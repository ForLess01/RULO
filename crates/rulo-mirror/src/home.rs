//! Home of the mirror on a phone: every session, full screen, the ones that need the user first.
//!
//! It is a place, not a dialog: cards such as the launcher open over it and closing them comes
//! back here. While it shows, the mirror asks for no pane size, so looking at the list never
//! changes the panes on the computer.

use crate::input::Action;
use crate::overlay::{
    ActiveOverlay, OverlayEffect, OverlayKey, PickerRow, QuickLauncher, SessionPicker,
    matches_filter,
};
use crate::render::PHONE_COLS;
use rulo_agents::AgentStatus;
use rulo_core::ipc::{SessionView, WorkspaceView};
use std::time::{Duration, Instant};

/// A phone on its side: wide, but with very few rows.
const LANDSCAPE_COLS: usize = 112;
const LANDSCAPE_ROWS: usize = 22;

/// Rows do not change place this long after the last touch.
const TOUCH_HOLD: Duration = Duration::from_secs(1);
/// Taps are ignored this long after rows changed place: they were meant for what was there.
pub const SETTLE: Duration = Duration::from_millis(400);
/// How long to wait for the daemon to bring a session to the front.
const OPENING_LIMIT: Duration = Duration::from_secs(3);

/// Whether a screen of this size gets the phone navigation.
pub fn is_phone(cols: usize, rows: usize) -> bool {
    cols < PHONE_COLS || (cols < LANDSCAPE_COLS && rows < LANDSCAPE_ROWS)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Group {
    NeedsYou,
    Working,
    Others,
}

impl Group {
    fn of(status: AgentStatus) -> Self {
        if status.is_waiting() {
            Self::NeedsYou
        } else if status.is_working() {
            Self::Working
        } else {
            Self::Others
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::NeedsYou => "Needs you",
            Self::Working => "Working",
            Self::Others => "Others",
        }
    }
}

/// A session the user asked for, until the daemon brings it to the front.
#[derive(Debug)]
struct Opening {
    /// The session in front when the user asked.
    from: Option<String>,
    /// The one asked for, or `None` for one that is being created.
    to: Option<String>,
    since: Instant,
}

#[derive(Debug, Default)]
pub struct Home {
    open: bool,
    /// The search field shows, even with nothing typed yet.
    pub searching: bool,
    /// Search text, selection and scroll.
    pub list: SessionPicker,
    order: Vec<(String, Group)>,
    /// What was listed last time, to notice when rows change place.
    shown: Vec<(String, Group)>,
    opened_at: Option<Instant>,
    moved_at: Option<Instant>,
    touched_at: Option<Instant>,
    opening: Option<Opening>,
}

/// Header, and the row that says how many sessions are below.
pub fn body_rows(pane_rows: usize) -> usize {
    pane_rows.saturating_sub(2).max(1)
}

impl Home {
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn open(&mut self, view: Option<&WorkspaceView>, now: Instant) {
        *self = Self {
            open: true,
            opened_at: Some(now),
            moved_at: Some(now),
            ..Self::default()
        };
        // The top of the list is what matters, not where the user was.
        self.list.follow_selection = false;
        self.arrange(view);
        self.shown = self.listed(view);
        self.select(view.and_then(|v| v.focused_pane_id()));
    }

    pub fn close(&mut self) {
        self.open = false;
        self.opening = None;
    }

    /// Whether a tap on the bar may be the second half of the one that opened this screen.
    pub fn just_opened(&self, now: Instant) -> bool {
        self.open
            && self
                .opened_at
                .is_some_and(|at| now.duration_since(at) < SETTLE)
    }

    /// Follows the workspace. Returns whether the screen has to be drawn again.
    pub fn sync(&mut self, view: Option<&WorkspaceView>, now: Instant) -> bool {
        if !self.open {
            return false;
        }
        if let Some(opening) = &self.opening {
            let front = view.and_then(|v| v.focused_pane_id());
            let arrived = match &opening.to {
                Some(to) => front == Some(to),
                None => front.is_some() && front != opening.from.as_deref(),
            };
            if arrived {
                self.close();
                return true;
            }
            if now.duration_since(opening.since) >= OPENING_LIMIT {
                self.opening = None;
            }
        }

        let selected = self.selected_id();
        let held = self
            .touched_at
            .is_some_and(|at| now.duration_since(at) < TOUCH_HOLD);
        let gone = self
            .order
            .iter()
            .any(|(id, _)| live(view).all(|s| s.pane_id != *id));
        if !held || gone {
            self.arrange(view);
        }
        let listed = self.listed(view);
        if listed == self.shown {
            return false;
        }
        self.shown = listed;
        self.moved_at = Some(now);
        self.select(selected.as_deref());
        true
    }

    fn arrange(&mut self, view: Option<&WorkspaceView>) {
        self.order = live(view)
            .map(|s| (s.pane_id.clone(), Group::of(s.status)))
            .collect();
        self.order.sort_by_key(|(_, group)| *group);
    }

    fn select(&mut self, pane_id: Option<&str>) {
        self.list.selected = self
            .shown
            .iter()
            .position(|(id, _)| Some(id.as_str()) == pane_id)
            .unwrap_or(0);
    }

    fn selected_id(&self) -> Option<String> {
        let (id, _) = self.shown.get(self.list.selected)?;
        Some(id.clone())
    }

    fn listed(&self, view: Option<&WorkspaceView>) -> Vec<(String, Group)> {
        let entries = self.entries(view);
        entries
            .iter()
            .map(|(s, group)| (s.pane_id.clone(), *group))
            .collect()
    }

    /// The sessions that match the search, in the order they are listed.
    pub fn entries<'a>(&self, view: Option<&'a WorkspaceView>) -> Vec<(&'a SessionView, Group)> {
        let needle = self.list.filter.trim().to_ascii_lowercase();
        self.order
            .iter()
            .filter_map(|(id, group)| Some((live(view).find(|s| s.pane_id == *id)?, *group)))
            .filter(|(s, _)| needle.is_empty() || matches_filter(s, &needle))
            .collect()
    }

    /// Visual rows of `entries`: a title for each group and two rows for each session, or
    /// three when they all fit in `body` that way.
    pub fn rows(entries: &[(&SessionView, Group)], body: usize) -> Vec<PickerRow> {
        let groups = entries.chunk_by(|a, b| a.1 == b.1).count();
        let roomy = groups + entries.len() * 3 <= body;
        let mut rows = Vec::new();
        let mut entry_idx = 0;
        for group in entries.chunk_by(|a, b| a.1 == b.1) {
            rows.push(PickerRow::Header {
                title: group[0].1.title().into(),
                count: group.len(),
            });
            for _ in group {
                rows.push(PickerRow::Session {
                    entry_idx,
                    number: entry_idx + 1,
                });
                rows.push(PickerRow::Detail { entry_idx });
                if roomy {
                    rows.push(PickerRow::Space { entry_idx });
                }
                entry_idx += 1;
            }
        }
        rows
    }

    pub fn scroll(
        &mut self,
        delta: i32,
        view: Option<&WorkspaceView>,
        pane_rows: usize,
        now: Instant,
    ) {
        self.touched_at = Some(now);
        let body = body_rows(pane_rows);
        let rows = Self::rows(&self.entries(view), body).len();
        self.list.scroll_by(delta, rows, body);
    }

    /// What a tap on the row of `pane_id` does.
    pub fn tap(&mut self, pane_id: &str, now: Instant) -> OverlayEffect {
        self.touched_at = Some(now);
        let settling = self
            .moved_at
            .is_some_and(|at| now.duration_since(at) < SETTLE);
        if settling {
            return OverlayEffect::None;
        }
        let at = self.shown.iter().position(|(id, _)| id == pane_id);
        self.list.selected = at.unwrap_or(self.list.selected);
        OverlayEffect::FocusPane(pane_id.into())
    }

    pub fn search(&mut self, on: bool) {
        self.searching = on;
        self.list.filter.clear();
        self.list.scroll = 0;
        self.list.follow_selection = false;
    }

    /// Stays on screen until the session is in front: the panes behind are still the old ones,
    /// and showing them would also ask for their size.
    pub fn wait_for(&mut self, to: Option<&str>, view: Option<&WorkspaceView>, now: Instant) {
        self.opening = Some(Opening {
            from: view.and_then(|v| v.focused_pane_id()).map(str::to_owned),
            to: to.map(str::to_owned),
            since: now,
        });
    }

    /// A key typed at home. Cards it opens go into `overlay`.
    pub fn key(
        &mut self,
        key: OverlayKey,
        view: Option<&WorkspaceView>,
        overlay: &mut Option<ActiveOverlay>,
        now: Instant,
    ) -> OverlayEffect {
        self.touched_at = Some(now);
        let entries = self.entries(view);
        if self.list.navigate(&key, entries.len()) {
            return OverlayEffect::Redraw;
        }
        let selected = entries.get(self.list.selected).map(|(s, _)| *s);
        match key {
            OverlayKey::Esc | OverlayKey::CtrlC => {
                if self.searching || !self.list.filter.is_empty() {
                    self.search(false);
                } else if view.is_some() {
                    self.close();
                }
            }
            OverlayKey::Enter => {
                if let Some(s) = selected {
                    return OverlayEffect::FocusPane(s.pane_id.clone());
                }
            }
            OverlayKey::CtrlW => *overlay = selected.map(ActiveOverlay::confirm_close),
            OverlayKey::CtrlD => return OverlayEffect::Detach,
            OverlayKey::Char('+') if self.list.filter.is_empty() => {
                *overlay = Some(ActiveOverlay::Launcher(QuickLauncher::default()));
            }
            OverlayKey::Char('?') if self.list.filter.is_empty() => {
                *overlay = Some(ActiveOverlay::Help { scroll: 0 });
            }
            OverlayKey::Char(ch) if !ch.is_control() => {
                self.searching = true;
                self.list.type_char(ch);
            }
            _ => return OverlayEffect::None,
        }
        OverlayEffect::Redraw
    }

    /// A `Ctrl+B` command at home, which is also what the swipes of the phone app send.
    pub fn command(
        &mut self,
        action: &Action,
        view: Option<&WorkspaceView>,
        overlay: &mut Option<ActiveOverlay>,
    ) -> OverlayEffect {
        match action {
            Action::Detach => return OverlayEffect::Detach,
            Action::OpenPicker => *overlay = None,
            Action::OpenLauncher | Action::NewTab => {
                *overlay = Some(ActiveOverlay::Launcher(QuickLauncher::default()));
            }
            Action::ToggleHelp => *overlay = Some(ActiveOverlay::Help { scroll: 0 }),
            Action::NextWaitingAgent => {
                let waiting = live(view).find(|s| s.status.is_waiting());
                if let Some(s) = waiting {
                    *overlay = None;
                    return OverlayEffect::FocusPane(s.pane_id.clone());
                }
            }
            // The rest needs a session in front.
            _ => return OverlayEffect::None,
        }
        OverlayEffect::Redraw
    }
}

fn live(view: Option<&WorkspaceView>) -> impl Iterator<Item = &SessionView> {
    view.into_iter()
        .flat_map(|v| v.sessions.iter())
        .filter(|s| !s.archived)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{session, snapshot, view_with};
    use rulo_agents::AgentKind;

    const TICK: Duration = Duration::from_millis(500);

    fn view(statuses: &[AgentStatus]) -> WorkspaceView {
        let mut view = view_with(snapshot(&["x"], 46));
        view.sessions = statuses
            .iter()
            .enumerate()
            .map(|(i, status)| session(&format!("p{}", i + 1), AgentKind::Claude, *status))
            .collect();
        view
    }

    fn opened(view: &WorkspaceView, now: Instant) -> Home {
        let mut home = Home::default();
        home.open(Some(view), now);
        home
    }

    fn listed(home: &Home, view: &WorkspaceView) -> Vec<String> {
        let listed = home.listed(Some(view)).into_iter();
        listed.map(|(id, _)| id).collect()
    }

    #[test]
    fn a_phone_is_narrow_or_lies_on_its_side() {
        assert!(is_phone(46, 40) && is_phone(59, 60) && is_phone(100, 16));
        assert!(!is_phone(80, 24) && !is_phone(60, 40));
        // There the list stays beside the panes.
        assert!(!is_phone(112, 16));
    }

    #[test]
    fn who_needs_you_comes_first_then_who_works() {
        use AgentStatus::*;
        let mut view = view(&[Idle, Working, Done, Blocked, RateLimited]);
        view.sessions
            .push(session("old", AgentKind::Claude, Blocked));
        view.sessions[5].archived = true;
        let home = opened(&view, Instant::now());
        assert_eq!(listed(&home, &view), ["p4", "p5", "p2", "p1", "p3"]);
        let titles: Vec<_> = Home::rows(&home.entries(Some(&view)), 10)
            .into_iter()
            .filter_map(|row| match row {
                PickerRow::Header { title, count } => Some((title, count)),
                _ => None,
            })
            .collect();
        let title = |text: &str, count| (text.to_string(), count);
        assert_eq!(
            titles,
            [
                title("Needs you", 2),
                title("Working", 1),
                title("Others", 2)
            ]
        );
        assert_eq!(home.list.scroll, 0);
    }

    #[test]
    fn rows_keep_their_place_under_the_finger() {
        use AgentStatus::*;
        let mut view = view(&[Working, Working]);
        let start = Instant::now();
        let mut home = opened(&view, start);
        home.scroll(-1, Some(&view), 30, start + TICK);

        view.sessions[1].status = Blocked;
        assert!(!home.sync(Some(&view), start + TICK));
        assert_eq!(listed(&home, &view), ["p1", "p2"]);

        // Once the finger is gone the one that waits goes first.
        let later = start + TICK * 4;
        assert!(home.sync(Some(&view), later));
        assert_eq!(listed(&home, &view), ["p2", "p1"]);
        // A tap that was on its way was meant for another row.
        assert_eq!(home.tap("p2", later), OverlayEffect::None);
        assert_eq!(
            home.tap("p2", later + TICK),
            OverlayEffect::FocusPane("p2".into())
        );
    }

    #[test]
    fn a_new_group_title_also_moves_the_rows() {
        use AgentStatus::*;
        let mut view = view(&[Working, Working]);
        let start = Instant::now();
        let mut home = opened(&view, start);
        view.sessions[1].status = Done;
        assert!(home.sync(Some(&view), start + TICK));
        assert_eq!(home.tap("p2", start + TICK), OverlayEffect::None);
    }

    #[test]
    fn rows_are_taller_only_when_everything_fits() {
        let view = view(&[AgentStatus::Working, AgentStatus::Blocked]);
        let home = opened(&view, Instant::now());
        let rows = |body| Home::rows(&home.entries(Some(&view)), body).len();
        assert_eq!((rows(7), rows(8)), (6, 8));
    }

    #[test]
    fn a_session_that_ends_leaves_the_list_at_once() {
        use AgentStatus::*;
        let mut view = view(&[Working, Working]);
        let start = Instant::now();
        let mut home = opened(&view, start);
        home.scroll(-1, Some(&view), 30, start + TICK);
        view.sessions.remove(0);
        assert!(home.sync(Some(&view), start + TICK));
        assert_eq!(home.tap("p2", start + TICK), OverlayEffect::None);
    }

    #[test]
    fn home_stays_until_the_session_is_in_front() {
        let mut view = view(&[AgentStatus::Working, AgentStatus::Idle]);
        let start = Instant::now();
        let mut home = opened(&view, start);
        home.wait_for(Some("p2"), Some(&view), start);
        home.sync(Some(&view), start);
        assert!(home.is_open(), "the old session would show and be resized");
        view.active_tab = 1;
        assert!(home.sync(Some(&view), start));
        assert!(!home.is_open());

        // The one already in front opens at once, and one being created when it appears.
        home.open(Some(&view), start);
        home.wait_for(Some("p2"), Some(&view), start);
        home.sync(Some(&view), start);
        assert!(!home.is_open());
        home.open(Some(&view), start);
        home.wait_for(None, Some(&view), start);
        home.sync(Some(&view), start);
        assert!(home.is_open());

        // Much later the change comes from the computer, and must not take the user away.
        home.sync(Some(&view), start + OPENING_LIMIT);
        view.active_tab = 0;
        home.sync(Some(&view), start + OPENING_LIMIT);
        assert!(home.is_open());
    }

    #[test]
    fn typing_searches_and_escape_steps_back() {
        let mut view = view(&[AgentStatus::Working, AgentStatus::Idle]);
        view.sessions[1].project = "storefront".into();
        let now = Instant::now();
        let mut home = opened(&view, now);
        let mut overlay = None;
        for ch in "store1".chars() {
            home.key(OverlayKey::Char(ch), Some(&view), &mut overlay, now);
        }
        assert_eq!(home.list.filter, "store1", "digits are text, not jumps");
        home.key(OverlayKey::Backspace, Some(&view), &mut overlay, now);
        assert_eq!(listed(&home, &view), ["p2"]);
        assert_eq!(
            home.key(OverlayKey::Enter, Some(&view), &mut overlay, now),
            OverlayEffect::FocusPane("p2".into())
        );
        home.key(OverlayKey::Esc, Some(&view), &mut overlay, now);
        assert!(home.is_open() && home.list.filter.is_empty() && !home.searching);
        home.key(OverlayKey::Esc, Some(&view), &mut overlay, now);
        assert!(!home.is_open());
    }

    #[test]
    fn swipes_do_nothing_strange_at_home() {
        let view = view(&[AgentStatus::Working, AgentStatus::Blocked]);
        let mut home = opened(&view, Instant::now());
        let mut overlay = None;
        for action in [Action::SelectTab(1), Action::CyclePane, Action::ClosePane] {
            let effect = home.command(&action, Some(&view), &mut overlay);
            assert_eq!(effect, OverlayEffect::None);
        }
        assert!(overlay.is_none() && home.is_open());
        assert_eq!(
            home.command(&Action::NextWaitingAgent, Some(&view), &mut overlay),
            OverlayEffect::FocusPane("p2".into())
        );
    }
}
