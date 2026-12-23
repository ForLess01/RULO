//! Turns raw bytes from the outer terminal (the phone's SSH client or desktop terminal) into
//! structured mirror actions.
//!
//! In normal mode everything is forwarded to the focused pane as-is, except:
//! - the prefix key `Ctrl+B` followed by a command key (tmux style);
//! - SGR mouse reports, so touch taps (status bar, split focus, overlays) and wheel scrolling
//!   work cleanly without leaking escape sequences.

use crate::overlay::{OverlayKey, decode_overlay_keys};

/// Ctrl+B.
pub const PREFIX: u8 = 0x02;

/// Lines scrolled by one mouse wheel step.
const WHEEL_LINES: i32 = 3;
/// Lines scrolled by the `[` / `]` prefix commands.
const PAGE_LINES: i32 = 10;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Bytes for the focused pane's PTY.
    Forward(Vec<u8>),
    Detach,
    /// Next (+1) or previous (-1) tab.
    SelectTab(isize),
    /// Direct 0-based tab index (`Ctrl+B 1`..`9`).
    SelectTabIndex(usize),
    CyclePane,
    NextAgent,
    NextWaitingAgent,
    NewTab,
    OpenPicker,
    OpenLauncher,
    SplitVertical,
    SplitHorizontal,
    ToggleSplits,
    /// Shows or hides the session list on the left of a wide screen.
    ToggleSide,
    ClosePane,
    /// Positive scrolls up (back in history), at the given 0-based screen cell.
    Scroll {
        delta: i32,
        col: usize,
        row: usize,
    },
    /// The same from the keyboard, for the focused pane.
    ScrollPane(i32),
    /// Primary mouse click / touch tap at the given 0-based screen cell.
    Click {
        col: usize,
        row: usize,
    },
    ToggleHelp,
    CopyPane,
}

/// Input event parsed while an interactive overlay (picker/launcher/help) is open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OverlayInput {
    Key(OverlayKey),
    Click {
        col: usize,
        row: usize,
    },
    Scroll {
        delta: i32,
        col: usize,
        row: usize,
    },
    /// A `Ctrl+B` command, only where they work over lists and cards.
    Command(Action),
}

#[derive(Debug, Default)]
pub struct InputParser {
    prefix: bool,
    /// Start of a mouse report split across two reads.
    pending: Vec<u8>,
}

impl InputParser {
    /// Whether Ctrl+B was pressed and the command key is still expected.
    pub fn prefix_pending(&self) -> bool {
        self.prefix
    }

    pub fn clear_prefix(&mut self) {
        self.prefix = false;
    }

    /// Normal-mode parser: forwards typing to the focused PTY while intercepting `Ctrl+B` commands
    /// and SGR mouse clicks/scrolls.
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<Action> {
        let mut data = std::mem::take(&mut self.pending);
        data.extend_from_slice(bytes);

        let mut actions = Vec::new();
        let mut out = Vec::new();
        let mut i = 0;
        while i < data.len() {
            let b = data[i];
            if self.splits_mouse_report(&data[i..]) {
                self.pending = data[i..].to_vec();
                break;
            } else if data[i..].starts_with(MOUSE_REPORT) {
                match parse_sgr_mouse(&data[i..]) {
                    MouseParse::Complete { len, event } => {
                        if let Some(ev) = event {
                            flush(&mut out, &mut actions);
                            actions.push(match ev {
                                MouseEvent::Scroll { delta, col, row } => {
                                    Action::Scroll { delta, col, row }
                                }
                                MouseEvent::Click { col, row } => Action::Click { col, row },
                            });
                        }
                        i += len;
                    }
                    MouseParse::Incomplete => {
                        self.pending = data[i..].to_vec();
                        break;
                    }
                    MouseParse::Invalid => {
                        out.push(b);
                        i += 1;
                    }
                }
            } else if self.prefix {
                self.prefix = false;
                if b == PREFIX {
                    out.push(PREFIX);
                } else if let Some(action) = prefix_command(b) {
                    flush(&mut out, &mut actions);
                    actions.push(action);
                }
                i += 1;
            } else if b == PREFIX {
                flush(&mut out, &mut actions);
                self.prefix = true;
                i += 1;
            } else {
                out.push(b);
                i += 1;
            }
        }
        flush(&mut out, &mut actions);
        actions
    }

    /// Overlay-mode parser: keeps SGR mouse framing intact (clicks & wheel never leak into filter
    /// text) and decodes keyboard bytes into `OverlayKey`s. With `commands`, `Ctrl+B` keeps its
    /// meaning: phone apps send it when the user swipes, and it must not end up as search text.
    pub fn feed_overlay(&mut self, bytes: &[u8], commands: bool) -> Vec<OverlayInput> {
        self.prefix &= commands;
        let mut data = std::mem::take(&mut self.pending);
        data.extend_from_slice(bytes);

        let mut out = Vec::new();
        let mut key_buf = Vec::new();
        let mut i = 0;
        while i < data.len() {
            if data[i..].starts_with(MOUSE_REPORT) {
                match parse_sgr_mouse(&data[i..]) {
                    MouseParse::Complete { len, event } => {
                        self.prefix = false;
                        flush_overlay_keys(&mut key_buf, &mut out);
                        if let Some(ev) = event {
                            out.push(match ev {
                                MouseEvent::Click { col, row } => OverlayInput::Click { col, row },
                                MouseEvent::Scroll { delta, col, row } => {
                                    OverlayInput::Scroll { delta, col, row }
                                }
                            });
                        }
                        i += len;
                    }
                    MouseParse::Incomplete => {
                        self.pending = data[i..].to_vec();
                        break;
                    }
                    MouseParse::Invalid => {
                        key_buf.push(data[i]);
                        i += 1;
                    }
                }
            } else if is_incomplete_csi(&data[i..]) || is_incomplete_utf8(&data[i..]) {
                self.pending = data[i..].to_vec();
                break;
            } else if self.prefix {
                self.prefix = false;
                // An arrow or Escape is a key of its own, not a command.
                if data[i] != 0x1b {
                    out.extend(prefix_command(data[i]).map(OverlayInput::Command));
                    i += 1;
                }
            } else if commands && data[i] == PREFIX {
                flush_overlay_keys(&mut key_buf, &mut out);
                self.prefix = true;
                i += 1;
            } else {
                key_buf.push(data[i]);
                i += 1;
            }
        }
        flush_overlay_keys(&mut key_buf, &mut out);
        out
    }

    /// Whether `rest` (the end of the data read so far) may be the start of a mouse report
    /// cut by the read boundary, to be held until the next read. A bare ESC is held only
    /// while the prefix is pending: otherwise it is the Escape key and must not wait.
    fn splits_mouse_report(&self, rest: &[u8]) -> bool {
        rest.len() < MOUSE_REPORT.len()
            && MOUSE_REPORT.starts_with(rest)
            && (rest.len() > 1 || self.prefix)
    }
}

/// True when `rest` starts with `ESC [` (or `ESC O`) and has not yet received its final byte,
/// so holding it prevents split arrow/PageUp/mouse sequences from leaking stray characters.
/// Never matches a lone `ESC` (length 1) so pressing Escape closes overlays immediately.
fn is_incomplete_csi(rest: &[u8]) -> bool {
    if rest.len() < 2 || rest.len() >= 24 || rest[0] != 0x1b {
        return false;
    }
    if rest[1] == b'O' {
        return rest.len() == 2;
    }
    if rest[1] != b'[' {
        return false;
    }
    rest[2..].iter().all(|&b| (0x20..=0x3f).contains(&b))
}

/// True when `rest` (1..=3 bytes at the end of a read) is a valid incomplete leading UTF-8
/// sequence split across SSH packets.
fn is_incomplete_utf8(rest: &[u8]) -> bool {
    if rest.is_empty() || rest.len() > 3 || rest[0] < 0x80 {
        return false;
    }
    match std::str::from_utf8(rest) {
        Ok(_) => false,
        Err(e) => e.valid_up_to() == 0 && e.error_len().is_none(),
    }
}

fn flush_overlay_keys(buf: &mut Vec<u8>, out: &mut Vec<OverlayInput>) {
    if buf.is_empty() {
        return;
    }
    for key in decode_overlay_keys(buf) {
        out.push(OverlayInput::Key(key));
    }
    buf.clear();
}

fn prefix_command(key: u8) -> Option<Action> {
    Some(match key {
        b'd' => Action::Detach,
        b'n' => Action::SelectTab(1),
        b'p' => Action::SelectTab(-1),
        b'1'..=b'9' => Action::SelectTabIndex((key - b'1') as usize),
        b'o' => Action::CyclePane,
        b'a' => Action::NextAgent,
        b'w' => Action::NextWaitingAgent,
        b'c' => Action::NewTab,
        b's' | b' ' => Action::OpenPicker,
        b'+' | b'l' => Action::OpenLauncher,
        b'%' | b'|' => Action::SplitVertical,
        b'"' | b'-' => Action::SplitHorizontal,
        b'z' => Action::ToggleSplits,
        b'b' => Action::ToggleSide,
        b'x' => Action::ClosePane,
        b'[' => Action::ScrollPane(PAGE_LINES),
        b']' => Action::ScrollPane(-PAGE_LINES),
        b'y' => Action::CopyPane,
        b'?' => Action::ToggleHelp,
        _ => return None,
    })
}

/// Moves pending typed bytes into `actions`. A carriage return ending the chunk goes out
/// on its own, the way the desktop app sends Enter, so the daemon can spot AI CLI launches.
fn flush(out: &mut Vec<u8>, actions: &mut Vec<Action>) {
    if out.is_empty() {
        return;
    }
    let mut bytes = std::mem::take(out);
    if bytes.len() > 1 && bytes.last() == Some(&b'\r') {
        bytes.pop();
        actions.push(Action::Forward(bytes));
        actions.push(Action::Forward(b"\r".to_vec()));
    } else {
        actions.push(Action::Forward(bytes));
    }
}

/// How an SGR mouse report starts.
const MOUSE_REPORT: &[u8] = b"\x1b[<";

enum MouseEvent {
    Click { col: usize, row: usize },
    Scroll { delta: i32, col: usize, row: usize },
}

enum MouseParse {
    /// A whole report of `len` bytes; `event` is set for left clicks and wheel events.
    Complete {
        len: usize,
        event: Option<MouseEvent>,
    },
    /// The report continues in the next read.
    Incomplete,
    /// Not a mouse report after all: forward the bytes.
    Invalid,
}

/// Parses an SGR mouse report `ESC [ < button ; col ; row (M|m)` at the start of `data`.
fn parse_sgr_mouse(data: &[u8]) -> MouseParse {
    const MAX_LEN: usize = 32;
    let body = &data[3..];
    let Some(end) = body.iter().position(|&c| c == b'M' || c == b'm') else {
        let partial = body.iter().all(|&c| c.is_ascii_digit() || c == b';');
        return if partial && data.len() < MAX_LEN {
            MouseParse::Incomplete
        } else {
            MouseParse::Invalid
        };
    };
    let is_press = body[end] == b'M';
    let Ok(text) = std::str::from_utf8(&body[..end]) else {
        return MouseParse::Invalid;
    };
    let mut fields = text.split(';').map(|f| f.parse::<usize>());
    let (Some(Ok(button)), Some(Ok(col)), Some(Ok(row)), None) =
        (fields.next(), fields.next(), fields.next(), fields.next())
    else {
        return MouseParse::Invalid;
    };
    let col0 = col.saturating_sub(1);
    let row0 = row.saturating_sub(1);
    let base_button = button & !0b0001_1100;
    let event = match base_button {
        64 => Some(MouseEvent::Scroll {
            delta: WHEEL_LINES,
            col: col0,
            row: row0,
        }),
        65 => Some(MouseEvent::Scroll {
            delta: -WHEEL_LINES,
            col: col0,
            row: row0,
        }),
        0 if is_press => Some(MouseEvent::Click {
            col: col0,
            row: row0,
        }),
        _ => None,
    };
    MouseParse::Complete {
        len: 3 + end + 1,
        event,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fwd(b: &[u8]) -> Action {
        Action::Forward(b.to_vec())
    }

    #[test]
    fn plain_typing_is_forwarded_unchanged() {
        let mut p = InputParser::default();
        assert_eq!(p.feed(b"ls -la"), vec![fwd(b"ls -la")]);
        assert_eq!(p.feed(b"\x1b[A"), vec![fwd(b"\x1b[A")]);
        assert_eq!(p.feed(b"\x1b"), vec![fwd(b"\x1b")]);
    }

    #[test]
    fn enter_at_the_end_of_a_chunk_is_sent_on_its_own() {
        let mut p = InputParser::default();
        assert_eq!(p.feed(b"claude\r"), vec![fwd(b"claude"), fwd(b"\r")]);
        assert_eq!(p.feed(b"\r"), vec![fwd(b"\r")]);
    }

    #[test]
    fn prefix_commands_map_to_actions() {
        let mut p = InputParser::default();
        let cases: [(&[u8], Action); 20] = [
            (b"\x02d", Action::Detach),
            (b"\x02n", Action::SelectTab(1)),
            (b"\x02p", Action::SelectTab(-1)),
            (b"\x021", Action::SelectTabIndex(0)),
            (b"\x029", Action::SelectTabIndex(8)),
            (b"\x02o", Action::CyclePane),
            (b"\x02a", Action::NextAgent),
            (b"\x02w", Action::NextWaitingAgent),
            (b"\x02c", Action::NewTab),
            (b"\x02s", Action::OpenPicker),
            (b"\x02 ", Action::OpenPicker),
            (b"\x02+", Action::OpenLauncher),
            (b"\x02%", Action::SplitVertical),
            (b"\x02\"", Action::SplitHorizontal),
            (b"\x02z", Action::ToggleSplits),
            (b"\x02b", Action::ToggleSide),
            (b"\x02x", Action::ClosePane),
            (b"\x02[", Action::ScrollPane(PAGE_LINES)),
            (b"\x02y", Action::CopyPane),
            (b"\x02?", Action::ToggleHelp),
        ];
        for (input, action) in cases {
            assert_eq!(p.feed(input), vec![action], "input {input:?}");
            assert!(!p.prefix_pending());
        }
    }

    #[test]
    fn prefix_split_across_reads_still_works() {
        let mut p = InputParser::default();
        assert_eq!(p.feed(b"ab\x02"), vec![fwd(b"ab")]);
        assert!(p.prefix_pending());
        assert_eq!(p.feed(b"d"), vec![Action::Detach]);
    }

    #[test]
    fn double_prefix_sends_a_literal_ctrl_b() {
        let mut p = InputParser::default();
        assert_eq!(p.feed(b"\x02\x02"), vec![fwd(b"\x02")]);
    }

    #[test]
    fn mouse_wheel_and_clicks_parse_cleanly() {
        let mut p = InputParser::default();
        assert_eq!(
            p.feed(b"\x1b[<64;5;10M"),
            vec![Action::Scroll {
                delta: WHEEL_LINES,
                col: 4,
                row: 9
            }]
        );
        assert_eq!(
            p.feed(b"\x1b[<0;12;24M\x1b[<0;12;24m"),
            vec![Action::Click { col: 11, row: 23 }]
        );
    }

    #[test]
    fn split_mouse_report_does_not_leak_in_normal_or_overlay_mode() {
        let mut p = InputParser::default();
        assert!(p.feed(b"\x1b[<0;").is_empty());
        assert_eq!(p.feed(b"3;4M"), vec![Action::Click { col: 2, row: 3 }]);

        assert!(p.feed_overlay(b"\x1b[<64;", false).is_empty());
        assert_eq!(
            p.feed_overlay(b"2;5M", false),
            vec![OverlayInput::Scroll {
                delta: WHEEL_LINES,
                col: 1,
                row: 4
            }]
        );
    }

    #[test]
    fn overlay_mode_mixes_keys_and_clicks_cleanly() {
        let mut p = InputParser::default();
        assert_eq!(
            p.feed_overlay(b"a\x1b[<0;10;5M\r", false),
            vec![
                OverlayInput::Key(OverlayKey::Char('a')),
                OverlayInput::Click { col: 9, row: 4 },
                OverlayInput::Key(OverlayKey::Enter),
            ]
        );
    }

    #[test]
    fn split_csi_and_utf8_in_overlay_mode_do_not_leak_garbage() {
        let mut p = InputParser::default();
        // PageUp split across two SSH packets must not leak '~' into the filter box.
        assert!(p.feed_overlay(b"\x1b[5", false).is_empty());
        assert_eq!(
            p.feed_overlay(b"~", false),
            vec![OverlayInput::Key(OverlayKey::PageUp)]
        );

        // UTF-8 'ñ' (0xC3 0xB1) split across two reads decodes intact.
        assert!(p.feed_overlay(&[0xC3], false).is_empty());
        assert_eq!(
            p.feed_overlay(&[0xB1], false),
            vec![OverlayInput::Key(OverlayKey::Char('ñ'))]
        );

        // A lone Escape key still fires immediately without waiting.
        assert_eq!(
            p.feed_overlay(b"\x1b", false),
            vec![OverlayInput::Key(OverlayKey::Esc)]
        );
    }

    #[test]
    fn swipes_are_commands_over_a_phone_list_and_never_search_text() {
        let mut p = InputParser::default();
        assert_eq!(
            p.feed_overlay(b"a\x02n", true),
            vec![
                OverlayInput::Key(OverlayKey::Char('a')),
                OverlayInput::Command(Action::SelectTab(1)),
            ]
        );
        // The prefix and its key may come in separate reads, and other keys end it.
        assert!(p.feed_overlay(b"\x02", true).is_empty());
        assert_eq!(
            p.feed_overlay(b"s", true),
            vec![OverlayInput::Command(Action::OpenPicker)]
        );
        assert_eq!(
            p.feed_overlay(b"\x02\x1b[A", true),
            vec![OverlayInput::Key(OverlayKey::Up)]
        );
        // A tap ends it too: what is typed next is text.
        assert_eq!(p.feed_overlay(b"\x02\x1b[<0;3;4M", true).len(), 1);
        assert_eq!(
            p.feed_overlay(b"n", true),
            vec![OverlayInput::Key(OverlayKey::Char('n'))]
        );
        // Elsewhere lists read plain keys, as before.
        assert_eq!(
            p.feed_overlay(b"\x02n", false),
            vec![OverlayInput::Key(OverlayKey::Char('n'))]
        );
    }
}
