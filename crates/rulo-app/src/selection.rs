//! Text selected in a pane. It stays with its lines, not with the rows that showed them, so the
//! text can scroll under it.

use crate::path_preview::extract_selection_from_snapshot;
use alacritty_terminal::term::TermMode;
use rulo_core::ipc::CompactPaneSnapshot;

/// Line and column; see [`CompactPaneSnapshot::line_at_row`].
pub(crate) type Place = (i64, usize);

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Selection {
    pub(crate) pane_id: String,
    /// Where it began.
    anchor: Place,
    /// Where the pointer took it.
    head: Place,
    /// What it held when it was last whole in view. The lines that leave the screen of a
    /// full-screen program are gone, so they cannot be asked for later.
    text: Option<String>,
}

/// Where the text of a selection comes from.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Copied {
    Text(String),
    /// Part of it is out of view: the daemon has it.
    Ask(Place, Place),
}

impl Selection {
    /// From one `(row, column)` of what `snap` shows to another.
    pub(crate) fn new(
        pane_id: String,
        snap: &CompactPaneSnapshot,
        a: (usize, usize),
        b: (usize, usize),
    ) -> Self {
        Self {
            pane_id,
            anchor: place(snap, a),
            head: place(snap, b),
            text: None,
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.anchor == self.head
    }

    /// Takes the end to a cell. Returns whether it was somewhere else.
    pub(crate) fn extend_to(&mut self, snap: &CompactPaneSnapshot, cell: (usize, usize)) -> bool {
        let head = place(snap, cell);
        if head == self.head {
            return false;
        }
        self.head = head;
        self.text = None;
        true
    }

    /// First and last places, in reading order.
    pub(crate) fn range(&self) -> (Place, Place) {
        (self.anchor.min(self.head), self.anchor.max(self.head))
    }

    pub(crate) fn copied(&self, snap: &CompactPaneSnapshot) -> Copied {
        let (start, end) = self.range();
        if let Some(text) = whole_text(snap, start, end) {
            return Copied::Text(text);
        }
        if let Some(text) = &self.text {
            return Copied::Text(text.clone());
        }
        if snap.top_line.is_some() && !on_alt_screen(snap) {
            return Copied::Ask(start, end);
        }
        // Only what is in view can be told.
        let rows: Vec<usize> = rows_in(snap, start, end).collect();
        let (Some(&first), Some(&last)) = (rows.first(), rows.last()) else {
            return Copied::Text(String::new());
        };
        let columns = |row| columns_in(snap, row, start, end);
        Copied::Text(extract_selection_from_snapshot(
            snap,
            (first, columns(first).0),
            (last, columns(last).1),
        ))
    }

    /// Goes with its text from one screen of the pane to the next. Returns false when that text
    /// is gone.
    pub(crate) fn follow(&mut self, old: &CompactPaneSnapshot, new: &CompactPaneSnapshot) -> bool {
        let alt = on_alt_screen(new);
        let recounted = old.rows == new.rows && new.newest_top_line() < old.newest_top_line();
        if old.cols != new.cols || alt != on_alt_screen(old) || recounted {
            return false;
        }
        let (start, end) = self.range();
        if alt && let Some(text) = whole_text(old, start, end) {
            self.text = Some(text);
        }
        let seen: Vec<(i64, (usize, usize), String)> = rows_in(old, start, end)
            .map(|row| {
                let columns = columns_in(old, row, start, end);
                (old.line_at_row(row), columns, row_text(old, row, columns))
            })
            .collect();
        // The lines that came into view, or left it, tell nothing.
        let is_there = |by: i64| {
            let mut told = false;
            let same = seen.iter().all(|(line, columns, text)| {
                new.row_of_line(line + by).is_none_or(|row| {
                    told |= !text.trim().is_empty();
                    row_text(new, row, *columns) == *text
                })
            });
            (same, told)
        };
        if is_there(0).0 && !(alt && seen.is_empty()) {
            return true;
        }
        // A full-screen program scrolls by drawing its lines somewhere else. The count of the
        // daemon may be off too once the scrollback is full.
        if alt || old.newest_top_line() != new.newest_top_line() || new.top_line.is_none() {
            let far = new.rows as i64;
            let found = (1..far)
                .flat_map(|n| [-n, n])
                .find(|&by| is_there(by) == (true, true));
            if let Some(by) = found {
                self.anchor.0 += by;
                self.head.0 += by;
                return true;
            }
        }
        // The program of a shell may have drawn over it, which leaves it where it was.
        !alt
    }
}

/// The columns of `row` that lie between two places, both included.
pub(crate) fn columns_in(
    snap: &CompactPaneSnapshot,
    row: usize,
    start: Place,
    end: Place,
) -> (usize, usize) {
    let line = snap.line_at_row(row);
    let last = snap.cols.saturating_sub(1);
    let first = if line == start.0 {
        start.1.min(last)
    } else {
        0
    };
    (first, if line == end.0 { end.1.min(last) } else { last })
}

/// The rows in view between two places.
pub(crate) fn rows_in(
    snap: &CompactPaneSnapshot,
    start: Place,
    end: Place,
) -> impl Iterator<Item = usize> + '_ {
    (0..snap.rows).filter(move |&row| (start.0..=end.0).contains(&snap.line_at_row(row)))
}

fn place(snap: &CompactPaneSnapshot, (row, col): (usize, usize)) -> Place {
    (snap.line_at_row(row.min(snap.rows.saturating_sub(1))), col)
}

fn on_alt_screen(snap: &CompactPaneSnapshot) -> bool {
    TermMode::from_bits_truncate(snap.term_mode).contains(TermMode::ALT_SCREEN)
}

/// The text between two places, if both are in view.
fn whole_text(snap: &CompactPaneSnapshot, start: Place, end: Place) -> Option<String> {
    let (first, last) = (snap.row_of_line(start.0)?, snap.row_of_line(end.0)?);
    let (a, b) = ((first, start.1), (last, end.1));
    Some(extract_selection_from_snapshot(snap, a, b))
}

fn row_text(snap: &CompactPaneSnapshot, row: usize, (first, last): (usize, usize)) -> String {
    let row = row * snap.cols;
    let cells = snap.cells.get(row + first..=row + last);
    cells.unwrap_or_default().iter().map(|c| c.0).collect()
}

/// Lines to scroll, up when positive, while a selection is dragged past the edge of the text:
/// the farther, the faster.
pub(crate) fn edge_scroll(pointer_y: f32, top: f32, bottom: f32, cell_h: f32) -> i32 {
    let lines = |past: f32| 1 + (past / cell_h.max(1.0)).min(7.0) as i32;
    if pointer_y < top {
        lines(top - pointer_y)
    } else if pointer_y > bottom {
        -lines(pointer_y - bottom)
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rulo_core::ipc::CompactCell;

    /// A screen of eight columns whose first row is line `top`.
    fn screen(lines: &[&str], top: i64) -> CompactPaneSnapshot {
        let cells = lines.iter().flat_map(|l| {
            let text = format!("{l:8}");
            text.chars()
                .map(|c| CompactCell(c, 0, 0, 0))
                .collect::<Vec<_>>()
        });
        CompactPaneSnapshot {
            cols: 8,
            rows: lines.len(),
            cells: cells.collect(),
            cursor_col: 0,
            cursor_row: 0,
            cursor_visible: true,
            cursor_shape: Default::default(),
            display_offset: 0,
            title: String::new(),
            term_mode: 0,
            semantic_colors: true,
            hyperlinks: Vec::new(),
            blocks: Vec::new(),
            spare_rows: Vec::new(),
            filled_rows: 0,
            top_line: Some(top),
            spare_skip: 0,
        }
    }

    fn full_screen(lines: &[&str]) -> CompactPaneSnapshot {
        CompactPaneSnapshot {
            term_mode: TermMode::ALT_SCREEN.bits(),
            ..screen(lines, 0)
        }
    }

    fn select(snap: &CompactPaneSnapshot, a: (usize, usize), b: (usize, usize)) -> Selection {
        Selection::new("p".into(), snap, a, b)
    }

    fn rows(sel: &Selection, snap: &CompactPaneSnapshot) -> Vec<usize> {
        let (start, end) = sel.range();
        rows_in(snap, start, end).collect()
    }

    fn text(s: &str) -> Copied {
        Copied::Text(s.into())
    }

    #[test]
    fn scrolling_takes_the_selection_along_and_copies_the_same_text() {
        let before = screen(&["two", "three", "four"], 2);
        let mut sel = select(&before, (2, 1), (1, 2));
        assert_eq!(sel.copied(&before), text("ree\nfo"));

        let back = CompactPaneSnapshot {
            display_offset: 1,
            ..screen(&["one", "two", "three"], 1)
        };
        assert!(sel.follow(&before, &back));
        assert_eq!(rows(&sel, &back), [2]);
        assert_eq!(sel.copied(&back), Copied::Ask((3, 2), (4, 1)));

        // New output pushes the lines up.
        let later = screen(&["four", "five", "six"], 4);
        assert!(sel.follow(&back, &later));
        assert_eq!(rows(&sel, &later), [0]);
        assert_eq!(columns_in(&later, 0, sel.range().0, sel.range().1), (0, 1));
    }

    #[test]
    fn it_grows_past_one_screen_while_it_is_dragged() {
        let before = screen(&["two", "three", "four"], 2);
        let mut sel = select(&before, (2, 3), (0, 0));
        let back = CompactPaneSnapshot {
            display_offset: 2,
            ..screen(&["zero", "one", "two"], 0)
        };
        assert!(sel.follow(&before, &back));
        assert!(sel.extend_to(&back, (0, 1)));
        assert!(!sel.extend_to(&back, (0, 1)));
        assert_eq!(sel.copied(&back), Copied::Ask((0, 1), (4, 3)));
        assert_eq!(rows(&sel, &back), [0, 1, 2]);
    }

    #[test]
    fn a_full_screen_program_that_scrolls_keeps_it_on_its_text() {
        let before = full_screen(&["title", "aaa", "bbb", "ccc", "input"]);
        let mut sel = select(&before, (2, 0), (3, 7));
        let scrolled = full_screen(&["title", "bbb", "ccc", "ddd", "input"]);
        assert!(sel.follow(&before, &scrolled));
        assert_eq!(rows(&sel, &scrolled), [1, 2]);
        assert_eq!(sel.copied(&scrolled), text("bbb\nccc"));

        // Its first line went away: it is still copied whole.
        let more = full_screen(&["ccc", "ddd", "eee", "fff", "input"]);
        assert!(sel.follow(&scrolled, &more));
        assert_eq!(rows(&sel, &more), [0]);
        assert_eq!(sel.copied(&more), text("bbb\nccc"));

        let gone = full_screen(&["eee", "fff", "ggg", "hhh", "input"]);
        assert!(!sel.follow(&more, &gone));
    }

    #[test]
    fn it_stays_put_when_other_lines_change_and_ends_with_its_screen() {
        let before = screen(&["one", "two", "spin"], 0);
        let mut sel = select(&before, (1, 0), (1, 7));
        let same = sel.clone();
        assert!(sel.follow(&before, &screen(&["two", "two", "nips"], 0)));
        assert!(sel.follow(&before, &screen(&["two", "2", "spin"], 0)));
        assert_eq!(sel, same);

        assert!(!sel.follow(&before, &full_screen(&["one", "two", "spin"])));
        let cleared = screen(&["two", "", ""], 0);
        assert!(!sel.follow(&screen(&["one", "two", "spin"], 5), &cleared));
        let mut wider = before.clone();
        (wider.cols, wider.rows) = (12, 2);
        assert!(!sel.follow(&before, &wider));
    }

    #[test]
    fn an_older_daemon_still_scrolls_with_the_selection() {
        let old = |lines: &[&str], display_offset| CompactPaneSnapshot {
            top_line: None,
            display_offset,
            ..screen(lines, 0)
        };
        let before = old(&["two", "three", "four"], 0);
        let mut sel = select(&before, (0, 0), (1, 7));
        let back = old(&["one", "two", "three"], 1);
        assert!(sel.follow(&before, &back));
        assert_eq!(sel.copied(&back), text("two\nthree"));
        let far = old(&["zero", "one", "two"], 2);
        assert!(sel.follow(&back, &far));
        assert_eq!(
            sel.copied(&far),
            text("two"),
            "it has no other lines to ask for"
        );
    }

    #[test]
    fn the_rows_of_a_filled_gap_know_their_lines() {
        let mut snap = screen(&["a", "b", "", ""], 10);
        // The two lines right above repeat the screen, so the ones before them fill the gap.
        snap.spare_rows = screen(&["x", "y"], 0).cells;
        snap.spare_skip = 2;
        let before = snap.clone();
        assert!(snap.fill_empty_rows(true));
        let lines: Vec<i64> = (0..4).map(|row| snap.line_at_row(row)).collect();
        assert_eq!(lines, [6, 7, 10, 11]);
        for (row, line) in lines.into_iter().enumerate() {
            assert_eq!(snap.row_of_line(line), Some(row));
        }
        for hidden in [5, 8, 9, 12] {
            assert_eq!(snap.row_of_line(hidden), None);
        }
        let mut sel = select(&before, (0, 0), (1, 0));
        assert!(sel.follow(&before, &snap));
        assert_eq!(rows(&sel, &snap), [2, 3]);
        assert_eq!(select(&snap, (1, 0), (2, 0)).copied(&snap), text("y\na"));
    }

    #[test]
    fn dragging_past_an_edge_scrolls_faster_the_farther_it_goes() {
        assert_eq!(edge_scroll(50.0, 10.0, 100.0, 20.0), 0);
        assert_eq!(edge_scroll(5.0, 10.0, 100.0, 20.0), 1);
        assert_eq!(edge_scroll(-35.0, 10.0, 100.0, 20.0), 3);
        assert_eq!(edge_scroll(101.0, 10.0, 100.0, 20.0), -1);
        assert_eq!(edge_scroll(9000.0, 10.0, 100.0, 20.0), -8);
    }
}
