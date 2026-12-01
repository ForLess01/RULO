use crate::process::{inspect_pty_process, LiveProcessInfo};
use crate::theme::{Rgba, Theme};
use alacritty_terminal::event::{Event, EventListener};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config as TermConfig, Term};
use alacritty_terminal::vte::ansi;
use parking_lot::Mutex;
use portable_pty::{native_pty_system, CommandBuilder, MasterPty, PtySize};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, Default)]
pub struct CellFlags {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub dim: bool,
    pub wide: bool,
    pub wide_spacer: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct RenderCell {
    pub ch: char,
    pub fg: Rgba,
    pub bg: Rgba,
    pub flags: CellFlags,
}

#[derive(Debug, Clone)]
pub struct TerminalRenderSnapshot {
    pub cols: usize,
    pub rows: usize,
    pub cells: Vec<RenderCell>,
    pub cursor_col: usize,
    pub cursor_row: usize,
    pub cursor_visible: bool,
    pub display_offset: usize,
    pub title: String,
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

struct TermEventProxy {
    title: Arc<Mutex<String>>,
    pty_writer: Arc<Mutex<Box<dyn Write + Send>>>,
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
                if let Some(mut w) = self.pty_writer.try_lock() {
                    let _ = w.write_all(text.as_bytes());
                    let _ = w.flush();
                }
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

pub struct TerminalPane {
    term: Arc<Mutex<Term<TermEventProxy>>>,
    master: Mutex<Box<dyn MasterPty + Send>>,
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    title: Arc<Mutex<String>>,
    cwd: PathBuf,
    command_hint: String,
    child_pid: Option<u32>,
    last_output: Arc<Mutex<Instant>>,
    exited: Arc<AtomicBool>,
    dirty_gen: Arc<AtomicU64>,
    size: Mutex<(usize, usize)>,
}

impl TerminalPane {
    pub fn spawn(
        cwd: PathBuf,
        initial_command: Option<&str>,
        cols: usize,
        rows: usize,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Self, String> {
        let cols = cols.max(10);
        let rows = rows.max(4);
        let pty_system = native_pty_system();
        let pair = pty_system
            .openpty(PtySize {
                rows: rows as u16,
                cols: cols as u16,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| format!("failed to open PTY: {e}"))?;

        let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".to_string());
        let mut cmd = CommandBuilder::new(&shell);
        if let Some(agent_cmd) = initial_command {
            cmd.arg("-l");
            cmd.arg("-i");
            cmd.arg("-c");
            cmd.arg(format!("{agent_cmd}; exec {shell} -l"));
        } else {
            cmd.arg("-l");
        }
        cmd.cwd(&cwd);
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        cmd.env("TERM_PROGRAM", "ReT");
        cmd.env("TERM_PROGRAM_VERSION", env!("CARGO_PKG_VERSION"));
        cmd.env("LANG", "en_US.UTF-8");
        cmd.env("LC_ALL", "en_US.UTF-8");

        let mut child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|e| format!("failed to spawn shell/agent: {e}"))?;
        let child_pid = child.process_id();
        drop(pair.slave);

        let writer: Arc<Mutex<Box<dyn Write + Send>>> = Arc::new(Mutex::new(
            pair.master
                .take_writer()
                .map_err(|e| format!("failed to acquire PTY writer: {e}"))?,
        ));
        let mut reader = pair
            .master
            .try_clone_reader()
            .map_err(|e| format!("failed to clone PTY reader: {e}"))?;

        let title = Arc::new(Mutex::new(
            initial_command
                .map(str::to_string)
                .unwrap_or_else(|| "zsh".to_string()),
        ));
        let exited = Arc::new(AtomicBool::new(false));
        let dirty_gen = Arc::new(AtomicU64::new(1));
        let last_output = Arc::new(Mutex::new(Instant::now() - Duration::from_secs(60)));

        let proxy = TermEventProxy {
            title: Arc::clone(&title),
            pty_writer: Arc::clone(&writer),
            wake: Arc::clone(&wake),
            exited: Arc::clone(&exited),
            dirty_gen: Arc::clone(&dirty_gen),
        };

        let mut config = TermConfig::default();
        config.scrolling_history = 4_000;
        let dims = TermDimensions { cols, rows };
        let term = Arc::new(Mutex::new(Term::new(config, &dims, proxy)));

        // Background PTY reader thread
        {
            let term = Arc::clone(&term);
            let wake = Arc::clone(&wake);
            let exited = Arc::clone(&exited);
            let dirty_gen = Arc::clone(&dirty_gen);
            let last_output = Arc::clone(&last_output);
            thread::Builder::new()
                .name("ret-pty-reader".to_string())
                .spawn(move || {
                    let mut parser: ansi::Processor = ansi::Processor::new();
                    let mut buf = [0u8; 16384];
                    loop {
                        match reader.read(&mut buf) {
                            Ok(0) => break,
                            Ok(n) => {
                                {
                                    let mut guard = term.lock();
                                    parser.advance(&mut *guard, &buf[..n]);
                                }
                                *last_output.lock() = Instant::now();
                                dirty_gen.fetch_add(1, Ordering::Release);
                                (wake)();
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
            master: Mutex::new(pair.master),
            writer,
            title,
            cwd,
            command_hint: initial_command.unwrap_or("zsh").to_string(),
            child_pid,
            last_output,
            exited,
            dirty_gen,
            size: Mutex::new((cols, rows)),
        })
    }

    pub fn write_bytes(&self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        let mut w = self.writer.lock();
        let _ = w.write_all(bytes);
        let _ = w.flush();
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
        let cols = cols.max(10);
        let rows = rows.max(4);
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
        if delta == 0 {
            return;
        }
        self.term.lock().scroll_display(Scroll::Delta(delta));
        self.dirty_gen.fetch_add(1, Ordering::Release);
    }

    pub fn scroll_to_bottom(&self) {
        self.term.lock().scroll_display(Scroll::Bottom);
        self.dirty_gen.fetch_add(1, Ordering::Release);
    }

    pub fn dirty_gen(&self) -> u64 {
        self.dirty_gen.load(Ordering::Acquire)
    }

    pub fn display_offset(&self) -> usize {
        self.term.lock().grid().display_offset()
    }

    pub fn title(&self) -> String {
        self.title.lock().clone()
    }

    pub fn cwd(&self) -> &PathBuf {
        &self.cwd
    }

    pub fn command_hint(&self) -> &str {
        &self.command_hint
    }

    pub fn child_pid(&self) -> Option<u32> {
        self.child_pid
    }

    /// Inspects the live foreground process group & CWD inside this PTY using native OS APIs.
    pub fn live_process_info(&self) -> LiveProcessInfo {
        let fg_pgid = self.master.lock().process_group_leader();
        inspect_pty_process(fg_pgid, self.child_pid)
    }

    /// Extracts text between two `(row, col)` visible grid coordinates for clipboard copy.
    pub fn extract_selection_text(&self, a: (usize, usize), b: (usize, usize)) -> String {
        let (start, end) = if a <= b { (a, b) } else { (b, a) };
        let term = self.term.lock();
        let grid = term.grid();
        let cols = grid.columns();
        let rows = grid.screen_lines();
        if rows == 0 || cols == 0 {
            return String::new();
        }
        let offset = grid.display_offset() as i32;
        let r0 = start.0.min(rows - 1);
        let r1 = end.0.min(rows - 1);
        let mut lines = Vec::new();
        for row in r0..=r1 {
            let c_start = if row == r0 { start.1.min(cols - 1) } else { 0 };
            let c_end = if row == r1 { end.1.min(cols - 1) } else { cols - 1 };
            let grid_line = Line(row as i32 - offset);
            let mut line_s = String::new();
            for col in c_start..=c_end {
                let cell = &grid[Point::new(grid_line, Column(col))];
                if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                    continue;
                }
                line_s.push(cell.c);
            }
            lines.push(line_s.trim_end().to_string());
        }
        lines.join("\n")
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

        let mut cells = vec![
            RenderCell {
                ch: ' ',
                fg: theme.terminal_fg,
                bg: theme.terminal_bg,
                flags: CellFlags::default(),
            };
            cols * rows
        ];

        let offset_i32 = display_offset as i32;
        for row in 0..rows {
            let grid_line = Line(row as i32 - offset_i32);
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
                    },
                };
            }
        }

        let cursor_row = (cursor_point.line.0.max(0) as usize).min(rows.saturating_sub(1));
        let cursor_col = cursor_point.column.0.min(cols.saturating_sub(1));
        drop(term);

        TerminalRenderSnapshot {
            cols,
            rows,
            cells,
            cursor_col,
            cursor_row,
            cursor_visible,
            display_offset,
            title: self.title.lock().clone(),
        }
    }
}
