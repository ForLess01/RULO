//! `rulo mirror`: interactive terminal mirror of the running RULO daemon.
//!
//! Run it inside any terminal, typically an SSH/Mosh session from a phone (Moshi, Blink,
//! Termius...) or another computer. It mirrors the same tabs, splits, chats and agents as the
//! desktop app, with a tappable bottom bar, a searchable session/project picker, a quick agent
//! launcher, and optional side-by-side split viewing.

pub mod home;
pub mod inbox;
pub mod input;
pub mod layout;
mod osc;
pub mod overlay;
pub mod push;
pub mod render;
#[cfg(test)]
mod test_support;
#[cfg(unix)]
mod tty;
pub mod viewport;

use input::Action;
use layout::{PaneLayout, ScreenLayout};
use rulo_core::ipc::{ClientRequest, TermModifiers, WorkspaceView};
use rulo_core::workspace::SplitDirection;
use std::collections::HashMap;

pub const USAGE: &str = "\
Usage: rulo mirror [--list]

Mirror the running RULO daemon in this terminal (starting it if needed) and drive the same
tabs, splits, chats and agents as the desktop app. Built for SSH/Mosh from a phone:
  ssh -t you@your-mac rulo mirror

Options:
  -l, --list   Open straight into the interactive session/project picker
  -h, --help   Show this help

On a phone:
  It starts at a list of your sessions, the ones that need you first. Tap one to open it and
  \"‹ Sessions\" to come back; \"Next\" goes to another agent that waits, and \"⋯\" has the rest
  (copy, split, close, help, disconnect).

Touch & Mouse on wider screens:
  Tap the bottom bar to open the session picker (≡, waiting sessions first), jump to a
  waiting agent (!N), spawn a new agent/split (+), toggle Split View (⊞), switch tabs (◂ ▸)
  or open help (?).
  Tap any split pane to focus it; swipe/scroll to browse history.
  When the agent in front asks something, tap the answer (✕ Hide shows its own menu).

Keys (press Ctrl+B, then):
  s / Space   open session & project picker (filter, 1-9 jump, close); on a phone, the list
  + / l       open quick launcher (Shell, Claude, Agy, Codex, Gemini, OpenCode, Split)
  w           jump to next agent waiting for input
  n / p       next / previous tab
  1..9        jump directly to tab 1..9
  o           next pane in the tab
  a           next agent
  z           toggle Split View vs focused single pane
  b           show or hide the session list (terminals of 112 columns or more)
  % / \"       split right / split down
  c           new shell tab in the focused session's folder
  x           close focused pane (with confirmation)
  [ / ]       scroll back / forward
  y           copy the pane's text to this device's clipboard (needs OSC 52)
  ?           open shortcut & quick-action sheet
  d           detach (sessions keep running)
  Ctrl+B      send a literal Ctrl+B
";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Options {
    pub open_picker: bool,
}

pub fn parse_args(args: &[String]) -> Result<Option<Options>, String> {
    let mut opts = Options::default();
    for arg in args {
        match arg.as_str() {
            "-h" | "--help" => return Ok(None),
            "-l" | "--list" => opts.open_picker = true,
            other => return Err(format!("unknown argument {other:?}\n\n{USAGE}")),
        }
    }
    Ok(Some(opts))
}

/// Entry point for `rulo mirror [args]` (also invoked by the legacy `rulo attach` alias).
pub fn run(args: &[String]) -> Result<(), String> {
    let Some(opts) = parse_args(args)? else {
        print!("{USAGE}");
        return Ok(());
    };
    platform::run(opts)
}

/// How the desktop lists this mirror: the app, when it says which one it is, and where from.
fn device_name(var: impl Fn(&str) -> Option<String>) -> String {
    let var = |name| var(name).filter(|v| !v.trim().is_empty());
    let app = match var("MOSHI_CLIENT") {
        Some(_) => Some("Moshi".to_string()),
        None => var("LC_TERMINAL").or_else(|| var("TERM_PROGRAM")),
    };
    // "client-ip client-port server-ip server-port"; Mosh inherits it from its SSH login.
    let address = var("SSH_CONNECTION")
        .and_then(|c| c.split_whitespace().next().map(str::to_string))
        .map(|ip| ip.split('%').next().unwrap_or_default().to_string());
    match address {
        Some(ip) => format!("{} ({ip})", app.as_deref().unwrap_or("SSH")),
        None => format!("{} (this computer)", app.as_deref().unwrap_or("Terminal")),
    }
}

/// First row of `pane` on screen, to turn screen rows into pane rows.
fn pane_top(view: Option<&WorkspaceView>, pane: &PaneLayout) -> usize {
    view.and_then(|v| v.visible_panes.get(&pane.pane_id))
        .map_or(0, |snap| viewport::top_row(snap, pane.rect.h))
}

/// Maps a direct (non-overlay) action to daemon requests.
pub fn requests_for(
    action: &Action,
    view: Option<&WorkspaceView>,
    layout: &ScreenLayout,
    screen: (usize, usize),
) -> Vec<ClientRequest> {
    let focused = view.and_then(|v| v.focused_pane_id()).map(str::to_string);
    let req = match action {
        Action::Forward(bytes) => focused.map(|pane_id| ClientRequest::WriteBytes {
            pane_id,
            bytes: bytes.clone(),
        }),
        Action::Scroll { delta, col, row } => {
            if let Some(pane) = layout.pane_at(*col, *row) {
                Some(ClientRequest::ScrollLines {
                    pane_id: pane.pane_id.clone(),
                    delta: *delta,
                    col: col.saturating_sub(pane.rect.x),
                    row: row.saturating_sub(pane.rect.y) + pane_top(view, pane),
                    mods: TermModifiers::default(),
                })
            } else {
                focused.map(|pane_id| ClientRequest::ScrollLines {
                    pane_id,
                    delta: *delta,
                    col: *col,
                    row: *row,
                    mods: TermModifiers::default(),
                })
            }
        }
        Action::ScrollPane(delta) => layout
            .focused_pane()
            .map(|pane| ClientRequest::ScrollLines {
                pane_id: pane.pane_id.clone(),
                delta: *delta,
                col: 0,
                row: pane_top(view, pane),
                mods: TermModifiers::default(),
            }),
        Action::SelectTab(delta) => Some(ClientRequest::SelectTabRelative { delta: *delta }),
        Action::SelectTabIndex(idx) => {
            let count = view.map(|v| v.tabs.len()).unwrap_or(0);
            (*idx < count).then_some(ClientRequest::SelectTab { index: *idx })
        }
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
                setup: None,
            })
        }
        Action::SplitVertical => {
            let (cols, rows) = render::pane_size(screen.0, screen.1);
            Some(ClientRequest::SplitFocused {
                direction: SplitDirection::Vertical,
                agent: None,
                cols: (cols / 2).max(10),
                rows,
            })
        }
        Action::SplitHorizontal => {
            let (cols, rows) = render::pane_size(screen.0, screen.1);
            Some(ClientRequest::SplitFocused {
                direction: SplitDirection::Horizontal,
                agent: None,
                cols,
                rows: (rows / 2).max(4),
            })
        }
        Action::Detach
        | Action::ToggleHelp
        | Action::CopyPane
        | Action::OpenPicker
        | Action::OpenLauncher
        | Action::ToggleSplits
        | Action::ToggleSide
        | Action::ClosePane
        | Action::Click { .. } => None,
    };
    req.into_iter().collect()
}

/// Decides when each visible pane's size must be sent to the daemon: on first display, whenever
/// the visible layout or screen dimensions change, and after a transparent re-attach.
#[derive(Debug, Default)]
pub struct SizeRequests {
    sent: HashMap<String, (usize, usize)>,
    generation: u64,
}

impl SizeRequests {
    pub fn next(&mut self, generation: u64, layout: &ScreenLayout) -> Vec<ClientRequest> {
        if generation != self.generation {
            self.generation = generation;
            self.sent.clear();
        }
        let mut reqs = Vec::new();
        self.sent
            .retain(|id, _| layout.panes.iter().any(|p| p.pane_id == *id));
        for pane in &layout.panes {
            let size = (pane.rect.w.max(1), pane.rect.h.max(1));
            if self.sent.get(&pane.pane_id).copied() != Some(size) {
                self.sent.insert(pane.pane_id.clone(), size);
                reqs.push(ClientRequest::ResizePane {
                    pane_id: pane.pane_id.clone(),
                    cols: size.0,
                    rows: size.1,
                });
            }
        }
        reqs
    }
}

#[cfg(not(unix))]
mod platform {
    use crate::Options;

    pub fn run(_opts: Options) -> Result<(), String> {
        Err("rulo mirror is only available on macOS and Linux".into())
    }
}

#[cfg(unix)]
mod platform {
    use crate::home::{Home, SETTLE, is_phone};
    use crate::inbox::{Event, InboxReader, inbox_with_wake};
    use crate::input::{Action, InputParser, OverlayInput};
    use crate::layout::{ScreenLayout, SplitViewMode};
    use crate::overlay::{
        ActiveOverlay, BriefingCard, HELP_ENTRIES, Menu, OverlayEffect, OverlayHitAction,
        OverlayKey, PHONE_HELP_ENTRIES, QuickLauncher, SessionPicker, handle_click, handle_key,
        sync_with_view,
    };
    use crate::render::{
        ENTER_SEQUENCE, FrameLayout, LEAVE_SEQUENCE, Questions, Renderer, StatusBarAction,
        help_body_rows, launcher_body_rows, pane_size, picker_body_rows, question_of, scroll_list,
        sheet_rows,
    };
    use crate::{Options, SizeRequests, device_name, osc, requests_for, tty, viewport};
    use rulo_core::client::DaemonClient;
    use rulo_core::ipc::{
        ClientRequest, TermModifiers, TermMouseAction, TermMouseButton, WorkspaceView,
    };
    use rulo_core::supervise::Supervise;
    use rulo_core::workspace::SplitDirection;
    use std::io::{self, Write};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    /// Burst coalesce cap (~80 fps during continuous streaming); interactive typing & taps
    /// after any >=12ms pause render immediately with 0ms added delay.
    const BURST_FRAME_INTERVAL: Duration = Duration::from_millis(12);

    /// How long the bar says what just happened.
    const NOTICE_TIME: Duration = Duration::from_millis(1800);

    /// Nobody types this much between two reads: it was pasted.
    const PASTED_BYTES: usize = 16;

    enum Exit {
        Detached,
        CutOff,
        NoSessionsLeft,
    }

    pub fn run(opts: Options) -> Result<(), String> {
        if !tty::is_terminal() {
            return Err("needs an interactive terminal (over SSH: ssh -t host rulo mirror)".into());
        }
        let wake =
            tty::WakePipe::new().map_err(|e| format!("cannot create mirror wakeup pipe: {e}"))?;
        let _signals = wake.install_signals();
        let wake_for_inbox = Arc::clone(&wake);
        let (writer, reader) = inbox_with_wake(Some(Arc::new(move || wake_for_inbox.notify())));
        let cwd = std::env::current_dir().unwrap_or_else(|_| rulo_core::home_dir());
        let device = device_name(|var| std::env::var(var).ok());
        let on_message = Arc::new(move |msg| writer.push(msg));
        let client = DaemonClient::connect_or_spawn_remote(cwd, device, on_message)?;
        let raw = tty::RawMode::enable()
            .map_err(|e| format!("cannot switch the terminal to raw mode: {e}"))?;
        struct ScreenGuard;
        impl Drop for ScreenGuard {
            fn drop(&mut self) {
                let mut out = io::stdout();
                let _ = out.write_all(LEAVE_SEQUENCE.as_bytes());
                let _ = out.flush();
            }
        }
        let mut out = io::stdout().lock();
        let _ = out.write_all(ENTER_SEQUENCE.as_bytes());
        let _ = out.flush();
        let screen_guard = ScreenGuard;

        let result = event_loop(&client, &reader, &wake, &mut out, opts);

        drop(out);
        drop(screen_guard);
        drop(raw);
        drop(client);
        match result? {
            Exit::Detached => println!("[detached from RULO; sessions keep running]"),
            Exit::CutOff => println!("[disconnected from the RULO window; sessions keep running]"),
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
        wake: &tty::WakePipe,
        out: &mut impl Write,
        opts: Options,
    ) -> Result<Exit, String> {
        let mut parser = InputParser::default();
        let mut renderer = Renderer::default();
        let mut view: Option<WorkspaceView> = None;
        let mut sizes = SizeRequests::default();
        let mut split_mode = SplitViewMode::Auto;
        let mut active_overlay: Option<ActiveOverlay> = None;
        // The briefing on screen, and the last one that opened by itself.
        let mut open_briefing: Option<String> = None;
        let mut told_already: Option<(String, u64)> = None;
        let mut questions = Questions::default();
        let mut open_picker_on_first_view = opts.open_picker;
        let mut first_view = true;
        let mut untouched = true;
        // The card on screen, and since when: a double tap must not press what it opens.
        let mut card = (None, Instant::now());
        let mut frame_layout = FrameLayout::default();
        let mut screen = screen_size();
        let mut dirty = true;
        let mut notice_until: Option<Instant> = None;
        let mut last_frame = Instant::now() - BURST_FRAME_INTERVAL;
        let mut buf = [0u8; 8192];
        if is_phone(screen.0, screen.1) {
            renderer.home.open(None, Instant::now());
        }

        loop {
            let (_, pane_rows) = pane_size(screen.0, screen.1);
            let phone = is_phone(screen.0, screen.1);
            let mut layout = layout_for(view.as_ref(), &renderer, screen, split_mode);
            // What the panes share, for requests that need a size.
            let panes_screen = (screen.0 - layout.left, screen.1);

            let timeout_ms = if dirty {
                let elapsed = last_frame.elapsed();
                if elapsed >= BURST_FRAME_INTERVAL {
                    0
                } else {
                    (BURST_FRAME_INTERVAL - elapsed).as_millis().clamp(1, 12) as i32
                }
            } else {
                250
            };

            let stdin_ready = tty::poll_events(wake, timeout_ms)
                .map_err(|e| format!("terminal poll failed: {e}"))?;

            if tty::terminate_requested() {
                return Ok(Exit::Detached);
            }

            if stdin_ready {
                let n =
                    tty::read_stdin(&mut buf).map_err(|e| format!("terminal read failed: {e}"))?;
                if n == 0 {
                    return Ok(Exit::Detached);
                }

                let prefix_before = parser.prefix_pending();
                untouched = false;
                let mut actions = Vec::new();
                let mut typed = false;
                if active_overlay.is_some() || renderer.home.is_open() {
                    for ev in parser.feed_overlay(&buf[..n], phone) {
                        let at_home = active_overlay.is_none();
                        if at_home && !renderer.home.is_open() {
                            // What follows was typed for a list that is no longer there.
                            break;
                        }
                        let now = Instant::now();
                        let effect = match ev {
                            OverlayInput::Command(action) if renderer.home.is_open() => renderer
                                .home
                                .command(&action, view.as_ref(), &mut active_overlay),
                            OverlayInput::Command(action) => match action {
                                Action::Detach | Action::OpenPicker => OverlayEffect::Run(action),
                                _ => OverlayEffect::None,
                            },
                            // The second half of a double tap on what opened this card.
                            OverlayInput::Click { .. }
                                if phone && !at_home && now.duration_since(card.1) < SETTLE =>
                            {
                                OverlayEffect::None
                            }
                            // Pasted lines are a search at most, never a choice.
                            OverlayInput::Key(OverlayKey::Enter)
                                if at_home && n >= PASTED_BYTES =>
                            {
                                OverlayEffect::None
                            }
                            OverlayInput::Click { col, row } if row >= pane_rows => {
                                apply_status_bar_click(
                                    col,
                                    &frame_layout,
                                    &layout,
                                    view.as_ref(),
                                    client,
                                    &mut split_mode,
                                    &mut active_overlay,
                                    &mut questions,
                                    &mut renderer.home,
                                );
                                OverlayEffect::Redraw
                            }
                            OverlayInput::Key(key) if at_home => {
                                let home = &mut renderer.home;
                                home.key(key, view.as_ref(), &mut active_overlay, now)
                            }
                            OverlayInput::Click { col, row } if at_home => {
                                let hits = &frame_layout.overlay_hits;
                                match hits
                                    .iter()
                                    .find(|h| h.contains(col, row))
                                    .map(|h| &h.action)
                                {
                                    Some(OverlayHitAction::SelectSession(id)) => {
                                        renderer.home.tap(id, now)
                                    }
                                    Some(OverlayHitAction::ClearSearch) => {
                                        renderer.home.search(false);
                                        OverlayEffect::Redraw
                                    }
                                    _ => OverlayEffect::None,
                                }
                            }
                            OverlayInput::Scroll { delta, .. } if at_home => {
                                renderer.home.scroll(delta, view.as_ref(), pane_rows, now);
                                OverlayEffect::Redraw
                            }
                            OverlayInput::Key(key) => {
                                handle_key(&mut active_overlay, key, view.as_ref())
                            }
                            OverlayInput::Click { col, row } => handle_click(
                                &mut active_overlay,
                                &frame_layout.overlay_hits,
                                frame_layout.overlay_card,
                                col,
                                row,
                                view.as_ref(),
                            ),
                            OverlayInput::Scroll { delta, .. } => {
                                match active_overlay.as_mut() {
                                    Some(ActiveOverlay::Picker(picker)) => {
                                        if layout.left > 0 {
                                            let view = view.as_ref();
                                            scroll_list(picker, delta, view, pane_rows);
                                            continue;
                                        }
                                        let entries = picker.entries(view.as_ref());
                                        let rows = SessionPicker::rows(&entries, false);
                                        let body_rows = picker_body_rows(pane_rows, rows.len());
                                        picker.scroll_by(delta, rows.len(), body_rows);
                                    }
                                    Some(ActiveOverlay::Launcher(launcher)) => {
                                        let body_rows = if phone {
                                            sheet_rows(pane_rows, launcher.items().len())
                                        } else {
                                            launcher_body_rows(pane_rows)
                                        };
                                        launcher.scroll_by(delta, body_rows);
                                    }
                                    Some(ActiveOverlay::Help { scroll }) => {
                                        let (count, body_rows) = if phone {
                                            let count = PHONE_HELP_ENTRIES.len();
                                            (count, sheet_rows(pane_rows, count))
                                        } else {
                                            (HELP_ENTRIES.len(), help_body_rows(pane_rows))
                                        };
                                        scroll_rows(scroll, delta, count, body_rows);
                                    }
                                    Some(ActiveOverlay::Briefing(card)) => {
                                        let count = card.lines.len() + usize::from(phone);
                                        let body_rows = sheet_rows(pane_rows, count);
                                        scroll_rows(&mut card.scroll, delta, count, body_rows);
                                    }
                                    Some(ActiveOverlay::Menu(menu)) => {
                                        let count = menu.items.len();
                                        let body_rows = sheet_rows(pane_rows, count);
                                        scroll_rows(&mut menu.scroll, delta, count, body_rows);
                                    }
                                    _ => {}
                                }
                                OverlayEffect::Redraw
                            }
                        };
                        let home = &mut renderer.home;
                        match &effect {
                            OverlayEffect::Run(action) => actions.push(action.clone()),
                            OverlayEffect::FocusPane(id) if home.is_open() => {
                                home.wait_for(Some(id), view.as_ref(), now);
                            }
                            OverlayEffect::SpawnTab { .. } if home.is_open() => {
                                home.wait_for(None, view.as_ref(), now);
                            }
                            // The session that comes to the front is not one the user chose.
                            OverlayEffect::ClosePane(_) if phone && !home.is_open() => {
                                home.open(view.as_ref(), now);
                            }
                            _ => {}
                        }
                        if apply_overlay_effect(effect, view.as_ref(), panes_screen, client) {
                            return Ok(Exit::Detached);
                        }
                        settle_overlay(phone, &mut active_overlay, home, view.as_ref());
                    }
                    dirty = true;
                } else {
                    actions = parser.feed(&buf[..n]);
                    typed = true;
                }
                for action in actions {
                    if typed && renderer.home.is_open() {
                        // The rest was for the session that is no longer on screen.
                        break;
                    }
                    match action {
                        Action::Detach => return Ok(Exit::Detached),
                        Action::OpenPicker => {
                            active_overlay = Some(ActiveOverlay::Picker(SessionPicker::open_for(
                                view.as_ref(),
                            )));
                            dirty = true;
                        }
                        Action::OpenLauncher => {
                            active_overlay =
                                Some(ActiveOverlay::Launcher(QuickLauncher::default()));
                            dirty = true;
                        }
                        Action::CopyPane => {
                            let snap = view.as_ref().and_then(|v| {
                                v.focused_pane_id().and_then(|id| v.visible_panes.get(id))
                            });
                            let text = snap.map(viewport::text).unwrap_or_default();
                            renderer.notice = Some(copy_out(out, &text)?);
                            notice_until = Some(Instant::now() + NOTICE_TIME);
                            dirty = true;
                        }
                        Action::ToggleHelp => {
                            active_overlay = Some(ActiveOverlay::Help { scroll: 0 });
                            dirty = true;
                        }
                        Action::ToggleSplits => {
                            if !layout.is_split_active
                                && view
                                    .as_ref()
                                    .and_then(|v| v.active_tab())
                                    .is_some_and(|t| t.zoomed)
                            {
                                client.send(ClientRequest::ToggleZoom);
                            }
                            split_mode = split_mode.toggle(layout.is_split_active);
                            layout = layout_for(view.as_ref(), &renderer, screen, split_mode);
                            dirty = true;
                        }
                        Action::ToggleSide => {
                            renderer.side.hidden = !renderer.side.hidden;
                            layout = layout_for(view.as_ref(), &renderer, screen, split_mode);
                            dirty = true;
                        }
                        Action::Scroll { delta, col, .. } if col < layout.left => {
                            renderer.side.scroll(delta, view.as_ref(), pane_rows);
                            dirty = true;
                        }
                        Action::ClosePane => {
                            if let Some(s) = view.as_ref().and_then(|v| v.focused_session()) {
                                active_overlay = Some(ActiveOverlay::confirm_close(s));
                                dirty = true;
                            }
                        }
                        Action::Click { col, row } => {
                            if row >= pane_rows {
                                apply_status_bar_click(
                                    col,
                                    &frame_layout,
                                    &layout,
                                    view.as_ref(),
                                    client,
                                    &mut split_mode,
                                    &mut active_overlay,
                                    &mut questions,
                                    &mut renderer.home,
                                );
                                settle_overlay(
                                    phone,
                                    &mut active_overlay,
                                    &mut renderer.home,
                                    view.as_ref(),
                                );
                                layout = layout_for(view.as_ref(), &renderer, screen, split_mode);
                                dirty = true;
                            } else if col < layout.left {
                                let effect = handle_click(
                                    &mut active_overlay,
                                    &frame_layout.side_hits,
                                    None,
                                    col,
                                    row,
                                    view.as_ref(),
                                );
                                apply_overlay_effect(effect, view.as_ref(), panes_screen, client);
                                dirty = true;
                            } else if frame_layout.question_top.is_some_and(|top| row >= top) {
                                let hits = &frame_layout.question_hits;
                                if let Some(req) = questions.tap(hits, col, row, Instant::now()) {
                                    client.send(req);
                                }
                                dirty = true;
                            } else if let Some(pane) = layout.pane_at(col, row) {
                                if !pane.focused {
                                    client.send(ClientRequest::FocusPane {
                                        pane_id: pane.pane_id.clone(),
                                    });
                                } else if let Some(snap) = view
                                    .as_ref()
                                    .and_then(|v| v.visible_panes.get(&pane.pane_id))
                                    && snap.mouse_reporting()
                                {
                                    let local_col = col.saturating_sub(pane.rect.x);
                                    let local_row = row.saturating_sub(pane.rect.y)
                                        + viewport::top_row(snap, pane.rect.h);
                                    client.send(ClientRequest::MouseEvent {
                                        pane_id: pane.pane_id.clone(),
                                        button: TermMouseButton::Left,
                                        action: TermMouseAction::Press,
                                        col: local_col,
                                        row: local_row,
                                        mods: TermModifiers::default(),
                                    });
                                    client.send(ClientRequest::MouseEvent {
                                        pane_id: pane.pane_id.clone(),
                                        button: TermMouseButton::Left,
                                        action: TermMouseAction::Release,
                                        col: local_col,
                                        row: local_row,
                                        mods: TermModifiers::default(),
                                    });
                                }
                            }
                        }
                        other => {
                            // Pure remote commands (Forward, Scroll, SelectTab, etc.) do not
                            // mutate local state; wait for the daemon's real echo frame so we
                            // never burn our frame budget on a stale redraw.
                            for req in requests_for(&other, view.as_ref(), &layout, panes_screen) {
                                client.send(req);
                            }
                        }
                    }
                }
                settle_overlay(
                    phone,
                    &mut active_overlay,
                    &mut renderer.home,
                    view.as_ref(),
                );
                if parser.prefix_pending() != prefix_before {
                    dirty = true;
                }
            }

            match inbox.take() {
                Some(Event::State(mut next)) => {
                    let mut cache = view.take().map(|v| v.visible_panes).unwrap_or_default();
                    next.apply_delta_cache(&mut cache);
                    view = Some(*next);
                    sync_with_view(&mut active_overlay, view.as_ref());
                    let told = view.as_ref().and_then(BriefingCard::of);
                    if let Some(card) = told.filter(|_| !renderer.home.is_open())
                        && active_overlay.is_none()
                        && told_already.as_ref() != Some(&(card.pane_id.clone(), card.away_secs))
                    {
                        told_already = Some((card.pane_id.clone(), card.away_secs));
                        active_overlay = Some(ActiveOverlay::Briefing(card));
                    }
                    if std::mem::take(&mut first_view) && renderer.home.is_open() {
                        renderer.home.open(view.as_ref(), Instant::now());
                        open_picker_on_first_view = false;
                    }
                    if open_picker_on_first_view {
                        open_picker_on_first_view = false;
                        active_overlay = Some(ActiveOverlay::Picker(SessionPicker::open_for(
                            view.as_ref(),
                        )));
                    }
                    dirty = true;
                }
                Some(Event::Copied(text)) => {
                    renderer.notice = Some(copy_out(out, &text)?);
                    notice_until = Some(Instant::now() + NOTICE_TIME);
                    dirty = true;
                }
                Some(Event::Shutdown) => return Ok(Exit::NoSessionsLeft),
                Some(Event::CutOff) => return Ok(Exit::CutOff),
                Some(Event::Disconnected) => {
                    return Err("lost the connection to the RULO daemon".into());
                }
                None => {}
            }

            if let Some(err) = client.protocol_error() {
                return Err(err);
            }

            if notice_until.is_some_and(|until| Instant::now() >= until) {
                notice_until = None;
                renderer.notice = None;
                dirty = true;
            }

            let now_screen = screen_size();
            if now_screen != screen {
                screen = now_screen;
                let phone = is_phone(screen.0, screen.1);
                let home = &mut renderer.home;
                adapt_to_size(phone, untouched, &mut active_overlay, home, view.as_ref());
                dirty = true;
            }
            let showing = active_overlay.as_ref().map(std::mem::discriminant);
            if showing != card.0 {
                card = (showing, Instant::now());
            }
            dirty |= renderer.home.sync(view.as_ref(), Instant::now());
            let at_home = renderer.home.is_open();

            layout = layout_for(view.as_ref(), &renderer, screen, split_mode);

            // Looking at the list must not change the panes on the computer.
            if !at_home {
                for req in sizes.next(client.connection_generation(), &layout) {
                    client.send(req);
                }
            }

            let briefing = match &active_overlay {
                Some(ActiveOverlay::Briefing(card)) => Some(card.pane_id.clone()),
                _ => None,
            };
            if let Some(pane_id) = open_briefing.filter(|_| briefing.is_none()) {
                let ask = Supervise::DismissBriefing { pane_id };
                client.send(ClientRequest::Supervise(ask));
            }
            open_briefing = briefing;

            if dirty && last_frame.elapsed() >= BURST_FRAME_INTERVAL {
                // At home the answers are not on screen; they count as new when they show.
                let question = question_of(view.as_ref(), screen).filter(|_| !at_home);
                questions.sync(question, Instant::now());
                renderer.hidden_question = questions.hidden();
                let (frame, next_layout) = renderer.render(
                    view.as_ref(),
                    &layout,
                    screen.0,
                    screen.1,
                    parser.prefix_pending(),
                    &mut active_overlay,
                );
                frame_layout = next_layout;
                if !frame.is_empty() {
                    out.write_all(frame.as_bytes())
                        .and_then(|_| out.flush())
                        .map_err(|e| format!("terminal write failed: {e}"))?;
                    last_frame = Instant::now();
                }
                dirty = false;
            }
        }
    }

    /// Where the panes go, beside the session list when the screen has room for it.
    fn layout_for(
        view: Option<&WorkspaceView>,
        renderer: &Renderer,
        screen: (usize, usize),
        mode: SplitViewMode,
    ) -> ScreenLayout {
        let (cols, rows) = pane_size(screen.0, screen.1);
        let left = renderer.side.width(cols, rows);
        ScreenLayout::compute(view, cols - left, rows, mode).beside(left)
    }

    /// Scrolls a card of `count` rows that shows `visible` at once.
    fn scroll_rows(scroll: &mut usize, delta: i32, count: usize, visible: usize) {
        let by = delta.unsigned_abs() as usize;
        *scroll = if delta > 0 {
            scroll.saturating_sub(by)
        } else {
            (*scroll + by).min(count.saturating_sub(visible))
        };
    }

    /// Keeps the list of sessions on screen when the terminal becomes a phone or stops being
    /// one, for example when it turns.
    fn adapt_to_size(
        phone: bool,
        untouched: bool,
        overlay: &mut Option<ActiveOverlay>,
        home: &mut Home,
        view: Option<&WorkspaceView>,
    ) {
        if !phone {
            if matches!(overlay, Some(ActiveOverlay::Menu(_))) {
                *overlay = None;
            }
            if home.is_open() {
                // The list goes on as a card, and is home again if the screen shrinks.
                home.close();
                overlay.get_or_insert(ActiveOverlay::Picker(SessionPicker::open_for(view)));
            }
        } else if untouched && !home.is_open() {
            // Some connections learn the real size of the phone a moment later.
            home.open(view, Instant::now());
        }
        settle_overlay(phone, overlay, home, view);
    }

    /// On a phone the list of sessions is a place, not a card, and nothing is in front there
    /// to split.
    fn settle_overlay(
        phone: bool,
        overlay: &mut Option<ActiveOverlay>,
        home: &mut Home,
        view: Option<&WorkspaceView>,
    ) {
        if phone && matches!(overlay, Some(ActiveOverlay::Picker(_))) {
            *overlay = None;
            home.open(view, Instant::now());
        }
        if home.is_open()
            && let Some(ActiveOverlay::Launcher(launcher)) = overlay
        {
            launcher.splits = false;
        }
    }

    /// Sends `text` to the clipboard of this terminal and says how it went. Whether the
    /// terminal accepts it cannot be known, so the notice only says it was sent.
    fn copy_out(out: &mut impl Write, text: &str) -> Result<String, String> {
        let Some(sequence) = osc::copy(text) else {
            return Ok(if text.is_empty() {
                "Nothing to copy".into()
            } else {
                "Too long to copy".into()
            });
        };
        out.write_all(sequence.as_bytes())
            .and_then(|_| out.flush())
            .map_err(|e| format!("terminal write failed: {e}"))?;
        let lines = text.lines().count();
        Ok(match lines {
            1 => "Copy sent · 1 line".into(),
            _ => format!("Copy sent · {lines} lines"),
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_status_bar_click(
        col: usize,
        frame_layout: &FrameLayout,
        layout: &ScreenLayout,
        view: Option<&WorkspaceView>,
        client: &DaemonClient,
        split_mode: &mut SplitViewMode,
        active_overlay: &mut Option<ActiveOverlay>,
        questions: &mut Questions,
        home: &mut Home,
    ) {
        let Some(hit) = frame_layout.status_hits.iter().find(|h| h.contains(col)) else {
            return;
        };
        if home.just_opened(Instant::now()) {
            return;
        }
        match hit.action {
            StatusBarAction::OpenPicker => {
                if matches!(active_overlay, Some(ActiveOverlay::Picker(_))) {
                    *active_overlay = None;
                } else {
                    *active_overlay = Some(ActiveOverlay::Picker(SessionPicker::open_for(view)));
                }
            }
            StatusBarAction::PrevTab => {
                *active_overlay = None;
                client.send(ClientRequest::SelectTabRelative { delta: -1 });
            }
            StatusBarAction::NextTab => {
                *active_overlay = None;
                client.send(ClientRequest::SelectTabRelative { delta: 1 });
            }
            StatusBarAction::NextWaitingAgent => {
                *active_overlay = None;
                client.send(ClientRequest::FocusNextWaitingAgent);
            }
            StatusBarAction::OpenLauncher => {
                if matches!(active_overlay, Some(ActiveOverlay::Launcher(_))) {
                    *active_overlay = None;
                } else {
                    *active_overlay = Some(ActiveOverlay::Launcher(QuickLauncher::default()));
                }
            }
            StatusBarAction::ToggleSplits => {
                *active_overlay = None;
                if !layout.is_split_active
                    && view.and_then(|v| v.active_tab()).is_some_and(|t| t.zoomed)
                {
                    client.send(ClientRequest::ToggleZoom);
                }
                *split_mode = split_mode.toggle(layout.is_split_active);
            }
            StatusBarAction::ScrollToBottom => {
                *active_overlay = None;
                if let Some(pane_id) = view.and_then(|v| v.focused_pane_id()) {
                    client.send(ClientRequest::ScrollToBottom {
                        pane_id: pane_id.to_string(),
                    });
                }
            }
            StatusBarAction::ShowQuestion => {
                *active_overlay = None;
                questions.show();
            }
            StatusBarAction::Search => {
                *active_overlay = None;
                let on = !home.searching;
                home.search(on);
            }
            StatusBarAction::OpenMenu => {
                *active_overlay = match active_overlay {
                    Some(ActiveOverlay::Menu(_)) => None,
                    _ if home.is_open() => Some(ActiveOverlay::Menu(Menu::at_home())),
                    _ => Some(ActiveOverlay::Menu(Menu::in_session(layout))),
                };
            }
            StatusBarAction::ToggleHelp => {
                if matches!(active_overlay, Some(ActiveOverlay::Help { .. })) {
                    *active_overlay = None;
                } else {
                    *active_overlay = Some(ActiveOverlay::Help { scroll: 0 });
                }
            }
        }
    }

    /// Sends any daemon requests for an overlay effect; returns `true` when the user chose Detach.
    fn apply_overlay_effect(
        effect: OverlayEffect,
        view: Option<&WorkspaceView>,
        screen: (usize, usize),
        client: &DaemonClient,
    ) -> bool {
        match effect {
            OverlayEffect::None
            | OverlayEffect::Redraw
            | OverlayEffect::CloseOverlay
            | OverlayEffect::Run(_) => false,
            OverlayEffect::FocusPane(pane_id) => {
                client.send(ClientRequest::FocusPane { pane_id });
                false
            }
            OverlayEffect::SpawnTab { agent } => {
                let (cols, rows) = pane_size(screen.0, screen.1);
                client.send(ClientRequest::SpawnTab {
                    cwd: view
                        .and_then(|v| v.focused_session())
                        .map(|s| s.cwd.clone()),
                    agent,
                    cols,
                    rows,
                    setup: None,
                });
                false
            }
            OverlayEffect::SplitFocused { direction } => {
                let (cols, rows) = pane_size(screen.0, screen.1);
                let (c, r) = match direction {
                    SplitDirection::Vertical => ((cols / 2).max(10), rows),
                    SplitDirection::Horizontal => (cols, (rows / 2).max(4)),
                };
                client.send(ClientRequest::SplitFocused {
                    direction,
                    agent: None,
                    cols: c,
                    rows: r,
                });
                false
            }
            OverlayEffect::ClosePane(pane_id) => {
                client.send(ClientRequest::ClosePane { pane_id });
                false
            }
            OverlayEffect::Detach => true,
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::test_support::{snapshot, view_with};

        #[test]
        fn the_list_stays_on_screen_when_the_size_changes() {
            let view = view_with(snapshot(&["x"], 4));
            let mut home = Home::default();
            let picker = || Some(ActiveOverlay::Picker(SessionPicker::open_for(None)));
            let mut resize = |phone, untouched, overlay: &mut Option<ActiveOverlay>| {
                adapt_to_size(phone, untouched, overlay, &mut home, Some(&view));
                home.is_open()
            };
            let mut card = picker();
            assert!(resize(true, false, &mut card), "nobody draws that card");
            assert!(card.is_none());
            assert!(!resize(false, false, &mut card));
            assert!(matches!(card, Some(ActiveOverlay::Picker(_))));
            card = None;
            assert!(!resize(true, false, &mut card), "a session stays open");
            assert!(resize(true, true, &mut card), "the real size came late");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::SplitViewMode;
    use crate::test_support::{snapshot, view_with};
    use rulo_core::workspace::SplitNode;

    fn debug(reqs: Vec<ClientRequest>) -> Vec<String> {
        reqs.into_iter().map(|r| format!("{r:?}")).collect()
    }

    #[test]
    fn cli_args_support_list_and_help() {
        assert_eq!(parse_args(&[]), Ok(Some(Options { open_picker: false })));
        assert_eq!(
            parse_args(&["--list".into()]),
            Ok(Some(Options { open_picker: true }))
        );
        assert_eq!(
            parse_args(&["-l".into()]),
            Ok(Some(Options { open_picker: true }))
        );
        assert_eq!(parse_args(&["--help".into()]), Ok(None));
        let err = parse_args(&["--nope".into()]).unwrap_err();
        assert!(err.contains("Usage: rulo mirror"));
    }

    #[test]
    fn typing_and_navigation_requests_route_cleanly() {
        let view = view_with(snapshot(&["x"], 4));
        let layout = ScreenLayout::compute(Some(&view), 40, 19, SplitViewMode::Auto);
        assert_eq!(
            debug(requests_for(
                &Action::Forward(b"hi".to_vec()),
                Some(&view),
                &layout,
                (40, 20)
            )),
            vec![r#"WriteBytes { pane_id: "p1", bytes: [104, 105] }"#]
        );
        assert_eq!(
            debug(requests_for(
                &Action::SelectTabIndex(1),
                Some(&view),
                &layout,
                (40, 20)
            )),
            vec!["SelectTab { index: 1 }"]
        );
        assert!(
            requests_for(&Action::SelectTabIndex(9), Some(&view), &layout, (40, 20)).is_empty()
        );
    }

    #[test]
    fn scroll_keys_move_the_focused_pane_beside_the_list_too() {
        let view = view_with(snapshot(&["x"], 40));
        for left in [0, 32] {
            let layout =
                ScreenLayout::compute(Some(&view), 80, 20, SplitViewMode::Auto).beside(left);
            for (key, delta) in [(b"\x02[", 10), (b"\x02]", -10)] {
                let actions = crate::input::InputParser::default().feed(key);
                assert_eq!(actions, [Action::ScrollPane(delta)]);
                let reqs = debug(requests_for(&actions[0], Some(&view), &layout, (80, 21)));
                let wanted = format!(r#"ScrollLines {{ pane_id: "p1", delta: {delta}, col: 0"#);
                assert!(reqs.len() == 1 && reqs[0].starts_with(&wanted), "{reqs:?}");
            }
        }
    }

    #[test]
    fn scroll_targets_the_split_pane_under_the_pointer() {
        let mut view = view_with(snapshot(&["x"], 40));
        view.tabs[0].root = SplitNode::Split {
            direction: SplitDirection::Vertical,
            ratio: 0.5,
            first: Box::new(SplitNode::Leaf("p1".into())),
            second: Box::new(SplitNode::Leaf("p2".into())),
        };
        let layout = ScreenLayout::compute(Some(&view), 81, 20, SplitViewMode::Auto);
        let reqs = debug(requests_for(
            &Action::Scroll {
                delta: 3,
                col: 50,
                row: 5,
            },
            Some(&view),
            &layout,
            (81, 21),
        ));
        assert_eq!(reqs.len(), 1);
        assert!(
            reqs[0].starts_with(r#"ScrollLines { pane_id: "p2", delta: 3, col: 9, row: 5"#),
            "{reqs:?}"
        );
    }

    #[test]
    fn the_device_name_says_the_app_and_where_it_connects_from() {
        let name = |vars: &[(&str, &str)]| {
            let get = |k: &str| {
                let found = vars.iter().find(|(name, _)| *name == k);
                found.map(|(_, value)| value.to_string())
            };
            device_name(get)
        };
        let ssh = ("SSH_CONNECTION", "100.64.0.3 51234 100.64.0.1 22");
        assert_eq!(name(&[ssh, ("MOSHI_CLIENT", "1")]), "Moshi (100.64.0.3)");
        assert_eq!(name(&[ssh, ("MOSHI_CLIENT", "")]), "SSH (100.64.0.3)");
        assert_eq!(
            name(&[ssh, ("LC_TERMINAL", "iTerm2")]),
            "iTerm2 (100.64.0.3)"
        );
        assert_eq!(
            name(&[("SSH_CONNECTION", "fe80::1%en0 1 fe80::2%en0 22")]),
            "SSH (fe80::1)"
        );
        assert_eq!(
            name(&[("TERM_PROGRAM", "ghostty")]),
            "ghostty (this computer)"
        );
        assert_eq!(name(&[]), "Terminal (this computer)");
    }

    #[test]
    fn size_requests_tracks_every_visible_split_pane_and_resends_on_reattach() {
        let mut view = view_with(snapshot(&["x"], 40));
        view.tabs[0].root = SplitNode::Split {
            direction: SplitDirection::Vertical,
            ratio: 0.5,
            first: Box::new(SplitNode::Leaf("p1".into())),
            second: Box::new(SplitNode::Leaf("p2".into())),
        };
        let layout = ScreenLayout::compute(Some(&view), 81, 20, SplitViewMode::Auto);
        let mut sizes = SizeRequests::default();
        let first = sizes.next(0, &layout);
        assert_eq!(first.len(), 2);
        assert!(sizes.next(0, &layout).is_empty());
        let after_reattach = sizes.next(1, &layout);
        assert_eq!(after_reattach.len(), 2);
    }
}
