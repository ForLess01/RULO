use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
#[cfg(target_os = "windows")]
use std::path::PathBuf;
use winit::event::KeyEvent;
use winit::keyboard::{Key, ModifiersState, NamedKey};

/// Maximum number of recent unique commands retained for Up/Down history and ghost autosuggestions.
const MAX_HISTORY_ENTRIES: usize = 2_000;

/// Visual wrapped line slice produced for rendering & click hit-testing inside the Warp Command Dock.
#[derive(Debug, Clone)]
pub struct WrappedLine<'a> {
    pub text: &'a str,
    pub byte_start: usize,
    pub byte_end: usize,
}

#[derive(Debug, Clone)]
struct TabCycle {
    /// Byte start of the token being replaced in `text`.
    token_start: usize,
    /// Byte end of the currently inserted completion in `text`.
    token_end: usize,
    matches: Vec<String>,
    index: usize,
}

/// Action returned when the Warp Command Dock processes a keyboard event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WarpKeyAction {
    /// Event was consumed and modified editor state (caller should redraw).
    Handled,
    /// User pressed Enter — submit this command string to the pane's PTY.
    Submit(String),
    /// Pass raw control bytes straight to the PTY (e.g. `Ctrl+C` / `Ctrl+D` when draft is empty).
    PassThroughBytes(Vec<u8>),
    /// Event was not handled by the editor.
    Ignored,
}

/// Per-pane Warp-style command input buffer with UTF-8 cursor, selection, history navigation,
/// ghost autosuggestions, and filesystem Tab completion.
#[derive(Debug, Clone, Default)]
pub struct WarpPromptState {
    pub text: String,
    /// Current caret byte offset (always on a valid UTF-8 char boundary in `0..=text.len()`).
    pub cursor: usize,
    /// Selection anchor byte offset, if a selection is active.
    pub anchor: Option<usize>,
    /// Current index into `CommandHistory` (from newest = 0), or `None` when editing fresh draft.
    history_idx: Option<usize>,
    /// Saved draft restored when pressing Down past the newest history item.
    saved_draft: String,
    /// Active repeated-Tab completion cycle.
    tab_cycle: Option<TabCycle>,
}

impl WarpPromptState {
    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn selection_range(&self) -> Option<(usize, usize)> {
        let a = self.anchor?;
        if a == self.cursor {
            None
        } else if a < self.cursor {
            Some((a, self.cursor))
        } else {
            Some((self.cursor, a))
        }
    }

    pub fn selected_text(&self) -> Option<&str> {
        let (s, e) = self.selection_range()?;
        self.text.get(s..e)
    }

    pub fn clear(&mut self) {
        self.text.clear();
        self.cursor = 0;
        self.anchor = None;
        self.history_idx = None;
        self.saved_draft.clear();
        self.tab_cycle = None;
    }

    pub fn select_all(&mut self) {
        self.tab_cycle = None;
        if self.text.is_empty() {
            self.anchor = None;
            self.cursor = 0;
        } else {
            self.anchor = Some(0);
            self.cursor = self.text.len();
        }
    }

    pub fn delete_selection(&mut self) -> bool {
        let Some((s, e)) = self.selection_range() else {
            return false;
        };
        self.text.replace_range(s..e, "");
        self.cursor = s;
        self.anchor = None;
        self.tab_cycle = None;
        true
    }

    pub fn cut_selection(&mut self) -> Option<String> {
        let out = self.selected_text()?.to_string();
        self.delete_selection();
        Some(out)
    }

    pub fn insert_str(&mut self, s: &str) {
        if s.is_empty() {
            return;
        }
        self.delete_selection();
        let clean = s.replace("\r\n", "\n").replace('\r', "\n");
        self.text.insert_str(self.cursor, &clean);
        self.cursor += clean.len();
        self.history_idx = None;
        self.tab_cycle = None;
    }

    fn set_cursor(&mut self, next: usize, extend_selection: bool) {
        let clamped = next.min(self.text.len());
        if extend_selection {
            if self.anchor.is_none() {
                self.anchor = Some(self.cursor);
            }
        } else {
            self.anchor = None;
        }
        self.cursor = clamped;
        self.tab_cycle = None;
    }

    fn prev_char_boundary(&self, idx: usize) -> usize {
        if idx == 0 {
            return 0;
        }
        let mut p = idx.min(self.text.len()) - 1;
        while p > 0 && !self.text.is_char_boundary(p) {
            p -= 1;
        }
        p
    }

    fn next_char_boundary(&self, idx: usize) -> usize {
        if idx >= self.text.len() {
            return self.text.len();
        }
        let mut p = idx + 1;
        while p < self.text.len() && !self.text.is_char_boundary(p) {
            p += 1;
        }
        p
    }

    fn prev_word_boundary(&self, idx: usize) -> usize {
        let prefix = &self.text[..idx.min(self.text.len())];
        let mut iter = prefix.char_indices().rev().peekable();
        while let Some(&(_, ch)) = iter.peek() {
            if ch.is_whitespace() {
                iter.next();
            } else {
                break;
            }
        }
        let mut target = 0usize;
        for (i, ch) in iter {
            if ch.is_whitespace() || matches!(ch, '/' | '-' | '.' | '=' | ':') {
                target = i + ch.len_utf8();
                if target < idx {
                    break;
                }
            }
            target = i;
        }
        target
    }

    fn next_word_boundary(&self, idx: usize) -> usize {
        let suffix = &self.text[idx.min(self.text.len())..];
        let mut iter = suffix.char_indices().peekable();
        while let Some(&(_, ch)) = iter.peek() {
            if ch.is_whitespace() {
                iter.next();
            } else {
                break;
            }
        }
        for (i, ch) in iter {
            if ch.is_whitespace() || matches!(ch, '/' | '-' | '.' | '=' | ':') {
                return idx + i + if ch.is_whitespace() { 0 } else { ch.len_utf8() };
            }
        }
        self.text.len()
    }

    fn line_start(&self, idx: usize) -> usize {
        let prefix = &self.text[..idx.min(self.text.len())];
        prefix.rfind('\n').map(|p| p + 1).unwrap_or(0)
    }

    fn line_end(&self, idx: usize) -> usize {
        let clamped = idx.min(self.text.len());
        self.text[clamped..]
            .find('\n')
            .map(|rel| clamped + rel)
            .unwrap_or(self.text.len())
    }

    fn backspace(&mut self, mods: ModifiersState) {
        if self.delete_selection() {
            return;
        }
        if self.cursor == 0 {
            return;
        }
        let target = if mods.super_key() {
            self.line_start(self.cursor)
        } else if mods.alt_key() {
            self.prev_word_boundary(self.cursor)
        } else {
            self.prev_char_boundary(self.cursor)
        };
        if target < self.cursor {
            self.text.replace_range(target..self.cursor, "");
            self.cursor = target;
            self.history_idx = None;
            self.tab_cycle = None;
        }
    }

    fn delete_forward(&mut self, mods: ModifiersState) {
        if self.delete_selection() {
            return;
        }
        if self.cursor >= self.text.len() {
            return;
        }
        let target = if mods.alt_key() {
            self.next_word_boundary(self.cursor)
        } else {
            self.next_char_boundary(self.cursor)
        };
        if target > self.cursor {
            self.text.replace_range(self.cursor..target, "");
            self.history_idx = None;
            self.tab_cycle = None;
        }
    }

    /// Computes soft-wrapped visual lines for rendering inside a dock of `max_cols` characters.
    pub fn wrapped_lines(&self, max_cols: usize) -> Vec<WrappedLine<'_>> {
        let max_cols = max_cols.max(8);
        let mut lines = Vec::new();
        let bytes = self.text.as_bytes();
        let mut pos = 0usize;

        loop {
            let nl = self.text[pos..]
                .find('\n')
                .map(|rel| pos + rel)
                .unwrap_or(self.text.len());
            let seg = &self.text[pos..nl];
            if seg.is_empty() {
                lines.push(WrappedLine {
                    text: "",
                    byte_start: pos,
                    byte_end: pos,
                });
            } else {
                let mut chunk_start = pos;
                let mut col_count = 0usize;
                for (rel_i, ch) in seg.char_indices() {
                    let abs_i = pos + rel_i;
                    let w = char_cells(ch);
                    if col_count > 0 && col_count + w > max_cols {
                        lines.push(WrappedLine {
                            text: &self.text[chunk_start..abs_i],
                            byte_start: chunk_start,
                            byte_end: abs_i,
                        });
                        chunk_start = abs_i;
                        col_count = 0;
                    }
                    col_count += w;
                }
                lines.push(WrappedLine {
                    text: &self.text[chunk_start..nl],
                    byte_start: chunk_start,
                    byte_end: nl,
                });
            }

            if nl >= bytes.len() {
                break;
            }
            pos = nl + 1;
        }

        if lines.is_empty() {
            lines.push(WrappedLine {
                text: "",
                byte_start: 0,
                byte_end: 0,
            });
        }
        lines
    }

    /// Returns `(visual_line_idx, char_col)` of the caret within `wrapped_lines(max_cols)`.
    pub fn cursor_visual_pos(&self, max_cols: usize) -> (usize, usize) {
        let lines = self.wrapped_lines(max_cols);
        for (i, line) in lines.iter().enumerate() {
            if self.cursor >= line.byte_start && self.cursor <= line.byte_end {
                // If cursor sits right at a soft-wrap boundary (not a newline), prefer the start of next wrapped line
                if self.cursor == line.byte_end
                    && i + 1 < lines.len()
                    && lines[i + 1].byte_start == self.cursor
                {
                    continue;
                }
                let col = str_cells(&self.text[line.byte_start..self.cursor]);
                return (i, col);
            }
        }
        let last = lines.len().saturating_sub(1);
        let col = str_cells(lines[last].text);
        (last, col)
    }

    /// Positions the caret at a clicked `(visual_line_idx, char_col)` inside the dock.
    pub fn set_cursor_from_visual_pos(&mut self, max_cols: usize, line_idx: usize, col: usize) {
        let lines = self.wrapped_lines(max_cols);
        let clamped_line = line_idx.min(lines.len().saturating_sub(1));
        let line = &lines[clamped_line];
        let mut target = line.byte_end;
        let mut acc = 0usize;
        for (rel_i, ch) in line.text.char_indices() {
            let w = char_cells(ch);
            if acc + w > col {
                target = line.byte_start + rel_i;
                break;
            }
            acc += w;
        }
        self.set_cursor(target, false);
    }

    /// Returns the dim ghost autosuggestion suffix for the current single-line draft, if any.
    pub fn ghost_suffix<'a>(&self, history: &'a CommandHistory) -> Option<&'a str> {
        if self.text.is_empty()
            || self.cursor != self.text.len()
            || self.anchor.is_some()
            || self.text.contains('\n')
        {
            return None;
        }
        history.suggest_suffix(&self.text)
    }

    fn complete_tab(&mut self, cwd: &Path, history: &CommandHistory) {
        // 1. Continue an active repeated-Tab cycle
        if let Some(mut cycle) = self.tab_cycle.take() {
            if self.cursor == cycle.token_end
                && cycle.token_start <= cycle.token_end
                && cycle.token_end <= self.text.len()
                && !cycle.matches.is_empty()
            {
                cycle.index = (cycle.index + 1) % cycle.matches.len();
                let next_val = cycle.matches[cycle.index].clone();
                self.text
                    .replace_range(cycle.token_start..cycle.token_end, &next_val);
                let new_end = cycle.token_start + next_val.len();
                self.cursor = new_end;
                self.anchor = None;
                cycle.token_end = new_end;
                self.tab_cycle = Some(cycle);
                return;
            }
        }

        // 2. If cursor is at the end and a ghost history suggestion exists on a command with no path separator yet,
        //    only prefer path completion when token looks like a path or after first word; otherwise accept ghost.
        let before = &self.text[..self.cursor];
        let token_start = before
            .rfind(|c: char| c.is_whitespace())
            .map(|i| i + 1)
            .unwrap_or(0);
        let token = &before[token_start..];
        let is_first_word = token_start == 0;

        // Try filesystem path completion against `cwd`
        let path_matches = complete_filesystem_token(cwd, token);
        if !path_matches.is_empty() {
            if path_matches.len() == 1 {
                let replacement = &path_matches[0];
                self.text
                    .replace_range(token_start..self.cursor, replacement);
                self.cursor = token_start + replacement.len();
                self.anchor = None;
                return;
            }
            let lcp = longest_common_prefix(&path_matches);
            if lcp.len() > token.len() {
                self.text.replace_range(token_start..self.cursor, &lcp);
                self.cursor = token_start + lcp.len();
                self.anchor = None;
                self.tab_cycle = Some(TabCycle {
                    token_start,
                    token_end: self.cursor,
                    matches: path_matches,
                    index: 0,
                });
            } else {
                let first = path_matches[0].clone();
                self.text.replace_range(token_start..self.cursor, &first);
                let new_end = token_start + first.len();
                self.cursor = new_end;
                self.anchor = None;
                self.tab_cycle = Some(TabCycle {
                    token_start,
                    token_end: new_end,
                    matches: path_matches,
                    index: 0,
                });
            }
            return;
        }

        // 3. Fallback: accept ghost history suggestion if present
        if is_first_word || !token.is_empty() {
            if let Some(suffix) = self.ghost_suffix(history).map(str::to_string) {
                self.insert_str(&suffix);
            }
        }
    }

    /// Handles a keyboard event directed at the Warp Command Dock.
    pub fn handle_key(
        &mut self,
        event: &KeyEvent,
        mods: ModifiersState,
        cwd: &Path,
        history: &mut CommandHistory,
    ) -> WarpKeyAction {
        let shift = mods.shift_key();
        let ctrl = mods.control_key();
        let alt = mods.alt_key();
        let super_k = mods.super_key();

        // Ctrl shortcuts (classic shell ergonomics!)
        if ctrl && !super_k && !alt {
            if let Key::Character(ref s) = event.logical_key {
                match s.to_ascii_lowercase().as_str() {
                    "c" => {
                        if !self.text.is_empty() {
                            self.clear();
                            return WarpKeyAction::Handled;
                        }
                        return WarpKeyAction::PassThroughBytes(vec![0x03]);
                    }
                    "d" => {
                        if self.text.is_empty() {
                            return WarpKeyAction::PassThroughBytes(vec![0x04]);
                        }
                        self.delete_forward(ModifiersState::empty());
                        return WarpKeyAction::Handled;
                    }
                    "a" => {
                        let start = self.line_start(self.cursor);
                        self.set_cursor(start, shift);
                        return WarpKeyAction::Handled;
                    }
                    "e" => {
                        let end = self.line_end(self.cursor);
                        self.set_cursor(end, shift);
                        return WarpKeyAction::Handled;
                    }
                    "u" => {
                        let start = self.line_start(self.cursor);
                        if start < self.cursor {
                            self.text.replace_range(start..self.cursor, "");
                            self.cursor = start;
                            self.anchor = None;
                            self.tab_cycle = None;
                        }
                        return WarpKeyAction::Handled;
                    }
                    "w" => {
                        self.backspace(ModifiersState::ALT);
                        return WarpKeyAction::Handled;
                    }
                    "l" => {
                        return WarpKeyAction::PassThroughBytes(vec![0x0c]);
                    }
                    _ => return WarpKeyAction::Ignored,
                }
            }
        }

        // Cmd+A (select all) — handled here so it works seamlessly inside the dock
        if super_k && !ctrl && !alt {
            if let Key::Character(ref s) = event.logical_key {
                if s.eq_ignore_ascii_case("a") {
                    self.select_all();
                    return WarpKeyAction::Handled;
                }
            }
        }

        match &event.logical_key {
            Key::Named(NamedKey::Enter) => {
                if shift || alt {
                    self.insert_str("\n");
                    return WarpKeyAction::Handled;
                }
                let cmd = self.text.clone();
                if !cmd.trim().is_empty() {
                    history.push(&cmd);
                }
                self.clear();
                return WarpKeyAction::Submit(cmd);
            }
            Key::Named(NamedKey::Escape) => {
                if self.anchor.is_some() {
                    self.anchor = None;
                    return WarpKeyAction::Handled;
                }
                if !self.text.is_empty() {
                    self.clear();
                    return WarpKeyAction::Handled;
                }
                return WarpKeyAction::PassThroughBytes(vec![0x1b]);
            }
            Key::Named(NamedKey::Tab) => {
                self.complete_tab(cwd, history);
                return WarpKeyAction::Handled;
            }
            Key::Named(NamedKey::Backspace) => {
                self.backspace(mods);
                return WarpKeyAction::Handled;
            }
            Key::Named(NamedKey::Delete) => {
                self.delete_forward(mods);
                return WarpKeyAction::Handled;
            }
            Key::Named(NamedKey::ArrowLeft) => {
                if !shift && !super_k && !alt {
                    if let Some((s, _)) = self.selection_range() {
                        self.set_cursor(s, false);
                        return WarpKeyAction::Handled;
                    }
                }
                let next = if super_k {
                    self.line_start(self.cursor)
                } else if alt {
                    self.prev_word_boundary(self.cursor)
                } else {
                    self.prev_char_boundary(self.cursor)
                };
                self.set_cursor(next, shift);
                return WarpKeyAction::Handled;
            }
            Key::Named(NamedKey::ArrowRight) => {
                if !shift && !super_k && !alt {
                    if let Some((_, e)) = self.selection_range() {
                        self.set_cursor(e, false);
                        return WarpKeyAction::Handled;
                    }
                    // Accept ghost autosuggestion when pressing Right at end of line!
                    if let Some(suffix) = self.ghost_suffix(history).map(str::to_string) {
                        self.insert_str(&suffix);
                        return WarpKeyAction::Handled;
                    }
                }
                let next = if super_k {
                    self.line_end(self.cursor)
                } else if alt {
                    self.next_word_boundary(self.cursor)
                } else {
                    self.next_char_boundary(self.cursor)
                };
                self.set_cursor(next, shift);
                return WarpKeyAction::Handled;
            }
            Key::Named(NamedKey::Home) => {
                let start = self.line_start(self.cursor);
                self.set_cursor(start, shift);
                return WarpKeyAction::Handled;
            }
            Key::Named(NamedKey::End) => {
                let end = self.line_end(self.cursor);
                self.set_cursor(end, shift);
                return WarpKeyAction::Handled;
            }
            Key::Named(NamedKey::ArrowUp) => {
                // If multiline and not on the first logical line, move up one logical line
                let line_start = self.line_start(self.cursor);
                if line_start > 0 {
                    let col_cells = str_cells(&self.text[line_start..self.cursor]);
                    let prev_end = line_start - 1;
                    let prev_start = self.line_start(prev_end);
                    let target = byte_at_cell_offset(&self.text, prev_start, prev_end, col_cells);
                    self.set_cursor(target, shift);
                    return WarpKeyAction::Handled;
                }
                // Otherwise navigate command history backward (older)
                if self.history_idx.is_none() {
                    self.saved_draft = self.text.clone();
                }
                let next_idx = match self.history_idx {
                    None => history.find_matching(&self.saved_draft, 0, true),
                    Some(i) => history.find_matching(&self.saved_draft, i + 1, true),
                };
                if let Some(idx) = next_idx {
                    if let Some(entry) = history.get(idx) {
                        self.history_idx = Some(idx);
                        self.text = entry.to_string();
                        self.cursor = self.text.len();
                        self.anchor = None;
                        self.tab_cycle = None;
                    }
                }
                return WarpKeyAction::Handled;
            }
            Key::Named(NamedKey::ArrowDown) => {
                // If multiline and not on the last logical line, move down one logical line
                let line_end = self.line_end(self.cursor);
                if line_end < self.text.len() {
                    let line_start = self.line_start(self.cursor);
                    let col_cells = str_cells(&self.text[line_start..self.cursor]);
                    let next_start = line_end + 1;
                    let next_end = self.line_end(next_start);
                    let target = byte_at_cell_offset(&self.text, next_start, next_end, col_cells);
                    self.set_cursor(target, shift);
                    return WarpKeyAction::Handled;
                }
                // Otherwise navigate command history forward (newer -> saved_draft)
                if let Some(cur_idx) = self.history_idx {
                    if cur_idx > 0 {
                        if let Some(prev_idx) =
                            history.find_matching(&self.saved_draft, cur_idx - 1, false)
                        {
                            if let Some(entry) = history.get(prev_idx) {
                                self.history_idx = Some(prev_idx);
                                self.text = entry.to_string();
                                self.cursor = self.text.len();
                                self.anchor = None;
                                self.tab_cycle = None;
                                return WarpKeyAction::Handled;
                            }
                        }
                    }
                    self.history_idx = None;
                    self.text = self.saved_draft.clone();
                    self.cursor = self.text.len();
                    self.anchor = None;
                    self.tab_cycle = None;
                }
                return WarpKeyAction::Handled;
            }
            Key::Named(NamedKey::Space) => {
                if !super_k && !ctrl {
                    self.insert_str(" ");
                    return WarpKeyAction::Handled;
                }
            }
            _ => {}
        }

        if !super_k && !ctrl {
            if let Some(ref txt) = event.text {
                let filtered: String = txt.chars().filter(|c| !c.is_control()).collect();
                if !filtered.is_empty() {
                    self.insert_str(&filtered);
                    return WarpKeyAction::Handled;
                }
            }
        }

        WarpKeyAction::Ignored
    }
}

/// Tab stop width used by the Warp dock editor.
const TAB_CELLS: usize = 4;

/// Terminal cells occupied by `ch` in the dock editor (tabs count as 4, wide CJK/emoji as 2).
pub fn char_cells(ch: char) -> usize {
    if ch == '\t' {
        TAB_CELLS
    } else {
        unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0)
    }
}

/// Terminal cells occupied by `s` in the dock editor.
pub fn str_cells(s: &str) -> usize {
    s.chars().map(char_cells).sum()
}

/// Byte offset in `text[start..end]` at visual cell column `cell_col`. A column inside a
/// wide char lands on that char's start; past the end it lands on `end`.
fn byte_at_cell_offset(text: &str, start: usize, end: usize, cell_col: usize) -> usize {
    let mut acc = 0;
    for (rel_i, ch) in text[start..end].char_indices() {
        let w = char_cells(ch);
        if acc + w > cell_col {
            return start + rel_i;
        }
        acc += w;
    }
    end
}

/// Shared shell command history pre-seeded from `~/.zsh_history` / `~/.bash_history`.
/// Stored newest-first (`entries[0]` is the most recent command).
#[derive(Debug, Clone, Default)]
pub struct CommandHistory {
    entries: Vec<String>,
}

impl CommandHistory {
    pub fn load_from_shell() -> Self {
        let mut hist = Self::default();
        let home = rulo_core::home_dir();
        let zsh_path = home.join(".zsh_history");
        if let Ok(bytes) = fs::read(&zsh_path) {
            hist.ingest_zsh_history(&bytes);
        }
        if hist.entries.is_empty() {
            let bash_path = home.join(".bash_history");
            if let Ok(bytes) = fs::read(&bash_path) {
                hist.ingest_plain_history(&bytes);
            }
        }
        #[cfg(target_os = "windows")]
        if hist.entries.is_empty() {
            if let Ok(appdata) = std::env::var("APPDATA") {
                let ps_hist = PathBuf::from(appdata)
                    .join("Microsoft")
                    .join("Windows")
                    .join("PowerShell")
                    .join("PSReadLine")
                    .join("ConsoleHost_history.txt");
                if let Ok(bytes) = fs::read(&ps_hist) {
                    hist.ingest_plain_history(&bytes);
                }
            }
        }
        hist
    }

    pub fn ingest_zsh_history(&mut self, raw: &[u8]) {
        let text = String::from_utf8_lossy(raw);
        let mut parsed = Vec::new();
        let mut accum = String::new();
        for line in text.lines() {
            let trimmed_end = line.trim_end_matches('\r');
            if !accum.is_empty() {
                accum.push('\n');
                if let Some(stripped) = trimmed_end.strip_suffix('\\') {
                    accum.push_str(stripped);
                } else {
                    accum.push_str(trimmed_end);
                    parsed.push(std::mem::take(&mut accum));
                }
                continue;
            }
            let cmd = if let Some(rest) = trimmed_end.strip_prefix(": ") {
                rest.split_once(';').map(|(_, c)| c).unwrap_or(trimmed_end)
            } else {
                trimmed_end
            };
            if let Some(stripped) = cmd.strip_suffix('\\') {
                accum.push_str(stripped);
            } else if !cmd.trim().is_empty() {
                parsed.push(cmd.to_string());
            }
        }
        if !accum.trim().is_empty() {
            parsed.push(accum);
        }
        self.load_chronological(parsed);
    }

    fn ingest_plain_history(&mut self, raw: &[u8]) {
        let text = String::from_utf8_lossy(raw);
        let parsed: Vec<String> = text
            .lines()
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .collect();
        self.load_chronological(parsed);
    }

    fn load_chronological(&mut self, chronological: Vec<String>) {
        let mut seen = HashSet::with_capacity(MAX_HISTORY_ENTRIES);
        self.entries.clear();
        for cmd in chronological.into_iter().rev() {
            if seen.insert(cmd.clone()) {
                self.entries.push(cmd);
                if self.entries.len() >= MAX_HISTORY_ENTRIES {
                    break;
                }
            }
        }
    }

    pub fn push(&mut self, cmd: &str) {
        let trimmed = cmd.trim();
        if trimmed.is_empty() {
            return;
        }
        if let Some(pos) = self.entries.iter().position(|e| e == trimmed) {
            self.entries.remove(pos);
        }
        self.entries.insert(0, trimmed.to_string());
        if self.entries.len() > MAX_HISTORY_ENTRIES {
            self.entries.truncate(MAX_HISTORY_ENTRIES);
        }
    }

    pub fn get(&self, idx: usize) -> Option<&str> {
        self.entries.get(idx).map(String::as_str)
    }

    /// Finds the first history entry matching `prefix`, searching older (`search_older = true`)
    /// or newer (`search_older = false`) starting at `start_idx`.
    pub fn find_matching(
        &self,
        prefix: &str,
        start_idx: usize,
        search_older: bool,
    ) -> Option<usize> {
        if self.entries.is_empty() || start_idx >= self.entries.len() {
            return None;
        }
        if search_older {
            for i in start_idx..self.entries.len() {
                if prefix.is_empty() || self.entries[i].starts_with(prefix) {
                    return Some(i);
                }
            }
        } else {
            for i in (0..=start_idx).rev() {
                if prefix.is_empty() || self.entries[i].starts_with(prefix) {
                    return Some(i);
                }
            }
        }
        None
    }

    /// Returns the matching suffix of the newest single-line history command starting with `prefix`.
    pub fn suggest_suffix(&self, prefix: &str) -> Option<&str> {
        if prefix.is_empty() {
            return None;
        }
        for entry in &self.entries {
            if entry.contains('\n') {
                continue;
            }
            if let Some(rest) = entry.strip_prefix(prefix) {
                if !rest.is_empty() {
                    return Some(rest);
                }
            }
        }
        None
    }
}

/// Manages per-pane Warp command drafts plus shared shell history.
pub struct WarpPromptStore {
    prompts: HashMap<String, WarpPromptState>,
    pub history: CommandHistory,
}

impl WarpPromptStore {
    pub fn new() -> Self {
        Self {
            prompts: HashMap::new(),
            history: CommandHistory::load_from_shell(),
        }
    }

    pub fn get(&self, pane_id: &str) -> Option<&WarpPromptState> {
        self.prompts.get(pane_id)
    }

    pub fn get_mut(&mut self, pane_id: &str) -> &mut WarpPromptState {
        self.prompts.entry(pane_id.to_string()).or_default()
    }

    pub fn handle_key(
        &mut self,
        pane_id: &str,
        event: &KeyEvent,
        mods: ModifiersState,
        cwd: &Path,
    ) -> WarpKeyAction {
        let prompt = self.prompts.entry(pane_id.to_string()).or_default();
        prompt.handle_key(event, mods, cwd, &mut self.history)
    }

    pub fn retain_panes(&mut self, active_ids: &HashSet<&str>) {
        self.prompts.retain(|k, _| active_ids.contains(k.as_str()));
    }
}

fn complete_filesystem_token(cwd: &Path, token: &str) -> Vec<String> {
    let (dir_prefix, file_prefix) = match token.rfind('/') {
        Some(idx) => (&token[..=idx], &token[idx + 1..]),
        None => ("", token),
    };

    let search_dir = if dir_prefix.is_empty() {
        cwd.to_path_buf()
    } else if let Some(rest) = dir_prefix.strip_prefix("~/") {
        rulo_core::home_dir().join(rest)
    } else if dir_prefix == "~" {
        rulo_core::home_dir()
    } else {
        let p = Path::new(dir_prefix);
        if p.is_absolute() {
            p.to_path_buf()
        } else {
            cwd.join(p)
        }
    };

    /// Upper bound on directory entries scanned so a huge directory cannot freeze the UI.
    const MAX_SCANNED_ENTRIES: usize = 2000;
    let Ok(entries) = fs::read_dir(&search_dir) else {
        return Vec::new();
    };
    let show_hidden = file_prefix.starts_with('.');
    let mut matches: Vec<String> = Vec::new();
    for entry in entries.flatten().take(MAX_SCANNED_ENTRIES) {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !show_hidden && name.starts_with('.') {
            continue;
        }
        if !name.starts_with(file_prefix) {
            continue;
        }
        let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
        let escaped_name = if name.contains(' ') {
            name.replace(' ', "\\ ")
        } else {
            name
        };
        let mut candidate = format!("{dir_prefix}{escaped_name}");
        if is_dir {
            candidate.push('/');
        }
        matches.push(candidate);
        if matches.len() >= 32 {
            break;
        }
    }
    matches.sort();
    matches
}

fn longest_common_prefix(items: &[String]) -> String {
    let Some(first) = items.first() else {
        return String::new();
    };
    let mut end = first.len();
    for item in &items[1..] {
        let mut next_end = 0usize;
        for ((i, a), (_, b)) in first.char_indices().zip(item.char_indices()) {
            if a == b {
                next_end = i + a.len_utf8();
            } else {
                break;
            }
        }
        end = end.min(next_end);
        if end == 0 {
            break;
        }
    }
    first[..end].to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vertical_moves_keep_the_visual_cell_column_over_wide_chars() {
        // Cell column 2 on "ab" is its end; on "日本" it is the start of "本".
        let t = "日本\nab";
        assert_eq!(byte_at_cell_offset(t, 7, 9, 2), 9);
        assert_eq!(byte_at_cell_offset(t, 0, 6, 2), 3);
        // Column 1 falls inside the wide "日" (cells 0..2): land on its start.
        assert_eq!(byte_at_cell_offset(t, 0, 6, 1), 0);
        // ASCII behaves exactly as the old char-based mapping.
        let a = "hello\nhi";
        assert_eq!(byte_at_cell_offset(a, 6, 8, 1), 7);
        assert_eq!(byte_at_cell_offset(a, 6, 8, 5), 8);
    }

    #[test]
    fn parses_zsh_extended_history_and_suggests_ghost_suffix() {
        let raw = b": 1733500001:0;git status\n: 1733500002:0;cargo test --workspace\n: 1733500003:0;git commit -m \"ok\"\n";
        let mut hist = CommandHistory::default();
        hist.ingest_zsh_history(raw);
        assert_eq!(hist.get(0), Some("git commit -m \"ok\""));
        assert_eq!(hist.get(1), Some("cargo test --workspace"));
        assert_eq!(hist.suggest_suffix("cargo "), Some("test --workspace"));
        assert_eq!(hist.suggest_suffix("git "), Some("commit -m \"ok\""));
    }

    #[test]
    fn edits_selects_and_navigates_utf8_and_multiline_cleanly() {
        let mut st = WarpPromptState::default();
        st.insert_str("echo hola mundo");
        assert_eq!(st.cursor, st.text.len());
        st.backspace(ModifiersState::ALT);
        assert_eq!(st.text, "echo hola ");
        st.select_all();
        assert_eq!(st.selected_text(), Some("echo hola "));
        let cut = st.cut_selection();
        assert_eq!(cut.as_deref(), Some("echo hola "));
        assert!(st.is_empty());

        st.insert_str("line one\nline two");
        let lines = st.wrapped_lines(40);
        assert_eq!(lines.len(), 2);
        assert_eq!(st.cursor_visual_pos(40), (1, 8));
        st.set_cursor_from_visual_pos(40, 0, 4);
        assert_eq!(st.cursor, 4);
    }

    #[test]
    fn completes_filesystem_paths_relative_to_cwd() {
        let cwd = std::env::current_dir().unwrap();
        let matches = complete_filesystem_token(&cwd, "Cargo.");
        assert!(
            matches.iter().any(|m| m == "Cargo.toml"),
            "expected Cargo.toml in {matches:?}"
        );
    }

    #[test]
    fn wrapped_lines_ascii_unchanged_and_wide_chars_wrap_by_cells() {
        let mut st = WarpPromptState::default();
        st.insert_str("abcdefghij");
        let l = st.wrapped_lines(8);
        assert_eq!(
            l.iter().map(|x| x.text).collect::<Vec<_>>(),
            vec!["abcdefgh", "ij"]
        );

        let mut st = WarpPromptState::default();
        st.insert_str("日本語日本語"); // 6 chars, 12 cells
        let l = st.wrapped_lines(8);
        assert_eq!(
            l.iter().map(|x| x.text).collect::<Vec<_>>(),
            vec!["日本語日", "本語"]
        );
        assert_eq!(st.cursor_visual_pos(8), (1, 4));
    }

    #[test]
    fn click_column_maps_through_wide_chars_and_tabs() {
        let mut st = WarpPromptState::default();
        st.insert_str("日a\tb");
        st.set_cursor_from_visual_pos(40, 0, 2);
        assert_eq!(st.cursor, "日".len());
        st.set_cursor_from_visual_pos(40, 0, 3);
        assert_eq!(st.cursor, "日a".len());
        st.set_cursor_from_visual_pos(40, 0, 7);
        assert_eq!(st.cursor, "日a\t".len());
    }
}
