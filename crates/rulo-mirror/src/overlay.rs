//! Interactive terminal overlays for `rulo mirror`:
//! - `SessionPicker`: project-grouped live session list with filter, 1-9 jump, close & touch support.
//! - `QuickLauncher`: spawn Shell or any AI agent directly, or split the focused pane.
//! - `ConfirmClose`: safe `[y/N]` guard before closing a pane.
//! - `HelpSheet`: scannable shortcut reference with tappable quick actions.
//! - `Menu`: on a phone, what the bar has no room for.

use crate::input::Action;
use crate::layout::ScreenLayout;
use rulo_agents::{AgentKind, AgentStatus};
use rulo_core::ipc::{SessionView, WorkspaceView};
use rulo_core::workspace::SplitDirection;

/// Key event decoded specifically while an overlay is open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OverlayKey {
    Char(char),
    Up,
    Down,
    PageUp,
    PageDown,
    Enter,
    Esc,
    Backspace,
    Tab,
    CtrlU,
    CtrlW,
    CtrlC,
    CtrlD,
}

/// Shared shortcut rows shown in the Help sheet (single source of truth for layout + scrolling).
pub const HELP_ENTRIES: [(&str, &str); 11] = [
    ("Tap ≡   / ^B s", "Sessions: tabs, filter, 1-9 jump"),
    ("^B b", "Show / hide the list on wide screens"),
    ("Tap +   / ^B +", "New Shell, Agent, or Split pane"),
    ("^B n   / ^B p", "Next / previous tab (^B 1-9 direct)"),
    ("Tap !N  / ^B w", "Jump to next waiting agent"),
    ("Tap ⊞   / ^B z", "Toggle Split View vs Single Pane"),
    ("^B % / ^B \"", "Split right / Split down"),
    ("^B o   / ^B x", "Next pane / Close pane"),
    ("Wheel  / ^B [ ]", "Scroll back / forward"),
    ("^B y", "Copy the pane to this device"),
    ("^B d   / ^B ^B", "Detach / send literal Ctrl+B"),
];

/// The same for a phone, where most of it is a tap away and swipes can send the rest.
pub const PHONE_HELP_ENTRIES: [(&str, &str); 9] = [
    ("‹ Sessions", "Back to the list. Swipe: C-b, s"),
    ("Next", "Go to the next agent that waits. C-b, w"),
    ("Tap an answer", "Answers the agent; ✕ Hide shows its menu"),
    ("Swipe up or down", "Scrolls. ↓ goes back to the end"),
    ("Next session", "Swipe: C-b, n · Previous: C-b, p"),
    ("Next pane of a split", "Swipe: C-b, o"),
    ("Copy this screen", "⋯ Copy text, or C-b, y"),
    ("Set up your swipes", "Moshi: Settings, Gestures, Terminal"),
    ("Leave", "⋯ Disconnect. Agents keep working"),
];

/// High-level action an overlay asks the mirror event loop to perform.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OverlayEffect {
    None,
    Redraw,
    CloseOverlay,
    FocusPane(String),
    SpawnTab {
        agent: Option<AgentKind>,
    },
    SplitFocused {
        direction: SplitDirection,
    },
    ClosePane(String),
    /// Something the keys can also do.
    Run(Action),
    Detach,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActiveOverlay {
    Picker(SessionPicker),
    Launcher(QuickLauncher),
    ConfirmClose { pane_id: String, label: String },
    Help { scroll: usize },
    Menu(Menu),
    Briefing(BriefingCard),
}

/// What happened in a session while the user was away.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BriefingCard {
    pub pane_id: String,
    pub away_secs: u64,
    /// The kind of each line and its text.
    pub lines: Vec<(&'static str, String)>,
    pub scroll: usize,
}

impl BriefingCard {
    /// The card of the session on screen, when there is something to tell.
    pub fn of(view: &WorkspaceView) -> Option<Self> {
        let session = view.focused_session()?;
        let told = session.work.as_ref()?.away.as_ref()?;
        let mut lines = Vec::new();
        lines.extend(told.attention.iter().map(|a| ("Needs you", a.clone())));
        if !told.objective.is_empty() {
            lines.push(("Objective", told.objective.clone()));
        }
        lines.extend(told.done.iter().map(|d| ("Done", d.clone())));
        lines.extend(told.pending.iter().map(|p| ("Pending", p.clone())));
        Some(Self {
            pane_id: session.pane_id.clone(),
            away_secs: told.away_secs,
            lines,
            scroll: 0,
        })
    }

    pub fn title(&self) -> String {
        let minutes = self.away_secs / 60;
        match minutes / 60 {
            0 => format!("Away for {minutes}m"),
            hours => format!("Away for {hours}h {}m", minutes % 60),
        }
    }
}

impl ActiveOverlay {
    pub fn confirm_close(s: &SessionView) -> Self {
        Self::ConfirmClose {
            pane_id: s.pane_id.clone(),
            label: format!("{} · {}", s.agent.display_name(), s.project),
        }
    }
}

/// Dismisses modal state that targets a pane which already closed in the background.
pub fn sync_with_view(overlay: &mut Option<ActiveOverlay>, view: Option<&WorkspaceView>) {
    let read = |card: &BriefingCard| {
        view.is_some_and(|v| BriefingCard::of(v).is_none_or(|c| c.pane_id != card.pane_id))
    };
    if matches!(overlay, Some(ActiveOverlay::Briefing(card)) if read(card)) {
        // Read on another device, or another session is on screen.
        *overlay = None;
    }
    if let Some(ActiveOverlay::ConfirmClose { pane_id, .. }) = overlay.as_ref()
        && let Some(v) = view
        && v.session(pane_id).is_none()
    {
        *overlay = None;
    }
}

#[derive(Debug, Clone)]
pub struct PickerEntry {
    pub pane_id: String,
    pub project: String,
    pub agent: AgentKind,
    pub status: AgentStatus,
    pub title: String,
    pub detail: String,
    pub is_focused: bool,
    /// Listed in the first group, for sessions that wait for the user.
    pub listed_as_waiting: bool,
}

impl PickerEntry {
    /// What the agent is doing, or what the session is about.
    pub fn line_detail(&self) -> &str {
        if self.detail.is_empty() {
            &self.title
        } else {
            &self.detail
        }
    }
}

pub const WAITING_TITLE: &str = "Waiting for you";

/// One visual row inside the session picker body.
#[derive(Debug, Clone)]
pub enum PickerRow {
    Header {
        title: String,
        count: usize,
    },
    Session {
        entry_idx: usize,
        number: usize,
    },
    /// Second line of a session on narrow screens.
    Detail {
        entry_idx: usize,
    },
    /// Room below a session where the list has plenty, which also makes it easier to tap.
    Space {
        entry_idx: usize,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionPicker {
    pub filter: String,
    /// Panes that were waiting when the list opened; they come first.
    waiting: Vec<String>,
    pub selected: usize,
    pub scroll: usize,
    /// When true (keyboard navigation / filter change), rendering keeps `selected` in view.
    /// Cleared by manual touch/wheel scrolling so the user can freely inspect the list.
    pub follow_selection: bool,
}

impl Default for SessionPicker {
    fn default() -> Self {
        Self {
            filter: String::new(),
            waiting: Vec::new(),
            selected: 0,
            scroll: 0,
            follow_selection: true,
        }
    }
}

impl SessionPicker {
    /// Sessions in the order they are listed: the ones that were waiting when the list opened,
    /// then the rest by project. The order is kept while the list is open, so a row never moves
    /// away from the finger about to tap it.
    pub fn entries(&self, view: Option<&WorkspaceView>) -> Vec<PickerEntry> {
        let Some(view) = view else {
            return Vec::new();
        };
        let focused = view.focused_pane_id().unwrap_or("");
        let needle = self.filter.trim().to_ascii_lowercase();
        let first = |s: &SessionView| self.waiting.contains(&s.pane_id);
        let live = || view.sessions.iter().filter(|s| !s.archived);

        let mut project_order: Vec<&str> = Vec::new();
        for s in live().filter(|s| !first(s)) {
            if !project_order.contains(&s.project.as_str()) {
                project_order.push(&s.project);
            }
        }
        let by_project = project_order
            .iter()
            .flat_map(|p| live().filter(move |s| !first(s) && s.project == *p));
        live()
            .filter(|s| first(s))
            .chain(by_project)
            .filter(|s| needle.is_empty() || matches_filter(s, &needle))
            .map(|s| PickerEntry {
                pane_id: s.pane_id.clone(),
                project: s.project.clone(),
                listed_as_waiting: first(s),
                agent: s.agent,
                status: s.status,
                title: s.display_title().to_string(),
                detail: s.display_status_detail().to_string(),
                is_focused: s.pane_id == focused,
            })
            .collect()
    }

    /// Visual rows of `entries`. With `two_lines` each session gets a second row for its
    /// detail, which also makes it easier to tap.
    pub fn rows(entries: &[PickerEntry], two_lines: bool) -> Vec<PickerRow> {
        let mut rows = Vec::new();
        let mut number = 1usize;
        let same = |a: &PickerEntry, b: &PickerEntry| {
            a.listed_as_waiting == b.listed_as_waiting
                && (a.listed_as_waiting || a.project == b.project)
        };
        let mut entry_idx = 0;
        for group in entries.chunk_by(same) {
            rows.push(PickerRow::Header {
                title: if group[0].listed_as_waiting {
                    WAITING_TITLE.into()
                } else {
                    group[0].project.clone()
                },
                count: group.len(),
            });
            for _ in group {
                rows.push(PickerRow::Session { entry_idx, number });
                if two_lines {
                    rows.push(PickerRow::Detail { entry_idx });
                }
                entry_idx += 1;
                number += 1;
            }
        }
        rows
    }

    /// Initializes selection on the currently focused pane when the picker opens.
    pub fn open_for(view: Option<&WorkspaceView>) -> Self {
        let mut picker = Self {
            waiting: view
                .map(|v| v.sessions.iter())
                .into_iter()
                .flatten()
                .filter(|s| s.status.is_waiting())
                .map(|s| s.pane_id.clone())
                .collect(),
            ..Self::default()
        };
        let entries = picker.entries(view);
        picker.selected = entries.iter().position(|e| e.is_focused).unwrap_or(0);
        picker
    }

    /// Lists the sessions by project only, as the list on the left of a wide screen does.
    pub fn dock(&mut self, view: Option<&WorkspaceView>) {
        if !self.waiting.is_empty() {
            let selected = self.entries(view).into_iter().nth(self.selected);
            self.waiting.clear();
            let place = |e: &PickerEntry| selected.as_ref().is_some_and(|s| s.pane_id == e.pane_id);
            self.selected = self.entries(view).iter().position(place).unwrap_or(0);
        }
    }

    pub fn clamp_selection(&mut self, entry_count: usize, body_rows: usize, rows: &[PickerRow]) {
        if entry_count == 0 {
            self.selected = 0;
            self.scroll = 0;
            return;
        }
        if self.selected >= entry_count {
            self.selected = entry_count - 1;
        }
        let vis = body_rows.max(1);
        if self.follow_selection {
            let sel_row = rows
                .iter()
                .position(|r| matches!(r, PickerRow::Session { entry_idx, .. } if *entry_idx == self.selected))
                .unwrap_or(0);
            // Its detail line belongs with it.
            let sel_end = sel_row
                + usize::from(matches!(
                    rows.get(sel_row + 1),
                    Some(PickerRow::Detail { .. })
                ));
            if sel_row < self.scroll {
                // Keep the project header directly above visible when jumping upward.
                self.scroll =
                    if sel_row > 0 && matches!(rows[sel_row - 1], PickerRow::Header { .. }) {
                        sel_row - 1
                    } else {
                        sel_row
                    };
            } else if sel_end >= self.scroll + vis {
                self.scroll = sel_end + 1 - vis;
            }
        }
        let max_scroll = rows.len().saturating_sub(vis);
        if self.scroll > max_scroll {
            self.scroll = max_scroll;
        }
    }

    /// Keys that move the selection or edit the search. Returns whether `key` was one of them.
    pub fn navigate(&mut self, key: &OverlayKey, count: usize) -> bool {
        let last = count.saturating_sub(1);
        match key {
            OverlayKey::Up if self.selected == 0 => self.selected = last,
            OverlayKey::Up => self.selected -= 1,
            OverlayKey::Down | OverlayKey::Tab if self.selected >= last => self.selected = 0,
            OverlayKey::Down | OverlayKey::Tab => self.selected += 1,
            OverlayKey::PageUp => self.selected = self.selected.saturating_sub(5),
            OverlayKey::PageDown => self.selected = (self.selected + 5).min(last),
            OverlayKey::Backspace => {
                if self.filter.pop().is_some() {
                    self.selected = 0;
                }
            }
            OverlayKey::CtrlU => {
                if !self.filter.is_empty() {
                    self.filter.clear();
                    self.selected = 0;
                }
            }
            _ => return false,
        }
        self.follow_selection = true;
        true
    }

    pub fn type_char(&mut self, ch: char) {
        self.filter.push(ch);
        self.selected = 0;
        self.follow_selection = true;
    }

    pub fn scroll_by(&mut self, delta: i32, total_rows: usize, body_rows: usize) {
        self.follow_selection = false;
        let max_scroll = total_rows.saturating_sub(body_rows.max(1));
        if delta > 0 {
            self.scroll = self.scroll.saturating_sub(delta as usize);
        } else {
            self.scroll = (self.scroll + delta.unsigned_abs() as usize).min(max_scroll);
        }
    }
}

pub(crate) fn matches_filter(s: &SessionView, needle: &str) -> bool {
    s.project.to_ascii_lowercase().contains(needle)
        || s.agent.display_name().to_ascii_lowercase().contains(needle)
        || s.display_title().to_ascii_lowercase().contains(needle)
        || s.status.label().to_ascii_lowercase().contains(needle)
        || s.status_detail.to_ascii_lowercase().contains(needle)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LauncherItem {
    SpawnShell,
    SpawnAgent(AgentKind),
    SplitVertical,
    SplitHorizontal,
}

impl LauncherItem {
    pub const ALL: [Self; 8] = [
        Self::SpawnShell,
        Self::SpawnAgent(AgentKind::Claude),
        Self::SpawnAgent(AgentKind::Agy),
        Self::SpawnAgent(AgentKind::Codex),
        Self::SpawnAgent(AgentKind::Gemini),
        Self::SpawnAgent(AgentKind::OpenCode),
        Self::SplitVertical,
        Self::SplitHorizontal,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::SpawnShell => "Shell",
            Self::SpawnAgent(a) => a.display_name(),
            Self::SplitVertical => "Split Right",
            Self::SplitHorizontal => "Split Down",
        }
    }

    pub fn subtitle(self) -> &'static str {
        match self {
            Self::SpawnShell => "New terminal tab",
            Self::SpawnAgent(AgentKind::Claude) => "Claude Code",
            Self::SpawnAgent(AgentKind::Agy) => "Antigravity CLI",
            Self::SpawnAgent(AgentKind::Codex) => "OpenAI Codex",
            Self::SpawnAgent(AgentKind::Gemini) => "Gemini CLI",
            Self::SpawnAgent(AgentKind::OpenCode) => "OpenCode",
            Self::SpawnAgent(AgentKind::Shell) => "New terminal tab",
            Self::SplitVertical => "Side-by-side pane",
            Self::SplitHorizontal => "Top/bottom pane",
        }
    }

    pub fn to_effect(self) -> OverlayEffect {
        match self {
            Self::SpawnShell => OverlayEffect::SpawnTab { agent: None },
            Self::SpawnAgent(a) => OverlayEffect::SpawnTab { agent: Some(a) },
            Self::SplitVertical => OverlayEffect::SplitFocused {
                direction: SplitDirection::Vertical,
            },
            Self::SplitHorizontal => OverlayEffect::SplitFocused {
                direction: SplitDirection::Horizontal,
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuickLauncher {
    /// Splits need a session in front.
    pub splits: bool,
    pub selected: usize,
    pub scroll: usize,
    pub follow_selection: bool,
}

impl Default for QuickLauncher {
    fn default() -> Self {
        Self {
            splits: true,
            selected: 0,
            scroll: 0,
            follow_selection: true,
        }
    }
}

impl QuickLauncher {
    pub fn items(&self) -> &'static [LauncherItem] {
        let count = LauncherItem::ALL.len() - if self.splits { 0 } else { 2 };
        &LauncherItem::ALL[..count]
    }

    pub fn clamp_scroll(&mut self, body_rows: usize) {
        let count = self.items().len();
        if self.selected >= count {
            self.selected = count - 1;
        }
        let vis = body_rows.max(1);
        if self.follow_selection {
            if self.selected < self.scroll {
                self.scroll = self.selected;
            } else if self.selected >= self.scroll + vis {
                self.scroll = self.selected + 1 - vis;
            }
        }
        let max_scroll = count.saturating_sub(vis);
        if self.scroll > max_scroll {
            self.scroll = max_scroll;
        }
    }

    pub fn scroll_by(&mut self, delta: i32, body_rows: usize) {
        self.follow_selection = false;
        let max_scroll = self.items().len().saturating_sub(body_rows.max(1));
        if delta > 0 {
            self.scroll = self.scroll.saturating_sub(delta as usize);
        } else {
            self.scroll = (self.scroll + delta.unsigned_abs() as usize).min(max_scroll);
        }
    }
}

/// What the `⋯` of the phone bar offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuItem {
    New,
    Copy,
    NextPane,
    ShowSplits,
    OnePane,
    Split,
    Close,
    Help,
    Disconnect,
}

impl MenuItem {
    pub fn label(self) -> &'static str {
        match self {
            Self::New => "New session",
            Self::Copy => "Copy text",
            Self::NextPane => "Next pane",
            Self::ShowSplits => "Show all panes",
            Self::OnePane => "One pane at a time",
            Self::Split => "Split pane",
            Self::Close => "Close session",
            Self::Help => "Help",
            Self::Disconnect => "Disconnect",
        }
    }

    pub fn subtitle(self) -> &'static str {
        match self {
            Self::New => "Shell or agent in this project",
            Self::Copy => "This screen, to your phone",
            Self::NextPane => "This tab is split",
            Self::ShowSplits => "Side by side, smaller",
            Self::OnePane => "Full screen, easier to read",
            Self::Split => "Add a shell below this one",
            Self::Close => "Ends what runs in it; asks first",
            Self::Help => "Taps, swipes and keys",
            Self::Disconnect => "Your agents keep working",
        }
    }

    pub fn action(self) -> Action {
        match self {
            Self::New => Action::OpenLauncher,
            Self::Copy => Action::CopyPane,
            Self::NextPane => Action::CyclePane,
            Self::ShowSplits | Self::OnePane => Action::ToggleSplits,
            Self::Split => Action::SplitHorizontal,
            Self::Close => Action::ClosePane,
            Self::Help => Action::ToggleHelp,
            Self::Disconnect => Action::Detach,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Menu {
    pub items: Vec<MenuItem>,
    pub selected: usize,
    pub scroll: usize,
}

impl Menu {
    fn of(items: Vec<MenuItem>) -> Self {
        Self {
            items,
            selected: 0,
            scroll: 0,
        }
    }

    pub fn at_home() -> Self {
        Self::of(vec![MenuItem::Help, MenuItem::Disconnect])
    }

    pub fn in_session(layout: &ScreenLayout) -> Self {
        let mut items = vec![MenuItem::Copy, MenuItem::New];
        if layout.has_splits {
            items.push(MenuItem::NextPane);
            items.push(if layout.is_split_active {
                MenuItem::OnePane
            } else {
                MenuItem::ShowSplits
            });
        }
        items.extend([
            MenuItem::Split,
            MenuItem::Close,
            MenuItem::Help,
            MenuItem::Disconnect,
        ]);
        Self::of(items)
    }
}

/// Interactive hit target inside an active overlay, recorded by the renderer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverlayHit {
    pub row: usize,
    pub col_start: usize,
    pub col_end: usize,
    pub action: OverlayHitAction,
}

impl OverlayHit {
    pub fn contains(&self, col: usize, row: usize) -> bool {
        row == self.row && col >= self.col_start && col < self.col_end
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OverlayHitAction {
    SelectSession(String),
    Launch(LauncherItem),
    OpenLauncher,
    OpenPicker,
    OpenHelp,
    AskCloseSelected,
    ConfirmClose(String),
    Menu(MenuItem),
    /// Puts the search field of the phone's home away.
    ClearSearch,
    Detach,
    Dismiss,
}

/// Processes a key press while an overlay is open. Mutates `overlay` (which may switch to another
/// overlay or become `None`) and returns the side effect to run.
pub fn handle_key(
    overlay: &mut Option<ActiveOverlay>,
    key: OverlayKey,
    view: Option<&WorkspaceView>,
) -> OverlayEffect {
    let Some(active) = overlay.as_mut() else {
        return OverlayEffect::None;
    };

    match active {
        ActiveOverlay::Picker(picker) => {
            let entries = picker.entries(view);
            let count = entries.len();
            if picker.navigate(&key, count) {
                return OverlayEffect::Redraw;
            }
            match key {
                OverlayKey::Esc | OverlayKey::CtrlC => {
                    *overlay = None;
                    OverlayEffect::CloseOverlay
                }
                OverlayKey::Enter => {
                    if let Some(entry) = entries.get(picker.selected) {
                        let id = entry.pane_id.clone();
                        *overlay = None;
                        OverlayEffect::FocusPane(id)
                    } else {
                        *overlay = None;
                        OverlayEffect::CloseOverlay
                    }
                }
                OverlayKey::CtrlW => {
                    if let Some(entry) = entries.get(picker.selected) {
                        let pane_id = entry.pane_id.clone();
                        let label = format!("{} · {}", entry.agent.display_name(), entry.project);
                        *overlay = Some(ActiveOverlay::ConfirmClose { pane_id, label });
                    }
                    OverlayEffect::Redraw
                }
                OverlayKey::CtrlD => {
                    *overlay = None;
                    OverlayEffect::Detach
                }
                OverlayKey::Char(ch) => {
                    // Instant 1-key shortcuts when the filter box is empty.
                    if picker.filter.is_empty() {
                        if let Some(d) = ch.to_digit(10).filter(|d| (1..=9).contains(d)) {
                            let idx = (d - 1) as usize;
                            if let Some(entry) = entries.get(idx) {
                                let id = entry.pane_id.clone();
                                *overlay = None;
                                return OverlayEffect::FocusPane(id);
                            }
                            return OverlayEffect::Redraw;
                        }
                        if ch == '+' {
                            *overlay = Some(ActiveOverlay::Launcher(QuickLauncher::default()));
                            return OverlayEffect::Redraw;
                        }
                    }
                    if !ch.is_control() {
                        picker.type_char(ch);
                    }
                    OverlayEffect::Redraw
                }
                _ => OverlayEffect::None,
            }
        }
        ActiveOverlay::Launcher(launcher) => {
            let items = launcher.items();
            let count = items.len();
            match key {
                OverlayKey::Esc | OverlayKey::CtrlC => {
                    *overlay = None;
                    OverlayEffect::CloseOverlay
                }
                OverlayKey::Up => {
                    launcher.selected = if launcher.selected == 0 {
                        count - 1
                    } else {
                        launcher.selected - 1
                    };
                    launcher.follow_selection = true;
                    OverlayEffect::Redraw
                }
                OverlayKey::Down | OverlayKey::Tab => {
                    launcher.selected = (launcher.selected + 1) % count;
                    launcher.follow_selection = true;
                    OverlayEffect::Redraw
                }
                OverlayKey::PageUp => {
                    launcher.selected = launcher.selected.saturating_sub(4);
                    launcher.follow_selection = true;
                    OverlayEffect::Redraw
                }
                OverlayKey::PageDown => {
                    launcher.selected = (launcher.selected + 4).min(count - 1);
                    launcher.follow_selection = true;
                    OverlayEffect::Redraw
                }
                OverlayKey::Enter => {
                    let item = items[launcher.selected.min(count - 1)];
                    *overlay = None;
                    item.to_effect()
                }
                OverlayKey::Char(ch) => {
                    if let Some(d) = ch.to_digit(10).filter(|&d| d >= 1 && d <= count as u32) {
                        let item = items[(d - 1) as usize];
                        *overlay = None;
                        return item.to_effect();
                    }
                    match ch {
                        'k' => {
                            launcher.selected = if launcher.selected == 0 {
                                count - 1
                            } else {
                                launcher.selected - 1
                            };
                            launcher.follow_selection = true;
                            OverlayEffect::Redraw
                        }
                        'j' => {
                            launcher.selected = (launcher.selected + 1) % count;
                            launcher.follow_selection = true;
                            OverlayEffect::Redraw
                        }
                        'q' => {
                            *overlay = None;
                            OverlayEffect::CloseOverlay
                        }
                        _ => OverlayEffect::None,
                    }
                }
                _ => OverlayEffect::None,
            }
        }
        ActiveOverlay::ConfirmClose { pane_id, .. } => {
            let id = pane_id.clone();
            match key {
                OverlayKey::Char('y' | 'Y') | OverlayKey::Enter => {
                    *overlay = None;
                    OverlayEffect::ClosePane(id)
                }
                OverlayKey::Char('n' | 'N') | OverlayKey::Esc | OverlayKey::CtrlC => {
                    *overlay = None;
                    OverlayEffect::CloseOverlay
                }
                _ => OverlayEffect::None,
            }
        }
        ActiveOverlay::Help { scroll } => match key {
            OverlayKey::Up | OverlayKey::Char('k') => {
                *scroll = scroll.saturating_sub(1);
                OverlayEffect::Redraw
            }
            OverlayKey::Down | OverlayKey::Char('j') => {
                *scroll = (*scroll + 1).min(HELP_ENTRIES.len().saturating_sub(1));
                OverlayEffect::Redraw
            }
            OverlayKey::PageUp => {
                *scroll = scroll.saturating_sub(4);
                OverlayEffect::Redraw
            }
            OverlayKey::PageDown => {
                *scroll = (*scroll + 4).min(HELP_ENTRIES.len().saturating_sub(1));
                OverlayEffect::Redraw
            }
            OverlayKey::Char('s') => {
                *overlay = Some(ActiveOverlay::Picker(SessionPicker::open_for(view)));
                OverlayEffect::Redraw
            }
            OverlayKey::Char('+') => {
                *overlay = Some(ActiveOverlay::Launcher(QuickLauncher::default()));
                OverlayEffect::Redraw
            }
            OverlayKey::Char('d') => {
                *overlay = None;
                OverlayEffect::Detach
            }
            OverlayKey::Esc
            | OverlayKey::Enter
            | OverlayKey::CtrlC
            | OverlayKey::Char('q' | '?') => {
                *overlay = None;
                OverlayEffect::CloseOverlay
            }
            _ => OverlayEffect::None,
        },
        ActiveOverlay::Briefing(card) => match key {
            OverlayKey::Up | OverlayKey::Char('k') | OverlayKey::PageUp => {
                card.scroll = card.scroll.saturating_sub(1);
                OverlayEffect::Redraw
            }
            OverlayKey::Down | OverlayKey::Char('j') | OverlayKey::PageDown => {
                card.scroll = (card.scroll + 1).min(card.lines.len().saturating_sub(1));
                OverlayEffect::Redraw
            }
            // Whoever writes wants the session, so the card never takes more than one key.
            _ => {
                *overlay = None;
                OverlayEffect::CloseOverlay
            }
        },
        ActiveOverlay::Menu(menu) => {
            let last = menu.items.len().saturating_sub(1);
            match key {
                OverlayKey::Up => menu.selected = menu.selected.saturating_sub(1),
                OverlayKey::Down | OverlayKey::Tab => menu.selected = (menu.selected + 1).min(last),
                OverlayKey::Enter => {
                    let item = menu.items[menu.selected.min(last)];
                    *overlay = None;
                    return OverlayEffect::Run(item.action());
                }
                OverlayKey::Esc | OverlayKey::CtrlC => {
                    *overlay = None;
                    return OverlayEffect::CloseOverlay;
                }
                _ => return OverlayEffect::None,
            }
            OverlayEffect::Redraw
        }
    }
}

/// Processes a mouse click/tap while an overlay is open.
pub fn handle_click(
    overlay: &mut Option<ActiveOverlay>,
    hits: &[OverlayHit],
    card_bounds: Option<(usize, usize, usize, usize)>,
    col: usize,
    row: usize,
    view: Option<&WorkspaceView>,
) -> OverlayEffect {
    if let Some(hit) = hits.iter().find(|h| h.contains(col, row)) {
        return match &hit.action {
            OverlayHitAction::SelectSession(pane_id) => {
                let id = pane_id.clone();
                *overlay = None;
                OverlayEffect::FocusPane(id)
            }
            OverlayHitAction::Launch(item) => {
                let eff = item.to_effect();
                *overlay = None;
                eff
            }
            OverlayHitAction::OpenLauncher => {
                *overlay = Some(ActiveOverlay::Launcher(QuickLauncher::default()));
                OverlayEffect::Redraw
            }
            OverlayHitAction::OpenPicker => {
                *overlay = Some(ActiveOverlay::Picker(SessionPicker::open_for(view)));
                OverlayEffect::Redraw
            }
            OverlayHitAction::OpenHelp => {
                *overlay = Some(ActiveOverlay::Help { scroll: 0 });
                OverlayEffect::Redraw
            }
            OverlayHitAction::AskCloseSelected => {
                if let Some(ActiveOverlay::Picker(picker)) = overlay.as_ref() {
                    let entries = picker.entries(view);
                    if let Some(entry) = entries.get(picker.selected) {
                        let pane_id = entry.pane_id.clone();
                        let label = format!("{} · {}", entry.agent.display_name(), entry.project);
                        *overlay = Some(ActiveOverlay::ConfirmClose { pane_id, label });
                        return OverlayEffect::Redraw;
                    }
                }
                OverlayEffect::None
            }
            OverlayHitAction::ConfirmClose(pane_id) => {
                let id = pane_id.clone();
                *overlay = None;
                OverlayEffect::ClosePane(id)
            }
            OverlayHitAction::Menu(item) => {
                let action = item.action();
                *overlay = None;
                OverlayEffect::Run(action)
            }
            OverlayHitAction::ClearSearch => OverlayEffect::None,
            OverlayHitAction::Detach => {
                *overlay = None;
                OverlayEffect::Detach
            }
            OverlayHitAction::Dismiss => {
                *overlay = None;
                OverlayEffect::CloseOverlay
            }
        };
    }

    // Tapping outside the modal card dismisses it cleanly.
    if let Some((cx, cy, cw, ch)) = card_bounds {
        let inside = col >= cx && col < cx + cw && row >= cy && row < cy + ch;
        if !inside {
            *overlay = None;
            return OverlayEffect::CloseOverlay;
        }
    }
    OverlayEffect::None
}

/// Converts raw bytes read from stdin into overlay key events (arrows, Esc, Enter, UTF-8 text).
pub fn decode_overlay_keys(bytes: &[u8]) -> Vec<OverlayKey> {
    let mut keys = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == 0x1b {
            if bytes[i..].starts_with(b"\x1b[A")
                || bytes[i..].starts_with(b"\x1bOA")
                || bytes[i..].starts_with(b"\x1b[Z")
            {
                keys.push(OverlayKey::Up);
                i += 3;
                continue;
            }
            if bytes[i..].starts_with(b"\x1b[B") || bytes[i..].starts_with(b"\x1bOB") {
                keys.push(OverlayKey::Down);
                i += 3;
                continue;
            }
            if bytes[i..].starts_with(b"\x1b[5~") {
                keys.push(OverlayKey::PageUp);
                i += 4;
                continue;
            }
            if bytes[i..].starts_with(b"\x1b[6~") {
                keys.push(OverlayKey::PageDown);
                i += 4;
                continue;
            }
            if bytes[i..].starts_with(b"\x1b[") {
                // Skip other CSI escape sequences (Left/Right/Home/End/etc.).
                i += 2;
                while i < bytes.len() && !(bytes[i].is_ascii_alphabetic() || bytes[i] == b'~') {
                    i += 1;
                }
                if i < bytes.len() {
                    i += 1;
                }
                continue;
            }
            if bytes[i..].starts_with(b"\x1bO") && i + 2 < bytes.len() {
                i += 3;
                continue;
            }
            keys.push(OverlayKey::Esc);
            i += 1;
            continue;
        }
        match b {
            b'\r' | b'\n' => {
                keys.push(OverlayKey::Enter);
                i += 1;
            }
            0x7f | 0x08 => {
                keys.push(OverlayKey::Backspace);
                i += 1;
            }
            b'\t' => {
                keys.push(OverlayKey::Tab);
                i += 1;
            }
            0x03 => {
                keys.push(OverlayKey::CtrlC);
                i += 1;
            }
            0x04 => {
                keys.push(OverlayKey::CtrlD);
                i += 1;
            }
            0x15 => {
                keys.push(OverlayKey::CtrlU);
                i += 1;
            }
            0x17 => {
                keys.push(OverlayKey::CtrlW);
                i += 1;
            }
            0x10 => {
                // Ctrl+P = Up
                keys.push(OverlayKey::Up);
                i += 1;
            }
            0x0e => {
                // Ctrl+N = Down
                keys.push(OverlayKey::Down);
                i += 1;
            }
            _ if b < 0x20 => {
                i += 1;
            }
            _ => {
                // Decode one UTF-8 character safely even when invalid/trailing bytes follow.
                let slice = &bytes[i..];
                let valid = match std::str::from_utf8(slice) {
                    Ok(s) => s,
                    Err(e) if e.valid_up_to() > 0 => {
                        std::str::from_utf8(&slice[..e.valid_up_to()]).unwrap_or("")
                    }
                    Err(_) => "",
                };
                if let Some(ch) = valid.chars().next() {
                    keys.push(OverlayKey::Char(ch));
                    i += ch.len_utf8();
                } else {
                    i += 1;
                }
            }
        }
    }
    keys
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{session, snapshot, view_with};

    #[test]
    fn picker_groups_sessions_by_project_and_filters_live() {
        let mut view = view_with(snapshot(&["hi"], 10));
        let mut s3 = session("p3", AgentKind::Agy, AgentStatus::Idle);
        s3.project = "api-service".into();
        view.sessions.push(s3);

        view.sessions[1].status = AgentStatus::Idle;
        let all = SessionPicker::open_for(Some(&view)).entries(Some(&view));
        assert_eq!(all.len(), 3);
        let rows = SessionPicker::rows(&all, false);
        assert!(matches!(rows[0], PickerRow::Header { ref title, count: 2 } if title == "RULO"));
        assert!(
            matches!(rows[3], PickerRow::Header { ref title, count: 1 } if title == "api-service")
        );

        let filtered = SessionPicker {
            filter: "api".into(),
            ..Default::default()
        }
        .entries(Some(&view));
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].pane_id, "p3");
    }

    #[test]
    fn sessions_waiting_when_the_list_opens_come_first_and_rows_stay_put() {
        let mut view = view_with(snapshot(&["hi"], 10));
        let picker = SessionPicker::open_for(Some(&view));
        let order = |view: &WorkspaceView| -> Vec<String> {
            let entries = picker.entries(Some(view));
            entries.iter().map(|e| e.pane_id.clone()).collect()
        };
        assert_eq!(order(&view), ["p2", "p1"]);
        assert_eq!(picker.selected, 1, "the focused session stays selected");
        let rows = SessionPicker::rows(&picker.entries(Some(&view)), true);
        assert!(
            matches!(&rows[0], PickerRow::Header { title, count: 1 } if title == WAITING_TITLE)
        );
        assert!(matches!(rows[2], PickerRow::Detail { entry_idx: 0 }));
        assert!(matches!(&rows[3], PickerRow::Header { title, count: 1 } if title == "RULO"));

        view.sessions[0].status = AgentStatus::Blocked;
        view.sessions[1].status = AgentStatus::Working;
        assert_eq!(
            order(&view),
            ["p2", "p1"],
            "rows moved while the list was open"
        );
    }

    #[test]
    fn picker_number_key_jumps_directly_when_filter_empty() {
        let view = view_with(snapshot(&["hi"], 10));
        let mut overlay = Some(ActiveOverlay::Picker(SessionPicker::open_for(Some(&view))));
        let eff = handle_key(&mut overlay, OverlayKey::Char('2'), Some(&view));
        assert_eq!(eff, OverlayEffect::FocusPane("p1".into()));
        assert!(overlay.is_none());
    }

    #[test]
    fn picker_ctrl_w_asks_confirmation_before_closing_pane() {
        let view = view_with(snapshot(&["hi"], 10));
        let mut overlay = Some(ActiveOverlay::Picker(SessionPicker::open_for(Some(&view))));
        let eff = handle_key(&mut overlay, OverlayKey::CtrlW, Some(&view));
        assert_eq!(eff, OverlayEffect::Redraw);
        assert!(
            matches!(overlay, Some(ActiveOverlay::ConfirmClose { ref pane_id, .. }) if pane_id == "p1")
        );

        let eff = handle_key(&mut overlay, OverlayKey::Char('y'), Some(&view));
        assert_eq!(eff, OverlayEffect::ClosePane("p1".into()));
        assert!(overlay.is_none());
    }

    #[test]
    fn launcher_spawns_agent_or_splits_by_number() {
        let view = view_with(snapshot(&["hi"], 10));
        let mut overlay = Some(ActiveOverlay::Launcher(QuickLauncher::default()));
        assert_eq!(
            handle_key(&mut overlay, OverlayKey::Char('2'), Some(&view)),
            OverlayEffect::SpawnTab {
                agent: Some(AgentKind::Claude)
            }
        );

        let mut overlay = Some(ActiveOverlay::Launcher(QuickLauncher::default()));
        assert_eq!(
            handle_key(&mut overlay, OverlayKey::Char('7'), Some(&view)),
            OverlayEffect::SplitFocused {
                direction: SplitDirection::Vertical
            }
        );
    }

    #[test]
    fn decode_overlay_keys_handles_arrows_utf8_and_escape() {
        assert_eq!(
            decode_overlay_keys(b"\x1b[A\x1b[B\x1b[Z\x1b[5~\x1b[6~\x15\r\x1b"),
            vec![
                OverlayKey::Up,
                OverlayKey::Down,
                OverlayKey::Up,
                OverlayKey::PageUp,
                OverlayKey::PageDown,
                OverlayKey::CtrlU,
                OverlayKey::Enter,
                OverlayKey::Esc
            ]
        );
        assert_eq!(
            decode_overlay_keys("ñ".as_bytes()),
            vec![OverlayKey::Char('ñ')]
        );
        // Valid UTF-8 before a stray invalid trailing byte is still preserved.
        assert_eq!(
            decode_overlay_keys(&[0xC3, 0xA1, 0xFF]),
            vec![OverlayKey::Char('á')]
        );
    }

    #[test]
    fn picker_manual_scroll_survives_clamp_until_keyboard_navigation() {
        let mut view = view_with(snapshot(&["hi"], 10));
        for i in 3..=10 {
            view.sessions.push(session(
                &format!("p{i}"),
                AgentKind::Claude,
                AgentStatus::Idle,
            ));
        }
        view.sessions[1].status = AgentStatus::Idle;
        let mut picker = SessionPicker::open_for(Some(&view));
        let entries = picker.entries(Some(&view));
        let rows = SessionPicker::rows(&entries, false);
        assert_eq!(picker.selected, 0);

        // Swipe/wheel scroll down by 4 rows must NOT snap back to row 0 on render clamp.
        picker.scroll_by(-4, rows.len(), 4);
        assert_eq!(picker.scroll, 4);
        picker.clamp_selection(entries.len(), 4, &rows);
        assert_eq!(picker.scroll, 4);

        // Moving with keyboard re-engages follow_selection.
        let mut overlay = Some(ActiveOverlay::Picker(picker));
        handle_key(&mut overlay, OverlayKey::Down, Some(&view));
        let Some(ActiveOverlay::Picker(mut picker)) = overlay else {
            panic!("picker closed");
        };
        assert!(picker.follow_selection);
        picker.clamp_selection(entries.len(), 4, &rows);
        assert!(picker.scroll <= 2);
    }

    #[test]
    fn what_was_missed_opens_as_a_card_until_it_is_read() {
        let mut view = view_with(snapshot(&["hi"], 10));
        assert!(BriefingCard::of(&view).is_none());
        view.sessions[0].work = Some(rulo_core::supervise::WorkBrief {
            away: Some(rulo_core::briefing::Briefing {
                away_secs: 2 * 3600 + 120,
                objective: "Faster renderer".into(),
                done: vec!["Fewer allocations".into()],
                pending: Vec::new(),
                attention: Some("Allow the benchmark?".into()),
            }),
            ..Default::default()
        });
        let card = BriefingCard::of(&view).unwrap();
        assert_eq!(card.title(), "Away for 2h 2m");
        let kinds: Vec<_> = card.lines.iter().map(|(kind, _)| *kind).collect();
        assert_eq!(kinds, ["Needs you", "Objective", "Done"]);

        let mut overlay = Some(ActiveOverlay::Briefing(card));
        sync_with_view(&mut overlay, Some(&view));
        assert!(overlay.is_some());
        handle_key(&mut overlay, OverlayKey::Down, Some(&view));
        assert!(overlay.is_some());
        handle_key(&mut overlay, OverlayKey::Char('x'), Some(&view));
        assert!(overlay.is_none(), "it does not hold up who writes");

        let mut overlay = BriefingCard::of(&view).map(ActiveOverlay::Briefing);
        view.sessions[0].work = None;
        sync_with_view(&mut overlay, Some(&view));
        assert!(overlay.is_none(), "read on another device");
    }

    #[test]
    fn confirm_close_auto_dismisses_when_target_pane_disappears() {
        let view = view_with(snapshot(&["hi"], 10));
        let mut overlay = Some(ActiveOverlay::ConfirmClose {
            pane_id: "gone".into(),
            label: "Claude · RULO".into(),
        });
        sync_with_view(&mut overlay, Some(&view));
        assert!(overlay.is_none());
    }
}
