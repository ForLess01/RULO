use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use winit::event::KeyEvent;
use winit::keyboard::{Key, ModifiersState, NamedKey};

/// Maximum number of recent unique commands retained for Up/Down history, fuzzy search, and ghost autosuggestions.
const MAX_HISTORY_ENTRIES: usize = 2_000;
/// Maximum undo snapshots kept per pane.
const MAX_UNDO_ENTRIES: usize = 64;
/// Maximum visible rows shown at once inside the floating History / Completions palette.
pub const PALETTE_VISIBLE_ROWS: usize = 8;

/// Visual wrapped line slice produced for rendering & click hit-testing inside the Warp Command Dock.
#[derive(Debug, Clone)]
pub struct WrappedLine<'a> {
    pub text: &'a str,
    pub byte_start: usize,
    pub byte_end: usize,
}

/// Semantic token category for live shell syntax highlighting in the Warp Command Dock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptTokenKind {
    CommandValid,
    CommandUnknown,
    Subcommand,
    Flag,
    String,
    EnvVar,
    Operator,
    Number,
    Comment,
    Path,
    Plain,
}

/// Byte-range syntax span within `WarpPromptState::text`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PromptSpan {
    pub start: usize,
    pub end: usize,
    pub kind: PromptTokenKind,
}

/// Lightweight risk classification for the non-blocking command safety cue in the dock header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandRisk {
    /// Privileged execution (`sudo`, `doas`).
    Privileged(&'static str),
    /// Destructive or history-rewriting operation (`rm -rf`, `git push --force`, `git reset --hard`, etc.).
    Destructive(&'static str),
}

impl CommandRisk {
    pub fn label(self) -> &'static str {
        match self {
            Self::Privileged(s) | Self::Destructive(s) => s,
        }
    }

    pub fn is_destructive(self) -> bool {
        matches!(self, Self::Destructive(_))
    }
}

/// Category of an item displayed in the Tab completion palette.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompletionKind {
    Directory,
    File,
    Branch,
    Subcommand,
    Command,
    History,
}

impl CompletionKind {
    pub fn badge(self) -> &'static str {
        match self {
            Self::Directory => "DIR",
            Self::File => "FILE",
            Self::Branch => "GIT",
            Self::Subcommand => "SUB",
            Self::Command => "CMD",
            Self::History => "HIST",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionItem {
    /// Text substituted into the command buffer when selected.
    pub insert_text: String,
    /// Primary label displayed in the palette row.
    pub display: String,
    pub kind: CompletionKind,
    /// Optional muted metadata shown on the right of the row.
    pub detail: Option<String>,
    /// When true, replaces the entire command line instead of just `token_start..token_end`.
    pub replace_whole_line: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FuzzyHistoryMatch {
    pub history_idx: usize,
    pub command: String,
    /// Character indices inside `command` that matched the query (for accent highlighting).
    pub match_chars: Vec<usize>,
    pub score: i32,
}

#[derive(Debug, Clone)]
pub struct HistoryPalette {
    pub has_more: bool,
    pub query: String,
    pub selected: usize,
    pub scroll: usize,
    pub matches: Vec<FuzzyHistoryMatch>,
    pub total_entries: usize,
}

impl HistoryPalette {
    fn refresh(&mut self, history: &CommandHistory) {
        const LIMIT: usize = 64;
        self.matches = history.fuzzy_search(&self.query, LIMIT + 1);
        self.has_more = self.matches.len() > LIMIT;
        self.matches.truncate(LIMIT);
        self.total_entries = history.len();
    }
}

#[derive(Debug, Clone)]
pub struct CompletionPalette {
    pub token_start: usize,
    pub token_end: usize,
    pub original_text: String,
    pub original_cursor: usize,
    pub selected: usize,
    pub scroll: usize,
    pub items: Vec<CompletionItem>,
}

/// Interactive floating sheet anchored above the Warp Command Dock.
#[derive(Debug, Clone)]
pub enum DockPalette {
    HistorySearch(HistoryPalette),
    Completions(CompletionPalette),
}

impl DockPalette {
    pub fn len(&self) -> usize {
        match self {
            Self::HistorySearch(h) => h.matches.len(),
            Self::Completions(c) => c.items.len(),
        }
    }

    pub fn selected(&self) -> usize {
        match self {
            Self::HistorySearch(h) => h.selected,
            Self::Completions(c) => c.selected,
        }
    }

    pub fn scroll(&self) -> usize {
        match self {
            Self::HistorySearch(h) => h.scroll,
            Self::Completions(c) => c.scroll,
        }
    }

    pub fn scroll_by(&mut self, delta: isize) -> bool {
        let len = self.len();
        let max_scroll = len.saturating_sub(PALETTE_VISIBLE_ROWS);
        let cur = match self {
            Self::HistorySearch(h) => &mut h.scroll,
            Self::Completions(c) => &mut c.scroll,
        };
        let next = (*cur as isize + delta).clamp(0, max_scroll as isize) as usize;
        if next != *cur {
            *cur = next;
            true
        } else {
            false
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct EditSnapshot {
    text: String,
    cursor: usize,
    anchor: Option<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum EditGroup {
    #[default]
    None,
    Typing,
    Deleting,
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

/// Per-pane Warp-style command input buffer with UTF-8 cursor, selection, undo/redo,
/// history navigation, fuzzy `Ctrl+R` history search, ghost autosuggestions (full & per-word),
/// and multi-source floating Tab completions.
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
    /// Active floating palette (either Fuzzy History Search or Tab Completions).
    pub palette: Option<DockPalette>,
    undo_stack: Vec<EditSnapshot>,
    redo_stack: Vec<EditSnapshot>,
    last_edit_group: EditGroup,
}

impl WarpPromptState {
    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn is_history_search_open(&self) -> bool {
        matches!(self.palette, Some(DockPalette::HistorySearch(_)))
    }

    pub fn has_open_palette(&self) -> bool {
        self.palette.is_some()
    }

    pub fn close_palette(&mut self) -> bool {
        match self.palette.take() {
            Some(DockPalette::Completions(c)) => {
                self.text = c.original_text;
                self.cursor = c.original_cursor.min(self.text.len());
                self.anchor = None;
                true
            }
            Some(DockPalette::HistorySearch(_)) => true,
            None => false,
        }
    }

    pub fn dismiss_palette_keep_text(&mut self) -> bool {
        self.palette.take().is_some()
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

    fn record_undo(&mut self, group: EditGroup) {
        if group != EditGroup::None && self.last_edit_group == group {
            return;
        }
        let snap = EditSnapshot {
            text: self.text.clone(),
            cursor: self.cursor,
            anchor: self.anchor,
        };
        if self.undo_stack.last() != Some(&snap) {
            self.undo_stack.push(snap);
            if self.undo_stack.len() > MAX_UNDO_ENTRIES {
                self.undo_stack.remove(0);
            }
        }
        self.redo_stack.clear();
        self.last_edit_group = group;
    }

    pub fn undo(&mut self) -> bool {
        let Some(prev) = self.undo_stack.pop() else {
            return false;
        };
        self.redo_stack.push(EditSnapshot {
            text: self.text.clone(),
            cursor: self.cursor,
            anchor: self.anchor,
        });
        self.text = prev.text;
        self.cursor = prev.cursor.min(self.text.len());
        self.anchor = prev.anchor.map(|a| a.min(self.text.len()));
        self.palette = None;
        self.history_idx = None;
        self.last_edit_group = EditGroup::None;
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(next) = self.redo_stack.pop() else {
            return false;
        };
        self.undo_stack.push(EditSnapshot {
            text: self.text.clone(),
            cursor: self.cursor,
            anchor: self.anchor,
        });
        self.text = next.text;
        self.cursor = next.cursor.min(self.text.len());
        self.anchor = next.anchor.map(|a| a.min(self.text.len()));
        self.palette = None;
        self.history_idx = None;
        self.last_edit_group = EditGroup::None;
        true
    }

    pub fn clear(&mut self) {
        if !self.text.is_empty() {
            self.record_undo(EditGroup::None);
        }
        self.text.clear();
        self.cursor = 0;
        self.anchor = None;
        self.history_idx = None;
        self.saved_draft.clear();
        self.palette = None;
        self.last_edit_group = EditGroup::None;
    }

    /// Clears buffer after a command submission (resets undo history for the fresh prompt).
    fn clear_after_submit(&mut self) {
        self.text.clear();
        self.cursor = 0;
        self.anchor = None;
        self.history_idx = None;
        self.saved_draft.clear();
        self.palette = None;
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.last_edit_group = EditGroup::None;
    }

    /// Replaces the current buffer with `text` and moves the caret to the end.
    pub fn set_text(&mut self, text: &str) {
        if self.text != text {
            self.record_undo(EditGroup::None);
        }
        self.text = text.to_string();
        self.cursor = self.text.len();
        self.anchor = None;
        self.history_idx = None;
        self.palette = None;
        self.last_edit_group = EditGroup::None;
    }

    pub fn select_all(&mut self) {
        self.palette = None;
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
        self.record_undo(EditGroup::None);
        self.text.replace_range(s..e, "");
        self.cursor = s;
        self.anchor = None;
        self.palette = None;
        self.last_edit_group = EditGroup::None;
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
        let clean = s.replace("\r\n", "\n").replace('\r', "\n");
        let is_single_word_char = clean.chars().count() == 1
            && !clean.chars().next().unwrap().is_whitespace()
            && self.selection_range().is_none();
        if self.selection_range().is_some() {
            self.delete_selection();
        } else {
            self.record_undo(if is_single_word_char {
                EditGroup::Typing
            } else {
                EditGroup::None
            });
        }
        self.text.insert_str(self.cursor, &clean);
        self.cursor += clean.len();
        self.history_idx = None;
        self.palette = None;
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
        self.palette = None;
        self.last_edit_group = EditGroup::None;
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
            let group = if mods.super_key() || mods.alt_key() {
                EditGroup::None
            } else {
                EditGroup::Deleting
            };
            self.record_undo(group);
            self.text.replace_range(target..self.cursor, "");
            self.cursor = target;
            self.history_idx = None;
            self.palette = None;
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
            self.record_undo(if mods.alt_key() {
                EditGroup::None
            } else {
                EditGroup::Deleting
            });
            self.text.replace_range(self.cursor..target, "");
            self.history_idx = None;
            self.palette = None;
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

    fn byte_offset_for_visual_pos(&self, max_cols: usize, line_idx: usize, col: usize) -> usize {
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
        target
    }

    /// Positions the caret at a clicked `(visual_line_idx, char_col)` inside the dock.
    #[cfg(test)]
    pub fn set_cursor_from_visual_pos(&mut self, max_cols: usize, line_idx: usize, col: usize) {
        self.set_cursor_from_visual_pos_ex(max_cols, line_idx, col, false);
    }

    /// Positions or drags the caret to `(visual_line_idx, char_col)`, optionally extending selection.
    pub fn set_cursor_from_visual_pos_ex(
        &mut self,
        max_cols: usize,
        line_idx: usize,
        col: usize,
        extend_selection: bool,
    ) {
        let target = self.byte_offset_for_visual_pos(max_cols, line_idx, col);
        self.set_cursor(target, extend_selection);
    }

    /// Double-click word selection at `(visual_line_idx, char_col)`.
    pub fn select_word_at_visual_pos(&mut self, max_cols: usize, line_idx: usize, col: usize) {
        if self.text.is_empty() {
            return;
        }
        let pos = self.byte_offset_for_visual_pos(max_cols, line_idx, col);
        let pos = pos.min(self.text.len());
        let is_word = |c: char| !c.is_whitespace() && !matches!(c, '|' | ';' | '&' | '>' | '<');
        let mut start = pos;
        for (i, ch) in self.text[..pos].char_indices().rev() {
            if is_word(ch) {
                start = i;
            } else {
                break;
            }
        }
        let mut end = pos;
        for (rel, ch) in self.text[pos..].char_indices() {
            if is_word(ch) {
                end = pos + rel + ch.len_utf8();
            } else {
                break;
            }
        }
        if start == end && pos < self.text.len() {
            if let Some(ch) = self.text[pos..].chars().next() {
                end = pos + ch.len_utf8();
            }
        }
        self.anchor = Some(start);
        self.cursor = end;
        self.palette = None;
    }

    /// Triple-click logical line selection at `visual_line_idx`.
    pub fn select_line_at_visual_pos(&mut self, max_cols: usize, line_idx: usize) {
        let pos = self.byte_offset_for_visual_pos(max_cols, line_idx, 0);
        let start = self.line_start(pos);
        let end = self.line_end(pos);
        self.anchor = Some(start);
        self.cursor = end;
        self.palette = None;
    }

    /// Returns the dim ghost autosuggestion suffix for the current single-line draft, if any.
    pub fn ghost_suffix<'a>(&self, history: &'a CommandHistory) -> Option<&'a str> {
        if self.text.is_empty()
            || self.cursor != self.text.len()
            || self.anchor.is_some()
            || self.text.contains('\n')
            || self.palette.is_some()
        {
            return None;
        }
        history.suggest_suffix(&self.text)
    }

    /// Accepts the entire ghost autosuggestion if one is visible.
    pub fn accept_ghost(&mut self, history: &CommandHistory) -> bool {
        let Some(suffix) = self.ghost_suffix(history).map(str::to_string) else {
            return false;
        };
        self.insert_str(&suffix);
        true
    }

    /// Accepts only the next word of the ghost autosuggestion (`Alt+Right` ergonomics).
    pub fn accept_ghost_word(&mut self, history: &CommandHistory) -> bool {
        let Some(suffix) = self.ghost_suffix(history) else {
            return false;
        };
        let chunk = next_ghost_word_chunk(suffix).to_string();
        if chunk.is_empty() {
            return false;
        }
        self.insert_str(&chunk);
        true
    }

    /// Opens or toggles the interactive fuzzy history search palette (`Ctrl+R` or click button).
    pub fn toggle_history_search(&mut self, history: &CommandHistory) {
        if self.is_history_search_open() {
            self.palette = None;
            return;
        }
        let initial_query = if self.text.contains('\n') {
            String::new()
        } else {
            self.text.trim().to_string()
        };
        let mut palette = HistoryPalette {
            query: initial_query,
            selected: 0,
            scroll: 0,
            matches: Vec::new(),
            has_more: false,
            total_entries: history.len(),
        };
        palette.refresh(history);
        self.palette = Some(DockPalette::HistorySearch(palette));
    }

    /// Selects and applies palette row `idx` (from mouse click). Returns `true` if handled.
    pub fn accept_palette_item(&mut self, idx: usize) -> bool {
        let Some(palette) = self.palette.take() else {
            return false;
        };
        match palette {
            DockPalette::HistorySearch(h) => {
                if let Some(m) = h.matches.get(idx) {
                    self.set_text(&m.command);
                    return true;
                }
                false
            }
            DockPalette::Completions(c) => {
                if let Some(item) = c.items.get(idx) {
                    self.apply_completion_item(&c, item);
                    return true;
                }
                false
            }
        }
    }

    fn apply_completion_item(&mut self, c: &CompletionPalette, item: &CompletionItem) {
        self.record_undo(EditGroup::None);
        if item.replace_whole_line {
            self.text = item.insert_text.clone();
            self.cursor = self.text.len();
            self.anchor = None;
            self.history_idx = None;
            return;
        }
        let start = c.token_start.min(self.text.len());
        let end = c.token_end.min(self.text.len()).max(start);
        self.text.replace_range(start..end, &item.insert_text);
        self.cursor = start + item.insert_text.len();
        self.anchor = None;
        self.history_idx = None;
    }

    fn preview_completion_selection(&mut self) {
        let Some(DockPalette::Completions(ref mut c)) = self.palette else {
            return;
        };
        let Some(item) = c.items.get(c.selected).cloned() else {
            return;
        };
        if item.replace_whole_line {
            self.text = item.insert_text.clone();
            self.cursor = self.text.len();
            c.token_start = 0;
            c.token_end = self.text.len();
        } else {
            let start = c.token_start.min(self.text.len());
            let end = c.token_end.min(self.text.len()).max(start);
            self.text.replace_range(start..end, &item.insert_text);
            let new_end = start + item.insert_text.len();
            self.cursor = new_end;
            c.token_end = new_end;
        }
        self.anchor = None;
        ensure_visible(c.selected, &mut c.scroll, PALETTE_VISIBLE_ROWS);
    }

    fn complete_tab(&mut self, cwd: &Path, history: &CommandHistory, reverse: bool) {
        // 1. If completion palette is already open, cycle selection and live-preview it.
        if let Some(DockPalette::Completions(ref mut c)) = self.palette {
            if !c.items.is_empty() {
                c.selected = if reverse {
                    if c.selected == 0 {
                        c.items.len() - 1
                    } else {
                        c.selected - 1
                    }
                } else {
                    (c.selected + 1) % c.items.len()
                };
                self.preview_completion_selection();
                return;
            }
        }

        let before = &self.text[..self.cursor];
        let token_start = before
            .char_indices()
            .rfind(|&(_, c)| c.is_whitespace())
            .map(|(i, c)| i + c.len_utf8())
            .unwrap_or(0);
        let token = &before[token_start..];
        let is_first_word = token_start == 0;
        let looks_like_path =
            token.contains('/') || token.starts_with('.') || token.starts_with('~');

        // 2. If a ghost autosuggestion is visible on a non-path first word (e.g. `z` -> `z rulo`),
        //    accepting it directly on Tab matches the visible `Tab ↹` hint!
        if !reverse && !looks_like_path && is_first_word {
            if let Some(suffix) = self.ghost_suffix(history).map(str::to_string) {
                self.insert_str(&suffix);
                return;
            }
        }

        // 3. Build rich context-aware completion candidates.
        let items = build_completions(before, token, is_first_word, cwd, history);
        if items.is_empty() {
            // Fallback: accept ghost history suggestion if present.
            if !reverse {
                let _ = self.accept_ghost(history);
            }
            return;
        }

        if items.len() == 1 {
            let item = &items[0];
            let dummy = CompletionPalette {
                token_start,
                token_end: self.cursor,
                original_text: self.text.clone(),
                original_cursor: self.cursor,
                selected: 0,
                scroll: 0,
                items: Vec::new(),
            };
            self.apply_completion_item(&dummy, item);
            return;
        }

        let original_text = self.text.clone();
        let original_cursor = self.cursor;

        // Apply longest common prefix across token-level items if it strictly extends `token`.
        let mut next_end = self.cursor;
        if !items.iter().any(|i| i.replace_whole_line) {
            let candidates: Vec<String> = items.iter().map(|i| i.insert_text.clone()).collect();
            let lcp = longest_common_prefix(&candidates);
            if lcp.len() > token.len() {
                self.record_undo(EditGroup::None);
                self.text.replace_range(token_start..self.cursor, &lcp);
                next_end = token_start + lcp.len();
                self.cursor = next_end;
                self.anchor = None;
            }
        }

        let initial_sel = if reverse { items.len() - 1 } else { 0 };
        let mut scroll = 0;
        ensure_visible(initial_sel, &mut scroll, PALETTE_VISIBLE_ROWS);
        self.palette = Some(DockPalette::Completions(CompletionPalette {
            token_start,
            token_end: next_end,
            original_text,
            original_cursor,
            selected: initial_sel,
            scroll,
            items,
        }));
    }

    fn handle_history_palette_key(
        &mut self,
        event: &KeyEvent,
        mods: ModifiersState,
        history: &mut CommandHistory,
    ) -> WarpKeyAction {
        let ctrl = mods.control_key();
        let super_k = mods.super_key();
        let alt = mods.alt_key();

        if ctrl && !super_k && !alt {
            if let Key::Character(ref s) = event.logical_key {
                match s.to_ascii_lowercase().as_str() {
                    "c" | "g" => {
                        self.palette = None;
                        return WarpKeyAction::Handled;
                    }
                    "r" | "n" => {
                        if let Some(DockPalette::HistorySearch(ref mut h)) = self.palette {
                            if !h.matches.is_empty() {
                                h.selected = (h.selected + 1) % h.matches.len();
                                ensure_visible(h.selected, &mut h.scroll, PALETTE_VISIBLE_ROWS);
                            }
                        }
                        return WarpKeyAction::Handled;
                    }
                    "p" => {
                        if let Some(DockPalette::HistorySearch(ref mut h)) = self.palette {
                            if !h.matches.is_empty() {
                                h.selected = if h.selected == 0 {
                                    h.matches.len() - 1
                                } else {
                                    h.selected - 1
                                };
                                ensure_visible(h.selected, &mut h.scroll, PALETTE_VISIBLE_ROWS);
                            }
                        }
                        return WarpKeyAction::Handled;
                    }
                    "u" => {
                        if let Some(DockPalette::HistorySearch(ref mut h)) = self.palette {
                            h.query.clear();
                            h.refresh(history);
                            h.selected = 0;
                            h.scroll = 0;
                        }
                        return WarpKeyAction::Handled;
                    }
                    _ => return WarpKeyAction::Handled,
                }
            }
        }

        match &event.logical_key {
            Key::Named(NamedKey::Escape) => {
                self.palette = None;
                return WarpKeyAction::Handled;
            }
            Key::Named(NamedKey::ArrowDown) => {
                if let Some(DockPalette::HistorySearch(ref mut h)) = self.palette {
                    if !h.matches.is_empty() {
                        h.selected = (h.selected + 1) % h.matches.len();
                        ensure_visible(h.selected, &mut h.scroll, PALETTE_VISIBLE_ROWS);
                    }
                }
                return WarpKeyAction::Handled;
            }
            Key::Named(NamedKey::ArrowUp) => {
                if let Some(DockPalette::HistorySearch(ref mut h)) = self.palette {
                    if !h.matches.is_empty() {
                        h.selected = if h.selected == 0 {
                            h.matches.len() - 1
                        } else {
                            h.selected - 1
                        };
                        ensure_visible(h.selected, &mut h.scroll, PALETTE_VISIBLE_ROWS);
                    }
                }
                return WarpKeyAction::Handled;
            }
            Key::Named(NamedKey::Tab) | Key::Named(NamedKey::ArrowRight) => {
                let picked = match self.palette.take() {
                    Some(DockPalette::HistorySearch(h)) => {
                        h.matches.get(h.selected).map(|m| m.command.clone())
                    }
                    _ => None,
                };
                if let Some(cmd) = picked {
                    self.set_text(&cmd);
                }
                return WarpKeyAction::Handled;
            }
            Key::Named(NamedKey::Enter) => {
                let picked = match self.palette.take() {
                    Some(DockPalette::HistorySearch(h)) => {
                        h.matches.get(h.selected).map(|m| m.command.clone())
                    }
                    _ => None,
                };
                if let Some(cmd) = picked {
                    if !cmd.trim().is_empty() {
                        history.push(&cmd);
                    }
                    self.clear_after_submit();
                    return WarpKeyAction::Submit(cmd);
                }
                return WarpKeyAction::Handled;
            }
            Key::Named(NamedKey::Backspace) => {
                if let Some(DockPalette::HistorySearch(ref mut h)) = self.palette {
                    if super_k {
                        h.query.clear();
                    } else {
                        h.query.pop();
                    }
                    h.refresh(history);
                    h.selected = 0;
                    h.scroll = 0;
                }
                return WarpKeyAction::Handled;
            }
            Key::Named(NamedKey::Space) => {
                if !super_k && !ctrl {
                    if let Some(DockPalette::HistorySearch(ref mut h)) = self.palette {
                        h.query.push(' ');
                        h.refresh(history);
                        h.selected = 0;
                        h.scroll = 0;
                    }
                    return WarpKeyAction::Handled;
                }
            }
            _ => {}
        }

        if !super_k && !ctrl {
            if let Some(ref txt) = event.text {
                let filtered: String = txt.chars().filter(|c| !c.is_control()).collect();
                if !filtered.is_empty() {
                    if let Some(DockPalette::HistorySearch(ref mut h)) = self.palette {
                        h.query.push_str(&filtered);
                        h.refresh(history);
                        h.selected = 0;
                        h.scroll = 0;
                    }
                    return WarpKeyAction::Handled;
                }
            }
        }

        WarpKeyAction::Handled
    }

    fn handle_completion_palette_key(
        &mut self,
        event: &KeyEvent,
        mods: ModifiersState,
        cwd: &Path,
        history: &mut CommandHistory,
    ) -> Option<WarpKeyAction> {
        let shift = mods.shift_key();
        let ctrl = mods.control_key();
        let super_k = mods.super_key();
        let alt = mods.alt_key();

        if ctrl && !super_k && !alt {
            if let Key::Character(ref s) = event.logical_key {
                match s.to_ascii_lowercase().as_str() {
                    "n" => {
                        self.complete_tab(cwd, history, false);
                        return Some(WarpKeyAction::Handled);
                    }
                    "p" => {
                        self.complete_tab(cwd, history, true);
                        return Some(WarpKeyAction::Handled);
                    }
                    "c" | "g" => {
                        self.close_palette();
                        return Some(WarpKeyAction::Handled);
                    }
                    _ => {}
                }
            }
        }

        match &event.logical_key {
            Key::Named(NamedKey::Escape) => {
                self.close_palette();
                return Some(WarpKeyAction::Handled);
            }
            Key::Named(NamedKey::Tab) => {
                self.complete_tab(cwd, history, shift);
                return Some(WarpKeyAction::Handled);
            }
            Key::Named(NamedKey::ArrowDown) => {
                self.complete_tab(cwd, history, false);
                return Some(WarpKeyAction::Handled);
            }
            Key::Named(NamedKey::ArrowUp) => {
                self.complete_tab(cwd, history, true);
                return Some(WarpKeyAction::Handled);
            }
            Key::Named(NamedKey::Enter) => {
                if let Some(DockPalette::Completions(c)) = self.palette.take() {
                    if let Some(item) = c.items.get(c.selected) {
                        self.apply_completion_item(&c, item);
                    }
                }
                return Some(WarpKeyAction::Handled);
            }
            Key::Named(NamedKey::ArrowRight) => {
                if let Some(DockPalette::Completions(c)) = self.palette.take() {
                    if let Some(item) = c.items.get(c.selected) {
                        self.apply_completion_item(&c, item);
                    }
                }
                return Some(WarpKeyAction::Handled);
            }
            _ => {
                // Keep whatever is currently in the buffer and let normal editing proceed.
                self.palette = None;
                None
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
        // Route directly to active floating palette when open.
        if self.is_history_search_open() {
            return self.handle_history_palette_key(event, mods, history);
        }
        if matches!(self.palette, Some(DockPalette::Completions(_))) {
            if let Some(act) = self.handle_completion_palette_key(event, mods, cwd, history) {
                return act;
            }
        }

        let shift = mods.shift_key();
        let ctrl = mods.control_key();
        let alt = mods.alt_key();
        let super_k = mods.super_key();

        // Ctrl shortcuts (classic shell + modern fuzzy search ergonomics)
        if ctrl && !super_k && !alt {
            if let Key::Character(ref s) = event.logical_key {
                match s.to_ascii_lowercase().as_str() {
                    "r" => {
                        self.toggle_history_search(history);
                        return WarpKeyAction::Handled;
                    }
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
                    "k" => {
                        let end = self.line_end(self.cursor);
                        if end > self.cursor {
                            self.record_undo(EditGroup::None);
                            self.text.replace_range(self.cursor..end, "");
                            self.anchor = None;
                            self.palette = None;
                        }
                        return WarpKeyAction::Handled;
                    }
                    "u" => {
                        let start = self.line_start(self.cursor);
                        if start < self.cursor {
                            self.record_undo(EditGroup::None);
                            self.text.replace_range(start..self.cursor, "");
                            self.cursor = start;
                            self.anchor = None;
                            self.palette = None;
                        }
                        return WarpKeyAction::Handled;
                    }
                    "w" => {
                        self.backspace(ModifiersState::ALT);
                        return WarpKeyAction::Handled;
                    }
                    "p" => {
                        self.history_step_older(history);
                        return WarpKeyAction::Handled;
                    }
                    "n" => {
                        self.history_step_newer(history);
                        return WarpKeyAction::Handled;
                    }
                    "l" => {
                        return WarpKeyAction::PassThroughBytes(vec![0x0c]);
                    }
                    _ => return WarpKeyAction::Ignored,
                }
            }
        }

        // Cmd+A (select all) & Cmd+Z / Cmd+Shift+Z (undo / redo)
        if super_k && !ctrl && !alt {
            if let Key::Character(ref s) = event.logical_key {
                if s.eq_ignore_ascii_case("a") {
                    self.select_all();
                    return WarpKeyAction::Handled;
                }
                if s.eq_ignore_ascii_case("z") {
                    if shift {
                        self.redo();
                    } else {
                        self.undo();
                    }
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
                self.clear_after_submit();
                return WarpKeyAction::Submit(cmd);
            }
            Key::Named(NamedKey::Escape) => {
                if self.close_palette() {
                    return WarpKeyAction::Handled;
                }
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
                self.complete_tab(cwd, history, shift);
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
                    // Accept full ghost autosuggestion at end of line.
                    if self.accept_ghost(history) {
                        return WarpKeyAction::Handled;
                    }
                }
                // Option+Right at end of line accepts the next word of the ghost suggestion!
                if alt && !shift && !super_k && self.cursor == self.text.len() {
                    if self.accept_ghost_word(history) {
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
                let line_start = self.line_start(self.cursor);
                if line_start > 0 {
                    let col_cells = str_cells(&self.text[line_start..self.cursor]);
                    let prev_end = line_start - 1;
                    let prev_start = self.line_start(prev_end);
                    let target = byte_at_cell_offset(&self.text, prev_start, prev_end, col_cells);
                    self.set_cursor(target, shift);
                    return WarpKeyAction::Handled;
                }
                self.history_step_older(history);
                return WarpKeyAction::Handled;
            }
            Key::Named(NamedKey::ArrowDown) => {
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
                self.history_step_newer(history);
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

    fn history_step_older(&mut self, history: &CommandHistory) {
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
                self.palette = None;
            }
        }
    }

    fn history_step_newer(&mut self, history: &CommandHistory) {
        if let Some(cur_idx) = self.history_idx {
            if cur_idx > 0 {
                if let Some(prev_idx) = history.find_matching(&self.saved_draft, cur_idx - 1, false)
                {
                    if let Some(entry) = history.get(prev_idx) {
                        self.history_idx = Some(prev_idx);
                        self.text = entry.to_string();
                        self.cursor = self.text.len();
                        self.anchor = None;
                        self.palette = None;
                        return;
                    }
                }
            }
            self.history_idx = None;
            self.text = self.saved_draft.clone();
            self.cursor = self.text.len();
            self.anchor = None;
            self.palette = None;
        }
    }
}

fn ensure_visible(selected: usize, scroll: &mut usize, visible: usize) {
    if selected < *scroll {
        *scroll = selected;
    } else if selected >= *scroll + visible {
        *scroll = selected + 1 - visible;
    }
}

fn next_ghost_word_chunk(suffix: &str) -> &str {
    let mut iter = suffix.char_indices().peekable();
    // Include leading whitespace so `z` + ` rulo` accepts ` rulo` cleanly in one step.
    while let Some(&(_, ch)) = iter.peek() {
        if ch.is_whitespace() {
            iter.next();
        } else {
            break;
        }
    }
    let mut started = false;
    for (i, ch) in iter {
        if started && (ch.is_whitespace() || ch == '/') {
            return if ch == '/' {
                &suffix[..i + ch.len_utf8()]
            } else {
                &suffix[..i]
            };
        }
        started = true;
    }
    suffix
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
    /// Set of first-word command names observed in user history (prevents false unknown-command warnings on shell aliases).
    known_heads: HashSet<String>,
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

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_known_head(&self, cmd: &str) -> bool {
        self.known_heads.contains(cmd)
    }

    fn record_head(&mut self, cmd: &str) {
        if let Some(head) = first_command_head(cmd) {
            self.known_heads.insert(head.to_string());
        }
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
        self.known_heads.clear();
        for cmd in chronological.into_iter().rev() {
            if seen.insert(cmd.clone()) {
                if let Some(head) = first_command_head(&cmd) {
                    self.known_heads.insert(head.to_string());
                }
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
        self.record_head(trimmed);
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
        if prefix.is_empty() || prefix.contains('\n') {
            return None;
        }
        for entry in &self.entries {
            if let Some(rest) = entry.strip_prefix(prefix)
                && !rest.is_empty()
                && !rest.contains('\n')
            {
                return Some(rest);
            }
        }
        None
    }

    /// Fuzzy-searches command history, ranking exact prefix > substring > fuzzy subsequence + recency.
    pub fn fuzzy_search(&self, query: &str, limit: usize) -> Vec<FuzzyHistoryMatch> {
        if limit == 0 {
            return Vec::new();
        }
        let q = query.trim();
        if q.is_empty() {
            return self
                .entries
                .iter()
                .enumerate()
                .take(limit)
                .map(|(idx, cmd)| FuzzyHistoryMatch {
                    history_idx: idx,
                    command: cmd.clone(),
                    match_chars: Vec::new(),
                    score: (MAX_HISTORY_ENTRIES as i32) - idx as i32,
                })
                .collect();
        }

        let query = q.to_ascii_lowercase();
        let mut candidate = String::new();
        let mut indices = Vec::new();
        // Keep the worst retained match at the root: lowest score, then oldest index.
        let mut best = BinaryHeap::with_capacity(limit.min(self.entries.len()));
        for (idx, cmd) in self.entries.iter().enumerate() {
            if cmd.len() < query.len() {
                continue;
            }
            candidate.clear();
            candidate.push_str(cmd);
            candidate.make_ascii_lowercase();
            let Some(base_score) = fuzzy_score_command(&candidate, &query, &mut indices) else {
                continue;
            };
            let recency = (MAX_HISTORY_ENTRIES.saturating_sub(idx) / 16) as i32;
            let rank = Reverse(base_score + recency);
            if best.len() < limit {
                best.push((rank, idx, std::mem::take(&mut indices)));
            } else if let Some(mut worst) = best.peek_mut()
                && rank < worst.0
            {
                // Entries arrive newest first, so an equal score never displaces a match.
                worst.0 = rank;
                worst.1 = idx;
                std::mem::swap(&mut worst.2, &mut indices);
            }
        }
        best.into_sorted_vec()
            .into_iter()
            .map(
                |(Reverse(score), history_idx, match_chars)| FuzzyHistoryMatch {
                    history_idx,
                    command: self.entries[history_idx].clone(),
                    match_chars,
                    score,
                },
            )
            .collect()
    }
}

fn first_command_head(cmd: &str) -> Option<&str> {
    let mut rest = cmd.trim_start();
    while !rest.is_empty() {
        let tok_end = rest.find(|c: char| c.is_whitespace()).unwrap_or(rest.len());
        let tok = &rest[..tok_end];
        if tok.contains('=') && !tok.starts_with('=') {
            rest = rest[tok_end..].trim_start();
            continue;
        }
        return Some(tok);
    }
    None
}

/// Inputs are ASCII-lowercased. Highlight offsets and length penalties count characters.
fn fuzzy_score_command(candidate: &str, query: &str, indices: &mut Vec<usize>) -> Option<i32> {
    indices.clear();
    let boundary = |c: char| matches!(c, ' ' | '/' | '-' | '_' | '.');
    if let Some(byte) = candidate.find(query) {
        let prefix = &candidate[..byte];
        let start = prefix.chars().count();
        let mut score = 400 - (start as i32 * 2);
        if start == 0 {
            score += 220;
        } else if prefix.ends_with(boundary) {
            score += 80;
        }
        score -= (candidate.chars().count() as i32).min(120) / 4;
        indices.extend(start..start + query.chars().count());
        return Some(score);
    }

    // Subsequence match with consecutive + word-boundary bonuses.
    let mut rest = candidate;
    let mut score = 120i32;
    let mut offset = 0;
    for ch in query.chars() {
        let byte = rest.find(ch)?;
        let skipped = rest[..byte].chars().count();
        score += match (offset, skipped) {
            (0, 0) => 40,
            (0, _) => 0,
            (_, 0) => 28,
            _ => -((skipped + 1).min(20) as i32),
        };
        let before = candidate.len() - rest.len() + byte;
        if candidate[..before].ends_with(boundary) {
            score += 24;
        }
        indices.push(offset + skipped);
        offset += skipped + 1;
        rest = &rest[byte + ch.len_utf8()..];
    }
    Some(score)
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

    pub fn toggle_history_search(&mut self, pane_id: &str) {
        let prompt = self.prompts.entry(pane_id.to_string()).or_default();
        prompt.toggle_history_search(&self.history);
    }

    pub fn accept_ghost(&mut self, pane_id: &str) -> bool {
        let prompt = self.prompts.entry(pane_id.to_string()).or_default();
        prompt.accept_ghost(&self.history)
    }

    pub fn submit_current(&mut self, pane_id: &str) -> Option<String> {
        let prompt = self.prompts.entry(pane_id.to_string()).or_default();
        let cmd = prompt.text.clone();
        if cmd.trim().is_empty() {
            return None;
        }
        self.history.push(&cmd);
        prompt.clear_after_submit();
        Some(cmd)
    }

    pub fn insert_committed_text(&mut self, pane_id: &str, text: &str) {
        let prompt = self.prompts.entry(pane_id.to_string()).or_default();
        if let Some(DockPalette::HistorySearch(ref mut h)) = prompt.palette {
            let filtered: String = text.chars().filter(|c| !c.is_control()).collect();
            if !filtered.is_empty() {
                h.query.push_str(&filtered);
                h.refresh(&self.history);
                h.selected = 0;
                h.scroll = 0;
            }
        } else {
            prompt.insert_str(text);
        }
    }

    pub fn retain_panes(&mut self, active_ids: &HashSet<&str>) {
        self.prompts.retain(|k, _| active_ids.contains(k.as_str()));
    }
}

/// Cached set of executable names found across `$PATH` + common shell builtins.
fn cached_path_commands() -> &'static HashSet<String> {
    static CMDS: OnceLock<HashSet<String>> = OnceLock::new();
    CMDS.get_or_init(|| {
        const BUILTINS: &[&str] = &[
            "alias", "bg", "bindkey", "builtin", "case", "cd", "clear", "command", "continue",
            "dirs", "doas", "echo", "env", "eval", "exec", "exit", "export", "false", "fg", "for",
            "function", "hash", "history", "if", "jobs", "kill", "la", "ll", "local", "ls",
            "nohup", "popd", "printf", "pushd", "pwd", "read", "return", "select", "set", "setopt",
            "shift", "source", "sudo", "test", "time", "trap", "true", "type", "typeset", "ulimit",
            "umask", "unalias", "unset", "until", "wait", "which", "while", "z", "zi", ".",
        ];
        let mut set: HashSet<String> = BUILTINS.iter().map(|s| (*s).to_string()).collect();
        const MAX_PATH_ENTRIES: usize = 12_000;
        if let Some(path_os) = std::env::var_os("PATH") {
            for dir in std::env::split_paths(&path_os) {
                let Ok(rd) = fs::read_dir(&dir) else {
                    continue;
                };
                for entry in rd.flatten() {
                    if let Some(name) = entry.file_name().to_str() {
                        if !name.starts_with('.') {
                            set.insert(name.to_string());
                            if set.len() >= MAX_PATH_ENTRIES {
                                return set;
                            }
                        }
                    }
                }
            }
        }
        set
    })
}

fn cached_path_exists(path: &Path) -> bool {
    use parking_lot::Mutex;
    use std::time::{Duration, Instant};
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, (bool, Instant)>>> = OnceLock::new();
    const TTL: Duration = Duration::from_secs(2);
    const MAX_ENTRIES: usize = 128;

    let now = Instant::now();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(&(exists, ts)) = cache.lock().get(path)
        && now.saturating_duration_since(ts) < TTL
    {
        return exists;
    }
    let exists = path.exists();
    let mut map = cache.lock();
    if map.len() >= MAX_ENTRIES {
        map.retain(|_, (_, ts)| now.saturating_duration_since(*ts) < TTL);
        if map.len() >= MAX_ENTRIES {
            map.clear();
        }
    }
    map.insert(path.to_path_buf(), (exists, now));
    exists
}

fn is_known_command(word: &str, cwd: &Path, history: &CommandHistory) -> bool {
    if word.is_empty() {
        return true;
    }
    if word.contains('/') || word.starts_with('.') || word.starts_with('~') {
        let expanded = expand_tilde(word);
        let p = if expanded.is_absolute() {
            expanded
        } else {
            cwd.join(expanded)
        };
        return cached_path_exists(&p);
    }
    history.is_known_head(word) || cached_path_commands().contains(word)
}

fn expand_tilde(token: &str) -> PathBuf {
    if let Some(rest) = token.strip_prefix("~/") {
        rulo_core::home_dir().join(rest)
    } else if token == "~" {
        rulo_core::home_dir()
    } else {
        PathBuf::from(token)
    }
}

/// Tokenizes a shell command buffer into byte-range [`PromptSpan`]s for live syntax highlighting.
pub fn tokenize_shell_command(
    text: &str,
    cwd: &Path,
    history: &CommandHistory,
    validate_last_word: bool,
) -> Vec<PromptSpan> {
    let mut spans = Vec::new();
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut expect_cmd = true;
    let mut active_cmd: Option<&str> = None;
    let mut expect_subcmd = false;

    while i < len {
        // Whitespace / newlines
        if bytes[i].is_ascii_whitespace() {
            let start = i;
            let mut saw_nl = false;
            while i < len && bytes[i].is_ascii_whitespace() {
                if bytes[i] == b'\n' {
                    saw_nl = true;
                }
                i += 1;
            }
            spans.push(PromptSpan {
                start,
                end: i,
                kind: PromptTokenKind::Plain,
            });
            if saw_nl {
                expect_cmd = true;
                active_cmd = None;
                expect_subcmd = false;
            }
            continue;
        }

        // Comment (`# ...` to end of line)
        if bytes[i] == b'#' && (i == 0 || bytes[i - 1].is_ascii_whitespace()) {
            let start = i;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            spans.push(PromptSpan {
                start,
                end: i,
                kind: PromptTokenKind::Comment,
            });
            continue;
        }

        // Quoted string (`"..."`, `'...'`, `` `...` ``)
        if matches!(bytes[i], b'"' | b'\'' | b'`') {
            let quote = bytes[i];
            let start = i;
            i += 1;
            while i < len {
                if quote != b'\'' && bytes[i] == b'\\' && i + 1 < len {
                    i += 2;
                    continue;
                }
                if bytes[i] == quote {
                    i += 1;
                    break;
                }
                i += 1;
            }
            spans.push(PromptSpan {
                start,
                end: i,
                kind: PromptTokenKind::String,
            });
            expect_cmd = false;
            expect_subcmd = false;
            continue;
        }

        // Shell operators (`&&`, `||`, `|`, `;`, `>>`, `>`, `<`, `&`)
        if matches!(bytes[i], b'|' | b'&' | b';' | b'>' | b'<') {
            let start = i;
            let b0 = bytes[i];
            i += 1;
            if i < len
                && ((b0 == b'|' && bytes[i] == b'|')
                    || (b0 == b'&' && bytes[i] == b'&')
                    || (b0 == b'>' && matches!(bytes[i], b'>' | b'&'))
                    || (b0 == b'<' && bytes[i] == b'<'))
            {
                i += 1;
            }
            spans.push(PromptSpan {
                start,
                end: i,
                kind: PromptTokenKind::Operator,
            });
            if matches!(b0, b'|' | b';' | b'&') {
                expect_cmd = true;
                active_cmd = None;
                expect_subcmd = false;
            }
            continue;
        }

        // Environment variable / expansion (`$VAR`, `${VAR}`)
        if bytes[i] == b'$' {
            let start = i;
            i += 1;
            if i < len && bytes[i] == b'{' {
                while i < len && bytes[i] != b'}' {
                    i += 1;
                }
                if i < len {
                    i += 1;
                }
            } else {
                while i < len
                    && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'_' | b'?' | b'$'))
                {
                    i += 1;
                }
            }
            spans.push(PromptSpan {
                start,
                end: i,
                kind: PromptTokenKind::EnvVar,
            });
            expect_cmd = false;
            continue;
        }

        // General word token
        let start = i;
        while i < len
            && !bytes[i].is_ascii_whitespace()
            && !matches!(
                bytes[i],
                b'|' | b'&' | b';' | b'>' | b'<' | b'"' | b'\'' | b'`'
            )
        {
            if bytes[i] == b'\\' && i + 1 < len {
                i += 2;
                continue;
            }
            i += 1;
        }
        let word = &text[start..i];
        let at_end = i == len;

        // `KEY=VALUE` env prefix before the actual command
        if expect_cmd && word.contains('=') && !word.starts_with('=') && !word.starts_with('-') {
            if let Some(eq) = word.find('=') {
                spans.push(PromptSpan {
                    start,
                    end: start + eq,
                    kind: PromptTokenKind::EnvVar,
                });
                spans.push(PromptSpan {
                    start: start + eq,
                    end: start + eq + 1,
                    kind: PromptTokenKind::Operator,
                });
                if eq + 1 < word.len() {
                    spans.push(PromptSpan {
                        start: start + eq + 1,
                        end: i,
                        kind: PromptTokenKind::String,
                    });
                }
                continue;
            }
        }

        let kind = if expect_cmd {
            expect_cmd = false;
            if matches!(word, "sudo" | "doas" | "env" | "time" | "nohup" | "command") {
                expect_cmd = true;
                PromptTokenKind::CommandValid
            } else {
                active_cmd = Some(word);
                expect_subcmd = matches!(
                    word,
                    "git"
                        | "cargo"
                        | "docker"
                        | "npm"
                        | "pnpm"
                        | "yarn"
                        | "bun"
                        | "brew"
                        | "kubectl"
                        | "gh"
                        | "rustup"
                        | "uv"
                        | "go"
                        | "tmux"
                );
                let skip_unknown = at_end && !validate_last_word && word.len() < 3;
                if skip_unknown || is_known_command(word, cwd, history) {
                    PromptTokenKind::CommandValid
                } else {
                    PromptTokenKind::CommandUnknown
                }
            }
        } else if word.starts_with('-') && word.len() > 1 {
            PromptTokenKind::Flag
        } else if expect_subcmd && !word.contains('/') && !word.starts_with('.') {
            expect_subcmd = false;
            if active_cmd.is_some() {
                PromptTokenKind::Subcommand
            } else {
                PromptTokenKind::Plain
            }
        } else if word.contains('/')
            || word.starts_with('~')
            || word.starts_with("./")
            || word == ".."
        {
            PromptTokenKind::Path
        } else if word.bytes().all(|b| b.is_ascii_digit() || b == b'.')
            && word.bytes().any(|b| b.is_ascii_digit())
        {
            PromptTokenKind::Number
        } else {
            PromptTokenKind::Plain
        };

        spans.push(PromptSpan {
            start,
            end: i,
            kind,
        });
    }

    spans
}

/// Detects privileged or high-risk destructive shell commands for the dock's subtle guard pill.
pub fn detect_command_risk(cmd: &str) -> Option<CommandRisk> {
    let trimmed = cmd.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    let words: Vec<&str> = lower.split_whitespace().collect();
    if words.is_empty() {
        return None;
    }

    // Check high-impact destructive operations first (takes precedence over `sudo`).
    for (idx, &w) in words.iter().enumerate() {
        if w == "rm" {
            let has_recursive = words[idx + 1..].iter().take_while(|t| !is_sep(t)).any(|t| {
                *t == "--recursive"
                    || (t.starts_with('-')
                        && !t.starts_with("--")
                        && (t.contains('r') || t.contains('R')))
            });
            if has_recursive {
                return Some(CommandRisk::Destructive("rm -rf"));
            }
        }
        if w == "git" {
            let sub = words.get(idx + 1).copied().unwrap_or("");
            let tail: Vec<&str> = words[idx + 1..]
                .iter()
                .copied()
                .take_while(|t| !is_sep(t))
                .collect();
            if sub == "push" && tail.iter().any(|t| *t == "-f" || *t == "--force") {
                return Some(CommandRisk::Destructive("force push"));
            }
            if sub == "reset" && tail.contains(&"--hard") {
                return Some(CommandRisk::Destructive("reset --hard"));
            }
            if sub == "clean" && tail.iter().any(|t| t.starts_with('-') && t.contains('f')) {
                return Some(CommandRisk::Destructive("git clean"));
            }
        }
        if w == "dd" || w.starts_with("mkfs") {
            return Some(CommandRisk::Destructive("disk write"));
        }
        if w == "chmod"
            && words[idx + 1..].iter().any(|t| *t == "-r" || *t == "-R")
            && words[idx + 1..].contains(&"777")
        {
            return Some(CommandRisk::Destructive("chmod 777"));
        }
    }

    if lower.contains("drop table")
        || lower.contains("drop database")
        || lower.contains("truncate table")
    {
        return Some(CommandRisk::Destructive("SQL drop"));
    }

    if matches!(words[0], "sudo" | "doas")
        || words
            .windows(2)
            .any(|w| is_sep(w[0]) && matches!(w[1], "sudo" | "doas"))
    {
        return Some(CommandRisk::Privileged("sudo"));
    }

    None
}

fn is_sep(tok: &str) -> bool {
    matches!(tok, "&&" | "||" | ";" | "|")
}

/// Builds multi-source completions (git subcommands & branches, cargo subcommands, filesystem,
/// PATH executables, and matching command history) for the token at the caret.
fn build_completions(
    before_cursor: &str,
    token: &str,
    is_first_word: bool,
    cwd: &Path,
    history: &CommandHistory,
) -> Vec<CompletionItem> {
    let mut out: Vec<CompletionItem> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    let prev_words: Vec<&str> = before_cursor[..before_cursor.len() - token.len()]
        .split_whitespace()
        .collect();
    let looks_like_path = token.contains('/') || token.starts_with('.') || token.starts_with('~');

    // 1. Contextual subcommand & Git branch completions
    if !is_first_word && !looks_like_path {
        if let Some(&head) = prev_words.first() {
            if prev_words.len() == 1 {
                let subs: &[&str] = match head {
                    "git" => &[
                        "status",
                        "diff",
                        "add",
                        "commit",
                        "push",
                        "pull",
                        "fetch",
                        "switch",
                        "checkout",
                        "branch",
                        "log",
                        "rebase",
                        "merge",
                        "stash",
                        "restore",
                        "reset",
                        "cherry-pick",
                        "worktree",
                        "tag",
                        "clean",
                    ],
                    "cargo" => &[
                        "build", "check", "test", "run", "clippy", "fmt", "doc", "bench", "clean",
                        "update", "add", "remove", "tree", "metadata", "publish",
                    ],
                    "docker" => &[
                        "ps", "images", "run", "exec", "build", "compose", "logs", "stop", "rm",
                        "pull", "push", "volume", "network",
                    ],
                    "npm" | "pnpm" | "bun" => &[
                        "install", "run", "dev", "build", "test", "lint", "add", "remove", "exec",
                        "update",
                    ],
                    _ => &[],
                };
                for &sub in subs {
                    if sub.starts_with(token) && seen.insert(sub.to_string()) {
                        out.push(CompletionItem {
                            insert_text: sub.to_string(),
                            display: sub.to_string(),
                            kind: CompletionKind::Subcommand,
                            detail: Some(head.to_string()),
                            replace_whole_line: false,
                        });
                    }
                }
            } else if head == "git"
                && matches!(
                    prev_words.get(1).copied(),
                    Some(
                        "checkout"
                            | "switch"
                            | "merge"
                            | "rebase"
                            | "branch"
                            | "diff"
                            | "log"
                            | "reset"
                    )
                )
            {
                for branch in list_git_branches(cwd) {
                    if branch.starts_with(token) && seen.insert(branch.clone()) {
                        out.push(CompletionItem {
                            insert_text: branch.clone(),
                            display: branch,
                            kind: CompletionKind::Branch,
                            detail: Some("branch".to_string()),
                            replace_whole_line: false,
                        });
                    }
                }
            }
        }
    }

    // 2. Filesystem path completions (directories first, then files)
    if !is_first_word || looks_like_path {
        for (candidate, is_dir) in complete_filesystem_entries(cwd, token) {
            if seen.insert(candidate.clone()) {
                out.push(CompletionItem {
                    display: candidate.clone(),
                    insert_text: candidate,
                    kind: if is_dir {
                        CompletionKind::Directory
                    } else {
                        CompletionKind::File
                    },
                    detail: None,
                    replace_whole_line: false,
                });
            }
        }
    }

    // 3. First-word completions: recent matching history commands + PATH executables & builtins
    if is_first_word && !looks_like_path && !token.is_empty() {
        for entry in history.entries.iter().filter(|e| !e.contains('\n')) {
            if entry.starts_with(token) && entry != token && seen.insert(entry.clone()) {
                out.push(CompletionItem {
                    insert_text: entry.clone(),
                    display: entry.clone(),
                    kind: CompletionKind::History,
                    detail: Some("history".to_string()),
                    replace_whole_line: true,
                });
                if out.len() >= 4 {
                    break;
                }
            }
        }

        let mut cmds: Vec<&String> = cached_path_commands()
            .iter()
            .filter(|c| c.starts_with(token))
            .collect();
        cmds.sort_unstable();
        for cmd in cmds.into_iter().take(24) {
            if seen.insert(cmd.clone()) {
                out.push(CompletionItem {
                    insert_text: cmd.clone(),
                    display: cmd.clone(),
                    kind: CompletionKind::Command,
                    detail: None,
                    replace_whole_line: false,
                });
            }
        }
    }

    out.truncate(32);
    out
}

fn find_git_dir(cwd: &Path) -> Option<PathBuf> {
    let mut cur = Some(cwd);
    while let Some(dir) = cur {
        let dot_git = dir.join(".git");
        if dot_git.is_dir() {
            return Some(dot_git);
        }
        if dot_git.is_file() {
            if let Ok(content) = fs::read_to_string(&dot_git) {
                if let Some(rest) = content.trim().strip_prefix("gitdir:") {
                    let p = PathBuf::from(rest.trim());
                    return Some(if p.is_absolute() { p } else { dir.join(p) });
                }
            }
        }
        cur = dir.parent();
    }
    None
}

fn list_git_branches(cwd: &Path) -> Vec<String> {
    let Some(git_dir) = find_git_dir(cwd) else {
        return Vec::new();
    };
    let mut branches = Vec::new();
    let heads = git_dir.join("refs").join("heads");
    collect_refs_recursive(&heads, "", &mut branches, 64);

    if let Ok(packed) = fs::read_to_string(git_dir.join("packed-refs")) {
        for line in packed.lines() {
            if line.starts_with('#') || line.starts_with('^') {
                continue;
            }
            if let Some((_, refname)) = line.split_once(' ') {
                if let Some(name) = refname.strip_prefix("refs/heads/") {
                    if !branches.iter().any(|b| b == name) {
                        branches.push(name.to_string());
                        if branches.len() >= 64 {
                            break;
                        }
                    }
                }
            }
        }
    }
    branches.sort();
    branches
}

fn collect_refs_recursive(dir: &Path, prefix: &str, out: &mut Vec<String>, cap: usize) {
    if out.len() >= cap {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if out.len() >= cap {
            break;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let full = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        let path = entry.path();
        if path.is_dir() {
            collect_refs_recursive(&path, &full, out, cap);
        } else {
            out.push(full);
        }
    }
}

fn complete_filesystem_entries(cwd: &Path, token: &str) -> Vec<(String, bool)> {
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
    let mut matches: Vec<(String, bool)> = Vec::new();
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
        matches.push((candidate, is_dir));
        if matches.len() >= 32 {
            break;
        }
    }
    // Directories first, then alphabetical.
    matches.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    matches
}

#[cfg(test)]
fn complete_filesystem_token(cwd: &Path, token: &str) -> Vec<String> {
    complete_filesystem_entries(cwd, token)
        .into_iter()
        .map(|(s, _)| s)
        .collect()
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
        let t = "日本\nab";
        assert_eq!(byte_at_cell_offset(t, 7, 9, 2), 9);
        assert_eq!(byte_at_cell_offset(t, 0, 6, 2), 3);
        assert_eq!(byte_at_cell_offset(t, 0, 6, 1), 0);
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
    fn history_suggestion_skips_exact_matches_and_multiline_commands() {
        let mut hist = CommandHistory::default();
        hist.push("git status");
        hist.push("git show");
        hist.push("git stage\ncargo test");
        hist.push("git s");
        assert_eq!(hist.suggest_suffix("git s"), Some("how"));
        assert_eq!(hist.suggest_suffix("git stage\n"), None);
        assert_eq!(hist.suggest_suffix(""), None);
    }

    #[test]
    fn fuzzy_history_search_ranks_prefix_and_returns_match_indices() {
        let raw = b": 1:0;cargo test --workspace\n: 2:0;git commit -m \"feat\"\n: 3:0;cargo build --release\n";
        let mut hist = CommandHistory::default();
        hist.ingest_zsh_history(raw);

        let res = hist.fuzzy_search("cbr", 10);
        assert!(!res.is_empty());
        assert_eq!(res[0].command, "cargo build --release");
        assert_eq!(res[0].match_chars.len(), 3);

        let prefix = hist.fuzzy_search("cargo b", 10);
        assert_eq!(prefix[0].command, "cargo build --release");
        assert_eq!(prefix[0].match_chars, vec![0, 1, 2, 3, 4, 5, 6]);
    }

    #[test]
    fn fuzzy_history_limit_keeps_late_winners_and_breaks_ties_by_recency() {
        let mut hist = CommandHistory::default();
        hist.push("git status");
        for i in 0..100 {
            hist.push(&format!("sudo git show {i:02}"));
        }
        let all = hist.fuzzy_search("git", usize::MAX);
        assert_eq!(all.len(), 101);
        assert_eq!(all[0].command, "git status");
        assert_eq!(all[1].command, "sudo git show 99");
        assert_eq!(all[2].command, "sudo git show 98");
        for limit in [0, 1, 3, 64, 100, 101] {
            assert_eq!(hist.fuzzy_search("  GIT ", limit), all[..limit]);
        }
        assert_eq!(hist.fuzzy_search("  ", 1)[0].command, "sudo git show 99");
    }

    #[test]
    fn fuzzy_scoring_discards_partial_highlights_between_candidates() {
        let mut indices = Vec::new();
        assert_eq!(fuzzy_score_command("g_i", "git", &mut indices), None);
        assert_eq!(
            fuzzy_score_command("go-it", "git", &mut indices),
            Some(120 + 40 - 3 + 24 + 28)
        );
        assert_eq!(indices, [0, 3, 4]);
        assert!(fuzzy_score_command("git status", "git", &mut indices).is_some());
        assert_eq!(indices, [0, 1, 2]);
    }

    #[test]
    fn fuzzy_history_uses_character_offsets_for_unicode_and_multiline_commands() {
        let mut hist = CommandHistory::default();
        hist.push("é🐚/Git\nstatus");
        hist.push("git");
        let matched = hist.fuzzy_search("git", 2);
        assert_eq!(matched[1].match_chars, [3, 4, 5]);
        assert_eq!(matched[1].score, 400 - 6 + 80 - 3 + 124);
        let fuzzy = hist.fuzzy_search("🐚Gs", 2);
        assert_eq!(fuzzy[0].match_chars, [1, 3, 7]);
        assert_eq!(fuzzy[0].score, 120 - 2 + 24 - 4 + 124);
        assert!(hist.fuzzy_search("É", 2).is_empty());
    }

    #[test]
    #[ignore = "manual timing of history searches and suggestions on synthetic shell history"]
    fn measure_history_search() {
        use std::hint::black_box;
        use std::time::Instant;

        let mut hist = CommandHistory::default();
        hist.load_chronological(
            (0..MAX_HISTORY_ENTRIES)
                .map(|i| format!("cargo test --workspace --test integration_{i:04}"))
                .collect(),
        );
        fn measure<T>(label: &str, search: impl Fn() -> T) {
            black_box(search());
            let mut samples = [0; 101];
            for sample in &mut samples {
                let start = Instant::now();
                black_box(search());
                *sample = start.elapsed().as_micros();
            }
            samples.sort_unstable();
            eprintln!("{label}: median {} µs, p95 {} µs", samples[50], samples[95]);
        }
        for query in ["cargo", "workspace", "ctw", "zzz"] {
            let expected = if query == "zzz" { 0 } else { 64 };
            assert_eq!(hist.fuzzy_search(query, 64).len(), expected);
            measure(query, || hist.fuzzy_search(black_box(query), 64));
        }
        assert_eq!(hist.suggest_suffix("git"), None);
        measure("suggest git", || hist.suggest_suffix(black_box("git")));
    }

    #[test]
    fn history_overflow_is_based_on_matching_commands_and_preserves_multiline_drafts() {
        let mut history = CommandHistory::default();
        let mut prompt = WarpPromptState::default();
        prompt.insert_str("first\nsecond");
        for i in 1..=65 {
            history.push(&format!("echo {i}"));
            prompt.toggle_history_search(&history);
            let Some(DockPalette::HistorySearch(h)) = &prompt.palette else {
                panic!()
            };
            assert_eq!(h.has_more, i > 64);
            assert_eq!(h.matches.len(), i.min(64));
            prompt.close_palette();
            assert_eq!(prompt.text, "first\nsecond");
        }
        prompt.set_text("missing");
        prompt.toggle_history_search(&history);
        let Some(DockPalette::HistorySearch(h)) = &prompt.palette else {
            panic!()
        };
        assert!(!h.has_more && h.matches.is_empty());
    }

    #[test]
    fn history_palette_toggle_and_accept_updates_editor_cleanly() {
        let mut hist = CommandHistory::default();
        hist.push("git status");
        hist.push("cargo check --workspace");
        let mut st = WarpPromptState::default();
        st.insert_str("cargo");
        st.toggle_history_search(&hist);
        assert!(st.is_history_search_open());
        assert!(st.accept_palette_item(0));
        assert!(!st.has_open_palette());
        assert_eq!(st.text, "cargo check --workspace");
        assert!(st.undo());
        assert_eq!(st.text, "cargo");
    }

    #[test]
    fn completion_palette_cycles_and_escape_restores_original_text() {
        let cwd = std::env::current_dir().unwrap();
        let hist = CommandHistory::default();
        let mut st = WarpPromptState::default();
        st.insert_str("git s");
        st.complete_tab(&cwd, &hist, false);
        assert!(matches!(st.palette, Some(DockPalette::Completions(_))));
        st.complete_tab(&cwd, &hist, false);
        assert!(st.text.starts_with("git s"));
        assert!(st.close_palette());
        assert_eq!(st.text, "git s");
        assert!(!st.has_open_palette());
    }

    #[test]
    fn shell_syntax_tokenizer_classifies_commands_subcommands_flags_strings_and_pipes() {
        let cwd = std::env::current_dir().unwrap();
        let mut hist = CommandHistory::default();
        hist.push("git commit -m \"hello\"");
        let cmd = "FOO=1 git commit --amend -m \"fix bug\" | rg $HOME # note";
        let spans = tokenize_shell_command(cmd, &cwd, &hist, true);
        let kinds: Vec<(&str, PromptTokenKind)> = spans
            .iter()
            .filter(|s| !cmd[s.start..s.end].trim().is_empty())
            .map(|s| (&cmd[s.start..s.end], s.kind))
            .collect();
        assert!(kinds.contains(&("FOO", PromptTokenKind::EnvVar)));
        assert!(kinds.contains(&("git", PromptTokenKind::CommandValid)));
        assert!(kinds.contains(&("commit", PromptTokenKind::Subcommand)));
        assert!(kinds.contains(&("--amend", PromptTokenKind::Flag)));
        assert!(kinds.contains(&("\"fix bug\"", PromptTokenKind::String)));
        assert!(kinds.contains(&("|", PromptTokenKind::Operator)));
        assert!(kinds.contains(&("$HOME", PromptTokenKind::EnvVar)));
        assert!(kinds.contains(&("# note", PromptTokenKind::Comment)));
    }

    #[test]
    fn detects_destructive_and_privileged_commands() {
        assert_eq!(
            detect_command_risk("rm -rf /tmp/foo"),
            Some(CommandRisk::Destructive("rm -rf"))
        );
        assert_eq!(
            detect_command_risk("git push --force origin main"),
            Some(CommandRisk::Destructive("force push"))
        );
        assert_eq!(
            detect_command_risk("git reset --hard HEAD~1"),
            Some(CommandRisk::Destructive("reset --hard"))
        );
        assert_eq!(
            detect_command_risk("sudo launchctl reboot"),
            Some(CommandRisk::Privileged("sudo"))
        );
        assert_eq!(detect_command_risk("cargo test --workspace"), None);
        assert_eq!(detect_command_risk("git push --force-with-lease"), None);
    }

    #[test]
    fn undo_redo_and_word_by_word_ghost_accept() {
        let mut hist = CommandHistory::default();
        hist.push("cargo test --workspace --nocapture");
        let mut st = WarpPromptState::default();
        st.insert_str("cargo");
        assert!(st.accept_ghost_word(&hist));
        assert_eq!(st.text, "cargo test");
        assert!(st.accept_ghost_word(&hist));
        assert_eq!(st.text, "cargo test --workspace");
        assert!(st.undo());
        assert_eq!(st.text, "cargo test");
        assert!(st.redo());
        assert_eq!(st.text, "cargo test --workspace");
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

        st.select_word_at_visual_pos(40, 0, 6);
        assert_eq!(st.selected_text(), Some("one"));
        st.select_line_at_visual_pos(40, 1);
        assert_eq!(st.selected_text(), Some("line two"));
    }

    #[test]
    fn completes_filesystem_paths_and_git_subcommands() {
        let cwd = std::env::current_dir().unwrap();
        let matches = complete_filesystem_token(&cwd, "Cargo.");
        assert!(
            matches.iter().any(|m| m == "Cargo.toml"),
            "expected Cargo.toml in {matches:?}"
        );

        let hist = CommandHistory::default();
        let git_subs = build_completions("git st", "st", false, &cwd, &hist);
        assert!(git_subs.iter().any(|c| c.insert_text == "status"));
        assert!(git_subs.iter().any(|c| c.insert_text == "stash"));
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
        st.insert_str("日本語日本語");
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

    #[test]
    fn tab_completion_after_multibyte_whitespace_never_panics() {
        let mut st = WarpPromptState::default();
        // NBSP (\u{00A0}) and CJK space (\u{3000}) are multi-byte char::is_whitespace() chars.
        st.insert_str("git\u{00A0}st");
        let cwd = std::env::current_dir().unwrap();
        let hist = CommandHistory::default();
        st.complete_tab(&cwd, &hist, false);
        assert!(st.text.is_char_boundary(st.cursor));

        let mut st2 = WarpPromptState::default();
        st2.insert_str("ls\u{3000}Cargo.");
        st2.complete_tab(&cwd, &hist, false);
        assert!(st2.text.is_char_boundary(st2.cursor));
    }
}
