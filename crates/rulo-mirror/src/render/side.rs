//! The session list that stays on the left of a wide terminal.
//!
//! It is the same list as the session picker, always in project order so rows stay put. Opening
//! the picker filters it in place, and the panes stay in view.

use super::*;

/// Columns of the list, with the line that separates it from the panes.
const SIDE_COLS: usize = 32;
/// What the panes keep: most programs expect at least this.
const MIN_PANE_COLS: usize = 80;
const MIN_ROWS: usize = 10;

/// The list while nobody filters it.
#[derive(Debug, Default)]
pub struct Side {
    pub hidden: bool,
    list: SessionPicker,
    focused: Option<String>,
}

impl Side {
    /// Columns the list takes on a screen of this size; 0 when it does not show.
    pub fn width(&self, cols: usize, rows: usize) -> usize {
        if self.hidden || cols < SIDE_COLS + MIN_PANE_COLS || rows < MIN_ROWS {
            0
        } else {
            SIDE_COLS
        }
    }

    pub fn scroll(&mut self, delta: i32, view: Option<&WorkspaceView>, pane_rows: usize) {
        scroll_list(&mut self.list, delta, view, pane_rows);
    }

    /// Selects the session in front, and brings it into view when it changes.
    fn follow(&mut self, view: Option<&WorkspaceView>) {
        let focused = view.and_then(|v| v.focused_pane_id());
        if focused != self.focused.as_deref() {
            self.focused = focused.map(str::to_owned);
            self.list.follow_selection = true;
        }
        let entries = self.list.entries(view);
        self.list.selected = entries.iter().position(|e| e.is_focused).unwrap_or(0);
    }
}

/// Header, line, and the row that says how many sessions are below.
fn body_rows(pane_rows: usize) -> usize {
    pane_rows.saturating_sub(3).max(1)
}

pub fn scroll_list(
    list: &mut SessionPicker,
    delta: i32,
    view: Option<&WorkspaceView>,
    pane_rows: usize,
) {
    let rows = SessionPicker::rows(&list.entries(view), true).len();
    list.scroll_by(delta, rows, body_rows(pane_rows));
}

/// Puts the list to the left of `lines`, which hold the panes, and moves the targets that
/// `frame_layout` has over them to their place on screen.
pub(super) fn draw(
    lines: &mut [String],
    view: Option<&WorkspaceView>,
    side: &mut Side,
    overlay: &mut Option<ActiveOverlay>,
    frame_layout: &mut FrameLayout,
) {
    for hit in &mut frame_layout.overlay_hits {
        hit.col_start += SIDE_COLS;
        hit.col_end += SIDE_COLS;
    }
    if let Some((x, ..)) = &mut frame_layout.overlay_card {
        *x += SIDE_COLS;
    }
    let filtering = matches!(overlay, Some(ActiveOverlay::Picker(_)));
    let (rows, hits) = match overlay {
        Some(ActiveOverlay::Picker(picker)) => {
            picker.dock(view);
            side_rows(picker, view, lines.len(), true)
        }
        _ => {
            side.follow(view);
            side_rows(&mut side.list, view, lines.len(), false)
        }
    };
    for (line, row) in lines.iter_mut().zip(rows) {
        line.insert_str(0, &row);
    }
    if filtering {
        frame_layout.overlay_card = Some((0, 0, SIDE_COLS, lines.len()));
        frame_layout.overlay_hits = hits;
    } else {
        frame_layout.side_hits = hits;
    }
}

fn side_rows(
    list: &mut SessionPicker,
    view: Option<&WorkspaceView>,
    height: usize,
    filtering: bool,
) -> (Vec<String>, Vec<OverlayHit>) {
    const W: usize = SIDE_COLS - 1;
    let entries = list.entries(view);
    let rows = SessionPicker::rows(&entries, true);
    let body = body_rows(height);
    list.clamp_selection(entries.len(), body, &rows);

    let mut hits = Vec::new();
    let mut hit = |row, action| {
        hits.push(OverlayHit {
            row,
            col_start: 0,
            col_end: W,
            action,
        });
    };
    let line = |runs: &[(&str, &str)], fill: &str, edge: char| {
        let mut out = String::new();
        let used = push_styled_runs(&mut out, runs, W);
        out.push_str(fill);
        out.extend(std::iter::repeat_n(' ', W - used));
        out.push_str(CARD_BORDER);
        out.push(edge);
        out
    };

    let count = format!(" {}", entries.len());
    let header = match (filtering, list.filter.as_str()) {
        (false, _) => line(
            &[(CARD_HEADER, " Sessions"), (CARD_DIM, &count)],
            CARD_BG,
            '│',
        ),
        (true, "") => line(
            &[(CARD_ACCENT, " / "), (CARD_DIM, "Filter · 1-9 jump · Esc")],
            CARD_BG,
            '│',
        ),
        (true, filter) => line(
            &[
                (CARD_ACCENT, " / "),
                (CARD_HEADER, filter),
                (CARD_ACCENT, "▎"),
            ],
            CARD_BG,
            '│',
        ),
    };
    if !filtering {
        hit(0, OverlayHitAction::OpenPicker);
    }
    let above = match list.scroll {
        0 => String::new(),
        n => format!(" ▲ {n} above "),
    };
    let rule = "─".repeat(W - text_width(&above));
    let mut out = vec![
        header,
        line(&[(CARD_BORDER, &rule), (CARD_DIM, &above)], CARD_BG, '┤'),
    ];

    let columns = ListColumns {
        docked: true,
        ..ListColumns::new(&entries, W, true)
    };
    for vis in 0..body {
        out.push(match rows.get(list.scroll + vis) {
            Some(row) => {
                let r = list_row(row, &entries, list, &columns);
                if let Some(pane_id) = r.pane_id {
                    hit(out.len(), OverlayHitAction::SelectSession(pane_id));
                }
                let pad = " ".repeat(W - r.width);
                format!("{}{}{pad}{CARD_BORDER}│", r.ansi, r.fill)
            }
            None if entries.is_empty() && vis == 0 => {
                line(&[(CARD_DIM, " No matching sessions")], CARD_BG, '│')
            }
            None => line(&[], CARD_BG, '│'),
        });
    }
    let below = match rows.len().saturating_sub(list.scroll + body) {
        0 => String::new(),
        n => format!(" ▼ {n} more"),
    };
    out.push(line(&[(CARD_DIM, &below)], CARD_BG, '│'));
    (out, hits)
}
