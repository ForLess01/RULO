//! `rulo attach`: a terminal client of the RULO daemon.
//!
//! Run it inside any terminal, typically an SSH session from a phone (Moshi, Blink,
//! Termius...). It attaches to the same daemon as the desktop app, so every tab, chat and
//! agent is there; the focused pane is shown full screen with a status line.

pub mod inbox;
pub mod input;
pub mod render;
#[cfg(test)]
mod test_support;
#[cfg(unix)]
mod tty;

use input::Action;
use rulo_core::ipc::{ClientRequest, TermModifiers, WorkspaceView};

pub const USAGE: &str = "\
Usage: rulo attach

Attach this terminal to the running RULO daemon (it is started if needed) and drive the
same tabs, chats and agents as the desktop app. Built for SSH sessions from a phone:
  ssh -t you@your-mac rulo attach

The focused pane fills the screen; the bottom line shows the tab, the agent and how many
agents are waiting for you. The pane size follows whichever device you typed on last.

Keys (press Ctrl+B, then):
  d        detach (sessions keep running)
  n / p    next / previous tab
  o        next pane in the tab
  a        next agent
  w        next agent waiting for input
  c        new tab in the focused session's folder
  [ / ]    scroll back / forward
  ?        show these keys in the status line
  Ctrl+B   send a literal Ctrl+B
Touch or wheel scrolling scrolls the pane.
";

/// Entry point for `rulo attach [args]`.
pub fn run(args: &[String]) -> Result<(), String> {
    if args.iter().any(|a| a == "-h" || a == "--help") {
        print!("{USAGE}");
        return Ok(());
    }
    if let Some(other) = args.first() {
        return Err(format!("unknown argument {other:?}\n\n{USAGE}"));
    }
    platform::run()
}

/// The daemon requests an input action turns into. `screen` is the terminal's
/// (columns, rows). Detach and help are handled by the client itself.
pub fn requests_for(
    action: &Action,
    view: Option<&WorkspaceView>,
    screen: (usize, usize),
) -> Vec<ClientRequest> {
    let focused = view.and_then(|v| v.focused_pane_id()).map(str::to_string);
    let req = match action {
        Action::Forward(bytes) => focused.map(|pane_id| ClientRequest::WriteBytes {
            pane_id,
            bytes: bytes.clone(),
        }),
        Action::Scroll { delta, col, row } => focused.map(|pane_id| ClientRequest::ScrollLines {
            pane_id,
            delta: *delta,
            col: *col,
            row: *row,
            mods: TermModifiers::default(),
        }),
        Action::SelectTab(delta) => Some(ClientRequest::SelectTabRelative { delta: *delta }),
        Action::CyclePane => Some(ClientRequest::CycleFocusInTab { delta: 1 }),
        Action::NextAgent => Some(ClientRequest::FocusNextAgent { delta: 1 }),
        Action::NextWaitingAgent => Some(ClientRequest::FocusNextWaitingAgent),
        Action::NewTab => {
            let (cols, rows) = render::pane_size(screen.0, screen.1);
            Some(ClientRequest::SpawnTab {
                cwd: view
                    .and_then(|v| v.focused_session())
                    .map(|s| s.cwd.clone()),
                agent: None,
                cols,
                rows,
            })
        }
        Action::Detach | Action::ToggleHelp => None,
    };
    req.into_iter().collect()
}

/// Decides when the focused pane's size must be sent to the daemon: on the first frame,
/// when focus or the screen size changes, and after a transparent re-attach (the new
/// connection starts with no remembered sizes).
#[derive(Debug, Default)]
pub struct SizeRequests {
    sent: Option<(String, (usize, usize))>,
    generation: u64,
}

impl SizeRequests {
    pub fn next(
        &mut self,
        generation: u64,
        view: Option<&WorkspaceView>,
        screen: (usize, usize),
    ) -> Option<ClientRequest> {
        if generation != self.generation {
            self.generation = generation;
            self.sent = None;
        }
        let pane_id = view?.focused_pane_id()?;
        let size = render::pane_size(screen.0, screen.1);
        if self.sent.as_ref().map(|(p, s)| (p.as_str(), *s)) == Some((pane_id, size)) {
            return None;
        }
        self.sent = Some((pane_id.to_string(), size));
        Some(ClientRequest::ResizePane {
            pane_id: pane_id.to_string(),
            cols: size.0,
            rows: size.1,
        })
    }
}

#[cfg(not(unix))]
mod platform {
    pub fn run() -> Result<(), String> {
        Err("rulo attach is only available on macOS and Linux".into())
    }
}

#[cfg(unix)]
mod platform {
    use crate::inbox::{Event, InboxReader, inbox};
    use crate::input::{Action, InputParser};
    use crate::render::{ENTER_SEQUENCE, LEAVE_SEQUENCE, Overlay, Renderer};
    use crate::{SizeRequests, requests_for, tty};
    use rulo_core::client::DaemonClient;
    use rulo_core::ipc::WorkspaceView;
    use std::io::{self, Write};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    /// At most ~30 redraws per second: plenty on a phone, light on a mobile link.
    const FRAME_INTERVAL: Duration = Duration::from_millis(33);
    const HELP_DURATION: Duration = Duration::from_secs(6);

    enum Exit {
        Detached,
        NoSessionsLeft,
    }

    pub fn run() -> Result<(), String> {
        if !tty::is_terminal() {
            return Err("needs an interactive terminal (over SSH: ssh -t host rulo attach)".into());
        }
        let (writer, reader) = inbox();
        let cwd = std::env::current_dir().unwrap_or_else(|_| rulo_core::home_dir());
        let client =
            DaemonClient::connect_or_spawn_remote(cwd, Arc::new(move |msg| writer.push(msg)))?;
        let raw = tty::RawMode::enable()
            .map_err(|e| format!("cannot switch the terminal to raw mode: {e}"))?;
        let mut out = io::stdout().lock();
        let _ = out.write_all(ENTER_SEQUENCE.as_bytes());
        let _ = out.flush();

        let result = event_loop(&client, &reader, &mut out);

        let _ = out.write_all(LEAVE_SEQUENCE.as_bytes());
        let _ = out.flush();
        drop(raw);
        drop(out);
        drop(client);
        match result? {
            Exit::Detached => println!("[detached from RULO; sessions keep running]"),
            Exit::NoSessionsLeft => println!("[RULO has no sessions left]"),
        }
        Ok(())
    }

    fn screen_size() -> (usize, usize) {
        tty::size().unwrap_or((80, 24))
    }

    fn event_loop(
        client: &DaemonClient,
        inbox: &InboxReader,
        out: &mut impl Write,
    ) -> Result<Exit, String> {
        let mut parser = InputParser::default();
        let mut renderer = Renderer::default();
        let mut view: Option<WorkspaceView> = None;
        let mut sizes = SizeRequests::default();
        let mut help_until: Option<Instant> = None;
        let mut screen = screen_size();
        let mut dirty = true;
        let mut last_frame = Instant::now() - FRAME_INTERVAL;
        let mut buf = [0u8; 8192];

        loop {
            if tty::stdin_ready(10).map_err(|e| format!("terminal read failed: {e}"))? {
                let n =
                    tty::read_stdin(&mut buf).map_err(|e| format!("terminal read failed: {e}"))?;
                if n == 0 {
                    return Ok(Exit::Detached);
                }
                for action in parser.feed(&buf[..n]) {
                    match action {
                        Action::Detach => return Ok(Exit::Detached),
                        Action::ToggleHelp => {
                            help_until = match help_until {
                                Some(_) => None,
                                None => Some(Instant::now() + HELP_DURATION),
                            };
                        }
                        other => {
                            for req in requests_for(&other, view.as_ref(), screen) {
                                client.send(req);
                            }
                        }
                    }
                }
                dirty = true;
            }

            match inbox.take() {
                Some(Event::State(mut next)) => {
                    // Delta frames only carry panes whose content changed.
                    let mut cache = view.take().map(|v| v.visible_panes).unwrap_or_default();
                    next.apply_delta_cache(&mut cache);
                    view = Some(*next);
                    dirty = true;
                }
                Some(Event::Shutdown) => return Ok(Exit::NoSessionsLeft),
                Some(Event::Disconnected) => {
                    return Err("lost the connection to the RULO daemon".into());
                }
                None => {}
            }

            if let Some(err) = client.protocol_error() {
                return Err(err);
            }
            if help_until.is_some_and(|t| Instant::now() >= t) {
                help_until = None;
                dirty = true;
            }
            let now_screen = screen_size();
            if now_screen != screen {
                screen = now_screen;
                dirty = true;
            }

            // Ask for the focused pane at this screen's size; the daemon applies it while
            // this device is the one being used and remembers it otherwise.
            if let Some(req) = sizes.next(client.connection_generation(), view.as_ref(), screen) {
                client.send(req);
            }

            if dirty && last_frame.elapsed() >= FRAME_INTERVAL {
                let overlay = Overlay {
                    prefix_pending: parser.prefix_pending(),
                    show_help: help_until.is_some(),
                };
                let frame = renderer.render(view.as_ref(), screen.0, screen.1, overlay);
                out.write_all(frame.as_bytes())
                    .and_then(|_| out.flush())
                    .map_err(|e| format!("terminal write failed: {e}"))?;
                dirty = false;
                last_frame = Instant::now();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{snapshot, view_with};

    fn debug(reqs: Vec<ClientRequest>) -> Vec<String> {
        reqs.into_iter().map(|r| format!("{r:?}")).collect()
    }

    #[test]
    fn typing_goes_to_the_focused_pane() {
        let view = view_with(snapshot(&["x"], 4));
        let reqs = requests_for(&Action::Forward(b"hi".to_vec()), Some(&view), (40, 20));
        assert_eq!(
            debug(reqs),
            vec![r#"WriteBytes { pane_id: "p1", bytes: [104, 105] }"#]
        );
    }

    #[test]
    fn nothing_is_sent_before_the_first_state() {
        assert!(requests_for(&Action::Forward(b"hi".to_vec()), None, (40, 20)).is_empty());
    }

    #[test]
    fn scrolling_targets_the_focused_pane_at_the_touched_cell() {
        let view = view_with(snapshot(&["x"], 4));
        let action = Action::Scroll {
            delta: 3,
            col: 2,
            row: 5,
        };
        let reqs = debug(requests_for(&action, Some(&view), (40, 20)));
        assert_eq!(reqs.len(), 1);
        assert!(
            reqs[0].starts_with(r#"ScrollLines { pane_id: "p1", delta: 3, col: 2, row: 5"#),
            "{reqs:?}"
        );
    }

    #[test]
    fn navigation_maps_to_workspace_commands() {
        let view = view_with(snapshot(&["x"], 4));
        let cases = [
            (Action::SelectTab(-1), "SelectTabRelative { delta: -1 }"),
            (Action::CyclePane, "CycleFocusInTab { delta: 1 }"),
            (Action::NextAgent, "FocusNextAgent { delta: 1 }"),
            (Action::NextWaitingAgent, "FocusNextWaitingAgent"),
        ];
        for (action, expected) in cases {
            assert_eq!(
                debug(requests_for(&action, Some(&view), (40, 20))),
                vec![expected.to_string()]
            );
        }
    }

    #[test]
    fn new_tab_opens_in_the_focused_folder_at_the_phone_size() {
        let view = view_with(snapshot(&["x"], 4));
        assert_eq!(
            debug(requests_for(&Action::NewTab, Some(&view), (45, 30))),
            vec![r#"SpawnTab { cwd: Some("/tmp"), agent: None, cols: 45, rows: 29 }"#]
        );
    }

    #[test]
    fn detach_and_help_stay_local() {
        let view = view_with(snapshot(&["x"], 4));
        assert!(requests_for(&Action::Detach, Some(&view), (40, 20)).is_empty());
        assert!(requests_for(&Action::ToggleHelp, Some(&view), (40, 20)).is_empty());
    }

    fn resize_of(req: Option<ClientRequest>) -> Option<(String, usize, usize)> {
        match req? {
            ClientRequest::ResizePane {
                pane_id,
                cols,
                rows,
            } => Some((pane_id, cols, rows)),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn pane_size_is_sent_once_per_pane_and_screen_size() {
        let view = view_with(snapshot(&["x"], 4));
        let mut sizes = SizeRequests::default();
        assert_eq!(
            resize_of(sizes.next(0, Some(&view), (45, 30))),
            Some(("p1".into(), 45, 29))
        );
        assert!(sizes.next(0, Some(&view), (45, 30)).is_none());
        // The phone rotates: the new size goes out.
        assert_eq!(
            resize_of(sizes.next(0, Some(&view), (90, 20))),
            Some(("p1".into(), 90, 19))
        );
        assert!(sizes.next(0, None, (90, 20)).is_none());
    }

    #[test]
    fn pane_size_is_sent_again_after_a_reattach() {
        let view = view_with(snapshot(&["x"], 4));
        let mut sizes = SizeRequests::default();
        sizes.next(0, Some(&view), (45, 30));
        assert!(sizes.next(0, Some(&view), (45, 30)).is_none());
        assert_eq!(
            resize_of(sizes.next(1, Some(&view), (45, 30))),
            Some(("p1".into(), 45, 29))
        );
    }

    #[test]
    fn focusing_another_pane_sends_its_size() {
        let mut view = view_with(snapshot(&["x"], 4));
        let mut sizes = SizeRequests::default();
        sizes.next(0, Some(&view), (45, 30));
        view.active_tab = 1;
        assert_eq!(
            resize_of(sizes.next(0, Some(&view), (45, 30))),
            Some(("p2".into(), 45, 29))
        );
    }

    #[test]
    fn help_and_unknown_arguments() {
        assert!(run(&["--help".to_string()]).is_ok());
        let err = run(&["--bogus".to_string()]).unwrap_err();
        assert!(err.starts_with("unknown argument \"--bogus\""), "{err}");
        assert!(err.contains("Usage: rulo attach"));
    }
}
