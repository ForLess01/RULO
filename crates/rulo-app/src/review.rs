//! State of the panel that shows the uncommitted changes of a session's repository.

use crate::syntax::{SyntaxLang, SyntaxToken, highlight_lines};
use parking_lot::Mutex;
use rulo_agents::AgentKind;
use rulo_core::review::{FileChange, Review};
use rulo_core::workspace::Rect;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub const FILE_ROW_H: f32 = 30.0;
const HEADER_H: f32 = 48.0;
const FOOTER_H: f32 = 34.0;
const FILE_HEADER_H: f32 = 34.0;

#[derive(Debug, Clone)]
pub enum ReviewContent {
    Loading,
    Ready(Review),
    Failed(String),
}

#[derive(Debug, Clone)]
pub struct ReviewState {
    pub pane_id: String,
    pub title: String,
    pub cwd: PathBuf,
    pub agent: AgentKind,
    pub content: ReviewContent,
    pub selected: usize,
    /// First line shown, and first column.
    pub line: usize,
    pub column: usize,
    /// Changed lines the sidebar knew about when this was read; a new count reads it again.
    pub counts: (u32, u32),
    /// The latest read asked for; an older one that ends later is not shown.
    pub request: u64,
    /// It shows a comparison that was made once, not the changes of the session as they are.
    pub fixed: bool,
    /// Part of a line or a column scrolled so far.
    wheel: (f32, f32),
    /// Cached full-file syntax highlight tokens keyed by `(selected_index, path, line_count)` so
    /// scrolling/hovering never re-highlights every frame and multi-line comments stay accurate.
    highlight_cache: Arc<Mutex<Option<(usize, String, usize, Arc<Vec<Vec<SyntaxToken>>>)>>>,
}

/// Where everything goes in a window of a given size.
#[derive(Debug, Clone, Copy)]
pub struct ReviewLayout {
    pub card: Rect,
    pub header: Rect,
    pub files: Rect,
    pub file_header: Rect,
    pub code: Rect,
    pub footer: Rect,
    pub rows: usize,
}

impl ReviewLayout {
    pub fn new(width: f32, height: f32, line_h: f32) -> Self {
        let margin_x = (width * 0.03).clamp(12.0, 48.0);
        let margin_y = (height * 0.04).clamp(12.0, 40.0);
        let card = Rect::new(
            margin_x.round(),
            margin_y.round(),
            (width - margin_x * 2.0).round(),
            (height - margin_y * 2.0).round(),
        );
        let list_w = (card.w * 0.28).clamp(150.0, 300.0).round();
        let body_y = card.y + HEADER_H;
        let body_h = card.h - HEADER_H - FOOTER_H;
        let code_x = card.x + list_w + 1.0;
        let code_w = card.w - list_w - 1.0;
        let code_h = body_h - FILE_HEADER_H;
        Self {
            card,
            header: Rect::new(card.x, card.y, card.w, HEADER_H),
            files: Rect::new(card.x, body_y, list_w, body_h),
            file_header: Rect::new(code_x, body_y, code_w, FILE_HEADER_H),
            code: Rect::new(code_x, body_y + FILE_HEADER_H, code_w, code_h),
            footer: Rect::new(card.x, card.y + card.h - FOOTER_H, card.w, FOOTER_H),
            rows: ((code_h - 8.0) / line_h).floor().max(1.0) as usize,
        }
    }

    pub fn file_rows(&self) -> usize {
        ((self.files.h - 8.0) / FILE_ROW_H).floor().max(1.0) as usize
    }
}

impl ReviewState {
    pub fn new(
        pane_id: String,
        title: String,
        cwd: PathBuf,
        agent: AgentKind,
        counts: (u32, u32),
    ) -> Self {
        Self {
            pane_id,
            title,
            cwd,
            agent,
            content: ReviewContent::Loading,
            selected: 0,
            line: 0,
            column: 0,
            counts,
            request: 0,
            fixed: false,
            wheel: (0.0, 0.0),
            highlight_cache: Arc::new(Mutex::new(None)),
        }
    }

    pub fn highlighted_lines(&self, file: &FileChange) -> Arc<Vec<Vec<SyntaxToken>>> {
        let len = file.lines.len();
        if let Some((idx, ref path, cached_len, ref tokens)) = *self.highlight_cache.lock()
            && idx == self.selected
            && cached_len == len
            && path == &file.path
        {
            return Arc::clone(tokens);
        }
        let texts: Vec<&str> = file.lines.iter().map(|l| l.text.as_str()).collect();
        let computed = Arc::new(highlight_lines(
            SyntaxLang::from_path(file.path.as_ref()),
            &texts,
        ));
        *self.highlight_cache.lock() =
            Some((self.selected, file.path.clone(), len, Arc::clone(&computed)));
        computed
    }

    pub fn review(&self) -> Option<&Review> {
        match &self.content {
            ReviewContent::Ready(review) => Some(review),
            _ => None,
        }
    }

    pub fn file(&self) -> Option<&FileChange> {
        self.review()?.files.get(self.selected)
    }

    /// Shows what was read, staying on the same file and line when it is still there.
    pub fn show(&mut self, result: Result<Review, String>) {
        let before = self.file().map(|f| f.path.clone());
        match result {
            Ok(review) => {
                *self.highlight_cache.lock() = None;
                let same =
                    before.and_then(|path| review.files.iter().position(|file| file.path == path));
                self.content = ReviewContent::Ready(review);
                match same {
                    Some(at) => self.selected = at,
                    None => self.select(0),
                }
            }
            // An agent may be rewriting the index right now; what is on screen is still useful.
            Err(_) if self.review().is_some() => {}
            Err(err) => self.content = ReviewContent::Failed(err),
        }
    }

    pub fn select(&mut self, at: usize) {
        let files = self.review().map_or(0, |r| r.files.len());
        self.selected = at.min(files.saturating_sub(1));
        self.line = 0;
        self.column = 0;
    }

    pub fn step_file(&mut self, delta: isize) {
        self.select(self.selected.saturating_add_signed(delta));
    }

    pub fn scroll_lines(&mut self, delta: isize, rows: usize) {
        let last = self
            .file()
            .map_or(0, |f| f.lines.len().saturating_sub(rows));
        self.line = self.line.saturating_add_signed(delta).min(last);
    }

    /// Takes a wheel movement in lines and columns, keeping the fraction for the next one.
    pub fn wheel(&mut self, lines: f32, columns: f32, rows: usize) {
        // A mostly vertical gesture must not drift sideways.
        let columns = if columns.abs() > lines.abs() {
            columns
        } else {
            0.0
        };
        self.wheel.0 += lines;
        self.wheel.1 += columns;
        let (whole_lines, whole_columns) = (self.wheel.0.trunc(), self.wheel.1.trunc());
        self.wheel.0 -= whole_lines;
        self.wheel.1 -= whole_columns;
        self.scroll_lines(whole_lines as isize, rows);
        let widest = self.file().map_or(0, |f| {
            let lines = f.lines.iter().map(|l| l.text.chars().count());
            lines.max().unwrap_or(0)
        });
        self.column = self
            .column
            .saturating_add_signed(whole_columns as isize)
            .min(widest.saturating_sub(20));
    }

    /// The file on screen, as the agent takes a mention of it.
    pub fn mention(&self) -> Option<String> {
        let path = self.review()?.root.join(&self.file()?.path);
        let cwd = std::fs::canonicalize(&self.cwd).unwrap_or_else(|_| self.cwd.clone());
        Some(mention_of(&path, &cwd))
    }
}

fn mention_of(path: &Path, cwd: &Path) -> String {
    let name = path.strip_prefix(cwd).unwrap_or(path).to_string_lossy();
    if name.contains(' ') {
        format!("@\"{name}\" ")
    } else {
        format!("@{name} ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rulo_core::review::{ChangeKind, DiffLine, LineKind};

    fn file(path: &str, lines: usize) -> FileChange {
        FileChange {
            path: path.into(),
            was: None,
            kind: ChangeKind::Modified,
            added: lines as u32,
            removed: 0,
            lines: vec![
                DiffLine {
                    kind: LineKind::Added,
                    old: None,
                    new: Some(1),
                    text: "x".repeat(60),
                };
                lines
            ],
            note: None,
        }
    }

    fn state(files: Vec<FileChange>) -> ReviewState {
        let mut state = ReviewState::new(
            "p1".into(),
            "t".into(),
            "/".into(),
            AgentKind::Claude,
            (0, 0),
        );
        state.show(Ok(Review {
            files,
            ..Default::default()
        }));
        state
    }

    #[test]
    fn reading_again_stays_on_the_same_file() {
        let mut s = state(vec![file("b", 100), file("c", 100)]);
        s.select(1);
        s.scroll_lines(30, 20);
        let more = vec![file("a", 5), file("b", 100), file("c", 90)];
        s.show(Ok(Review {
            files: more,
            ..Default::default()
        }));
        assert_eq!((s.file().unwrap().path.as_str(), s.line), ("c", 30));
        s.show(Err("index.lock".into()));
        assert!(s.review().is_some(), "a passing failure keeps the panel");
        s.show(Ok(Review::default()));
        assert_eq!((s.selected, s.line), (0, 0));
        assert!(s.file().is_none());
    }

    #[test]
    fn scrolling_stops_at_the_ends() {
        let mut s = state(vec![file("a", 50), file("b", 3)]);
        s.scroll_lines(500, 20);
        assert_eq!(s.line, 30);
        s.scroll_lines(-500, 20);
        assert_eq!(s.line, 0);
        for _ in 0..4 {
            s.wheel(0.5, 0.2, 20);
        }
        assert_eq!((s.line, s.column), (2, 0));
        s.wheel(0.0, 500.0, 20);
        assert_eq!(s.column, 40);
        s.step_file(9);
        assert_eq!((s.selected, s.line, s.column), (1, 0, 0));
        s.scroll_lines(5, 20);
        assert_eq!(s.line, 0);
        s.step_file(-9);
        assert_eq!(s.selected, 0);
    }

    #[test]
    fn a_mention_is_relative_to_the_agents_folder() {
        let of = |path: &str| mention_of(Path::new(path), Path::new("/repo/app"));
        assert_eq!(of("/repo/app/src/a.rs"), "@src/a.rs ");
        assert_eq!(of("/repo/app/my file.rs"), "@\"my file.rs\" ");
        assert_eq!(of("/repo/lib/b.rs"), "@/repo/lib/b.rs ");
    }

    #[test]
    fn the_layout_fits_small_and_large_windows() {
        for (w, h) in [(720.0, 480.0), (2560.0, 1600.0)] {
            let l = ReviewLayout::new(w, h, 18.0);
            assert!(l.card.x >= 0.0 && l.card.x + l.card.w <= w);
            assert!(l.rows >= 10, "{}", l.rows);
            assert!(l.code.y + l.code.h <= l.footer.y + 0.5);
            assert!(l.code.w > 300.0);
        }
    }
}
