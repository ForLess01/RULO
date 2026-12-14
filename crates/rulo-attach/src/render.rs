//! Draws the focused pane full screen plus a one-line status bar with ANSI escapes.
//!
//! Only rows that changed since the previous frame are written, and every frame is wrapped
//! in synchronized output, so redraws stay small and flicker free over a mobile link.

use alacritty_terminal::term::TermMode;
use rulo_agents::AgentKind;
use rulo_core::ipc::{CompactPaneSnapshot, WorkspaceView, unpack_flags};
use rulo_core::terminal::CursorShapeKind;
use std::fmt::Write as _;
use unicode_width::UnicodeWidthChar;

/// Alternate screen, hidden cursor, no autowrap (writing the last cell must never scroll),
/// and SGR mouse reporting so touch scrolling arrives as wheel events.
pub const ENTER_SEQUENCE: &str = "\x1b[?1049h\x1b[?25l\x1b[?7l\x1b[?1000h\x1b[?1006h\x1b[2J";
/// Undoes everything `ENTER_SEQUENCE` and the mirrored pane modes turned on.
pub const LEAVE_SEQUENCE: &str =
    "\x1b[?2004l\x1b[?1l\x1b[?1006l\x1b[?1000l\x1b[?7h\x1b[0 q\x1b[0m\x1b[?25h\x1b[?1049l";

pub const HELP_TEXT: &str =
    " d detach  n/p tab  o pane  a agent  w waiting  c new tab  [ ] scroll  ^B^B literal ";

/// The grid size requested for the focused pane: the whole screen minus the status row.
pub fn pane_size(cols: usize, rows: usize) -> (usize, usize) {
    (cols.max(1), rows.saturating_sub(1).max(1))
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Overlay {
    pub prefix_pending: bool,
    pub show_help: bool,
}

#[derive(Debug, Default)]
pub struct Renderer {
    prev_rows: Vec<String>,
    size: (usize, usize),
    app_cursor: bool,
    bracketed_paste: bool,
    cursor_shape: Option<CursorShapeKind>,
}

impl Renderer {
    /// Returns the bytes that bring the screen up to date with `view`.
    pub fn render(
        &mut self,
        view: Option<&WorkspaceView>,
        cols: usize,
        rows: usize,
        overlay: Overlay,
    ) -> String {
        let mut out = String::from("\x1b[?2026h");
        if (cols, rows) != self.size {
            self.size = (cols, rows);
            self.prev_rows.clear();
            out.push_str("\x1b[2J");
        }
        let (_, pane_rows) = pane_size(cols, rows);
        let snap = view.and_then(|v| v.focused_pane_id().and_then(|id| v.visible_panes.get(id)));

        let mut lines = Vec::with_capacity(pane_rows + 1);
        for r in 0..pane_rows {
            lines.push(match (view, snap) {
                (_, Some(s)) => pane_row(s, r, cols),
                (None, None) if r == 0 => plain_row(" Connecting to RULO...", cols),
                _ => plain_row("", cols),
            });
        }
        lines.push(status_row(view, cols, overlay));

        let mut hid_cursor = false;
        for (i, line) in lines.iter().enumerate() {
            if self.prev_rows.get(i) == Some(line) {
                continue;
            }
            if !hid_cursor {
                out.push_str("\x1b[?25l");
                hid_cursor = true;
            }
            let _ = write!(out, "\x1b[{};1H", i + 1);
            out.push_str(line);
        }
        self.prev_rows = lines;

        let mode = snap
            .map(|s| TermMode::from_bits_truncate(s.term_mode))
            .unwrap_or_else(TermMode::empty);
        let app_cursor = mode.contains(TermMode::APP_CURSOR);
        if app_cursor != self.app_cursor {
            self.app_cursor = app_cursor;
            out.push_str(if app_cursor { "\x1b[?1h" } else { "\x1b[?1l" });
        }
        let bracketed = mode.contains(TermMode::BRACKETED_PASTE);
        if bracketed != self.bracketed_paste {
            self.bracketed_paste = bracketed;
            out.push_str(if bracketed {
                "\x1b[?2004h"
            } else {
                "\x1b[?2004l"
            });
        }

        match snap {
            Some(s)
                if s.cursor_visible
                    && s.display_offset == 0
                    && s.cursor_row < pane_rows
                    && s.cursor_col < cols =>
            {
                if self.cursor_shape != Some(s.cursor_shape) {
                    self.cursor_shape = Some(s.cursor_shape);
                    let code = match s.cursor_shape {
                        CursorShapeKind::Block | CursorShapeKind::HollowBlock => 2,
                        CursorShapeKind::Underline => 4,
                        CursorShapeKind::Beam => 6,
                    };
                    let _ = write!(out, "\x1b[{code} q");
                }
                let _ = write!(
                    out,
                    "\x1b[{};{}H\x1b[?25h",
                    s.cursor_row + 1,
                    s.cursor_col + 1
                );
            }
            _ => out.push_str("\x1b[?25l"),
        }
        out.push_str("\x1b[?2026l");
        out
    }
}

/// One screen row of the pane, clipped to `cols` columns.
fn pane_row(s: &CompactPaneSnapshot, r: usize, cols: usize) -> String {
    let mut line = String::new();
    let mut width = 0;
    let mut style: Option<(u32, u32, u8)> = None;
    if r < s.rows {
        for cell in &s.cells[r * s.cols..(r + 1) * s.cols] {
            if width >= cols {
                break;
            }
            let flags = unpack_flags(cell.3);
            if flags.wide_spacer {
                continue;
            }
            let cell_width = if flags.wide { 2 } else { 1 };
            let (ch, cell_width) = if width + cell_width > cols {
                (' ', 1)
            } else {
                (printable(cell.0, cell_width), cell_width)
            };
            let attrs = cell.3 & 0b1111;
            if style != Some((cell.1, cell.2, attrs)) {
                style = Some((cell.1, cell.2, attrs));
                push_sgr(&mut line, cell.1, cell.2, attrs);
            }
            line.push(ch);
            if ch == ' ' {
                // A blank stands for every column of the cell it replaces.
                line.extend(std::iter::repeat_n(' ', cell_width - 1));
            }
            width += cell_width;
        }
    }
    line.push_str("\x1b[0m");
    if width < cols {
        line.push_str("\x1b[K");
    }
    line
}

/// Characters the outer terminal could misplace (controls, or a width the pane did not
/// lay out) are drawn as blanks so every later cell stays in its column.
fn printable(ch: char, cell_width: usize) -> char {
    match ch.width() {
        Some(w) if w == cell_width => ch,
        _ => ' ',
    }
}

fn push_sgr(line: &mut String, fg: u32, bg: u32, attrs: u8) {
    line.push_str("\x1b[0");
    let flags = unpack_flags(attrs);
    if flags.bold {
        line.push_str(";1");
    }
    if flags.dim {
        line.push_str(";2");
    }
    if flags.italic {
        line.push_str(";3");
    }
    if flags.underline {
        line.push_str(";4");
    }
    push_color(line, fg, "38", "39");
    push_color(line, bg, "48", "49");
    line.push('m');
}

/// A fully transparent color means "the terminal's default".
fn push_color(line: &mut String, rgba: u32, truecolor: &str, default: &str) {
    if rgba & 0xFF == 0 {
        let _ = write!(line, ";{default}");
    } else {
        let _ = write!(
            line,
            ";{truecolor};2;{};{};{}",
            (rgba >> 24) & 0xFF,
            (rgba >> 16) & 0xFF,
            (rgba >> 8) & 0xFF
        );
    }
}

fn plain_row(text: &str, cols: usize) -> String {
    let mut line = String::from("\x1b[0m");
    let (fitted, width) = fit(text, cols);
    line.push_str(&fitted);
    if width < cols {
        line.push_str("\x1b[K");
    }
    line
}

/// Status bar: tab position, focused session, agents waiting for input and the prefix hint.
fn status_row(view: Option<&WorkspaceView>, cols: usize, overlay: Overlay) -> String {
    let text = if overlay.show_help {
        HELP_TEXT.to_string()
    } else {
        let left = match view {
            Some(v) => {
                let label = match v.focused_session() {
                    Some(s) if s.agent == AgentKind::Shell => {
                        format!("{} \u{b7} {}", s.display_title(), s.project)
                    }
                    Some(s) => format!(
                        "{} \u{b7} {} \u{b7} {}",
                        s.agent.display_name(),
                        s.status.label(),
                        s.project
                    ),
                    None => String::new(),
                };
                format!(" {}/{} {label} ", v.active_tab + 1, v.tabs.len())
            }
            None => " RULO ".to_string(),
        };
        let waiting = view.map(|v| v.counts().1).unwrap_or(0);
        // Longest first: on a narrow phone screen the session info keeps priority.
        let right_options: Vec<String> = if overlay.prefix_pending {
            vec![" ^B: d n p o a w c [ ] ? ".into(), " ^B ".into()]
        } else if waiting > 0 {
            vec![
                format!(" {waiting} waiting  ^B ? "),
                format!(" {waiting} waiting "),
                format!(" !{waiting} "),
            ]
        } else {
            vec![" ^B ? ".into(), String::new()]
        };
        // The session info keeps at least half the bar (or all of it when shorter).
        let left_min = text_width(&left).min(cols / 2);
        let right = right_options
            .iter()
            .find(|r| left_min + text_width(r) <= cols)
            .or(right_options.last())
            .cloned()
            .unwrap_or_default();
        let (left, _) = fit(&left, cols.saturating_sub(text_width(&right)));
        left + &right
    };
    let (fitted, _) = fit(&text, cols);
    format!("\x1b[0;7m{fitted}\x1b[0m")
}

fn text_width(text: &str) -> usize {
    text.chars().filter_map(|c| c.width()).sum()
}

/// Truncates or pads `text` to exactly `width` columns; returns it with its width.
fn fit(text: &str, width: usize) -> (String, usize) {
    let mut out = String::new();
    let mut used = 0;
    for ch in text.chars() {
        let w = ch.width().unwrap_or(0);
        if w == 0 {
            continue;
        }
        if used + w > width {
            break;
        }
        out.push(ch);
        used += w;
    }
    let padded = width.max(used);
    out.extend(std::iter::repeat_n(' ', padded - used));
    (out, padded)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{BG, FG, snapshot, view_with};
    use rulo_core::ipc::{CompactCell, pack_flags};
    use rulo_core::terminal::CellFlags;

    /// Text written for one screen row (1-based), with escape sequences removed.
    fn row_text(out: &str, row: usize) -> Option<String> {
        let marker = format!("\x1b[{row};1H");
        let start = out.find(&marker)? + marker.len();
        let rest = &out[start..];
        let next_row = rest.match_indices("\x1b[").find_map(|(i, _)| {
            let tail = &rest[i + 2..];
            let digits = tail.chars().take_while(|c| c.is_ascii_digit()).count();
            (digits > 0 && tail[digits..].starts_with(";1H")).then_some(i)
        });
        let end = [rest.find("\x1b[K"), rest.find("\x1b[?2026l"), next_row]
            .into_iter()
            .flatten()
            .min()
            .unwrap_or(rest.len());
        Some(strip_escapes(&rest[..end]))
    }

    fn strip_escapes(s: &str) -> String {
        let mut out = String::new();
        let mut chars = s.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '\x1b' {
                if chars.peek() == Some(&'[') {
                    chars.next();
                    for c in chars.by_ref() {
                        if c.is_ascii_alphabetic() || c == '~' {
                            break;
                        }
                    }
                }
                continue;
            }
            out.push(c);
        }
        out
    }

    #[test]
    fn draws_the_focused_pane_and_a_status_line() {
        let view = view_with(snapshot(&["hello", "world"], 10));
        let out = Renderer::default().render(Some(&view), 40, 3, Overlay::default());
        assert!(out.starts_with("\x1b[?2026h") && out.ends_with("\x1b[?2026l"));
        assert_eq!(row_text(&out, 1).unwrap().trim_end(), "hello");
        assert_eq!(row_text(&out, 2).unwrap().trim_end(), "world");
        let status = row_text(&out, 3).unwrap();
        assert!(status.contains("1/2"), "status: {status:?}");
        assert!(status.contains("Claude Code"), "status: {status:?}");
    }

    #[test]
    fn status_line_counts_agents_waiting_for_input() {
        let view = view_with(snapshot(&["x"], 40));
        let out = Renderer::default().render(Some(&view), 40, 2, Overlay::default());
        assert!(row_text(&out, 2).unwrap().contains("1 waiting"));
    }

    #[test]
    fn narrow_screens_keep_the_session_info_before_the_hints() {
        let view = view_with(snapshot(&["x"], 12));
        let out = Renderer::default().render(Some(&view), 12, 2, Overlay::default());
        let status = row_text(&out, 2).unwrap();
        assert!(status.starts_with(" 1/2 Cla"), "status: {status:?}");
        assert!(status.ends_with(" !1 "), "status: {status:?}");
        assert_eq!(status.chars().count(), 12);
    }

    #[test]
    fn unchanged_rows_are_not_rewritten() {
        let mut r = Renderer::default();
        let view = view_with(snapshot(&["hello", "world"], 10));
        r.render(Some(&view), 10, 3, Overlay::default());
        let again = r.render(Some(&view), 10, 3, Overlay::default());
        assert!(row_text(&again, 1).is_none() && row_text(&again, 2).is_none());

        let changed = view_with(snapshot(&["hello", "there"], 10));
        let out = r.render(Some(&changed), 10, 3, Overlay::default());
        assert!(row_text(&out, 1).is_none());
        assert_eq!(row_text(&out, 2).unwrap().trim_end(), "there");
    }

    #[test]
    fn a_new_screen_size_redraws_everything() {
        let mut r = Renderer::default();
        let view = view_with(snapshot(&["hello", "world"], 10));
        r.render(Some(&view), 10, 3, Overlay::default());
        let out = r.render(Some(&view), 12, 3, Overlay::default());
        assert!(out.contains("\x1b[2J"));
        assert!(row_text(&out, 1).is_some() && row_text(&out, 2).is_some());
    }

    #[test]
    fn rows_never_exceed_the_screen_width() {
        // The Mac owns the size: the snapshot is wider than the phone screen.
        let view = view_with(snapshot(&["0123456789ABCDEF"], 16));
        let out = Renderer::default().render(Some(&view), 8, 2, Overlay::default());
        assert_eq!(row_text(&out, 1).unwrap(), "01234567");
        let status = row_text(&out, 2).unwrap();
        assert_eq!(status.chars().count(), 8, "status: {status:?}");
    }

    #[test]
    fn wide_characters_skip_their_spacer_cell_and_never_straddle_the_edge() {
        let wide = pack_flags(CellFlags {
            wide: true,
            ..Default::default()
        });
        let spacer = pack_flags(CellFlags {
            wide_spacer: true,
            ..Default::default()
        });
        let mut snap = snapshot(&["a     "], 6);
        snap.cells[1] = CompactCell('漢', FG, BG, wide);
        snap.cells[2] = CompactCell(' ', FG, BG, spacer);
        snap.cells[3] = CompactCell('字', FG, BG, wide);
        snap.cells[4] = CompactCell(' ', FG, BG, spacer);
        let view = view_with(snap);
        assert_eq!(
            row_text(
                &Renderer::default().render(Some(&view), 6, 2, Overlay::default()),
                1
            )
            .unwrap(),
            "a漢字 "
        );
        // Only four columns: the second wide char would cross the edge, so it is blanked.
        assert_eq!(
            row_text(
                &Renderer::default().render(Some(&view), 4, 2, Overlay::default()),
                1
            )
            .unwrap(),
            "a漢 "
        );
    }

    #[test]
    fn a_blanked_wide_character_keeps_both_of_its_columns() {
        let wide = pack_flags(CellFlags {
            wide: true,
            ..Default::default()
        });
        let spacer = pack_flags(CellFlags {
            wide_spacer: true,
            ..Default::default()
        });
        // The pane lays 'a' out as wide, but the outer terminal draws it one column wide.
        let mut snap = snapshot(&["xa yz"], 5);
        snap.cells[1] = CompactCell('a', FG, BG, wide);
        snap.cells[2] = CompactCell(' ', FG, BG, spacer);
        let view = view_with(snap);
        assert_eq!(
            row_text(
                &Renderer::default().render(Some(&view), 5, 2, Overlay::default()),
                1
            )
            .unwrap(),
            "x  yz"
        );
    }

    #[test]
    fn colors_and_bold_become_sgr_sequences() {
        let mut snap = snapshot(&["ab"], 2);
        snap.cells[0] = CompactCell(
            'a',
            0xFF000080,
            0x00FF00FF,
            pack_flags(CellFlags {
                bold: true,
                ..Default::default()
            }),
        );
        let out = Renderer::default().render(Some(&view_with(snap)), 2, 2, Overlay::default());
        assert!(out.contains("38;2;255;0;0"), "{out:?}");
        assert!(out.contains("48;2;0;255;0"), "{out:?}");
        assert!(out.contains("\x1b[0;1;"), "{out:?}");
    }

    #[test]
    fn mirrors_cursor_key_and_bracketed_paste_modes_once() {
        let mut snap = snapshot(&["x"], 4);
        snap.term_mode = (TermMode::APP_CURSOR | TermMode::BRACKETED_PASTE).bits();
        let view = view_with(snap);
        let mut r = Renderer::default();
        let out = r.render(Some(&view), 4, 2, Overlay::default());
        assert!(out.contains("\x1b[?1h") && out.contains("\x1b[?2004h"));
        let again = r.render(Some(&view), 4, 2, Overlay::default());
        assert!(!again.contains("\x1b[?1h") && !again.contains("\x1b[?2004h"));

        let off = view_with(snapshot(&["x"], 4));
        let out = r.render(Some(&off), 4, 2, Overlay::default());
        assert!(out.contains("\x1b[?1l") && out.contains("\x1b[?2004l"));
    }

    #[test]
    fn shows_the_cursor_where_the_pane_has_it() {
        let mut snap = snapshot(&["abc", "def"], 3);
        snap.cursor_visible = true;
        snap.cursor_row = 1;
        snap.cursor_col = 2;
        snap.cursor_shape = CursorShapeKind::Beam;
        let out = Renderer::default().render(Some(&view_with(snap)), 3, 3, Overlay::default());
        assert!(out.contains("\x1b[6 q"), "{out:?}");
        assert!(out.ends_with("\x1b[2;3H\x1b[?25h\x1b[?2026l"), "{out:?}");
    }

    #[test]
    fn hides_the_cursor_while_reading_scrollback() {
        let mut snap = snapshot(&["abc"], 3);
        snap.cursor_visible = true;
        snap.display_offset = 5;
        let out = Renderer::default().render(Some(&view_with(snap)), 3, 2, Overlay::default());
        assert!(out.ends_with("\x1b[?25l\x1b[?2026l"), "{out:?}");
    }

    #[test]
    fn help_and_prefix_replace_the_status_hint() {
        let view = view_with(snapshot(&["x"], 80));
        let help = Renderer::default().render(
            Some(&view),
            80,
            2,
            Overlay {
                show_help: true,
                ..Default::default()
            },
        );
        assert!(row_text(&help, 2).unwrap().contains("d detach"));
        let prefix = Renderer::default().render(
            Some(&view),
            80,
            2,
            Overlay {
                prefix_pending: true,
                ..Default::default()
            },
        );
        assert!(row_text(&prefix, 2).unwrap().contains("^B"));
    }

    #[test]
    fn waits_for_the_first_state_with_a_message() {
        let out = Renderer::default().render(None, 30, 3, Overlay::default());
        assert!(row_text(&out, 1).unwrap().contains("Connecting to RULO"));
    }
}
