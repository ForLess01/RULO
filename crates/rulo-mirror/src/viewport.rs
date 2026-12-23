//! Which part of a pane to show when it is taller than the screen, which happens while
//! another client (usually the desktop) owns the PTY size.

use rulo_core::ipc::{CompactPaneSnapshot, unpack_flags};

/// First pane row to draw in `height` screen rows: the end of what the pane shows, without
/// the blank rows under it, moved up when that would leave the cursor out.
pub fn top_row(snap: &CompactPaneSnapshot, height: usize) -> usize {
    if height == 0 || snap.rows <= height {
        return 0;
    }
    let cursor = (snap.cursor_visible && snap.display_offset == 0)
        .then_some(snap.cursor_row.min(snap.rows - 1));
    let last_text = (0..snap.rows).rev().find(|&r| has_text(snap, r));
    let end = last_text.max(cursor).map_or(0, |r| r + 1);
    let top = end.saturating_sub(height);
    cursor.map_or(top, |c| top.min(c))
}

/// Text of the whole pane, without blank lines around it nor blanks at the end of lines.
pub fn text(snap: &CompactPaneSnapshot) -> String {
    if snap.cols == 0 {
        return String::new();
    }
    let lines: Vec<String> = snap
        .cells
        .chunks(snap.cols)
        .map(|row| {
            let chars = row.iter().filter(|c| !unpack_flags(c.3).wide_spacer);
            let line: String = chars.map(|c| if c.0 == '\0' { ' ' } else { c.0 }).collect();
            line.trim_end().to_string()
        })
        .collect();
    let first = lines.iter().position(|l| !l.is_empty()).unwrap_or(0);
    let last = lines.iter().rposition(|l| !l.is_empty());
    last.map_or(String::new(), |last| lines[first..=last].join("\n"))
}

fn has_text(snap: &CompactPaneSnapshot, row: usize) -> bool {
    snap.cells
        .get(row * snap.cols..(row + 1) * snap.cols)
        .is_some_and(|cells| cells.iter().any(|c| !matches!(c.0, ' ' | '\0')))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::snapshot;

    fn numbered(rows: usize) -> CompactPaneSnapshot {
        let lines: Vec<String> = (0..rows).map(|r| format!("line {r}")).collect();
        let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
        snapshot(&refs, 20)
    }

    #[test]
    fn a_pane_that_fits_starts_at_its_first_row() {
        assert_eq!(top_row(&numbered(10), 10), 0);
        assert_eq!(top_row(&numbered(4), 10), 0);
    }

    #[test]
    fn copies_the_text_without_the_blanks_around_it() {
        let snap = snapshot(&["", "$ ls", "", "  a.txt  ", "", ""], 20);
        assert_eq!(text(&snap), "$ ls\n\n  a.txt");
        assert_eq!(text(&snapshot(&["", ""], 20)), "");
    }

    #[test]
    fn a_taller_pane_shows_its_end() {
        assert_eq!(top_row(&numbered(40), 17), 23);
    }

    #[test]
    fn blank_rows_under_the_prompt_do_not_push_the_text_out() {
        let mut lines = vec![""; 40];
        lines[0] = "$ ls";
        lines[1] = "$";
        let mut snap = snapshot(&lines, 20);
        snap.cursor_visible = true;
        snap.cursor_row = 1;
        assert_eq!(top_row(&snap, 17), 0);
    }

    #[test]
    fn the_cursor_stays_in_view() {
        let mut snap = numbered(40);
        snap.cursor_visible = true;
        snap.cursor_row = 5;
        assert_eq!(top_row(&snap, 17), 5);
        // While reading history the cursor is somewhere else.
        snap.display_offset = 12;
        assert_eq!(top_row(&snap, 17), 23);
    }
}
