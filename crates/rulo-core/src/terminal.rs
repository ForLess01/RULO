use crate::ipc::{TermModifiers, TermMouseAction, TermMouseButton};
use crate::process::{
    LiveProcessInfo, ResourceUsage, inspect_and_sample_pty, inspect_pty_process,
    sample_pty_tree_usage,
};
use crate::shell_integration::{OscEvent, OscScanner, ShellPromptState};
use crate::theme::{Rgba, Theme};
use crate::worktree::TabSetup;
use alacritty_terminal::event::{Event, EventListener};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::{ClipboardType, Config as TermConfig, Term, TermMode};
use alacritty_terminal::vte::ansi;
use parking_lot::Mutex;
use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};
use rulo_agents::program_status::PROBE_REPLY;
use rulo_agents::{ProgramStatus, StatusRecords, StatusReport};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering, fence};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

pub(crate) fn resolve_default_shell() -> (String, String) {
    #[cfg(unix)]
    {
        let shell = std::env::var("SHELL")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| {
                if cfg!(target_os = "macos") {
                    "/bin/zsh".to_string()
                } else if std::path::Path::new("/bin/bash").is_file() {
                    "/bin/bash".to_string()
                } else {
                    "/bin/sh".to_string()
                }
            });
        let title = std::path::Path::new(&shell)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("sh")
            .to_string();
        (shell, title)
    }
    #[cfg(windows)]
    {
        // Prefer PowerShell 7 (`pwsh.exe`), then Windows PowerShell, then `%COMSPEC%` / `cmd.exe`.
        for candidate in ["pwsh.exe", "powershell.exe"] {
            if find_in_path(candidate) {
                let title = candidate.trim_end_matches(".exe").to_string();
                return (candidate.to_string(), title);
            }
        }
        let comspec = std::env::var("COMSPEC")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "cmd.exe".to_string());
        let title = std::path::Path::new(&comspec)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("cmd")
            .to_string();
        (comspec, title)
    }
}

#[cfg(windows)]
fn find_in_path(bin: &str) -> bool {
    let Some(path_var) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path_var).any(|dir| dir.join(bin).is_file())
}

#[derive(Debug, Clone, Copy, Default)]
pub struct CellFlags {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub dim: bool,
    pub wide: bool,
    pub wide_spacer: bool,
    pub wrapline: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct RenderCell {
    pub ch: char,
    pub fg: Rgba,
    pub bg: Rgba,
    pub flags: CellFlags,
}

/// Shape of the terminal cursor as requested by the application (DECSCUSR).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CursorShapeKind {
    #[default]
    Block,
    Underline,
    Beam,
    HollowBlock,
}

impl CursorShapeKind {
    /// `Hidden` maps to the default block: visibility travels separately in `cursor_visible`.
    pub fn from_alacritty(shape: ansi::CursorShape) -> Self {
        match shape {
            ansi::CursorShape::Underline => Self::Underline,
            ansi::CursorShape::Beam => Self::Beam,
            ansi::CursorShape::HollowBlock => Self::HollowBlock,
            ansi::CursorShape::Block | ansi::CursorShape::Hidden => Self::Block,
        }
    }
}

#[derive(Debug, Clone)]
pub struct TerminalRenderSnapshot {
    pub cols: usize,
    pub rows: usize,
    pub cells: Vec<RenderCell>,
    pub cursor_col: usize,
    pub cursor_row: usize,
    pub cursor_visible: bool,
    pub cursor_shape: CursorShapeKind,
    pub display_offset: usize,
    pub title: String,
    pub term_mode: u32,
    pub hyperlinks: Vec<crate::ipc::CompactHyperlinkSpan>,
}

#[derive(Clone, Copy)]
struct TermDimensions {
    cols: usize,
    rows: usize,
}

impl Dimensions for TermDimensions {
    fn total_lines(&self) -> usize {
        self.rows
    }

    fn screen_lines(&self) -> usize {
        self.rows
    }

    fn columns(&self) -> usize {
        self.cols
    }
}

/// Upper bound on input bytes waiting for a child that stopped reading stdin. Past it,
/// new input is dropped instead of growing without limit.
const MAX_QUEUED_PTY_INPUT: usize = 4 * 1024 * 1024;
const PTY_WRITE_CHUNK: usize = 2048;
/// Queued small writes are merged up to this size; anything larger is a paste and is paced.
const PTY_COALESCE_LIMIT: usize = PTY_WRITE_CHUNK * 2;

/// Non-blocking handle to a PTY's input side.
///
/// Every write (keystrokes, pastes, mouse reports and replies to terminal queries such as
/// DA/DSR) goes through one queue drained by a dedicated `rulo-pty-writer` thread, in order.
/// A blocking `write` on the PTY master (input queue full because the child is busy and not
/// reading stdin) therefore stalls only that thread, never the PTY reader or a daemon client
/// thread. Blocking the reader was a deadlock: the child then blocks writing its output,
/// never drains stdin, and the reader holds the terminal lock the broadcaster needs.
#[derive(Clone)]
pub struct PtyInput {
    tx: mpsc::Sender<PtyInputItem>,
    queued: Arc<AtomicUsize>,
}

enum PtyInputItem {
    Bytes(Vec<u8>),
    /// Waits after every earlier item was written, so a pause before Enter is measured from
    /// the moment the text actually reached the child, not from when it was queued.
    Pause(Duration),
    /// Runs on the writer thread once every earlier item was written.
    Run(Box<dyn FnOnce() + Send>),
}

impl PtyInput {
    pub fn spawn(mut writer: Box<dyn Write + Send>) -> Self {
        let (tx, rx) = mpsc::channel::<PtyInputItem>();
        let queued = Arc::new(AtomicUsize::new(0));
        let pending = Arc::clone(&queued);
        let spawned = thread::Builder::new()
            .name("rulo-pty-writer".to_string())
            .spawn(move || {
                let mut broken = false;
                // An item taken from the queue while coalescing, handled next.
                let mut carried: Option<PtyInputItem> = None;
                // Ends when every sender (pane, terminal proxies) has been dropped.
                while let Some(item) = carried.take().or_else(|| rx.recv().ok()) {
                    let mut bytes = match item {
                        PtyInputItem::Bytes(bytes) => bytes,
                        PtyInputItem::Pause(pause) => {
                            if !broken {
                                thread::sleep(pause);
                            }
                            continue;
                        }
                        PtyInputItem::Run(action) => {
                            if !broken {
                                action();
                            }
                            continue;
                        }
                    };
                    // Merge keystrokes and mouse reports that queued up behind a slow child
                    // into one write, keeping order; pastes and pauses stay separate.
                    while bytes.len() < PTY_COALESCE_LIMIT {
                        match rx.try_recv() {
                            Ok(PtyInputItem::Bytes(more))
                                if bytes.len() + more.len() <= PTY_COALESCE_LIMIT =>
                            {
                                bytes.extend_from_slice(&more);
                            }
                            Ok(other) => {
                                carried = Some(other);
                                break;
                            }
                            Err(_) => break,
                        }
                    }
                    pending.fetch_sub(bytes.len(), Ordering::AcqRel);
                    if broken {
                        continue;
                    }
                    let paced = bytes.len() > PTY_COALESCE_LIMIT;
                    for chunk in bytes.chunks(PTY_WRITE_CHUNK) {
                        if writer.write_all(chunk).is_err() {
                            broken = true;
                            break;
                        }
                        let _ = writer.flush();
                        if paced {
                            // Large pastes: give the child a moment to drain its input queue.
                            thread::sleep(Duration::from_millis(2));
                        }
                    }
                }
            });
        if let Err(err) = spawned {
            tracing::error!("failed to spawn PTY writer thread: {err}");
        }
        Self { tx, queued }
    }

    /// Queues `bytes` for the child without blocking. Returns `false` when they were dropped
    /// because the child is not reading its input or the PTY is gone.
    pub fn send(&self, bytes: &[u8]) -> bool {
        if bytes.is_empty() {
            return true;
        }
        let before = self.queued.fetch_add(bytes.len(), Ordering::AcqRel);
        if before + bytes.len() > MAX_QUEUED_PTY_INPUT {
            self.queued.fetch_sub(bytes.len(), Ordering::AcqRel);
            tracing::warn!(
                "dropping {} byte(s) of PTY input: child is not reading its input",
                bytes.len()
            );
            return false;
        }
        if self.tx.send(PtyInputItem::Bytes(bytes.to_vec())).is_err() {
            self.queued.fetch_sub(bytes.len(), Ordering::AcqRel);
            return false;
        }
        true
    }

    /// Queues a pause between the input already queued and the input queued next.
    pub fn pause(&self, pause: Duration) {
        let _ = self.tx.send(PtyInputItem::Pause(pause));
    }

    /// Queues `action` to run on the writer thread once the input already queued was written.
    /// It must not block, and must not keep the pane alive (capture a `Weak`).
    pub fn then(&self, action: impl FnOnce() + Send + 'static) {
        let _ = self.tx.send(PtyInputItem::Run(Box::new(action)));
    }
}

#[derive(Clone)]
struct TermEventProxy {
    title: Arc<Mutex<String>>,
    /// Last text a program copied with OSC 52, until someone takes it.
    copied: Arc<Mutex<Option<String>>>,
    pty_writer: PtyInput,
    wake: Arc<dyn Fn() + Send + Sync>,
    exited: Arc<AtomicBool>,
    dirty_gen: Arc<AtomicU64>,
}

impl EventListener for TermEventProxy {
    fn send_event(&self, event: Event) {
        match event {
            Event::Title(title) => {
                *self.title.lock() = title;
                self.dirty_gen.fetch_add(1, Ordering::Release);
                (self.wake)();
            }
            Event::ResetTitle => {
                self.title.lock().clear();
                self.dirty_gen.fetch_add(1, Ordering::Release);
                (self.wake)();
            }
            Event::PtyWrite(text) => {
                // Runs on the PTY reader thread with the terminal locked: must never block.
                self.pty_writer.send(text.as_bytes());
            }
            Event::ClipboardStore(ClipboardType::Clipboard, text) => {
                *self.copied.lock() = Some(text);
                (self.wake)();
            }
            Event::Wakeup => {
                (self.wake)();
            }
            Event::Exit => {
                self.exited.store(true, Ordering::Relaxed);
                self.dirty_gen.fetch_add(1, Ordering::Release);
                (self.wake)();
            }
            _ => {}
        }
    }
}

struct AiOverlayState {
    saved_shell: Term<TermEventProxy>,
    saved_blocks: CommandBlockTracker,
    child_seen: bool,
    started_at: Instant,
}

/// What tells that the shell runs the launch line, and draws it no more. A shell takes the
/// highlight off a pasted command after Enter by drawing it again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OverlayStart {
    /// `OSC 133;C`, from a shell with the integration of RULO.
    CommandRuns,
    /// The shell stops taking bracketed pastes.
    PasteModeEnds,
}

/// `CSI ? 2004 l`, which ends bracketed paste mode.
const PASTE_MODE_OFF: &[u8] = b"\x1b[?2004l";

/// Puts the shell screen aside and gives the AI TUI an empty one.
fn start_ai_overlay(
    term: &mut Term<TermEventProxy>,
    blocks: &mut CommandBlockTracker,
    overlay: &Mutex<Option<AiOverlayState>>,
    proxy: &TermEventProxy,
) {
    let mut config = TermConfig::default();
    config.scrolling_history = SCROLLING_HISTORY_LIMIT;
    let dims = TermDimensions {
        cols: term.grid().columns(),
        rows: term.grid().screen_lines(),
    };
    let fresh = Term::new(config, &dims, proxy.clone());
    let fresh_blocks = CommandBlockTracker::new(std::path::Path::new(&blocks.current_cwd));
    *overlay.lock() = Some(AiOverlayState {
        saved_shell: std::mem::replace(term, fresh),
        saved_blocks: std::mem::replace(blocks, fresh_blocks),
        child_seen: false,
        started_at: Instant::now(),
    });
}

const MAX_TRACKED_BLOCKS: usize = 256;
const SCROLLING_HISTORY_LIMIT: usize = 4_000;

/// `CSI ? 2026 h`, which opens a synchronized update.
const SYNC_START_LEN: usize = 8;
/// Smallest read that suggests the program is still writing: macOS hands PTY output over in
/// 1 KiB pieces, Linux in 4 KiB ones. A typed key's echo is far below this.
const BURST_CHUNK: usize = 1024;
/// How long to wait for the rest of a burst before announcing what has arrived.
const BURST_GAP: Duration = Duration::from_millis(1);
/// A burst that keeps going is announced at the latest after this long.
const BURST_LIMIT: Duration = Duration::from_millis(8);
/// Bursts are only gathered after a quiet moment: right after an announcement the daemon is
/// already coalescing output for one frame.
const BURST_QUIET: Duration = Duration::from_millis(16);

/// Bytes the parser is holding back for an open synchronized update; `None` outside of one.
fn buffered_sync_bytes(parser: &ansi::Processor) -> Option<usize> {
    parser
        .sync_timeout()
        .sync_timeout()
        .map(|_| parser.sync_bytes_count())
}

/// Whether a chunk of `len` bytes got past the synchronized-update buffer and may have
/// changed the grid. `before` and `after` are the buffered bytes around parsing it.
fn chunk_reached_screen(len: usize, before: Option<usize>, after: Option<usize>) -> bool {
    match (before, after) {
        (_, None) => true,
        (None, Some(held)) => len > held + SYNC_START_LEN,
        (Some(old), Some(held)) => held != old + len,
    }
}

#[derive(Debug, Clone)]
struct TrackedBlock {
    id: u64,
    abs_start: i64,
    abs_output_start: i64,
    abs_end: i64,
    command: String,
    cwd: String,
    exit_code: Option<i32>,
    running: bool,
    started_at: Instant,
    duration_ms: Option<u64>,
}

struct CommandBlockTracker {
    next_id: u64,
    evicted_lines: i64,
    current_cwd: String,
    pending_prompt_abs: Option<i64>,
    pending_submitted_cmd: Option<String>,
    blocks: Vec<TrackedBlock>,
}

impl CommandBlockTracker {
    fn new(cwd: &std::path::Path) -> Self {
        Self {
            next_id: 1,
            evicted_lines: 0,
            current_cwd: cwd.display().to_string(),
            pending_prompt_abs: None,
            pending_submitted_cmd: None,
            blocks: Vec::new(),
        }
    }

    fn note_submitted_command(&mut self, cmd: &str) {
        let trimmed = cmd.trim();
        if !trimmed.is_empty() {
            self.pending_submitted_cmd = Some(trimmed.to_string());
        }
    }

    fn set_cwd(&mut self, cwd: &std::path::Path) {
        self.current_cwd = cwd.display().to_string();
    }

    /// Number of the first line of the screen, counting those that left the scrollback.
    fn screen_line(&self, term: &Term<TermEventProxy>) -> i64 {
        self.evicted_lines + term.grid().history_size() as i64
    }

    #[inline]
    fn cursor_abs(&self, term: &Term<TermEventProxy>) -> i64 {
        let grid = term.grid();
        self.evicted_lines + grid.history_size() as i64 + grid.cursor.point.line.0 as i64
    }

    fn advance_slice(
        &mut self,
        term: &mut Term<TermEventProxy>,
        parser: &mut ansi::Processor,
        slice: &[u8],
    ) {
        if slice.is_empty() {
            return;
        }
        let alt_before = term.mode().contains(TermMode::ALT_SCREEN);
        let prev_hist = term.grid().history_size();
        let prev_cursor_line = term.grid().cursor.point.line.0;
        let screen_lines = term.grid().screen_lines() as i32;

        parser.advance(term, slice);

        let alt_after = term.mode().contains(TermMode::ALT_SCREEN);
        if alt_before || alt_after {
            return;
        }
        let new_hist = term.grid().history_size();
        if new_hist == 0 && prev_hist > 0 {
            self.blocks.clear();
            self.pending_prompt_abs = None;
            self.evicted_lines = 0;
            return;
        }
        if prev_hist >= SCROLLING_HISTORY_LIMIT && new_hist >= SCROLLING_HISTORY_LIMIT {
            let lfs = slice.iter().filter(|&&b| b == b'\n').count() as i32;
            let overflow = (prev_cursor_line + lfs).saturating_sub(screen_lines - 1);
            if overflow > 0 {
                self.evicted_lines += overflow as i64;
            }
        }
        let cur_abs = self.cursor_abs(term);
        if let Some(last) = self.blocks.last_mut()
            && last.running
            && cur_abs > last.abs_end
        {
            last.abs_end = cur_abs;
        }
    }

    fn on_prompt_event(&mut self, term: &Term<TermEventProxy>, st: ShellPromptState) {
        if term.mode().contains(TermMode::ALT_SCREEN) {
            return;
        }
        let cur_abs = self.cursor_abs(term);
        match st {
            ShellPromptState::Prompt => {
                if let Some(last) = self.blocks.last_mut()
                    && last.running
                {
                    last.running = false;
                    last.duration_ms = Some(last.started_at.elapsed().as_millis() as u64);
                    last.abs_end = trim_trailing_blank(
                        term,
                        self.evicted_lines,
                        cur_abs.saturating_sub(1),
                        last.abs_start,
                    );
                }
                self.pending_prompt_abs = Some(cur_abs);
            }
            ShellPromptState::CommandInput => {
                if self.pending_prompt_abs.is_none() {
                    self.pending_prompt_abs = Some(cur_abs);
                }
            }
            ShellPromptState::Running => {
                if let Some(last) = self.blocks.last_mut()
                    && last.running
                {
                    last.running = false;
                    last.duration_ms = Some(last.started_at.elapsed().as_millis() as u64);
                }
                let abs_start = self
                    .pending_prompt_abs
                    .take()
                    .unwrap_or(cur_abs)
                    .min(cur_abs);
                let command = self
                    .pending_submitted_cmd
                    .take()
                    .unwrap_or_else(|| self.extract_command_text(term, abs_start, cur_abs));
                let id = self.next_id;
                self.next_id = self.next_id.wrapping_add(1).max(1);
                self.blocks.push(TrackedBlock {
                    id,
                    abs_start,
                    abs_output_start: cur_abs,
                    abs_end: cur_abs,
                    command,
                    cwd: self.current_cwd.clone(),
                    exit_code: None,
                    running: true,
                    started_at: Instant::now(),
                    duration_ms: None,
                });
                if self.blocks.len() > MAX_TRACKED_BLOCKS {
                    let drop_n = self.blocks.len() - MAX_TRACKED_BLOCKS;
                    self.blocks.drain(..drop_n);
                }
            }
            ShellPromptState::CommandDone(exit_code) => {
                let evicted = self.evicted_lines;
                let Some(last) = self.blocks.last_mut() else {
                    return;
                };
                if last.running {
                    last.running = false;
                    last.exit_code = exit_code;
                    last.duration_ms = Some(last.started_at.elapsed().as_millis() as u64);
                    let end_candidate = trim_trailing_blank(term, evicted, cur_abs, last.abs_start);
                    last.abs_end = end_candidate.max(last.abs_start);
                }
            }
            ShellPromptState::Unknown => {}
        }
    }

    fn extract_command_text(
        &self,
        term: &Term<TermEventProxy>,
        abs_start: i64,
        abs_cmd_end: i64,
    ) -> String {
        let grid = term.grid();
        let hist = grid.history_size() as i64;
        let screen = grid.screen_lines() as i64;
        let cols = grid.columns();
        let scan_end = abs_cmd_end.min(abs_start + 3);
        let mut fallback = String::new();
        for abs_row in (abs_start..=scan_end).rev() {
            let rel = abs_row - self.evicted_lines - hist;
            if rel < -hist || rel >= screen {
                continue;
            }
            let line = Line(rel as i32);
            let mut s = String::with_capacity(cols);
            for c in 0..cols {
                s.push(grid[Point::new(line, Column(c))].c);
            }
            let trimmed = s.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Some(cmd) = extract_command_after_prompt_glyph(trimmed) {
                return cmd;
            }
            if fallback.is_empty() {
                fallback = trimmed.to_string();
            }
        }
        fallback
    }

    fn visible_blocks(&self, term: &Term<TermEventProxy>) -> Vec<crate::ipc::CompactCommandBlock> {
        if self.blocks.is_empty() || term.mode().contains(TermMode::ALT_SCREEN) {
            return Vec::new();
        }
        let grid = term.grid();
        let hist = grid.history_size() as i64;
        let rows = grid.screen_lines();
        if rows == 0 {
            return Vec::new();
        }
        let display_offset = grid.display_offset() as i64;
        let viewport_top = self.evicted_lines + hist - display_offset;
        let viewport_bot = viewport_top + rows as i64 - 1;
        let mut out = Vec::new();
        for b in &self.blocks {
            if b.abs_end < viewport_top || b.abs_start > viewport_bot {
                continue;
            }
            let row_start = (b.abs_start - viewport_top).clamp(0, rows as i64 - 1) as usize;
            let row_end = (b.abs_end - viewport_top).clamp(0, rows as i64 - 1) as usize;
            if row_start > row_end {
                continue;
            }
            let output_row_start =
                if b.abs_output_start >= viewport_top && b.abs_output_start <= viewport_bot {
                    let o = (b.abs_output_start - viewport_top) as usize;
                    (o >= row_start && o <= row_end).then_some(o)
                } else {
                    None
                };
            let duration_ms = if b.running {
                Some(b.started_at.elapsed().as_millis() as u64)
            } else {
                b.duration_ms
            };
            out.push(crate::ipc::CompactCommandBlock {
                id: b.id,
                row_start,
                row_end,
                output_row_start,
                top_clipped: b.abs_start < viewport_top,
                bottom_clipped: b.abs_end > viewport_bot,
                command: b.command.clone(),
                cwd: b.cwd.clone(),
                exit_code: b.exit_code,
                running: b.running,
                duration_ms,
            });
            if out.len() >= crate::ipc::MAX_SNAPSHOT_BLOCKS {
                break;
            }
        }
        out
    }
}

fn trim_trailing_blank(
    term: &Term<TermEventProxy>,
    evicted_lines: i64,
    mut candidate: i64,
    min_abs: i64,
) -> i64 {
    let grid = term.grid();
    let hist = grid.history_size() as i64;
    let screen = grid.screen_lines() as i64;
    let cols = grid.columns();
    while candidate > min_abs {
        let rel = candidate - evicted_lines - hist;
        if rel < -hist || rel >= screen {
            break;
        }
        let line = Line(rel as i32);
        let non_empty = (0..cols).any(|c| {
            let ch = grid[Point::new(line, Column(c))].c;
            ch != ' ' && ch != '\0'
        });
        if non_empty {
            break;
        }
        candidate -= 1;
    }
    candidate
}

fn extract_command_after_prompt_glyph(line: &str) -> Option<String> {
    for glyph in ['❯', '➜', '›', 'λ'] {
        if let Some(idx) = line.rfind(glyph) {
            let after = line[idx + glyph.len_utf8()..].trim();
            if !after.is_empty() {
                return Some(after.to_string());
            }
        }
    }
    for sep in ["% ", "$ ", "# "] {
        if let Some(idx) = line.find(sep) {
            let after = line[idx + sep.len()..].trim();
            if !after.is_empty() {
                return Some(after.to_string());
            }
        }
    }
    None
}

pub struct TerminalPane {
    term: Arc<Mutex<Term<TermEventProxy>>>,
    master: Arc<Mutex<Box<dyn MasterPty + Send>>>,
    writer: PtyInput,
    proxy: TermEventProxy,
    ai_overlay: Arc<Mutex<Option<AiOverlayState>>>,
    /// An AI CLI was launched, and its overlay starts when this happens.
    overlay_start: Arc<Mutex<Option<OverlayStart>>>,
    title: Arc<Mutex<String>>,
    osc7_cwd: Arc<Mutex<(Option<PathBuf>, u64)>>,
    prompt_state: Arc<Mutex<ShellPromptState>>,
    program_status: Arc<Mutex<StatusRecords>>,
    blocks: Arc<Mutex<CommandBlockTracker>>,
    cwd: PathBuf,
    command_hint: String,
    child_pid: Option<u32>,
    last_output: Arc<Mutex<Instant>>,
    exited: Arc<AtomicBool>,
    dirty_gen: Arc<AtomicU64>,
    on_screen: Arc<AtomicBool>,
    size: Arc<Mutex<(usize, usize)>>,
    killer: Mutex<Box<dyn ChildKiller + Send + Sync>>,
}

/// What a new pane runs.
enum Start<'a> {
    /// The command, if any, and then a shell.
    Command(Option<&'a str>),
    /// Only the command.
    Service(&'a str),
    Setup(&'a TabSetup),
}

impl TerminalPane {
    pub fn spawn(
        cwd: PathBuf,
        initial_command: Option<&str>,
        cols: usize,
        rows: usize,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Self, String> {
        Self::spawn_started_by(cwd, Start::Command(initial_command), cols, rows, wake)
    }

    /// Runs the user's setup and then opens a shell, also when the setup fails or is interrupted.
    pub fn spawn_with_setup(
        cwd: PathBuf,
        setup: &TabSetup,
        cols: usize,
        rows: usize,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Self, String> {
        Self::spawn_started_by(cwd, Start::Setup(setup), cols, rows, wake)
    }

    /// Runs `command` through the login shell like `spawn`, but without the trailing
    /// interactive shell: the PTY exits when the command exits. For daemon-owned services
    /// that must be noticed (and restarted) when they die, instead of dropping to a prompt.
    pub fn spawn_service(
        cwd: PathBuf,
        command: &str,
        cols: usize,
        rows: usize,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Self, String> {
        Self::spawn_started_by(cwd, Start::Service(command), cols, rows, wake)
    }

    fn spawn_started_by(
        cwd: PathBuf,
        start: Start<'_>,
        cols: usize,
        rows: usize,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Self, String> {
        let (initial_command, shell_after_command, setup) = match start {
            Start::Command(command) => (command, true, None),
            Start::Service(command) => (Some(command), false, None),
            Start::Setup(setup) => (Some(setup.command.as_str()), true, Some(setup)),
        };
        // Words in a setup, such as the name of an agent, say nothing about what the pane runs.
        let shown_command = initial_command.filter(|_| setup.is_none());
        let (cols, rows) = clamp_pty_dims(cols, rows);
        let pty_system = native_pty_system();
        let pair = pty_system
            .openpty(PtySize {
                rows: rows as u16,
                cols: cols as u16,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| format!("failed to open PTY: {e}"))?;

        let (shell, shell_title) = resolve_default_shell();
        let mut cmd = CommandBuilder::new(&shell);
        #[cfg(unix)]
        {
            if let Some(setup) = setup {
                // Ctrl+C ends the setup and not this script, which has the shell to open. With job
                // control (`set -m`) the script also gets the terminal back to hand it over.
                cmd = CommandBuilder::new("/bin/sh");
                cmd.arg("-c");
                cmd.arg(r#"set -m; trap : INT; "$1" -l -i -c "$2"; set +m; exec "$1" -l"#);
                // The outer shell owns job control. Interactive bash otherwise
                // puts each program in a separate group and can run the next
                // command after Ctrl+C interrupts the foreground program.
                let command = if shell_title == "bash" {
                    format!("set +m; trap 'exit 130' INT;\n{}", setup.command)
                } else {
                    setup.command.clone()
                };
                cmd.args(["rulo", &shell, &command]);
            } else if let Some(agent_cmd) = initial_command {
                cmd.arg("-l");
                cmd.arg("-i");
                cmd.arg("-c");
                if shell_after_command {
                    cmd.arg(format!("{agent_cmd}; exec {shell} -l"));
                } else {
                    cmd.arg(agent_cmd);
                }
            } else {
                cmd.arg("-l");
            }
        }
        #[cfg(windows)]
        {
            let lower = shell.to_ascii_lowercase();
            let is_pwsh = lower.contains("pwsh") || lower.contains("powershell");
            if let Some(agent_cmd) = initial_command {
                if is_pwsh {
                    cmd.arg("-NoLogo");
                    if shell_after_command {
                        cmd.arg("-NoExit");
                    }
                    cmd.arg("-Command");
                    cmd.arg(agent_cmd);
                } else {
                    cmd.arg(if shell_after_command { "/K" } else { "/C" });
                    cmd.arg(agent_cmd);
                }
            } else if is_pwsh {
                cmd.arg("-NoLogo");
            }
        }
        cmd.cwd(&cwd);
        for var in crate::env_sanitize::inherited_env_removals_current() {
            cmd.env_remove(var);
        }
        for (name, value) in setup.iter().flat_map(|setup| &setup.env) {
            cmd.env(name, value);
        }
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        cmd.env("TERM_PROGRAM", "RULO");
        cmd.env("TERM_PROGRAM_VERSION", env!("CARGO_PKG_VERSION"));
        #[cfg(unix)]
        {
            if std::env::var("LANG").is_err() {
                cmd.env("LANG", "en_US.UTF-8");
            }
            if std::env::var("LC_ALL").is_err() {
                cmd.env("LC_ALL", "en_US.UTF-8");
            }
            // Automatic zsh shell integration (OSC 7 CWD + OSC 133 prompt markers) via ZDOTDIR.
            // Never injected into daemon service panes (`shell_after_command == false`).
            if shell_after_command
                && crate::shell_integration::is_zsh_shell(&shell)
                && crate::config::AppConfig::load().shell_integration
            {
                let state_dir = crate::ipc::default_state_dir();
                match crate::shell_integration::prepare_zsh_integration_dir(&state_dir) {
                    Ok(zsh_dir) => {
                        match std::env::var_os("ZDOTDIR") {
                            Some(orig) if std::path::Path::new(&orig) != zsh_dir => {
                                cmd.env("RULO_ORIG_ZDOTDIR", orig);
                            }
                            _ => {
                                cmd.env_remove("RULO_ORIG_ZDOTDIR");
                            }
                        }
                        cmd.env("ZDOTDIR", &zsh_dir);
                        cmd.env("RULO_SHELL_INTEGRATION", "1");
                    }
                    Err(err) => {
                        tracing::debug!("skipping zsh shell integration: {err}");
                    }
                }
            }
        }

        let mut child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|e| format!("failed to spawn shell/agent: {e}"))?;
        let child_pid = child.process_id();
        let killer = Mutex::new(child.clone_killer());
        drop(pair.slave);

        let writer = PtyInput::spawn(
            pair.master
                .take_writer()
                .map_err(|e| format!("failed to acquire PTY writer: {e}"))?,
        );
        let mut reader = pair
            .master
            .try_clone_reader()
            .map_err(|e| format!("failed to clone PTY reader: {e}"))?;

        let title = Arc::new(Mutex::new(
            shown_command.map(str::to_string).unwrap_or(shell_title),
        ));
        let osc7_cwd: Arc<Mutex<(Option<PathBuf>, u64)>> = Arc::new(Mutex::new((None, 0)));
        let prompt_state: Arc<Mutex<ShellPromptState>> =
            Arc::new(Mutex::new(ShellPromptState::Unknown));
        let program_status = Arc::new(Mutex::new(StatusRecords::default()));
        let exited = Arc::new(AtomicBool::new(false));
        let dirty_gen = Arc::new(AtomicU64::new(1));
        let last_output = Arc::new(Mutex::new(Instant::now() - Duration::from_secs(60)));
        let on_screen = Arc::new(AtomicBool::new(true));
        let wake: Arc<dyn Fn() + Send + Sync> = {
            let on_screen = Arc::clone(&on_screen);
            Arc::new(move || {
                // Pairs with the fence in `set_on_screen`.
                fence(Ordering::SeqCst);
                if on_screen.load(Ordering::Relaxed) {
                    (wake)();
                }
            })
        };

        let proxy = TermEventProxy {
            title: Arc::clone(&title),
            copied: Arc::default(),
            pty_writer: writer.clone(),
            wake: Arc::clone(&wake),
            exited: Arc::clone(&exited),
            dirty_gen: Arc::clone(&dirty_gen),
        };

        let mut config = TermConfig::default();
        config.scrolling_history = SCROLLING_HISTORY_LIMIT;
        let dims = TermDimensions { cols, rows };
        let term = Arc::new(Mutex::new(Term::new(config, &dims, proxy.clone())));
        let master: Arc<Mutex<Box<dyn MasterPty + Send>>> = Arc::new(Mutex::new(pair.master));
        let ai_overlay: Arc<Mutex<Option<AiOverlayState>>> = Arc::new(Mutex::new(None));
        let overlay_start: Arc<Mutex<Option<OverlayStart>>> = Arc::default();
        let blocks: Arc<Mutex<CommandBlockTracker>> =
            Arc::new(Mutex::new(CommandBlockTracker::new(&cwd)));
        let size = Arc::new(Mutex::new((cols, rows)));

        // Background PTY reader thread
        {
            let term = Arc::clone(&term);
            let master = Arc::clone(&master);
            let ai_overlay = Arc::clone(&ai_overlay);
            let overlay_start = Arc::clone(&overlay_start);
            let proxy = proxy.clone();
            let osc7_cwd = Arc::clone(&osc7_cwd);
            let prompt_state = Arc::clone(&prompt_state);
            let program_status = Arc::clone(&program_status);
            let replies = writer.clone();
            let blocks = Arc::clone(&blocks);
            let size = Arc::clone(&size);
            let wake = Arc::clone(&wake);
            let exited = Arc::clone(&exited);
            let dirty_gen = Arc::clone(&dirty_gen);
            let last_output = Arc::clone(&last_output);
            thread::Builder::new()
                .name("rulo-pty-reader".to_string())
                .spawn(move || {
                    let mut parser: ansi::Processor = ansi::Processor::new();
                    let mut osc_scanner = OscScanner::new();
                    let mut osc_events: Vec<(usize, OscEvent)> = Vec::new();
                    let mut buf = [0u8; 16384];
                    let pty_fd = pty_poll_fd(&**master.lock());
                    // Start of the output that no client has been told about yet.
                    let mut unannounced: Option<Instant> = None;
                    let mut last_announced: Option<Instant> = None;
                    loop {
                        let sync_deadline = parser.sync_timeout().sync_timeout();
                        let wait = match (unannounced, sync_deadline) {
                            (Some(_), _) => Some(BURST_GAP),
                            (None, Some(at)) => Some(at.saturating_duration_since(Instant::now())),
                            (None, None) => None,
                        };
                        if let (Some(fd), Some(wait)) = (pty_fd, wait)
                            && !pty_readable(fd, wait)
                        {
                            // A program that never closes its synchronized update must not
                            // freeze the pane.
                            if sync_deadline.is_some_and(|at| Instant::now() >= at) {
                                parser.stop_sync(&mut *term.lock());
                                dirty_gen.fetch_add(1, Ordering::Release);
                                unannounced = Some(Instant::now());
                            }
                            if unannounced.take().is_some() {
                                last_announced = Some(Instant::now());
                                (wake)();
                            }
                            continue;
                        }
                        match reader.read(&mut buf) {
                            Ok(0) => break,
                            Ok(n) => {
                                let chunk = &buf[..n];
                                let mut reached_screen = false;
                                let held_before = buffered_sync_bytes(&parser);
                                osc_events.clear();
                                osc_scanner.feed_with_offsets(chunk, &mut osc_events);
                                let had_events = !osc_events.is_empty();
                                // If an inline AI CLI overlay buffer is active, track the live
                                // foreground PGID (`tcgetpgrp`, ~1us) and seamlessly restore the
                                // saved shell buffer the instant the AI CLI exits back to the shell!
                                let mut restore_now = false;
                                {
                                    let mut ov_guard = ai_overlay.lock();
                                    if let Some(ref mut ov) = *ov_guard {
                                        let fg = foreground_pgid(&**master.lock());
                                        let at_shell = match (fg, child_pid) {
                                            (Some(fg_pid), Some(sh_pid)) if fg_pid > 0 => {
                                                fg_pid as u32 == sh_pid
                                            }
                                            _ => false,
                                        };
                                        if !at_shell {
                                            ov.child_seen = true;
                                        } else if ov.child_seen
                                            || ov.started_at.elapsed() > Duration::from_secs(2)
                                        {
                                            restore_now = true;
                                        }
                                    }
                                }

                                {
                                    let mut guard = term.lock();
                                    let mut tracker = blocks.lock();
                                    if restore_now {
                                        if let Some(ov) = ai_overlay.lock().take() {
                                            restore_shell_term(
                                                &mut *guard,
                                                ov.saved_shell,
                                                *size.lock(),
                                                Some(chunk),
                                            );
                                            *tracker = ov.saved_blocks;
                                            parser = ansi::Processor::new();
                                            reached_screen = true;
                                        }
                                    }
                                    let mut feed =
                                        |tracker: &mut CommandBlockTracker,
                                         term: &mut Term<TermEventProxy>,
                                         mut slice: &[u8]| {
                                            let waits = || {
                                                *overlay_start.lock()
                                                    == Some(OverlayStart::PasteModeEnds)
                                            };
                                            let start = |term: &mut Term<TermEventProxy>,
                                                         tracker: &mut CommandBlockTracker| {
                                                *overlay_start.lock() = None;
                                                start_ai_overlay(term, tracker, &ai_overlay, &proxy);
                                            };
                                            if waits()
                                                && let Some(at) = slice
                                                    .windows(PASTE_MODE_OFF.len())
                                                    .position(|w| w == PASTE_MODE_OFF)
                                            {
                                                let (head, rest) =
                                                    slice.split_at(at + PASTE_MODE_OFF.len());
                                                tracker.advance_slice(term, &mut parser, head);
                                                start(term, tracker);
                                                slice = rest;
                                            }
                                            tracker.advance_slice(term, &mut parser, slice);
                                            // The sequence came in two reads.
                                            if waits()
                                                && !term.mode().contains(TermMode::BRACKETED_PASTE)
                                            {
                                                start(term, tracker);
                                            }
                                        };
                                    let mut pos = 0usize;
                                    for (end_off, ev) in osc_events.drain(..) {
                                        let end_clamped = end_off.min(chunk.len());
                                        if end_clamped > pos {
                                            feed(
                                                &mut tracker,
                                                &mut guard,
                                                &chunk[pos..end_clamped],
                                            );
                                            pos = end_clamped;
                                        }
                                        match ev {
                                            OscEvent::Cwd(path) => {
                                                tracker.set_cwd(&path);
                                                let mut cwd_guard = osc7_cwd.lock();
                                                if cwd_guard.0.as_ref() != Some(&path) {
                                                    cwd_guard.0 = Some(path);
                                                    cwd_guard.1 =
                                                        cwd_guard.1.wrapping_add(1).max(1);
                                                }
                                            }
                                            OscEvent::Prompt(st) => {
                                                *prompt_state.lock() = st;
                                                if st == ShellPromptState::Prompt {
                                                    program_status.lock().program_ended();
                                                }
                                                tracker.on_prompt_event(&*guard, st);
                                                let mut start = overlay_start.lock();
                                                if *start == Some(OverlayStart::CommandRuns) {
                                                    match st {
                                                        ShellPromptState::Running => {
                                                            *start = None;
                                                            start_ai_overlay(
                                                                &mut guard,
                                                                &mut tracker,
                                                                &ai_overlay,
                                                                &proxy,
                                                            );
                                                        }
                                                        // The launch line was given up.
                                                        ShellPromptState::Prompt => *start = None,
                                                        _ => {}
                                                    }
                                                }
                                            }
                                            // Answered before the rest of the chunk, which may
                                            // hold the query that marks the end of the wait.
                                            OscEvent::Status(StatusReport::Probe) => {
                                                replies.send(PROBE_REPLY);
                                            }
                                            OscEvent::Status(report) => {
                                                program_status.lock().apply(report);
                                            }
                                            OscEvent::Reset => program_status.lock().clear(),
                                        }
                                    }
                                    if pos < chunk.len() {
                                        feed(&mut tracker, &mut guard, &chunk[pos..]);
                                    }
                                }
                                let now = Instant::now();
                                *last_output.lock() = now;
                                reached_screen |= had_events
                                    || chunk_reached_screen(
                                        n,
                                        held_before,
                                        buffered_sync_bytes(&parser),
                                    );
                                if !reached_screen {
                                    continue;
                                }
                                dirty_gen.fetch_add(1, Ordering::Release);
                                let since = *unannounced.get_or_insert(now);
                                let more_coming = pty_fd.is_some()
                                    && n >= BURST_CHUNK
                                    && now.saturating_duration_since(since) < BURST_LIMIT
                                    && last_announced.is_none_or(|at| {
                                        now.saturating_duration_since(at) >= BURST_QUIET
                                    });
                                if !more_coming {
                                    unannounced = None;
                                    last_announced = Some(now);
                                    (wake)();
                                }
                            }
                            Err(_) => break,
                        }
                    }
                    let _ = child.wait();
                    exited.store(true, Ordering::Relaxed);
                    dirty_gen.fetch_add(1, Ordering::Release);
                    (wake)();
                })
                .map_err(|e| format!("failed to spawn PTY reader thread: {e}"))?;
        }

        Ok(Self {
            term,
            master,
            writer,
            proxy,
            ai_overlay,
            overlay_start,
            title,
            osc7_cwd,
            prompt_state,
            program_status,
            blocks,
            cwd,
            command_hint: shown_command.unwrap_or("zsh").to_string(),
            child_pid,
            last_output,
            exited,
            dirty_gen,
            on_screen,
            size,
            killer,
        })
    }

    /// Terminates every running child/descendant process inside this pane while keeping
    /// the pane's shell alive (or letting an `initial_command; exec $SHELL` pane fall back
    /// to its interactive shell). Sends `SIGTERM` immediately and escalates surviving
    /// descendants to `SIGKILL` after a brief grace period.
    pub fn kill_child_processes(&self) -> usize {
        #[cfg(unix)]
        {
            if self.exited.load(Ordering::Acquire) {
                return 0;
            }
            let fg = foreground_pgid(&**self.master.lock())
                .filter(|&g| g > 1 && Some(g as u32) != self.child_pid);
            let pids = crate::process::collect_descendant_pids(fg, self.child_pid);
            if pids.is_empty() && fg.is_none() {
                return 0;
            }
            // SAFETY: signaling verified descendant PIDs and the pane's non-shell foreground group.
            unsafe {
                for &pid in &pids {
                    libc::kill(pid as libc::pid_t, libc::SIGTERM);
                }
                if let Some(g) = fg {
                    libc::kill(-g as libc::pid_t, libc::SIGTERM);
                }
            }
            let count = if pids.is_empty() { 1 } else { pids.len() };

            // Escalate any survivors to SIGKILL after a brief grace window, re-querying the
            // shell's live descendant tree right before signaling so a reaped PID reused by
            // an unrelated process is never touched.
            let shell_pid = self.child_pid;
            let exited = Arc::clone(&self.exited);
            let _ = thread::Builder::new()
                .name("rulo-pane-killall".to_string())
                .spawn(move || {
                    let deadline = Instant::now() + Duration::from_millis(300);
                    let group_alive =
                        || fg.is_some_and(|g| unsafe { libc::kill(-g as libc::pid_t, 0) } == 0);
                    while Instant::now() < deadline {
                        let any_desc = !exited.load(Ordering::Acquire)
                            && !crate::process::collect_descendant_pids(fg, shell_pid).is_empty();
                        if !any_desc && !group_alive() {
                            return;
                        }
                        thread::sleep(Duration::from_millis(30));
                    }
                    if !exited.load(Ordering::Acquire) {
                        for pid in crate::process::collect_descendant_pids(fg, shell_pid) {
                            unsafe {
                                libc::kill(pid as libc::pid_t, libc::SIGKILL);
                            }
                        }
                    }
                    if let Some(g) = fg
                        && unsafe { libc::kill(-g as libc::pid_t, 0) } == 0
                    {
                        unsafe {
                            libc::kill(-g as libc::pid_t, libc::SIGKILL);
                        }
                    }
                });
            count
        }
        #[cfg(not(unix))]
        {
            0
        }
    }

    /// Escalates to SIGKILL when the process (or its foreground group) is still alive after
    /// `grace`. `Drop` only sends SIGHUP, which a process that is still starting up, or one
    /// that ignores it, can survive. Call before dropping a pane whose process must die.
    #[cfg(unix)]
    pub fn kill_if_alive_after(&self, grace: Duration) {
        let Some(pid) = self.child_pid.map(|p| p as libc::pid_t) else {
            return;
        };
        let group = foreground_pgid(&**self.master.lock()).filter(|g| *g > 0);
        let exited = Arc::clone(&self.exited);
        let spawned = thread::Builder::new()
            .name("rulo-pty-reaper".to_string())
            .spawn(move || {
                let deadline = Instant::now() + grace;
                // The PTY reader reaps the child and then sets `exited`. Once the child is
                // reaped its pid (and group id) may be reused by an unrelated process, so
                // `exited` is checked before every signal and a probe alone is never trusted.
                let gone = || exited.load(Ordering::Acquire);
                // SAFETY: signal 0 only probes for existence.
                let group_alive = || group.is_some_and(|g| unsafe { libc::kill(-g, 0) } == 0);
                while Instant::now() < deadline
                    && ((!gone() && unsafe { libc::kill(pid, 0) } == 0) || group_alive())
                {
                    thread::sleep(Duration::from_millis(50));
                }
                // SAFETY: plain signal delivery. The child is signalled only while `exited` is
                // unset, so its pid is not reusable yet. The foreground group is signalled even
                // after the shell was reaped: a job-control shell can put the command in its
                // own group, which outlives the shell, and a group id cannot be reused while
                // any member of the group is still alive.
                unsafe {
                    if !gone() && libc::kill(pid, 0) == 0 {
                        libc::kill(pid, libc::SIGKILL);
                    }
                    if let Some(g) = group
                        && libc::kill(-g, 0) == 0
                    {
                        libc::kill(-g, libc::SIGKILL);
                    }
                }
            });
        if let Err(err) = spawned {
            tracing::warn!("could not start the PTY reaper thread: {err}");
        }
    }

    pub fn input(&self) -> PtyInput {
        self.writer.clone()
    }

    pub fn note_submitted_command(&self, cmd: &str) {
        self.blocks.lock().note_submitted_command(cmd);
    }

    pub fn write_bytes(&self, bytes: &[u8]) {
        self.writer.send(bytes);
    }

    pub fn send_text(&self, text: &str) {
        self.write_bytes(text.as_bytes());
    }

    pub fn submit_text(&self, text: &str) {
        self.send_text(text);
        thread::sleep(Duration::from_millis(35));
        self.write_bytes(b"\r");
    }

    pub fn send_named_keys(&self, keys: &[String]) {
        for key in keys {
            let seq: &[u8] = match key.to_ascii_lowercase().as_str() {
                "enter" | "return" => b"\r",
                "up" => b"\x1b[A",
                "down" => b"\x1b[B",
                "right" => b"\x1b[C",
                "left" => b"\x1b[D",
                "esc" | "escape" => b"\x1b",
                "tab" => b"\t",
                "space" => b" ",
                "backspace" => b"\x7f",
                "ctrl+c" => b"\x03",
                other => {
                    self.write_bytes(other.as_bytes());
                    continue;
                }
            };
            self.write_bytes(seq);
            thread::sleep(Duration::from_millis(20));
        }
    }

    pub fn resize(&self, cols: usize, rows: usize) {
        let (cols, rows) = clamp_pty_dims(cols, rows);
        {
            let mut size = self.size.lock();
            if *size == (cols, rows) {
                return;
            }
            *size = (cols, rows);
        }
        let _ = self.master.lock().resize(PtySize {
            rows: rows as u16,
            cols: cols as u16,
            pixel_width: 0,
            pixel_height: 0,
        });
        let dims = TermDimensions { cols, rows };
        self.term.lock().resize(dims);
        self.dirty_gen.fetch_add(1, Ordering::Release);
    }

    pub fn scroll_lines(&self, delta: i32) {
        let (_, pty_bytes) = self.scroll_at(delta, 0, 0, TermModifiers::default());
        if let Some(bytes) = pty_bytes {
            self.write_bytes(&bytes);
        }
    }

    /// Handles a mouse-wheel / trackpad scroll at `(col, row)`.
    ///
    /// Returns `(local_scrollback_changed, pty_bytes_to_write)`:
    /// - If the running TUI enabled mouse reporting (and Shift is not held), encodes SGR/X10 wheel
    ///   sequences for the PTY (enabling scroll in OpenCode, Claude Code, vim, tmux, etc.).
    /// - If in Alternate Screen with Alternate Scroll enabled, translates wheel to arrow keys.
    /// - Otherwise scrolls the terminal's local scrollback history.
    pub fn scroll_at(
        &self,
        delta: i32,
        col: usize,
        row: usize,
        mods: TermModifiers,
    ) -> (bool, Option<Vec<u8>>) {
        if delta == 0 {
            return (false, None);
        }
        let mut term = self.term.lock();
        let mode = *term.mode();
        let cols = term.grid().columns();
        let rows = term.grid().screen_lines();

        if let Some(bytes) = encode_scroll_report(mode, delta, col, row, cols, rows, mods) {
            return (false, Some(bytes));
        }

        let prev_offset = term.grid().display_offset();
        term.scroll_display(Scroll::Delta(delta));
        let changed = term.grid().display_offset() != prev_offset;
        if changed {
            self.dirty_gen.fetch_add(1, Ordering::Release);
        }
        (changed, None)
    }

    /// Encodes a mouse press/release/motion event for the PTY when the TUI requested mouse reporting.
    pub fn prepare_mouse_event(
        &self,
        button: TermMouseButton,
        action: TermMouseAction,
        col: usize,
        row: usize,
        mods: TermModifiers,
    ) -> Option<Vec<u8>> {
        let term = self.term.lock();
        let mode = *term.mode();
        let cols = term.grid().columns();
        let rows = term.grid().screen_lines();
        encode_mouse_report(mode, button, action, col, row, cols, rows, mods)
    }

    /// Prepares clipboard/dropped text for pasting into the PTY, honoring DECSET 2004 Bracketed Paste.
    pub fn prepare_paste_bytes(&self, text: &str) -> Vec<u8> {
        let mut term = self.term.lock();
        if term.grid().display_offset() > 0 {
            term.scroll_display(Scroll::Bottom);
            self.dirty_gen.fetch_add(1, Ordering::Release);
        }
        let bracketed = term.mode().contains(TermMode::BRACKETED_PASTE);
        encode_paste_bytes(text, bracketed)
    }

    /// Whether the program takes a paste as one piece of text, instead of as keys.
    pub fn takes_paste(&self) -> bool {
        self.term.lock().mode().contains(TermMode::BRACKETED_PASTE)
    }

    /// Encodes DECSET 1004 Focus In / Focus Out escape sequences when enabled by the TUI.
    pub fn prepare_focus_bytes(&self, focused: bool) -> Option<Vec<u8>> {
        let term = self.term.lock();
        if term.mode().contains(TermMode::FOCUS_IN_OUT) {
            Some(if focused {
                b"\x1b[I".to_vec()
            } else {
                b"\x1b[O".to_vec()
            })
        } else {
            None
        }
    }

    pub fn scroll_to_bottom(&self) {
        let mut term = self.term.lock();
        if term.grid().display_offset() > 0 {
            term.scroll_display(Scroll::Bottom);
            self.dirty_gen.fetch_add(1, Ordering::Release);
        }
    }

    /// When the user presses Enter in a shell prompt to launch an inline AI CLI
    /// (`agy`, `claude`, `codex`, `gemini`, `aider`, `goose`), saves the entire shell buffer
    /// (preserving all prior commands + the exact launch line) and swaps in a clean full-scrollback
    /// terminal buffer starting at `(0, 0)` for the AI TUI. When the AI CLI exits (`Ctrl+C` x2),
    /// the original shell buffer is automatically restored right below the launch line!
    ///
    /// Call it before sending Enter. The swap waits until the shell is done with the launch line,
    /// where the shell tells. Returns whether this is such a launch.
    pub fn enter_ai_overlay_if_launching(&self) -> bool {
        if self.ai_overlay.lock().is_some() {
            return false;
        }
        // Only trigger when the shell itself is the foreground process (never inside vim/AI chats)
        // When the foreground group or shell pid is unknown (always on Windows), the overlay could
        // never be restored, so never enter it.
        if !overlay_entry_allowed(foreground_pgid(&**self.master.lock()), self.child_pid) {
            return false;
        }

        let mut term = self.term.lock();
        if term.mode().contains(TermMode::ALT_SCREEN) {
            return false;
        }
        let cursor_line = term.grid().cursor.point.line.0;
        let cols = term.grid().columns();
        let mut line_str = String::with_capacity(cols);
        for col in 0..cols {
            let cell = &term.grid()[Point::new(Line(cursor_line), Column(col))];
            if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                continue;
            }
            line_str.push(cell.c);
        }
        if !is_ai_cli_launch_command(&line_str) {
            *self.overlay_start.lock() = None;
            return false;
        }

        let start = match *self.prompt_state.lock() {
            ShellPromptState::Prompt | ShellPromptState::CommandInput => {
                Some(OverlayStart::CommandRuns)
            }
            _ if term.mode().contains(TermMode::BRACKETED_PASTE) => {
                Some(OverlayStart::PasteModeEnds)
            }
            _ => None,
        };
        *self.overlay_start.lock() = start;
        if start.is_some() {
            return true;
        }
        let mut blocks = self.blocks.lock();
        start_ai_overlay(&mut term, &mut blocks, &self.ai_overlay, &self.proxy);
        self.dirty_gen.fetch_add(1, Ordering::Release);
        true
    }

    /// Safety-net restore called by the workspace monitor if the foreground process returned to the
    /// shell without a subsequent PTY read chunk yet.
    pub fn restore_ai_overlay_if_at_shell(&self) -> bool {
        let should_restore = {
            let ov_guard = self.ai_overlay.lock();
            if let Some(ref ov) = *ov_guard {
                let fg = foreground_pgid(&**self.master.lock());
                let at_shell = match (fg, self.child_pid) {
                    (Some(fg_pid), Some(sh_pid)) if fg_pid > 0 => fg_pid as u32 == sh_pid,
                    _ => false,
                };
                at_shell && (ov.child_seen || ov.started_at.elapsed() > Duration::from_secs(2))
            } else {
                false
            }
        };
        if !should_restore {
            return false;
        }
        let mut term = self.term.lock();
        let mut blocks = self.blocks.lock();
        if let Some(ov) = self.ai_overlay.lock().take() {
            restore_shell_term(&mut *term, ov.saved_shell, *self.size.lock(), None);
            *blocks = ov.saved_blocks;
            self.dirty_gen.fetch_add(1, Ordering::Release);
            return true;
        }
        false
    }

    /// Whether some client shows this pane. Output of a hidden one wakes nobody: agents
    /// working in other tabs must not make the window redraw an unchanged screen. After
    /// this returns, output is either in the current `dirty_gen` or wakes the clients.
    pub fn set_on_screen(&self, on_screen: bool) {
        self.on_screen.store(on_screen, Ordering::Relaxed);
        fence(Ordering::SeqCst);
    }

    #[cfg(test)]
    pub(crate) fn is_on_screen(&self) -> bool {
        self.on_screen.load(Ordering::Relaxed)
    }

    /// Goes up with every change of the screen.
    pub(crate) fn dirty_counter(&self) -> Arc<AtomicU64> {
        Arc::clone(&self.dirty_gen)
    }

    pub fn dirty_gen(&self) -> u64 {
        self.dirty_gen.load(Ordering::Acquire)
    }

    pub fn display_offset(&self) -> usize {
        self.term.lock().grid().display_offset()
    }

    /// Text that a program in the pane copied (OSC 52) since the last call.
    pub fn take_copied(&self) -> Option<String> {
        self.proxy.copied.lock().take()
    }

    pub fn title(&self) -> String {
        self.title.lock().clone()
    }

    pub fn cwd(&self) -> &PathBuf {
        &self.cwd
    }

    /// Latest local working directory reported via OSC 7 and its monotonic update counter.
    pub fn osc7_cwd(&self) -> (Option<PathBuf>, u64) {
        self.osc7_cwd.lock().clone()
    }

    /// Latest shell prompt/command lifecycle marker reported via OSC 133.
    pub fn shell_prompt_state(&self) -> ShellPromptState {
        *self.prompt_state.lock()
    }

    /// What the program in this pane says it is doing (OSC 7501).
    pub fn program_status(&self) -> Option<ProgramStatus> {
        self.program_status.lock().summary().cloned()
    }

    /// The chat the agent named in its reports.
    pub fn reported_chat(&self) -> Option<String> {
        self.program_status.lock().chat().map(str::to_owned)
    }

    /// Processes running in this pane besides its shell, children first.
    pub fn process_ids(&self) -> Vec<i32> {
        let fg_pgid = foreground_pgid(&**self.master.lock());
        crate::process::collect_descendant_pids(fg_pgid, self.child_pid)
    }

    /// Forgets what an agent said once it is no longer the one running.
    pub fn clear_program_status(&self) {
        self.program_status.lock().forget();
    }

    pub fn command_hint(&self) -> &str {
        &self.command_hint
    }

    pub fn child_pid(&self) -> Option<u32> {
        self.child_pid
    }

    /// Inspects the live foreground process group & CWD inside this PTY using native OS APIs.
    pub fn live_process_info(&self) -> LiveProcessInfo {
        let fg_pgid = foreground_pgid(&**self.master.lock());
        inspect_pty_process(fg_pgid, self.child_pid)
    }

    /// Samples aggregated RSS memory and cumulative CPU time for this pane's live process tree.
    pub fn live_resource_usage(&self) -> ResourceUsage {
        let fg_pgid = foreground_pgid(&**self.master.lock());
        sample_pty_tree_usage(fg_pgid, self.child_pid)
    }

    /// Inspects foreground process info and optionally samples CPU/RSS in a single tree traversal.
    pub fn live_process_and_usage(
        &self,
        sample_resources: bool,
    ) -> (LiveProcessInfo, Option<ResourceUsage>) {
        let fg_pgid = foreground_pgid(&**self.master.lock());
        inspect_and_sample_pty(fg_pgid, self.child_pid, sample_resources)
    }

    /// Extracts text between two `(row, col)` visible grid coordinates for clipboard copy.
    pub fn extract_selection_text(&self, a: (usize, usize), b: (usize, usize)) -> String {
        let term = self.term.lock();
        let last = term.grid().screen_lines().saturating_sub(1);
        let offset = term.grid().display_offset() as i32;
        let place = |(row, col): (usize, usize)| (row.min(last) as i32 - offset, col);
        text_between(&term, place(a), place(b))
    }

    /// Extracts text between two `(line, col)` places of the scrollback or the screen, with the
    /// numbers of `CompactPaneSnapshot::line_at_row`.
    pub fn extract_lines(&self, a: (i64, usize), b: (i64, usize)) -> String {
        let term = self.term.lock();
        let screen = self.blocks.lock().screen_line(&term);
        let (oldest, last) = (
            -(term.grid().history_size() as i64),
            term.grid().screen_lines() as i64 - 1,
        );
        let (start, end) = if a <= b { (a, b) } else { (b, a) };
        let (start, end) = ((start.0 - screen, start.1), (end.0 - screen, end.1));
        if end.0 < oldest || start.0 > last {
            return String::new();
        }
        let start = if start.0 < oldest { (oldest, 0) } else { start };
        let end = if end.0 > last {
            (last, usize::MAX)
        } else {
            end
        };
        text_between(&term, (start.0 as i32, start.1), (end.0 as i32, end.1))
    }

    pub fn is_alive(&self) -> bool {
        !self.exited.load(Ordering::Relaxed)
    }

    pub fn is_recently_active(&self, within: Duration) -> bool {
        self.last_output.lock().elapsed() <= within
    }

    pub fn last_output_instant(&self) -> Instant {
        *self.last_output.lock()
    }

    /// Extracts plain visible screen text for agent detection & smart preview.
    pub fn extract_screen_text(&self) -> String {
        let term = self.term.lock();
        let grid = term.grid();
        let cols = grid.columns();
        let rows = grid.screen_lines();
        let mut out = String::with_capacity(rows * (cols + 1));

        for row in 0..rows {
            let line = Line(row as i32);
            let mut line_str = String::with_capacity(cols);
            for col in 0..cols {
                let cell = &grid[Point::new(line, Column(col))];
                if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                    continue;
                }
                line_str.push(cell.c);
            }
            let trimmed = line_str.trim_end();
            out.push_str(trimmed);
            out.push('\n');
        }
        out
    }

    /// Captures a lock-free renderable snapshot of the visible terminal grid.
    pub fn snapshot(&self, theme: &Theme) -> TerminalRenderSnapshot {
        let term = self.term.lock();
        let grid = term.grid();
        let cols = grid.columns();
        let rows = grid.screen_lines();
        let display_offset = grid.display_offset();
        let cursor_point = grid.cursor.point;
        let content = term.renderable_content();
        let cursor_visible = display_offset == 0
            && !matches!(
                content.cursor.shape,
                alacritty_terminal::vte::ansi::CursorShape::Hidden
            );
        let cursor_shape = CursorShapeKind::from_alacritty(content.cursor.shape);

        let mut cells = vec![
            RenderCell {
                ch: ' ',
                fg: theme.terminal_fg,
                bg: theme.terminal_bg,
                flags: CellFlags::default(),
            };
            cols * rows
        ];

        let mut hyperlinks = Vec::new();
        let offset_i32 = display_offset as i32;
        for row in 0..rows {
            let grid_line = Line(row as i32 - offset_i32);
            let mut active_hl: Option<crate::ipc::CompactHyperlinkSpan> = None;
            for col in 0..cols {
                let cell = &grid[Point::new(grid_line, Column(col))];
                let flags = cell.flags;
                let mut fg = theme.resolve_color(cell.fg, true);
                let mut bg = theme.resolve_color(cell.bg, false);
                if flags.contains(Flags::INVERSE) {
                    std::mem::swap(&mut fg, &mut bg);
                }
                if flags.contains(Flags::DIM) {
                    fg = Rgba::new(fg.r * 0.65, fg.g * 0.65, fg.b * 0.65, fg.a);
                }
                if flags.contains(Flags::HIDDEN) {
                    fg = bg;
                }
                cells[row * cols + col] = RenderCell {
                    ch: cell.c,
                    fg,
                    bg,
                    flags: CellFlags {
                        bold: flags.contains(Flags::BOLD),
                        italic: flags.contains(Flags::ITALIC),
                        underline: flags.contains(Flags::UNDERLINE),
                        dim: flags.contains(Flags::DIM),
                        wide: flags.contains(Flags::WIDE_CHAR),
                        wide_spacer: flags.contains(Flags::WIDE_CHAR_SPACER),
                        wrapline: flags.contains(Flags::WRAPLINE),
                    },
                };
                record_cell_hyperlink(&mut hyperlinks, &mut active_hl, row, col, cell.hyperlink());
            }
            flush_cell_hyperlink(&mut hyperlinks, &mut active_hl);
        }

        let cursor_row = (cursor_point.line.0.max(0) as usize).min(rows.saturating_sub(1));
        let cursor_col = cursor_point.column.0.min(cols.saturating_sub(1));
        let term_mode = term.mode().bits();
        drop(term);

        TerminalRenderSnapshot {
            cols,
            rows,
            cells,
            cursor_col,
            cursor_row,
            cursor_visible,
            cursor_shape,
            display_offset,
            title: self.title.lock().clone(),
            term_mode,
            hyperlinks,
        }
    }

    /// Captures a compact IPC-ready snapshot directly from the terminal grid in a single pass,
    /// encoding theme-dependent colors (default fg/bg, cursor, ANSI 0..15) as semantic tags so
    /// every client resolves them locally against its own active theme.
    pub fn snapshot_compact_semantic(&self) -> crate::ipc::CompactPaneSnapshot {
        self.compact_snapshot(false)
    }

    /// The same with the scrollback that a client can show in the empty rows of an agent.
    pub fn snapshot_compact_with_spare_rows(&self) -> crate::ipc::CompactPaneSnapshot {
        self.compact_snapshot(true)
    }

    fn compact_snapshot(&self, spare_rows: bool) -> crate::ipc::CompactPaneSnapshot {
        let term = self.term.lock();
        let grid = term.grid();
        let cols = grid.columns();
        let rows = grid.screen_lines();
        let display_offset = grid.display_offset();
        let cursor_point = grid.cursor.point;
        let content = term.renderable_content();
        let cursor_visible = display_offset == 0
            && !matches!(
                content.cursor.shape,
                alacritty_terminal::vte::ansi::CursorShape::Hidden
            );
        let cursor_shape = CursorShapeKind::from_alacritty(content.cursor.shape);

        let mut cells = Vec::with_capacity(cols * rows);
        let mut hyperlinks = Vec::new();
        let offset_i32 = display_offset as i32;
        for row in 0..rows {
            let grid_line = Line(row as i32 - offset_i32);
            let mut active_hl: Option<crate::ipc::CompactHyperlinkSpan> = None;
            for col in 0..cols {
                let cell = &grid[Point::new(grid_line, Column(col))];
                cells.push(pack_cell(cell));
                record_cell_hyperlink(&mut hyperlinks, &mut active_hl, row, col, cell.hyperlink());
            }
            flush_cell_hyperlink(&mut hyperlinks, &mut active_hl);
        }

        let cursor_row = (cursor_point.line.0.max(0) as usize).min(rows.saturating_sub(1));
        let cursor_col = cursor_point.column.0.min(cols.saturating_sub(1));
        let term_mode = term.mode().bits();
        let (blocks, top_line) = {
            let tracker = self.blocks.lock();
            let top_line = tracker.screen_line(&term) - display_offset as i64;
            (tracker.visible_blocks(&term), top_line)
        };
        let (spare_rows, spare_skip) = if spare_rows {
            rows_for_the_gap(&term)
        } else {
            (Vec::new(), 0)
        };
        drop(term);

        crate::ipc::CompactPaneSnapshot {
            cols,
            rows,
            cells,
            cursor_col,
            cursor_row,
            cursor_visible,
            cursor_shape,
            display_offset,
            title: self.title.lock().clone(),
            term_mode,
            semantic_colors: true,
            hyperlinks,
            blocks,
            spare_rows,
            filled_rows: 0,
            top_line: Some(top_line),
            spare_skip,
        }
    }

    /// Captures a compact IPC-ready snapshot with concrete colors pre-resolved against `theme`.
    pub fn snapshot_compact(&self, theme: &Theme) -> crate::ipc::CompactPaneSnapshot {
        self.snapshot_compact_semantic().resolve_legacy(theme)
    }
}

fn pack_cell(cell: &Cell) -> crate::ipc::CompactCell {
    let flags = cell.flags;
    let mut fg = crate::ipc::pack_terminal_color(cell.fg);
    let mut bg = crate::ipc::pack_terminal_color(cell.bg);
    if flags.contains(Flags::INVERSE) {
        std::mem::swap(&mut fg, &mut bg);
    }
    if flags.contains(Flags::DIM) {
        fg = crate::ipc::dim_packed_color(fg);
    }
    if flags.contains(Flags::HIDDEN) {
        fg = bg;
    }
    let mut packed_flags = 0u8;
    if flags.contains(Flags::BOLD) {
        packed_flags |= 1 << 0;
    }
    if flags.contains(Flags::ITALIC) {
        packed_flags |= 1 << 1;
    }
    if flags.contains(Flags::UNDERLINE) {
        packed_flags |= 1 << 2;
    }
    if flags.contains(Flags::DIM) {
        packed_flags |= 1 << 3;
    }
    if flags.contains(Flags::WIDE_CHAR) {
        packed_flags |= 1 << 4;
    }
    if flags.contains(Flags::WIDE_CHAR_SPACER) {
        packed_flags |= 1 << 5;
    }
    if flags.contains(Flags::WRAPLINE) {
        packed_flags |= crate::ipc::CELL_FLAG_WRAPLINE;
    }
    crate::ipc::CompactCell(cell.c, fg, bg, packed_flags)
}

/// Text between two places of the grid, both included; the lines of the scrollback are negative.
fn text_between(term: &Term<TermEventProxy>, a: (i32, usize), b: (i32, usize)) -> String {
    let grid = term.grid();
    let (cols, rows) = (grid.columns(), grid.screen_lines());
    if rows == 0 || cols == 0 {
        return String::new();
    }
    let (start, end) = if a <= b { (a, b) } else { (b, a) };
    let mut lines = Vec::new();
    for line in start.0..=end.0 {
        let first = if line == start.0 { start.1 } else { 0 };
        let last = if line == end.0 { end.1 } else { cols };
        let text: String = (first.min(cols - 1)..=last.min(cols - 1))
            .map(|col| &grid[Point::new(Line(line), Column(col))])
            .filter(|cell| !cell.flags.contains(Flags::WIDE_CHAR_SPACER))
            .map(|cell| cell.c)
            .collect();
        lines.push(text.trim_end().to_string());
    }
    lines.join("\n")
}

/// The scrollback that fits in the empty rows under what the program draws, oldest first, and
/// how many lines after it are left out.
///
/// A program on the main screen that closes a menu or a panel leaves those rows empty, and the
/// lines that the panel pushed out stay in the scrollback.
fn rows_for_the_gap(term: &Term<TermEventProxy>) -> (Vec<crate::ipc::CompactCell>, usize) {
    let grid = term.grid();
    let (cols, rows) = (grid.columns(), grid.screen_lines() as i32);
    if term.mode().contains(TermMode::ALT_SCREEN) || grid.display_offset() > 0 {
        return (Vec::new(), 0);
    }
    let row = |line: i32| (0..cols).map(move |c| &grid[Point::new(Line(line), Column(c))]);
    let empty = |line: i32| {
        row(line).all(|cell| {
            matches!(cell.c, ' ' | '\0')
                && cell.bg == ansi::Color::Named(ansi::NamedColor::Background)
                && !cell.flags.contains(Flags::INVERSE)
        })
    };
    let last = (0..rows).rev().find(|&line| !empty(line)).unwrap_or(0);
    let gap = rows - 1 - last.max(grid.cursor.point.line.0);
    let oldest = -(grid.history_size() as i32);
    // Programs draw their first lines again when everything fits, which leaves the ones that
    // scrolled away twice.
    let same = |a: i32, b: i32| row(a).map(|c| c.c).eq(row(b).map(|c| c.c));
    // Short lines, such as a lone brace, are often the same by chance.
    let tells = |n: i32| {
        let ink = (0..n).flat_map(row).filter(|c| !matches!(c.c, ' ' | '\0'));
        ink.take(8).count() == 8
    };
    let mut end = 0;
    if gap > 0 {
        while let Some(twice) = (1..=last.min(end - oldest))
            .rev()
            .find(|&n| (0..n).all(|i| same(end - n + i, i)) && tells(n))
        {
            end -= twice;
        }
    }
    let start = (end - gap).max(oldest);
    let rows = (start..end).flat_map(row).map(pack_cell).collect();
    (rows, -end as usize)
}

fn flush_cell_hyperlink(
    out: &mut Vec<crate::ipc::CompactHyperlinkSpan>,
    active: &mut Option<crate::ipc::CompactHyperlinkSpan>,
) {
    if let Some(span) = active.take()
        && out.len() < crate::ipc::MAX_SNAPSHOT_HYPERLINKS
    {
        out.push(span);
    }
}

fn record_cell_hyperlink(
    out: &mut Vec<crate::ipc::CompactHyperlinkSpan>,
    active: &mut Option<crate::ipc::CompactHyperlinkSpan>,
    row: usize,
    col: usize,
    hl: Option<alacritty_terminal::term::cell::Hyperlink>,
) {
    let Some(hl) = hl else {
        flush_cell_hyperlink(out, active);
        return;
    };
    let uri = hl.uri();
    if uri.is_empty() || uri.len() > crate::ipc::MAX_HYPERLINK_URI_BYTES {
        flush_cell_hyperlink(out, active);
        return;
    }
    let id = hl.id();
    let id_opt = if !id.is_empty() && id.len() <= crate::ipc::MAX_HYPERLINK_ID_BYTES {
        Some(id)
    } else {
        None
    };

    if let Some(cur) = active.as_mut()
        && cur.row == row
        && cur.col_end + 1 == col
        && cur.uri == uri
        && cur.id.as_deref() == id_opt
    {
        cur.col_end = col;
        return;
    }
    flush_cell_hyperlink(out, active);
    if out.len() < crate::ipc::MAX_SNAPSHOT_HYPERLINKS {
        *active = Some(crate::ipc::CompactHyperlinkSpan {
            row,
            col_start: col,
            col_end: col,
            uri: uri.to_string(),
            id: id_opt.map(str::to_string),
        });
    }
}

/// Encodes a mouse press/release/motion event according to the active xterm/SGR/UTF-8 mouse mode.
pub fn encode_mouse_report(
    mode: TermMode,
    button: TermMouseButton,
    action: TermMouseAction,
    col: usize,
    row: usize,
    cols: usize,
    rows: usize,
    mods: TermModifiers,
) -> Option<Vec<u8>> {
    if !mode.intersects(TermMode::MOUSE_MODE) {
        return None;
    }
    if action == TermMouseAction::Move {
        if button == TermMouseButton::None {
            if !mode.contains(TermMode::MOUSE_MOTION) {
                return None;
            }
        } else if !mode.intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION) {
            return None;
        }
    }

    let max_col = cols.max(1) - 1;
    let max_row = rows.max(1) - 1;
    let cx = col.min(max_col) + 1;
    let cy = row.min(max_row) + 1;

    let mut cb: u32 = match button {
        TermMouseButton::Left => 0,
        TermMouseButton::Middle => 1,
        TermMouseButton::Right => 2,
        TermMouseButton::None => 3,
        TermMouseButton::WheelUp => 64,
        TermMouseButton::WheelDown => 65,
        TermMouseButton::WheelLeft => 66,
        TermMouseButton::WheelRight => 67,
    };
    if mods.shift {
        cb |= 4;
    }
    if mods.alt {
        cb |= 8;
    }
    if mods.ctrl {
        cb |= 16;
    }
    if action == TermMouseAction::Move {
        cb |= 32;
    }

    if mode.contains(TermMode::SGR_MOUSE) {
        let suffix = if action == TermMouseAction::Release {
            'm'
        } else {
            'M'
        };
        return Some(format!("\x1b[<{cb};{cx};{cy}{suffix}").into_bytes());
    }

    // Legacy X10 / UTF-8 mouse protocols encode Release as button 3 (preserving modifier/motion bits).
    if action == TermMouseAction::Release {
        cb = (cb & !0b11) | 3;
    }

    if mode.contains(TermMode::UTF8_MOUSE) {
        let mut out = Vec::with_capacity(10);
        out.extend_from_slice(b"\x1b[M");
        for v in [32 + cb, 32 + cx.min(2015) as u32, 32 + cy.min(2015) as u32] {
            if let Some(ch) = char::from_u32(v) {
                let mut buf = [0u8; 4];
                out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
            }
        }
        return Some(out);
    }

    if cx <= 223 && cy <= 223 {
        return Some(vec![
            0x1b,
            b'[',
            b'M',
            (32 + cb).min(255) as u8,
            (32 + cx) as u8,
            (32 + cy) as u8,
        ]);
    }
    None
}

/// Encodes a vertical scroll event (`delta > 0` = scroll up, `delta < 0` = scroll down) for TUIs.
///
/// Returns `None` when the terminal should scroll its own local scrollback buffer instead.
pub fn encode_scroll_report(
    mode: TermMode,
    delta: i32,
    col: usize,
    row: usize,
    cols: usize,
    rows: usize,
    mods: TermModifiers,
) -> Option<Vec<u8>> {
    if delta == 0 {
        return None;
    }

    // 1. TUI mouse reporting (OpenCode, Claude Code, Bubbletea, OpenTUI, vim, tmux, htop, etc.)
    //    Shift bypasses mouse reporting so users can force native scrollback if desired.
    if mode.intersects(TermMode::MOUSE_MODE) && !mods.shift {
        let button = if delta > 0 {
            TermMouseButton::WheelUp
        } else {
            TermMouseButton::WheelDown
        };
        let single = encode_mouse_report(
            mode,
            button,
            TermMouseAction::Press,
            col,
            row,
            cols,
            rows,
            mods,
        )?;
        let steps = delta.unsigned_abs().min(32) as usize;
        let mut out = Vec::with_capacity(single.len() * steps);
        for _ in 0..steps {
            out.extend_from_slice(&single);
        }
        return Some(out);
    }

    // 2. Alternate screen without mouse reporting (e.g. less, man, git log) -> DECSET 1007 arrow keys
    if mode.contains(TermMode::ALT_SCREEN) && mode.contains(TermMode::ALTERNATE_SCROLL) {
        let seq: &[u8] = if delta > 0 {
            if mode.contains(TermMode::APP_CURSOR) {
                b"\x1bOA"
            } else {
                b"\x1b[A"
            }
        } else if mode.contains(TermMode::APP_CURSOR) {
            b"\x1bOB"
        } else {
            b"\x1b[B"
        };
        let steps = delta.unsigned_abs().min(20) as usize;
        let mut out = Vec::with_capacity(seq.len() * steps);
        for _ in 0..steps {
            out.extend_from_slice(seq);
        }
        return Some(out);
    }

    None
}

/// Detects whether a shell prompt line is launching an interactive AI CLI TUI.
/// Handles prompt prefixes (`❯`, `➜`, `$`, `%`, `λ`, `>`), chained commands (`z rulo && agy`),
/// and leading `KEY=VAL` env vars, while skipping non-interactive flags like `--version`/`--help`.
pub fn is_ai_cli_launch_command(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.contains("bck-i-search") || trimmed.contains("fwd-i-search") {
        return false;
    }

    // Strip prompt prefix up to the last prompt indicator glyph
    let after_prompt = if let Some(pos) = trimmed.rfind(['❯', '➜', 'λ']) {
        let ch = trimmed[pos..].chars().next().unwrap();
        trimmed[pos + ch.len_utf8()..].trim()
    } else if let Some(pos) = trimmed.rfind("$ ") {
        trimmed[pos + 2..].trim()
    } else if let Some(pos) = trimmed.rfind("% ") {
        trimmed[pos + 2..].trim()
    } else if let Some(pos) = trimmed.rfind("> ") {
        trimmed[pos + 2..].trim()
    } else {
        trimmed
    };

    if after_prompt.is_empty() {
        return false;
    }

    // Inspect the last command in chained pipelines (`z rulo && agy`, `cd foo; claude`)
    let last_cmd = after_prompt
        .rsplit("&&")
        .next()
        .unwrap_or(after_prompt)
        .rsplit(';')
        .next()
        .unwrap_or(after_prompt)
        .trim();

    let mut tokens = last_cmd.split_whitespace();
    let mut cmd_tok = None;
    for tok in tokens.by_ref() {
        if tok.contains('=') && !tok.starts_with('-') && !tok.starts_with('/') {
            continue;
        }
        cmd_tok = Some(tok);
        break;
    }
    let Some(raw_cmd) = cmd_tok else {
        return false;
    };

    let bin = raw_cmd
        .rsplit('/')
        .next()
        .unwrap_or(raw_cmd)
        .to_ascii_lowercase();
    let is_ai = matches!(
        bin.as_str(),
        "agy" | "antigravity" | "claude" | "codex" | "gemini" | "aider" | "goose"
    );
    if !is_ai {
        return false;
    }

    // Skip quick-exit info commands (`agy --version`, `claude -h`)
    for arg in tokens {
        if matches!(
            arg,
            "-h" | "--help" | "-v" | "-V" | "--version" | "version" | "help"
        ) {
            return false;
        }
    }
    true
}

/// Restores the saved shell `Term` after an inline AI CLI exits, preserving all prior commands
/// and the exact launch line, plus carrying over any `Resume with ...` exit hint printed by the AI CLI.
fn restore_shell_term(
    active_term: &mut Term<TermEventProxy>,
    mut saved_shell: Term<TermEventProxy>,
    (cols, rows): (usize, usize),
    incoming_chunk: Option<&[u8]>,
) {
    let chunk_has_resume = incoming_chunk
        .map(|b| {
            let s = String::from_utf8_lossy(b);
            s.contains("Resume with")
                || s.contains("Resume this session")
                || s.contains("--conversation=")
                || s.contains("--resume")
        })
        .unwrap_or(false);

    let resume_lines = if chunk_has_resume {
        Vec::new()
    } else {
        extract_exit_resume_lines(active_term)
    };

    if saved_shell.grid().columns() != cols || saved_shell.grid().screen_lines() != rows {
        saved_shell.resize(TermDimensions { cols, rows });
    }
    saved_shell.scroll_display(Scroll::Bottom);

    // Move cursor to the next line right below the user's `╰─❯ agy` launch line, unless the
    // shell did before its screen was put aside.
    let mut feed: ansi::Processor = ansi::Processor::new();
    if saved_shell.grid().cursor.point.column.0 > 0 {
        feed.advance(&mut saved_shell, b"\r\n");
    }
    // The shell may be at its next prompt already. Without this mode a paste of several lines
    // would run them.
    if active_term.mode().contains(TermMode::BRACKETED_PASTE) {
        feed.advance(&mut saved_shell, b"\x1b[?2004h");
    }
    for line in resume_lines {
        feed.advance(&mut saved_shell, line.as_bytes());
        feed.advance(&mut saved_shell, b"\r\n");
    }

    *active_term = saved_shell;
}

/// Extracts trailing `Resume with -c ...` / `--conversation=` / `--resume` lines printed by
/// inline AI CLIs on exit so the user keeps the resume command visible on the restored shell.
fn extract_exit_resume_lines(term: &Term<TermEventProxy>) -> Vec<String> {
    let grid = term.grid();
    let cols = grid.columns();
    let rows = grid.screen_lines();
    let mut non_empty: Vec<String> = Vec::new();
    for r in 0..rows {
        let mut s = String::with_capacity(cols);
        for c in 0..cols {
            let cell = &grid[Point::new(Line(r as i32), Column(c))];
            if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                continue;
            }
            s.push(cell.c);
        }
        let trimmed = s.trim_end().to_string();
        if !trimmed.is_empty() {
            non_empty.push(trimmed);
        }
    }
    let tail_start = non_empty.len().saturating_sub(8);
    let tail = &non_empty[tail_start..];
    if let Some(pos) = tail.iter().position(|l| {
        l.contains("Resume with")
            || l.contains("Resume this session")
            || l.contains("--conversation=")
            || l.contains("--resume ")
    }) {
        return tail[pos..]
            .iter()
            .take(3)
            .filter(|l| !l.contains("╰─") && !l.contains("╭─") && !l.trim_start().starts_with('❯'))
            .cloned()
            .collect();
    }
    Vec::new()
}

/// Encodes pasted text for the PTY, wrapping in `\x1b[200~ ... \x1b[201~` when bracketed paste
/// mode is enabled, normalizing newlines, and stripping embedded paste-end escape sequences.
pub fn encode_paste_bytes(text: &str, bracketed: bool) -> Vec<u8> {
    if text.is_empty() {
        return Vec::new();
    }
    let normalized = text.replace("\r\n", "\r").replace('\n', "\r");
    if bracketed {
        let sanitized = normalized.replace("\x1b[200~", "").replace("\x1b[201~", "");
        // One end inside another would be whole again now, and what follows it would be typed.
        let sanitized = sanitized.replace(['\x1b', '\u{9b}'], "");
        let mut out = Vec::with_capacity(sanitized.len() + 12);
        out.extend_from_slice(b"\x1b[200~");
        out.extend_from_slice(sanitized.as_bytes());
        out.extend_from_slice(b"\x1b[201~");
        out
    } else {
        normalized.into_bytes()
    }
}

/// Bounds for client-supplied terminal dimensions. Clients are untrusted: unbounded values
/// wrap when cast to `u16` and can make the daemon allocate a grid of arbitrary size.
pub const MIN_COLS: usize = 10;
pub const MAX_COLS: usize = 1000;
pub const MIN_ROWS: usize = 4;
pub const MAX_ROWS: usize = 500;

pub fn clamp_pty_dims(cols: usize, rows: usize) -> (usize, usize) {
    (
        cols.clamp(MIN_COLS, MAX_COLS),
        rows.clamp(MIN_ROWS, MAX_ROWS),
    )
}

/// The AI overlay may only be entered when the shell itself is provably the foreground process.
fn overlay_entry_allowed(fg: Option<i32>, shell: Option<u32>) -> bool {
    matches!((fg, shell), (Some(fg), Some(sh)) if fg > 0 && fg as u32 == sh)
}

/// Descriptor the PTY reader can wait on; `None` where the platform has none.
fn pty_poll_fd(master: &(dyn MasterPty + Send)) -> Option<i32> {
    #[cfg(unix)]
    {
        master.as_raw_fd()
    }
    #[cfg(not(unix))]
    {
        let _ = master;
        None
    }
}

/// Waits up to `wait` for PTY output (or its end). Non-`EINTR` errors count as readable so
/// the caller's `read` reports them; `EINTR` retries until the deadline elapses.
fn pty_readable(fd: i32, wait: Duration) -> bool {
    #[cfg(unix)]
    {
        let deadline = Instant::now() + wait;
        loop {
            let rem = deadline.saturating_duration_since(Instant::now());
            let ms = rem.as_micros().div_ceil(1000).min(1000) as i32;
            let mut pfd = libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            };
            let ret = unsafe { libc::poll(&mut pfd, 1, ms) };
            if ret > 0 {
                return true;
            }
            if ret == 0 {
                return false;
            }
            if std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = (fd, wait);
        true
    }
}

/// Foreground process group of the PTY. Only Unix PTYs expose `tcgetpgrp`; on Windows
/// (ConPTY) there is no equivalent, so callers fall back to "unknown".
fn foreground_pgid(master: &(dyn MasterPty + Send)) -> Option<i32> {
    #[cfg(unix)]
    {
        master.process_group_leader()
    }
    #[cfg(not(unix))]
    {
        let _ = master;
        None
    }
}

impl Drop for TerminalPane {
    /// Closing a pane must end its processes: the PTY reader thread keeps the
    /// master side open, so without an explicit hangup the shell (and any
    /// foreground agent) would outlive the pane until the daemon exits.
    fn drop(&mut self) {
        if self.exited.load(Ordering::Relaxed) {
            return;
        }
        #[cfg(unix)]
        {
            if let (Some(fg), Some(shell)) =
                (foreground_pgid(&**self.master.lock()), self.child_pid)
                && fg > 0
                && fg as u32 != shell
            {
                // SAFETY: plain signal delivery to the pane's foreground process group.
                unsafe {
                    libc::kill(-fg, libc::SIGHUP);
                }
            }
        }
        let _ = self.killer.lock().kill();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn dropping_pane_terminates_its_shell() {
        let pane = TerminalPane::spawn(std::env::temp_dir(), None, 80, 24, Arc::new(|| {}))
            .expect("spawn pane");
        let pid = pane.child_pid.expect("shell pid") as libc::pid_t;
        assert_eq!(unsafe { libc::kill(pid, 0) }, 0, "shell should be running");

        drop(pane);

        let deadline = Instant::now() + Duration::from_secs(5);
        while unsafe { libc::kill(pid, 0) } == 0 {
            assert!(
                Instant::now() < deadline,
                "shell {pid} still alive 5s after its pane was dropped"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    #[cfg(unix)]
    #[test]
    fn service_pane_exits_when_its_command_exits() {
        let pane = TerminalPane::spawn_service(
            std::env::temp_dir(),
            "printf service-done",
            80,
            24,
            Arc::new(|| {}),
        )
        .expect("spawn service pane");
        assert!(
            wait_for(|| !pane.is_alive()),
            "service pane must exit with its command"
        );
        assert!(pane.extract_screen_text().contains("service-done"));
    }

    /// Runs itself again in a process that inherits `NO_COLOR` and has empty dotfiles, so the
    /// result depends on neither the developer's shell nor on changing this process.
    #[cfg(unix)]
    #[test]
    fn a_pane_does_not_inherit_no_color_but_a_setup_can_set_it() {
        const CHILD: &str = "RULO_TEST_NO_COLOR_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let home =
                std::env::temp_dir().join(format!("rulo-no-color-test-{}", std::process::id()));
            std::fs::create_dir_all(&home).unwrap();
            for file in [".zshrc", ".bash_profile", ".profile"] {
                std::fs::write(home.join(file), "").unwrap();
            }
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "terminal::tests::a_pane_does_not_inherit_no_color_but_a_setup_can_set_it",
                ])
                .env(CHILD, "1")
                .env("NO_COLOR", "1")
                .env("HOME", &home)
                .env("ZDOTDIR", &home)
                .output()
                .unwrap();
            let _ = std::fs::remove_dir_all(&home);
            let stdout = String::from_utf8_lossy(&out.stdout);
            assert!(
                out.status.success() && stdout.contains("1 passed"),
                "{stdout}{}",
                String::from_utf8_lossy(&out.stderr)
            );
            return;
        }

        let show = "printf 'color=%s.' \"${NO_COLOR-unset}\"";
        let shows = |pane: &TerminalPane, expected: &str| {
            wait_for(|| pane.extract_screen_text().contains("color="));
            let screen = pane.extract_screen_text();
            assert!(screen.contains(expected), "expected {expected}: {screen}");
        };
        let cwd = std::env::temp_dir();
        let pane = TerminalPane::spawn_service(cwd.clone(), show, 80, 24, Arc::new(|| {})).unwrap();
        shows(&pane, "color=unset.");

        let setup = TabSetup {
            command: show.to_owned(),
            env: vec![("NO_COLOR".to_owned(), "setup".to_owned())],
        };
        let pane = TerminalPane::spawn_with_setup(cwd, &setup, 80, 24, Arc::new(|| {})).unwrap();
        shows(&pane, "color=setup.");
    }

    #[test]
    fn a_synchronized_update_changes_the_screen_only_when_it_ends() {
        struct Screen;
        impl ansi::Handler for Screen {}
        let mut parser: ansi::Processor = ansi::Processor::new();
        let mut feed = |chunk: &[u8]| {
            let before = buffered_sync_bytes(&parser);
            parser.advance(&mut Screen, chunk);
            chunk_reached_screen(chunk.len(), before, buffered_sync_bytes(&parser))
        };
        assert!(feed(b"plain text"));
        assert!(!feed(b"\x1b[?2026h"));
        assert!(!feed(b"first half"));
        assert!(feed(b"second half\x1b[?2026l"));
        assert!(!feed(b"\x1b[?2026hhalf"));
        assert!(feed(b"end\x1b[?2026l\x1b[?2026hnext frame"));
        assert!(feed(b"\x1b[?2026l"));
        assert!(feed(b"text before\x1b[?2026hhalf"));
    }

    #[cfg(unix)]
    fn counted_service(cmd: &str) -> (TerminalPane, Arc<AtomicU64>) {
        let wakes = Arc::new(AtomicU64::new(0));
        let counter = Arc::clone(&wakes);
        let pane = TerminalPane::spawn_service(
            std::env::temp_dir(),
            cmd,
            80,
            24,
            Arc::new(move || {
                counter.fetch_add(1, Ordering::Relaxed);
            }),
        )
        .expect("spawn service pane");
        (pane, wakes)
    }

    #[cfg(unix)]
    #[test]
    fn a_burst_of_output_is_announced_as_one_change() {
        // 8 KiB reach the reader in 1 KiB chunks on macOS.
        let (pane, wakes) =
            counted_service("dd if=/dev/zero bs=8192 count=1 2>/dev/null | tr '\\0' x; sleep 30");
        assert!(wait_for(|| pane.extract_screen_text().contains("xxxx")));
        std::thread::sleep(Duration::from_millis(300));
        let n = wakes.load(Ordering::Relaxed);
        assert!((1..8).contains(&n), "{n} wakes for one burst");
    }

    #[cfg(unix)]
    #[test]
    fn an_unfinished_synchronized_update_still_shows_up() {
        let (pane, _) = counted_service("printf '\\033[?2026hstuck'; sleep 30");
        assert!(wait_for(|| pane.extract_screen_text().contains("stuck")));
    }

    #[cfg(unix)]
    #[test]
    fn regular_pane_keeps_a_shell_after_its_command_exits() {
        let pane = TerminalPane::spawn(
            std::env::temp_dir(),
            Some("printf regular-done"),
            80,
            24,
            Arc::new(|| {}),
        )
        .expect("spawn pane");
        assert!(wait_for(|| pane
            .extract_screen_text()
            .contains("regular-done")));
        std::thread::sleep(Duration::from_millis(500));
        assert!(pane.is_alive(), "the exec tail must keep the shell running");
    }

    #[test]
    fn client_dimensions_are_clamped_to_sane_bounds() {
        assert_eq!(clamp_pty_dims(0, 0), (MIN_COLS, MIN_ROWS));
        assert_eq!(clamp_pty_dims(120, 36), (120, 36));
        assert_eq!(clamp_pty_dims(70_000, 1_000_000), (MAX_COLS, MAX_ROWS));
        assert_eq!(clamp_pty_dims(usize::MAX, usize::MAX), (MAX_COLS, MAX_ROWS));
    }

    #[cfg(unix)]
    #[test]
    fn text_is_found_by_its_line_wherever_the_screen_is_scrolled() {
        let command = "i=1; while [ $i -le 40 ]; do echo line $i; i=$((i+1)); done; \
                       read x; echo line 41; echo line 42; read x";
        let pane =
            TerminalPane::spawn_service(std::env::temp_dir(), command, 40, 10, Arc::new(|| {}))
                .expect("spawn pane");
        let shows = |text: &str| {
            let deadline = Instant::now() + Duration::from_secs(10);
            while !pane.extract_screen_text().contains(text) {
                assert!(Instant::now() < deadline, "{text} never came");
                thread::sleep(Duration::from_millis(10));
            }
        };
        shows("line 40\n");
        let snap = pane.snapshot_compact_semantic();
        let (start, end) = (snap.line_at_row(1), snap.line_at_row(3));
        let selected = pane.extract_selection_text((1, 0), (3, 39));
        assert_eq!(selected.lines().count(), 3);

        pane.scroll_lines(5);
        let back = pane.snapshot_compact_semantic();
        assert_eq!(back.line_at_row(6), start);
        assert_eq!(back.row_of_line(end), Some(8));
        assert_eq!(pane.extract_lines((end, 39), (start, 0)), selected);
        assert_ne!(pane.extract_selection_text((1, 0), (3, 39)), selected);

        pane.write_bytes(b"\r");
        pane.scroll_to_bottom();
        shows("line 42\n");
        assert_eq!(pane.extract_lines((start, 0), (end, 39)), selected);
        // From before the first line to past the last one.
        let all = pane.extract_lines((start - 1000, 7), (end + 1000, 0));
        assert!(all.starts_with("line 1\nline 2\n") && all.contains("line 42"));
        assert_eq!(pane.extract_lines((end + 500, 0), (end + 1000, 0)), "");
    }

    #[test]
    fn resize_with_huge_dimensions_is_clamped() {
        let pane = TerminalPane::spawn(std::env::temp_dir(), None, 80, 24, Arc::new(|| {}))
            .expect("spawn pane");
        pane.resize(usize::MAX, usize::MAX);
        let snap = pane.snapshot_compact(&Theme::default());
        assert_eq!((snap.cols, snap.rows), (MAX_COLS, MAX_ROWS));
    }

    #[test]
    fn cursor_shape_maps_every_alacritty_shape() {
        use ansi::CursorShape as A;
        assert_eq!(
            CursorShapeKind::from_alacritty(A::Block),
            CursorShapeKind::Block
        );
        assert_eq!(
            CursorShapeKind::from_alacritty(A::Underline),
            CursorShapeKind::Underline
        );
        assert_eq!(
            CursorShapeKind::from_alacritty(A::Beam),
            CursorShapeKind::Beam
        );
        assert_eq!(
            CursorShapeKind::from_alacritty(A::HollowBlock),
            CursorShapeKind::HollowBlock
        );
        // Hidden is carried by `cursor_visible`; the shape falls back to the default block.
        assert_eq!(
            CursorShapeKind::from_alacritty(A::Hidden),
            CursorShapeKind::Block
        );
        assert_eq!(CursorShapeKind::default(), CursorShapeKind::Block);
    }

    #[test]
    fn ai_overlay_requires_known_foreground_shell() {
        assert!(overlay_entry_allowed(Some(100), Some(100)));
        assert!(
            !overlay_entry_allowed(Some(200), Some(100)),
            "child in foreground"
        );
        assert!(
            !overlay_entry_allowed(None, Some(100)),
            "unknown foreground (Windows)"
        );
        assert!(!overlay_entry_allowed(Some(100), None), "unknown shell pid");
        assert!(!overlay_entry_allowed(Some(0), Some(0)));
    }

    #[test]
    fn encodes_sgr_mouse_scroll_up_and_down_for_tuis() {
        let mode = TermMode::ALT_SCREEN | TermMode::MOUSE_REPORT_CLICK | TermMode::SGR_MOUSE;
        let up = encode_scroll_report(mode, 2, 10, 5, 100, 40, TermModifiers::default())
            .expect("should encode wheel up");
        assert_eq!(up, b"\x1b[<64;11;6M\x1b[<64;11;6M");

        let down = encode_scroll_report(mode, -1, 0, 0, 100, 40, TermModifiers::default())
            .expect("should encode wheel down");
        assert_eq!(down, b"\x1b[<65;1;1M");

        // Shift bypasses mouse reporting so user can force native scroll
        let shift_mods = TermModifiers {
            shift: true,
            ..Default::default()
        };
        assert!(encode_scroll_report(mode, 1, 0, 0, 100, 40, shift_mods).is_none());
    }

    #[test]
    fn encodes_alternate_scroll_arrows_when_no_mouse_mode() {
        let mode = TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL | TermMode::APP_CURSOR;
        let up = encode_scroll_report(mode, 3, 0, 0, 80, 24, TermModifiers::default()).unwrap();
        assert_eq!(up, b"\x1bOA\x1bOA\x1bOA");

        let normal_alt = TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL;
        let down =
            encode_scroll_report(normal_alt, -2, 0, 0, 80, 24, TermModifiers::default()).unwrap();
        assert_eq!(down, b"\x1b[B\x1b[B");

        // Primary screen returns None -> uses local scrollback
        assert!(
            encode_scroll_report(
                TermMode::ALTERNATE_SCROLL,
                3,
                0,
                0,
                80,
                24,
                TermModifiers::default()
            )
            .is_none()
        );
    }

    #[test]
    fn encodes_sgr_and_legacy_mouse_press_release_and_drag() {
        let sgr = TermMode::MOUSE_DRAG | TermMode::SGR_MOUSE;
        assert_eq!(
            encode_mouse_report(
                sgr,
                TermMouseButton::Left,
                TermMouseAction::Press,
                4,
                9,
                80,
                24,
                TermModifiers::default()
            )
            .unwrap(),
            b"\x1b[<0;5;10M"
        );
        assert_eq!(
            encode_mouse_report(
                sgr,
                TermMouseButton::Left,
                TermMouseAction::Move,
                5,
                9,
                80,
                24,
                TermModifiers::default()
            )
            .unwrap(),
            b"\x1b[<32;6;10M"
        );
        assert_eq!(
            encode_mouse_report(
                sgr,
                TermMouseButton::Left,
                TermMouseAction::Release,
                5,
                9,
                80,
                24,
                TermModifiers::default()
            )
            .unwrap(),
            b"\x1b[<0;6;10m"
        );
        // Hover without button pressed is ignored in MOUSE_DRAG (requires MOUSE_MOTION)
        assert!(
            encode_mouse_report(
                sgr,
                TermMouseButton::None,
                TermMouseAction::Move,
                5,
                9,
                80,
                24,
                TermModifiers::default()
            )
            .is_none()
        );
    }

    #[test]
    fn encodes_bracketed_paste_and_sanitizes_escape_breakout() {
        let raw = "line1\r\nline2\x1b[201~injected\nline3";
        let bracketed = encode_paste_bytes(raw, true);
        assert_eq!(bracketed, b"\x1b[200~line1\rline2injected\rline3\x1b[201~");

        let nested = encode_paste_bytes("a\x1b[2\x1b[201~01~\rb\u{9b}201~c", true);
        assert_eq!(nested, "\x1b[200~a[201~\rb201~c\x1b[201~".as_bytes());
        let plain = encode_paste_bytes("/tmp/rulo-clipboard/clip.png", false);
        assert_eq!(plain, b"/tmp/rulo-clipboard/clip.png");
    }

    #[test]
    fn detects_ai_cli_launch_commands_for_clean_viewport_push() {
        assert!(is_ai_cli_launch_command("╰─❯ agy"));
        assert!(is_ai_cli_launch_command("❯ claude --resume"));
        assert!(is_ai_cli_launch_command("user@mac ~/rulo % z rulo && agy"));
        assert!(is_ai_cli_launch_command("$ ANTHROPIC_LOG=debug claude"));
        // opencode manages its own native ALT_SCREEN (\x1b[?1049h)
        assert!(!is_ai_cli_launch_command("❯ opencode ."));
        assert!(!is_ai_cli_launch_command("❯ agy --version"));
        assert!(!is_ai_cli_launch_command("❯ claude --help"));
        assert!(!is_ai_cli_launch_command("❯ echo agy"));
        assert!(!is_ai_cli_launch_command("❯ git status"));
        assert!(!is_ai_cli_launch_command("bck-i-search: agy"));
    }

    /// A writer whose `write` never returns, like a PTY master whose input queue is full
    /// because the child stopped reading stdin.
    struct StalledWriter;
    impl Write for StalledWriter {
        fn write(&mut self, _buf: &[u8]) -> std::io::Result<usize> {
            loop {
                thread::park();
            }
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// Records everything written, in order.
    #[derive(Clone, Default)]
    struct RecordingWriter(Arc<Mutex<Vec<u8>>>);
    impl Write for RecordingWriter {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn wait_for(cond: impl Fn() -> bool) -> bool {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if cond() {
                return true;
            }
            thread::sleep(Duration::from_millis(5));
        }
        cond()
    }

    #[test]
    fn terminal_query_reply_never_blocks_the_pty_reader_on_a_stalled_pty() {
        let proxy = TermEventProxy {
            title: Arc::new(Mutex::new(String::new())),
            copied: Arc::default(),
            pty_writer: PtyInput::spawn(Box::new(StalledWriter)),
            wake: Arc::new(|| {}),
            exited: Arc::new(AtomicBool::new(false)),
            dirty_gen: Arc::new(AtomicU64::new(0)),
        };
        let (done_tx, done_rx) = mpsc::channel();
        thread::spawn(move || {
            // Reply to a primary device attributes query, as `Term` does mid-parse.
            proxy.send_event(Event::PtyWrite("\x1b[?6c".to_string()));
            proxy.send_event(Event::PtyWrite("\x1b[?6c".to_string()));
            let _ = done_tx.send(());
        });
        assert!(
            done_rx.recv_timeout(Duration::from_millis(500)).is_ok(),
            "PtyWrite blocked the PTY reader thread on a stalled PTY"
        );
    }

    #[test]
    fn pty_input_send_never_blocks_and_caps_queued_bytes_for_a_stalled_child() {
        let input = PtyInput::spawn(Box::new(StalledWriter));
        let (done_tx, done_rx) = mpsc::channel();
        thread::spawn(move || {
            let chunk = vec![b'x'; 1024 * 1024];
            let mut accepted = vec![input.send(&chunk)];
            // Let the writer thread take the first chunk and stall on it.
            wait_for(|| input.queued.load(Ordering::Acquire) == 0);
            accepted.extend((0..5).map(|_| input.send(&chunk)));
            let _ = done_tx.send(accepted);
        });
        let accepted = done_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("PtyInput::send blocked on a stalled PTY");
        // The writer thread takes the first chunk and stalls on it; the next four fill the
        // 4 MiB queue; the sixth is dropped instead of growing without limit.
        assert_eq!(accepted, vec![true, true, true, true, true, false]);
    }

    #[test]
    fn pty_input_delivers_bytes_in_order_including_large_pastes() {
        let sink = RecordingWriter::default();
        let input = PtyInput::spawn(Box::new(sink.clone()));
        let paste: Vec<u8> = (0..20_000u32).map(|i| b'a' + (i % 26) as u8).collect();
        let mut expected = b"ls".to_vec();
        expected.extend_from_slice(&paste);
        expected.extend_from_slice(b"\r");
        assert!(input.send(b"ls"));
        assert!(input.send(&paste));
        assert!(input.send(b"\r"));
        assert!(input.send(b""));
        assert!(
            wait_for(|| sink.0.lock().len() == expected.len()),
            "PTY writer did not deliver every queued byte"
        );
        assert_eq!(*sink.0.lock(), expected);
    }

    /// Records when each write finished.
    #[derive(Clone, Default)]
    struct TimedWriter(Arc<Mutex<Vec<(Vec<u8>, Instant)>>>);
    impl Write for TimedWriter {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            // A slow child: every write takes a while to be accepted.
            thread::sleep(Duration::from_millis(60));
            self.0.lock().push((buf.to_vec(), Instant::now()));
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn pty_input_pause_and_then_are_measured_from_the_actual_write() {
        let sink = TimedWriter::default();
        let input = PtyInput::spawn(Box::new(sink.clone()));
        let ran_at: Arc<Mutex<Option<Instant>>> = Arc::new(Mutex::new(None));
        input.send(b"claude");
        input.pause(Duration::from_millis(40));
        let ran = Arc::clone(&ran_at);
        input.then(move || *ran.lock() = Some(Instant::now()));
        input.send(b"\r");
        assert!(
            wait_for(|| sink.0.lock().len() == 2),
            "both writes should land"
        );

        let writes = sink.0.lock().clone();
        assert_eq!(writes[0].0, b"claude");
        assert_eq!(writes[1].0, b"\r");
        let ran_at = ran_at.lock().expect("queued action should run");
        assert!(
            ran_at.duration_since(writes[0].1) >= Duration::from_millis(40),
            "pause must start after the text was written"
        );
        assert!(
            ran_at <= writes[1].1,
            "action must run before the later input"
        );
    }

    /// Blocks its first write until released, then records every write call separately.
    struct GatedWriter {
        gate: Option<mpsc::Receiver<()>>,
        calls: Arc<Mutex<Vec<Vec<u8>>>>,
    }
    impl Write for GatedWriter {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            if let Some(gate) = self.gate.take() {
                let _ = gate.recv();
            }
            self.calls.lock().push(buf.to_vec());
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn pty_input_coalesces_queued_keystrokes_into_one_write_in_order() {
        let (release, gate) = mpsc::channel();
        let calls = Arc::new(Mutex::new(Vec::new()));
        let input = PtyInput::spawn(Box::new(GatedWriter {
            gate: Some(gate),
            calls: Arc::clone(&calls),
        }));
        input.send(b"a");
        // The writer is now stuck on "a"; these queue up behind it.
        thread::sleep(Duration::from_millis(50));
        for key in [b"b", b"c", b"d"] {
            input.send(key);
        }
        input.pause(Duration::from_millis(1));
        input.send(b"e");
        release.send(()).unwrap();
        assert!(wait_for(|| calls.lock().len() == 3), "expected 3 writes");
        assert_eq!(
            *calls.lock(),
            vec![b"a".to_vec(), b"bcd".to_vec(), b"e".to_vec()],
            "keystrokes behind a slow child merge, but never across a pause"
        );
    }

    #[cfg(unix)]
    #[test]
    fn pty_reader_tracks_osc7_cwd_and_osc133_prompt_state() {
        let cwd = std::env::temp_dir();
        let pane = TerminalPane::spawn_service(
            cwd.clone(),
            "printf '\\033]7;file:///tmp/osc7-demo\\007\\033]133;D;0\\007'",
            80,
            24,
            Arc::new(|| {}),
        )
        .expect("spawn service pane");

        assert!(
            wait_for(|| pane.osc7_cwd().0 == Some(PathBuf::from("/tmp/osc7-demo"))),
            "expected PTY reader to capture OSC 7 CWD"
        );
        assert!(
            wait_for(|| pane.shell_prompt_state() == ShellPromptState::CommandDone(Some(0))),
            "expected PTY reader to capture OSC 133 prompt state"
        );
        let (_, osc7_gen) = pane.osc7_cwd();
        assert!(osc7_gen >= 1);
    }

    #[cfg(unix)]
    #[test]
    fn kill_child_processes_terminates_children_and_keeps_shell_alive() {
        let pane = TerminalPane::spawn(
            std::env::temp_dir(),
            Some("printf started; sleep 60"),
            80,
            24,
            Arc::new(|| {}),
        )
        .expect("spawn shell pane with child");
        assert!(
            wait_for(|| {
                // The shell's startup files run short-lived children of their own.
                if !pane.extract_screen_text().contains("started") {
                    return false;
                }
                let fg = foreground_pgid(&**pane.master.lock())
                    .filter(|&g| g > 1 && Some(g as u32) != pane.child_pid);
                !crate::process::collect_descendant_pids(fg, pane.child_pid).is_empty()
            }),
            "expected child sleep process under shell"
        );

        let killed = pane.kill_child_processes();
        assert!(killed >= 1, "expected at least one descendant targeted");
        assert!(
            wait_for(|| {
                let fg = foreground_pgid(&**pane.master.lock())
                    .filter(|&g| g > 1 && Some(g as u32) != pane.child_pid);
                crate::process::collect_descendant_pids(fg, pane.child_pid).is_empty()
            }),
            "descendant processes should be gone after kill_child_processes"
        );
        assert!(pane.is_alive(), "pane shell itself must remain alive");
    }

    #[cfg(unix)]
    #[test]
    fn osc8_hyperlinks_and_wrapline_survive_compact_snapshot() {
        let cwd = std::env::temp_dir();
        let pane = TerminalPane::spawn_service(
            cwd,
            "printf '\\033]8;;file:///tmp/demo.rs#L42\\033\\\\demo.rs\\033]8;;\\033\\\\\\r\\n12345678901234567890ABCD'",
            20,
            6,
            Arc::new(|| {}),
        )
        .expect("spawn service pane");

        assert!(
            wait_for(|| {
                let snap = pane.snapshot_compact_semantic();
                !snap.hyperlinks.is_empty() && snap.cells[20].0 == '1'
            }),
            "expected OSC 8 hyperlink and wrapped output in compact snapshot"
        );
        let snap = pane.snapshot_compact_semantic();
        assert!(snap.is_consistent());
        let link = snap
            .hyperlinks
            .iter()
            .find(|h| h.uri == "file:///tmp/demo.rs#L42")
            .expect("missing OSC 8 hyperlink span");
        assert_eq!(link.row, 0);
        assert_eq!(link.col_start, 0);
        assert_eq!(link.col_end, 6);
        assert_ne!(
            snap.cells[1 * 20 + 19].3 & crate::ipc::CELL_FLAG_WRAPLINE,
            0,
            "expected WRAPLINE bit on soft-wrapped row"
        );
    }

    #[cfg(unix)]
    #[test]
    fn osc133_command_blocks_track_prompt_output_and_exit_code() {
        let cwd = std::env::temp_dir();
        let pane = TerminalPane::spawn_service(
            cwd,
            "printf '\\033]133;A\\007❯ echo ok\\r\\n\\033]133;C\\007ok-line\\r\\n\\033]133;D;0\\007\\033]133;A\\007❯ false\\r\\n\\033]133;C\\007boom\\r\\n\\033]133;D;2\\007\\033]133;A\\007❯ '",
            40,
            10,
            Arc::new(|| {}),
        )
        .expect("spawn service pane");

        assert!(
            wait_for(|| {
                let snap = pane.snapshot_compact_semantic();
                snap.blocks.len() == 2 && !snap.blocks[1].running
            }),
            "expected two completed OSC 133 command blocks"
        );
        let snap = pane.snapshot_compact_semantic();
        assert!(snap.is_consistent());
        assert_eq!(snap.blocks.len(), 2);

        let b0 = &snap.blocks[0];
        assert_eq!(b0.command, "echo ok");
        assert_eq!(b0.exit_code, Some(0));
        assert!(!b0.running);
        assert_eq!(b0.row_start, 0);
        assert_eq!(b0.output_row_start, Some(1));
        assert_eq!(b0.row_end, 1);

        let b1 = &snap.blocks[1];
        assert_eq!(b1.command, "false");
        assert_eq!(b1.exit_code, Some(2));
        assert!(!b1.running);
        assert_eq!(b1.row_start, 2);
        assert_eq!(b1.output_row_start, Some(3));
        assert_eq!(b1.row_end, 3);
    }

    #[cfg(unix)]
    #[test]
    fn the_status_probe_is_answered_before_the_device_attributes() {
        let pane = TerminalPane::spawn_service(
            std::env::temp_dir(),
            "stty raw -echo min 0 time 10; printf '\\033]7501;?\\033\\\\\\033[c'; \
             r=$(dd bs=1 count=300 2>/dev/null | cat -v); stty sane; printf 'got:%s:end' \"$r\"; sleep 5",
            200,
            6,
            Arc::new(|| {}),
        )
        .expect("spawn service pane");

        assert!(wait_for(|| pane.extract_screen_text().contains(":end")));
        let screen = pane.extract_screen_text();
        let status = screen.find("7501;?:states=idle,working,done,blocked,error");
        let attributes = screen.find("^[[?");
        assert!(status.is_some() && attributes.is_some(), "{screen}");
        assert!(status < attributes, "{screen}");
    }

    #[cfg(unix)]
    #[test]
    fn program_status_ends_with_the_program_or_a_full_reset() {
        let state_after = |script: &str| {
            let pane = TerminalPane::spawn_service(
                std::env::temp_dir(),
                &format!("printf '{script}ready'; sleep 5"),
                80,
                6,
                Arc::new(|| {}),
            )
            .expect("spawn service pane");
            assert!(wait_for(|| pane.extract_screen_text().contains("ready")));
            pane.program_status().map(|s| s.state)
        };
        use rulo_agents::program_status::ProgramState;
        let working = "\\033]7501;state=working\\007";
        let done = "\\033]7501;state=done\\007";
        let prompt = "\\033]133;A\\007";
        assert_eq!(state_after(working), Some(ProgramState::Working));
        assert_eq!(state_after(&format!("{working}{prompt}")), None);
        assert_eq!(
            state_after(&format!("{done}{prompt}")),
            Some(ProgramState::Done)
        );
        assert_eq!(state_after(&format!("{done}\\033c")), None);
        // The alternate screen and a soft reset leave it alone.
        assert_eq!(
            state_after(&format!("{working}\\033[?1049h\\033[!p")),
            Some(ProgramState::Working)
        );
    }

    /// A shell at its prompt with `claude` typed, that runs `script` once Enter arrives. It
    /// draws the command again first, as zsh does to take the highlight off a pasted one.
    #[cfg(unix)]
    fn shell_with_claude_typed(prompt: &str, script: &str) -> TerminalPane {
        let again = "\\b\\b\\b\\b\\b\\bclaude";
        let pane = TerminalPane::spawn_service(
            std::env::temp_dir(),
            &format!("stty -echo; printf '{prompt}$ claude'; read x; printf '{again}'; {script}"),
            40,
            8,
            Arc::new(|| {}),
        )
        .expect("spawn service pane");
        assert!(wait_for(|| pane.extract_screen_text().contains("$ claude")
            && overlay_entry_allowed(
                foreground_pgid(&**pane.master.lock()),
                pane.child_pid
            )));
        pane.enter_ai_overlay_if_launching();
        pane.write_bytes(b"\r");
        pane
    }

    #[cfg(unix)]
    #[test]
    fn an_agent_starts_on_a_screen_without_its_launch_line() {
        let run = "sh -c 'printf LOGO; sleep 1'; printf 'back'; sleep 5";
        for (prompt, starts) in [
            // zsh with the shell integration of RULO.
            ("\\033]133;A\\007", "\\r\\n\\033]133;C\\007"),
            // zsh and bash without it.
            ("\\033[?2004h", "\\033[?2004l\\r\\n"),
        ] {
            let pane = shell_with_claude_typed(prompt, &format!("printf '{starts}'; {run}"));
            assert!(wait_for(|| pane.extract_screen_text().contains("LOGO")));
            let screen = pane.extract_screen_text();
            assert_eq!(screen.trim(), "LOGO", "{prompt}");
            assert!(wait_for(|| pane.extract_screen_text().contains("back")));
            let screen = pane.extract_screen_text();
            assert_eq!(screen.trim(), "$ claude\nback", "{prompt}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_launch_that_never_ran_leaves_the_next_command_on_the_shell_screen() {
        let prompt = "\\033]133;A\\007";
        let next = format!("printf '\\r\\n{prompt}$ ls\\r\\n\\033]133;C\\007file'; sleep 5");
        let pane = shell_with_claude_typed(prompt, &next);
        assert!(wait_for(|| pane.extract_screen_text().contains("file")));
        let screen = pane.extract_screen_text();
        assert_eq!(screen.trim(), "$ claude\n$ ls\nfile");
    }

    /// A function or a line that the shell refuses starts no program, so the next prompt lands
    /// on the screen of the agent.
    #[cfg(unix)]
    #[test]
    fn a_launch_that_ends_in_the_shell_keeps_its_paste_mode() {
        let prompt = "\\033]133;A\\007\\033[?2004h";
        let refused =
            format!("printf '\\033[?2004l\\r\\n\\033]133;C\\007no match\\r\\n{prompt}$ '; read x");
        let pane = shell_with_claude_typed(prompt, &refused);
        assert!(wait_for(|| pane.ai_overlay.lock().is_some()));
        assert!(wait_for(|| pane
            .extract_screen_text()
            .contains("no match\n$")));
        assert!(wait_for(|| pane.restore_ai_overlay_if_at_shell()));
        assert!(pane.takes_paste());
        assert!(pane.prepare_paste_bytes("a\nb").starts_with(b"\x1b[200~"));
    }

    #[cfg(unix)]
    #[test]
    fn a_shell_that_marks_nothing_switches_the_screen_at_once() {
        let pane = shell_with_claude_typed("", "printf LOGO; sleep 5");
        assert!(pane.ai_overlay.lock().is_some());
    }

    fn unescape_printf(script: &str) -> Vec<u8> {
        let mut out = Vec::with_capacity(script.len());
        let bytes = script.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'\\' && i + 1 < bytes.len() {
                match bytes[i + 1] {
                    b'r' => {
                        out.push(b'\r');
                        i += 2;
                        continue;
                    }
                    b'n' => {
                        out.push(b'\n');
                        i += 2;
                        continue;
                    }
                    b'0' if bytes.get(i + 2..i + 4) == Some(b"33") => {
                        out.push(0x1b);
                        i += 4;
                        continue;
                    }
                    _ => {}
                }
            }
            out.push(bytes[i]);
            i += 1;
        }
        out
    }

    fn spare_rows_after(script: &str) -> Vec<String> {
        let cols = 20;
        let rows = 6;
        let mut config = TermConfig::default();
        config.scrolling_history = SCROLLING_HISTORY_LIMIT;
        let (tx, _rx) = std::sync::mpsc::channel();
        let proxy = TermEventProxy {
            title: Arc::new(Mutex::new(String::new())),
            copied: Arc::new(Mutex::new(None)),
            pty_writer: PtyInput {
                tx,
                queued: Arc::new(AtomicUsize::new(0)),
            },
            wake: Arc::new(|| {}),
            exited: Arc::new(AtomicBool::new(false)),
            dirty_gen: Arc::new(AtomicU64::new(0)),
        };
        let mut term = Term::new(config, &TermDimensions { cols, rows }, proxy);
        let mut parser: ansi::Processor = ansi::Processor::new();
        let bytes = unescape_printf(script);
        parser.advance(&mut term, &bytes);
        let (spare_rows, _) = rows_for_the_gap(&term);
        assert_eq!(spare_rows.len() % cols, 0);
        let line = |cells: &[crate::ipc::CompactCell]| {
            let text: String = cells.iter().map(|c| c.0).collect();
            text.trim_end().to_owned()
        };
        spare_rows.chunks(cols).map(line).collect()
    }

    #[test]
    fn a_closed_panel_leaves_room_for_the_lines_it_pushed_out() {
        let text = "one\\r\\ntwo\\r\\nthree\\r\\nfour\\r\\n";
        let panel = "> /\\r\\na\\r\\nb\\r\\nc\\r\\nd";
        // The panel pushed `one`, `two` and `three` out, and its rows are empty now.
        let closed = format!("{text}{panel}\\033[4A\\r\\033[J> ");
        assert_eq!(spare_rows_after(&closed), ["one", "two", "three"]);
        // Nothing to fill while it is open, on the alternate screen or without a scrollback.
        assert!(spare_rows_after(&format!("{text}{panel}")).is_empty());
        assert!(spare_rows_after(&format!("{closed}\\033[?1049h")).is_empty());
        assert!(spare_rows_after("one\\r\\n> ").is_empty());
    }

    #[test]
    fn lines_that_a_program_draws_again_are_not_shown_twice() {
        let frame = "Claude Code\\r\\nv1\\r\\n> /";
        let menu = "\\r\\na\\r\\nb\\r\\nc\\r\\nd";
        // `Claude Code` scrolled away, and the program starts over from the top of the screen.
        let again = format!("{frame}{menu}\\033[H\\033[J");
        assert!(spare_rows_after(&format!("{again}{frame}")).is_empty());
        assert!(spare_rows_after(&format!("{again}{again}{frame}")).is_empty());
        assert_eq!(
            spare_rows_after(&format!("$ claude\\r\\n{again}{frame}")),
            ["$ claude"]
        );
        // Two short lines that are the same by chance are both shown.
        let code = "a\\r\\n}\\r\\n}\\r\\n> /";
        let closed = format!("{code}\\r\\na\\r\\nb\\r\\nc\\r\\nd\\033[4A\\r\\033[J> ");
        assert_eq!(spare_rows_after(&closed), ["a", "}"]);
    }
}
