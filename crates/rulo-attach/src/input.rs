//! Turns raw bytes from the outer terminal (the phone's SSH client) into actions.
//!
//! Everything is forwarded to the focused pane as-is, except:
//! - the prefix key Ctrl+B followed by a command key (tmux style);
//! - SGR mouse reports, which the client enables so touch scrolling reaches RULO.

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
    CyclePane,
    NextAgent,
    NextWaitingAgent,
    NewTab,
    /// Positive scrolls up (back in history), at the given 0-based cell.
    Scroll {
        delta: i32,
        col: usize,
        row: usize,
    },
    ToggleHelp,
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
                    MouseParse::Complete { len, action } => {
                        if let Some(action) = action {
                            flush(&mut out, &mut actions);
                            actions.push(action);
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
}

impl InputParser {
    /// Whether `rest` (the end of the data read so far) may be the start of a mouse report
    /// cut by the read boundary, to be held until the next read. A bare ESC is held only
    /// while the prefix is pending: otherwise it is the Escape key and must not wait.
    fn splits_mouse_report(&self, rest: &[u8]) -> bool {
        rest.len() < MOUSE_REPORT.len()
            && MOUSE_REPORT.starts_with(rest)
            && (rest.len() > 1 || self.prefix)
    }
}

fn prefix_command(key: u8) -> Option<Action> {
    Some(match key {
        b'd' => Action::Detach,
        b'n' => Action::SelectTab(1),
        b'p' => Action::SelectTab(-1),
        b'o' => Action::CyclePane,
        b'a' => Action::NextAgent,
        b'w' => Action::NextWaitingAgent,
        b'c' => Action::NewTab,
        b'[' => Action::Scroll {
            delta: PAGE_LINES,
            col: 0,
            row: 0,
        },
        b']' => Action::Scroll {
            delta: -PAGE_LINES,
            col: 0,
            row: 0,
        },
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

enum MouseParse {
    /// A whole report of `len` bytes; `action` is set for wheel events.
    Complete { len: usize, action: Option<Action> },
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
    let Ok(text) = std::str::from_utf8(&body[..end]) else {
        return MouseParse::Invalid;
    };
    let mut fields = text.split(';').map(|f| f.parse::<usize>());
    let (Some(Ok(button)), Some(Ok(col)), Some(Ok(row)), None) =
        (fields.next(), fields.next(), fields.next(), fields.next())
    else {
        return MouseParse::Invalid;
    };
    let delta = match button & !0b0001_1100 {
        64 => Some(WHEEL_LINES),
        65 => Some(-WHEEL_LINES),
        _ => None,
    };
    MouseParse::Complete {
        len: 3 + end + 1,
        action: delta.map(|delta| Action::Scroll {
            delta,
            col: col.saturating_sub(1),
            row: row.saturating_sub(1),
        }),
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
        // The daemon detects AI CLI launches on a lone carriage return, like the GUI sends it.
        let mut p = InputParser::default();
        assert_eq!(p.feed(b"claude\r"), vec![fwd(b"claude"), fwd(b"\r")]);
        assert_eq!(p.feed(b"\r"), vec![fwd(b"\r")]);
    }

    #[test]
    fn prefix_commands_map_to_actions() {
        let mut p = InputParser::default();
        let cases: [(&[u8], Action); 10] = [
            (b"\x02d", Action::Detach),
            (b"\x02n", Action::SelectTab(1)),
            (b"\x02p", Action::SelectTab(-1)),
            (b"\x02o", Action::CyclePane),
            (b"\x02a", Action::NextAgent),
            (b"\x02w", Action::NextWaitingAgent),
            (b"\x02c", Action::NewTab),
            (
                b"\x02[",
                Action::Scroll {
                    delta: PAGE_LINES,
                    col: 0,
                    row: 0,
                },
            ),
            (
                b"\x02]",
                Action::Scroll {
                    delta: -PAGE_LINES,
                    col: 0,
                    row: 0,
                },
            ),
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
    fn unknown_prefix_command_is_dropped() {
        let mut p = InputParser::default();
        assert_eq!(p.feed(b"\x02zx"), vec![fwd(b"x")]);
    }

    #[test]
    fn mouse_wheel_becomes_scroll_at_the_touched_cell() {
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
            p.feed(b"\x1b[<65;1;1M"),
            vec![Action::Scroll {
                delta: -WHEEL_LINES,
                col: 0,
                row: 0
            }]
        );
    }

    #[test]
    fn mouse_clicks_are_not_typed_into_the_pane() {
        let mut p = InputParser::default();
        assert_eq!(p.feed(b"a\x1b[<0;3;4Mb\x1b[<0;3;4m"), vec![fwd(b"ab")]);
    }

    #[test]
    fn mouse_report_split_right_after_its_csi_is_reassembled() {
        let mut p = InputParser::default();
        assert_eq!(p.feed(b"x\x1b["), vec![fwd(b"x")]);
        assert_eq!(
            p.feed(b"<64;2;3M"),
            vec![Action::Scroll {
                delta: WHEEL_LINES,
                col: 1,
                row: 2
            }]
        );
    }

    #[test]
    fn held_csi_that_is_not_a_mouse_report_reaches_the_pane_whole() {
        let mut p = InputParser::default();
        assert_eq!(p.feed(b"\x1b["), vec![]);
        assert_eq!(p.feed(b"A"), vec![fwd(b"\x1b[A")]);
    }

    #[test]
    fn mouse_wheel_while_the_prefix_is_pending_scrolls_and_keeps_the_prefix() {
        let mut p = InputParser::default();
        assert_eq!(p.feed(b"\x02"), vec![]);
        assert_eq!(
            p.feed(b"\x1b[<64;2;3M"),
            vec![Action::Scroll {
                delta: WHEEL_LINES,
                col: 1,
                row: 2
            }]
        );
        assert!(p.prefix_pending());
        assert_eq!(p.feed(b"d"), vec![Action::Detach]);
    }

    #[test]
    fn mouse_report_split_after_the_prefix_is_not_typed() {
        let mut p = InputParser::default();
        assert_eq!(p.feed(b"\x02\x1b"), vec![]);
        assert_eq!(
            p.feed(b"[<65;1;1M"),
            vec![Action::Scroll {
                delta: -WHEEL_LINES,
                col: 0,
                row: 0
            }]
        );
    }

    #[test]
    fn mouse_report_split_across_reads_is_reassembled() {
        let mut p = InputParser::default();
        assert_eq!(p.feed(b"x\x1b[<64;2"), vec![fwd(b"x")]);
        assert_eq!(
            p.feed(b";3M"),
            vec![Action::Scroll {
                delta: WHEEL_LINES,
                col: 1,
                row: 2
            }]
        );
    }
}
