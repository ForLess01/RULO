//! The Supervisor: one sheet whose pages tell what the agents did and what they left running.
//! A page is a list of rows made from data, so it can be tested without drawing anything.

use crate::command::Command;
use crate::orbital::format_remaining;
use rulo_agents::AgentKind;
use rulo_agents::{AgentStatus, HealthState};
use rulo_core::checkpoints::{Changed, Checkpoint, Kind};
use rulo_core::checks::{Level, Verification};
use rulo_core::compat::{AgentCompat, Standing};
use rulo_core::conflicts::{Conflict, What};
use rulo_core::context::Context;
use rulo_core::journal::{At, Journal, Outcome};
use rulo_core::process_table::{Pressure, ProcessInfo, ProcessKind};
use rulo_core::supervise::Processes;
use rulo_core::tasks::{Change, Priority, Stage, Task, TaskView};
use rulo_core::usage::{AgentUsage, Risk};
use rulo_core::workspace::Rect;
use rulo_core::{SessionView, WorkspaceView};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// How long a dangerous button waits for the click that confirms it.
const ARMED_FOR: Duration = Duration::from_secs(5);
const FILES_SHOWN: usize = 14;
const CHANGES_SHOWN: usize = 200;
const OUTPUT_SHOWN: usize = 10;
const MAX_DRAFT: usize = 2000;
const OTHERS_SHOWN: usize = 8;
const LONG_POINT: usize = 70;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Page {
    Session,
    Context,
    Checks,
    Checkpoints,
    Conflicts,
    Processes,
    Usage,
    Tasks,
    Agents,
}

impl Page {
    pub const ALL: [Page; 9] = [
        Page::Session,
        Page::Context,
        Page::Checks,
        Page::Checkpoints,
        Page::Conflicts,
        Page::Processes,
        Page::Usage,
        Page::Tasks,
        Page::Agents,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Session => "Session",
            Self::Checks => "Checks",
            Self::Context => "Context",
            Self::Checkpoints => "Checkpoints",
            Self::Conflicts => "Conflicts",
            Self::Processes => "Processes",
            Self::Usage => "Usage",
            Self::Agents => "Agents",
            Self::Tasks => "Tasks",
        }
    }

    pub fn is_about_a_session(self) -> bool {
        matches!(
            self,
            Self::Session | Self::Context | Self::Checks | Self::Checkpoints
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Primary,
    Secondary,
    Muted,
    /// At work.
    Busy,
    Good,
    Warn,
    Bad,
}

/// What a button of the panel does.
#[derive(Debug, Clone, PartialEq)]
pub enum Do {
    /// Leaves the panel and does something in the workspace.
    Run(Command),
    CloseProcess {
        pid: i32,
        started: String,
    },
    DismissConflict(u64),
    TakeCheckpoint,
    /// Shows or hides the whole text of a point of the context.
    ShowPoint(u64),
    KeepPoint {
        id: u64,
        keep: bool,
    },
    AddPoint(String),
    /// Writes the context in the prompt of its own agent again.
    Remind,
    /// Opens another agent with the context in its prompt.
    HandOff(AgentKind),
    CopyContext,
    /// The context as a task for later.
    QueueContext,
    AddTask(String),
    /// Shows or hides what can be changed in a task.
    ShowTask(u64),
    EditTask {
        id: u64,
        change: Change,
    },
    StartTask(u64),
    /// Whether tasks start by themselves.
    StartAlone(bool),
    CopyDiagnostics,
    /// The screen of the session as a sample.
    CopyScreen,
    /// One check, or all of them.
    RunChecks(Option<String>),
    StopChecks,
    /// The checks from now on; `None` for the ones RULO finds.
    ChooseChecks(Option<Vec<String>>),
    /// Shows the files that changed since a checkpoint, or hides them.
    ShowFiles(u64),
    CompareCheckpoint(u64),
    /// Everything, or one file.
    Restore {
        id: u64,
        path: Option<String>,
    },
    BranchFrom(u64),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Button {
    pub label: String,
    pub act: Do,
    /// Asks for a second click.
    pub danger: bool,
}

impl Button {
    pub fn new(label: impl Into<String>, act: Do) -> Self {
        Self {
            label: label.into(),
            act,
            danger: false,
        }
    }

    pub fn danger(label: impl Into<String>, act: Do) -> Self {
        Self {
            danger: true,
            ..Self::new(label, act)
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Row {
    Heading(String),
    AgentHeading(AgentKind, String),
    /// Wraps over as many lines as it needs.
    Text(String, Tone),
    /// Text the user writes. Enter hands it to the page.
    Field {
        value: String,
        placeholder: &'static str,
        typing: bool,
    },
    Item {
        /// Visual status, independent of the displayed text.
        mark: Option<Tone>,
        /// Percentage remaining. Missing data must not draw an empty meter.
        quota: Option<f32>,
        title: String,
        /// Second line, smaller. Empty for none.
        note: String,
        /// At the right, before the buttons.
        side: String,
        indent: u16,
        buttons: Vec<Button>,
    },
}

impl Row {
    pub fn item(mark: Tone, title: impl Into<String>) -> Self {
        Self::Item {
            mark: Some(mark),
            quota: None,
            title: title.into(),
            note: String::new(),
            side: String::new(),
            indent: 0,
            buttons: Vec::new(),
        }
    }

    fn quota(mut self, left: Option<f32>) -> Self {
        if let Self::Item { quota, .. } = &mut self {
            *quota = left;
        }
        self
    }

    pub fn note(mut self, text: impl Into<String>) -> Self {
        if let Self::Item { note, .. } = &mut self {
            *note = text.into();
        }
        self
    }

    pub fn side(mut self, text: impl Into<String>) -> Self {
        if let Self::Item { side, .. } = &mut self {
            *side = text.into();
        }
        self
    }

    pub fn indented(mut self, by: u16) -> Self {
        if let Self::Item { indent, .. } = &mut self {
            *indent = by;
        }
        self
    }

    pub fn button(mut self, button: Button) -> Self {
        if let Self::Item { buttons, .. } = &mut self {
            buttons.push(button);
        }
        self
    }

    pub fn buttons(&self) -> &[Button] {
        match self {
            Self::Item { buttons, .. } => buttons,
            _ => &[],
        }
    }
}

/// Everything the pages were told by the daemon.
#[derive(Debug, Clone, Default)]
pub struct Known {
    /// The pane it belongs to, and what its agent did; `None` when it keeps no transcript.
    pub journal: Option<(String, Option<Box<Journal>>)>,
    pub processes: Option<Processes>,
    pub usage: Option<Vec<AgentUsage>>,
    pub tasks: Option<Queue>,
    pub shown_task: Option<u64>,
    /// What works with each agent, and all of it in words.
    pub agents: Option<(Vec<AgentCompat>, String)>,
    pub context: Option<Told>,
    /// The point of the context that is shown whole.
    pub shown_point: Option<u64>,
    pub checkpoints: Option<Kept>,
    /// The pane it belongs to, the folder of its project and what is known.
    pub checks: Option<(String, PathBuf, Verification)>,
    /// The checkpoint whose files are shown, and them once they are known.
    pub files: Option<(u64, Option<Vec<Changed>>)>,
}

/// The tasks, whether they start by themselves, and the models each agent used lately.
#[derive(Debug, Clone)]
pub struct Queue {
    pub tasks: Vec<TaskView>,
    pub alone: bool,
    pub models: Vec<(AgentKind, String)>,
}

/// The context of a pane, and the texts made from it.
#[derive(Debug, Clone)]
pub struct Told {
    pub pane_id: String,
    pub context: Context,
    pub handoff: String,
    pub reminder: String,
}

/// The checkpoints of the repository of a pane.
#[derive(Debug, Clone)]
pub struct Kept {
    pub pane_id: String,
    pub list: Vec<Checkpoint>,
    /// Why there are none.
    pub problem: Option<String>,
}

/// Where a step of the Supervisor visual guide anchors its balloon and spotlight.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TourTarget {
    /// The four per-session pages in the left navigation.
    SessionTools,
    /// The main content area of the active page.
    Body,
    /// The Context entry in the left navigation.
    ContextPage,
    /// The Checks and Checkpoints entries in the left navigation.
    ChecksAndCheckpoints,
    /// The five workspace-wide pages in the left navigation.
    WorkspaceTools,
    /// The Guide button in the header.
    GuideButton,
}

/// One balloon in the interactive Supervisor walkthrough.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TourStep {
    pub target: TourTarget,
    /// Page to display while this step is active, or `None` to return to the page the user opened.
    pub page: Option<Page>,
    pub title: &'static str,
    pub body: &'static str,
}

pub const TOUR_STEPS: &[TourStep] = &[
    TourStep {
        target: TourTarget::SessionTools,
        page: Some(Page::Session),
        title: "One agent at a time",
        body: "These four pages inspect a single session: what the agent did, its context, project checks, and file checkpoints. Pick any open session below to switch.",
    },
    TourStep {
        target: TourTarget::Body,
        page: Some(Page::Session),
        title: "What the agent actually did",
        body: "Read the objective, failing commands, edited files, and context usage straight from the transcript. Action buttons sit on the right of each row.",
    },
    TourStep {
        target: TourTarget::ContextPage,
        page: Some(Page::Context),
        title: "Keep or hand off context",
        body: "When an agent compacts or hits a quota limit, choose which points to keep, remind it, copy as Markdown, or continue the work in another agent.",
    },
    TourStep {
        target: TourTarget::ChecksAndCheckpoints,
        page: Some(Page::Checks),
        title: "Verify and roll back safely",
        body: "Checks runs your tests to prove edits passed. Checkpoints saves snapshots before and after each turn so you can compare or restore files anytime.",
    },
    TourStep {
        target: TourTarget::WorkspaceTools,
        page: Some(Page::Conflicts),
        title: "Watch the whole workspace",
        body: "Catch file or port conflicts, close leftover processes, track quota pace, queue tasks, and inspect installed agents.",
    },
    TourStep {
        target: TourTarget::GuideButton,
        page: None,
        title: "Replay this guide anytime",
        body: "Use ← → to switch pages, ↑ ↓ and Enter for actions, or Esc to close. Click Guide here or press ? whenever you want to see these tips again.",
    },
];

/// Active state of the interactive Supervisor visual guide.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tour {
    pub step: usize,
    /// Page to restore when the guide finishes or is skipped.
    pub return_page: Page,
}

impl Tour {
    pub fn start(return_page: Page) -> Self {
        Self {
            step: 0,
            return_page,
        }
    }

    pub fn current(self) -> &'static TourStep {
        &TOUR_STEPS[self.step.min(TOUR_STEPS.len() - 1)]
    }

    pub fn target_page(self) -> Page {
        self.current().page.unwrap_or(self.return_page)
    }

    pub fn is_last(self) -> bool {
        self.step + 1 >= TOUR_STEPS.len()
    }
}

#[derive(Debug, Clone)]
pub struct Panel {
    pub page: Page,
    /// The session the pages are about.
    pub pane_id: String,
    pub rows: Vec<Row>,
    pub scroll: f32,
    pub nav_scroll: f32,
    /// The button the keyboard is on: its row and its place in it.
    pub focus: Option<(usize, usize)>,
    armed: Option<((usize, usize), Instant)>,
    /// What is in the field of the page, and whether the keyboard writes there.
    pub draft: String,
    pub typing: bool,
    pub known: Known,
    /// Interactive walkthrough balloons when open.
    pub tour: Option<Tour>,
}

impl Panel {
    pub fn new(page: Page, pane_id: String) -> Self {
        Self {
            page,
            pane_id,
            rows: Vec::new(),
            scroll: 0.0,
            nav_scroll: 0.0,
            focus: None,
            armed: None,
            draft: String::new(),
            typing: false,
            known: Known::default(),
            tour: None,
        }
    }

    /// Starts (or restarts) the visual guide and switches to its first page.
    pub fn start_tour(&mut self) {
        let return_page = self.tour.map_or(self.page, |t| t.return_page);
        let tour = Tour::start(return_page);
        self.open_page(tour.target_page());
        self.tour = Some(tour);
    }

    /// Moves to step `index`, updating the displayed page to match.
    pub fn set_tour_step(&mut self, index: usize) -> bool {
        let Some(mut tour) = self.tour else {
            return false;
        };
        let clamped = index.min(TOUR_STEPS.len().saturating_sub(1));
        tour.step = clamped;
        let target_page = tour.target_page();
        if self.page != target_page {
            self.open_page(target_page);
        } else {
            self.nav_scroll = 0.0;
        }
        self.tour = Some(tour);
        true
    }

    /// Advances the guide by one step; returns `false` and closes it after the last step.
    pub fn advance_tour(&mut self) -> bool {
        let Some(tour) = self.tour else {
            return false;
        };
        if tour.is_last() {
            self.finish_tour();
            return false;
        }
        self.set_tour_step(tour.step + 1)
    }

    /// Moves back one step if not already on the first step.
    pub fn retreat_tour(&mut self) -> bool {
        let Some(tour) = self.tour else {
            return false;
        };
        if tour.step == 0 {
            return false;
        }
        self.set_tour_step(tour.step - 1)
    }

    /// Closes the visual guide and restores the page the user originally opened.
    pub fn finish_tour(&mut self) {
        if let Some(tour) = self.tour.take()
            && self.page != tour.return_page
        {
            self.open_page(tour.return_page);
        }
    }

    pub fn open_page(&mut self, page: Page) {
        self.page = page;
        self.scroll = 0.0;
        self.nav_scroll = 0.0;
        self.focus = None;
        self.armed = None;
        self.draft.clear();
        self.typing = false;
        self.rows.clear();
    }

    /// Makes the rows again from what is known now.
    pub fn rebuild(&mut self, view: &WorkspaceView, now: At) {
        let rows = match self.page {
            Page::Session => session_rows(&self.pane_id, &self.known, view, now),
            Page::Checks => check_rows(self, now),
            Page::Context => context_rows(self, view, now),
            Page::Agents => agent_rows(self, view, now),
            Page::Tasks => task_rows(self, view, now),
            Page::Usage => usage_rows(self.known.usage.as_deref(), view, now),
            Page::Checkpoints => checkpoint_rows(&self.pane_id, &self.known, now),
            Page::Conflicts => conflict_rows(view, now),
            Page::Processes => process_rows(self.known.processes.as_ref(), view),
        };
        if rows != self.rows {
            // A button that moved must not take the click meant for another.
            self.armed = None;
            self.rows = rows;
        }
        if self.focus.is_some_and(|at| self.button(at).is_none()) {
            self.focus = None;
        }
    }

    pub fn button(&self, (row, at): (usize, usize)) -> Option<&Button> {
        self.rows.get(row)?.buttons().get(at)
    }

    pub fn is_armed(&self, at: (usize, usize)) -> bool {
        self.armed
            .is_some_and(|(armed, since)| armed == at && since.elapsed() < ARMED_FOR)
    }

    /// What a click on a button does. A dangerous one only gets ready the first time.
    pub fn press(&mut self, at: (usize, usize)) -> Option<Do> {
        let button = self.button(at)?.clone();
        if button.danger && !self.is_armed(at) {
            self.armed = Some((at, Instant::now()));
            return None;
        }
        self.armed = None;
        Some(button.act)
    }

    /// Moves the keyboard to another button. Returns whether there is any.
    pub fn step(&mut self, delta: isize) -> bool {
        let all: Vec<(usize, usize)> = self
            .rows
            .iter()
            .enumerate()
            .flat_map(|(row, r)| (0..r.buttons().len()).map(move |at| (row, at)))
            .collect();
        let Some(last) = all.len().checked_sub(1) else {
            return false;
        };
        let next = match self.focus.and_then(|f| all.iter().position(|b| *b == f)) {
            Some(at) => at.saturating_add_signed(delta).min(last),
            None if delta < 0 => last,
            None => 0,
        };
        self.focus = Some(all[next]);
        true
    }

    pub fn has_field(&self) -> bool {
        self.rows.iter().any(|r| matches!(r, Row::Field { .. }))
    }

    /// Adds text to the field, on one line.
    pub fn write(&mut self, text: &str) {
        let room = MAX_DRAFT.saturating_sub(self.draft.chars().count());
        let text = text.chars().map(|c| if c == '\n' { ' ' } else { c });
        self.draft
            .extend(text.filter(|c| !c.is_control()).take(room));
    }

    /// What Enter does in the field of this page.
    pub fn submit(&mut self) -> Option<Do> {
        let text = std::mem::take(&mut self.draft).trim().to_owned();
        self.typing = false;
        if text.is_empty() {
            return None;
        }
        if self.page == Page::Context {
            return Some(Do::AddPoint(text));
        }
        if self.page == Page::Tasks {
            return Some(Do::AddTask(text));
        }
        let (_, _, known) = self.known.checks.as_ref()?;
        let checks = known.checks.iter().map(|c| c.check.command.clone());
        Some(Do::ChooseChecks(Some(checks.chain([text]).collect())))
    }

    pub fn turn(&mut self, delta: isize) -> Page {
        let at = Page::ALL.iter().position(|p| *p == self.page).unwrap_or(0) as isize;
        let next = (at + delta).rem_euclid(Page::ALL.len() as isize) as usize;
        self.open_page(Page::ALL[next]);
        self.page
    }
}

/// Where everything goes in a window of a given size.
#[derive(Debug, Clone, Copy)]
pub struct PanelLayout {
    pub card: Rect,
    pub header: Rect,
    pub nav: Rect,
    pub body: Rect,
    pub footer: Rect,
}

impl PanelLayout {
    pub fn new(width: f32, height: f32) -> Self {
        let w = (width - 32.0).min(980.0).round();
        let h = (height - 32.0).min(720.0).round();
        let card = Rect::new(
            ((width - w) * 0.5).round(),
            ((height - h) * 0.5).round(),
            w,
            h,
        );
        let (header_h, footer_h) = (48.0, 34.0);
        let nav_w = (w * 0.24).clamp(140.0, 210.0).round();
        let (top, body_h) = (card.y + header_h, h - header_h - footer_h);
        Self {
            card,
            header: Rect::new(card.x, card.y, w, header_h),
            nav: Rect::new(card.x, top, nav_w, body_h),
            body: Rect::new(card.x + nav_w + 1.0, top, w - nav_w - 1.0, body_h),
            footer: Rect::new(card.x, card.y + h - footer_h, w, footer_h),
        }
    }
}

pub fn now() -> At {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |d| d.as_secs())
}

/// `just now`, `4m ago`, `3h ago`, `2d ago`.
pub fn ago(at: At, now: At) -> String {
    match now.saturating_sub(at) {
        0..60 => "just now".into(),
        s @ 60..3600 => format!("{}m ago", s / 60),
        s @ 3600..86_400 => format!("{}h ago", s / 3600),
        s => format!("{}d ago", s / 86_400),
    }
}

pub fn bytes(n: u64) -> String {
    let mib = n as f64 / (1024.0 * 1024.0);
    match mib {
        m if m >= 1024.0 => format!("{:.1} GB", m / 1024.0),
        m if m >= 10.0 => format!("{m:.0} MB"),
        m => format!("{m:.1} MB"),
    }
}

pub fn tokens(n: u64) -> String {
    match n {
        0..1000 => n.to_string(),
        1000..1_000_000 => format!("{:.0}k", n as f64 / 1000.0),
        _ => format!("{:.1}M", n as f64 / 1_000_000.0),
    }
}

pub fn counted(n: usize, one: &str) -> String {
    let plural = match one {
        _ if n == 1 => "",
        _ if one.ends_with("ss") => "es",
        _ => "s",
    };
    format!("{n} {one}{plural}")
}

fn first_line(text: &str) -> &str {
    text.lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .trim()
}

/// `path` as seen from the folder of the session.
fn short(path: &Path, cwd: &Path) -> String {
    let cwd = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
    let home = rulo_core::home_dir();
    if let Ok(inside) = path.strip_prefix(&cwd) {
        return inside.display().to_string();
    }
    match path.strip_prefix(home) {
        Ok(inside) => format!("~/{}", inside.display()),
        Err(_) => path.display().to_string(),
    }
}

/// What the agent is doing, in the words the evidence allows.
pub(crate) fn session_status(s: &SessionView) -> (Tone, &'static str) {
    match (s.status, s.health.map(|h| h.state)) {
        (AgentStatus::Working, Some(HealthState::Quiet)) => (Tone::Warn, "Possibly stalled"),
        (AgentStatus::Working, Some(HealthState::Retrying)) => (Tone::Warn, "Reconnecting"),
        (AgentStatus::Working, Some(HealthState::Thinking)) => (Tone::Busy, "Thinking"),
        (AgentStatus::Working, _) => (Tone::Busy, "Working"),
        (AgentStatus::Blocked, _) => (Tone::Warn, "Waiting for you"),
        (AgentStatus::Failed, _) => (Tone::Bad, "Failed"),
        (AgentStatus::RateLimited, _) => (Tone::Warn, "Stopped at its limit"),
        (AgentStatus::Done, _) => (Tone::Good, "Done"),
        (AgentStatus::Idle, _) => (Tone::Muted, "Idle"),
    }
}

fn state_row(s: &SessionView) -> Row {
    let (tone, title) = session_status(s);
    let mut note = s.display_status_detail().to_owned();
    if let Some(h) = s.health.filter(|h| h.state != HealthState::Active) {
        if h.command {
            note.push_str("  ·  a command is running");
        }
        if h.retries > 0 {
            note.push_str(&format!(
                "  ·  {}",
                counted(h.retries as usize, "reconnection")
            ));
        }
    }
    let row = Row::item(tone, title).note(note);
    let go = Do::Run(Command::FocusSession(s.pane_id.clone()));
    row.button(Button::new("Go to Session", go))
}

fn session_rows(pane_id: &str, known: &Known, view: &WorkspaceView, now: At) -> Vec<Row> {
    let Some(s) = view.session(pane_id) else {
        return vec![Row::Text("This session was closed".into(), Tone::Muted)];
    };
    let mut rows = vec![Row::Heading("Now".into()), state_row(s)];
    if s.git_added + s.git_deleted > 0 {
        let title = format!("+{} -{} uncommitted lines", s.git_added, s.git_deleted);
        let review = Do::Run(Command::ReviewSession(s.pane_id.clone()));
        rows.push(Row::item(Tone::Secondary, title).button(Button::new("Review Changes", review)));
    }
    let journal = match &known.journal {
        Some((of, journal)) if of == pane_id => journal.as_deref(),
        _ if s.agent.is_ai_agent() => {
            rows.push(Row::Text("Reading what it did…".into(), Tone::Muted));
            return rows;
        }
        _ => None,
    };
    let Some(journal) = journal else {
        let why = if s.agent.is_ai_agent() {
            format!(
                "{} keeps no transcript that RULO can read, so only its screen and Git tell what it does.",
                s.agent.display_name()
            )
        } else {
            "There is no agent in this session.".into()
        };
        rows.push(Row::Text(why, Tone::Muted));
        return rows;
    };
    if let Some(objective) = journal.objective() {
        rows.push(Row::Heading("Objective".into()));
        let text: String = objective.chars().take(700).collect();
        rows.push(Row::Text(text, Tone::Primary));
        if let Some(last) = journal.asks.last().filter(|_| journal.asks.len() > 1) {
            let title = format!("Last asked: {}", first_line(&last.text));
            rows.push(Row::item(Tone::Secondary, title).side(ago(last.at, now)));
        }
    }
    let failing = journal.failing();
    if !failing.is_empty() {
        rows.push(Row::Heading("Commands that still fail".into()));
        for run in failing.iter().rev().take(6) {
            let why = run.error.lines().rev().find(|l| !l.trim().is_empty());
            let row = Row::item(Tone::Bad, first_line(&run.command));
            rows.push(
                row.note(why.unwrap_or_default().trim())
                    .side(ago(run.at, now)),
            );
        }
    }
    if !journal.files.is_empty() {
        rows.push(Row::Heading(format!(
            "Files it edited ({})",
            journal.files.len()
        )));
        let mut files: Vec<_> = journal.files.iter().collect();
        files.sort_by_key(|(_, f)| std::cmp::Reverse(f.last));
        for (path, f) in files.iter().take(FILES_SHOWN) {
            let mark = if f.created {
                Tone::Good
            } else {
                Tone::Secondary
            };
            let note = if f.created { "new  ·  " } else { "" };
            let side = format!(
                "{note}{}  ·  {}",
                counted(f.edits as usize, "edit"),
                ago(f.last, now)
            );
            rows.push(Row::item(mark, short(path, &s.cwd)).side(side));
        }
        if files.len() > FILES_SHOWN {
            let more = format!("and {} more", files.len() - FILES_SHOWN);
            rows.push(Row::Text(more, Tone::Muted));
        }
    }
    rows.push(Row::Heading("Conversation".into()));
    let ended = |o| journal.commands.iter().filter(|c| c.outcome == o).count();
    let mut facts = vec![format!(
        "{}, {} failed",
        counted(journal.commands.len(), "command"),
        ended(Outcome::Failed)
    )];
    if journal.tokens.context > 0 {
        facts.push(match journal.tokens.window {
            Some(window) => {
                let used = journal.tokens.context * 100 / window.max(1);
                format!("{used}% of its context in use")
            }
            None => format!("{} tokens in its context", tokens(journal.tokens.context)),
        });
    }
    if let Some(last) = journal.compactions.last() {
        let times = counted(journal.compactions.len(), "time");
        facts.push(format!("compacted {times}, {}", ago(*last, now)));
    }
    if journal.partial {
        facts.push("some of the oldest parts are left out".into());
    }
    rows.push(Row::Text(facts.join("  ·  "), Tone::Secondary));
    let mut outputs: Vec<_> = journal.outputs.iter().filter(|(_, n)| **n > 0).collect();
    outputs.sort_by_key(|(_, n)| std::cmp::Reverse(**n));
    if !outputs.is_empty() {
        let largest = outputs.iter().take(4);
        let largest: Vec<_> = largest
            .map(|(t, n)| format!("{t} {}", bytes(**n)))
            .collect();
        let text = format!("Tools that wrote most into it: {}", largest.join(", "));
        rows.push(Row::Text(text, Tone::Secondary));
    }
    rows
}

/// What an agent has left in its shortest window.
fn remaining(view: &WorkspaceView, agent: AgentKind) -> Option<f32> {
    let quota = view.quota(agent);
    let known = quota.five_hour.is_some() || quota.weekly.is_some();
    let windows = [&quota.five_hour, &quota.weekly].into_iter().flatten();
    let left = windows.map(|w| (100.0 - w.used_percent).max(0.0));
    let left = left.fold(100.0, f32::min);
    match quota.rate_limited {
        true => Some(0.0),
        false => known.then_some(left),
    }
}

fn task_rows(panel: &Panel, view: &WorkspaceView, now: At) -> Vec<Row> {
    let Some(queue) = &panel.known.tasks else {
        return vec![Row::Text("Looking at the tasks…".into(), Tone::Muted)];
    };
    let mut rows = Vec::new();
    let (mark, title, note, button) = if queue.alone {
        let stop = Button::new("Stop That", Do::StartAlone(false));
        let note = "When their agent has quota and nothing is in their way";
        (Tone::Good, "Tasks start by themselves", note, stop)
    } else {
        let start = Button::danger("Let Them Start", Do::StartAlone(true));
        let note = "It spends quota and lets agents change files without you";
        (Tone::Muted, "Tasks wait until you start them", note, start)
    };
    rows.push(Row::item(mark, title).note(note).button(button));
    rows.push(Row::Field {
        value: panel.draft.clone(),
        placeholder: "Write a task and press Enter",
        typing: panel.typing,
    });
    if let Some(s) = view.session(&panel.pane_id) {
        let about = format!(
            "New tasks are for {}, the project of this session.",
            s.project
        );
        rows.push(Row::Text(about, Tone::Muted));
    }
    let mut group = "";
    for one in &queue.tasks {
        let task = &one.task;
        let name = match task.stage {
            Stage::Running { .. } => "Running",
            Stage::Done { .. } => "Done",
            _ => "Waiting",
        };
        if name != group {
            group = name;
            rows.push(Row::Heading(name.into()));
        }
        rows.push(task_row(
            one,
            panel.known.shown_task == Some(task.id),
            view,
            now,
        ));
        if panel.known.shown_task == Some(task.id) {
            rows.extend(task_choices(task, queue, view));
        }
    }
    if queue.tasks.is_empty() {
        let none = "There are none. A task waits here for an agent with quota, for another task \
                    or for its folder to be free, without a session of its own.";
        rows.push(Row::Text(none.into(), Tone::Secondary));
    }
    rows
}

fn task_row(one: &TaskView, open: bool, view: &WorkspaceView, now: At) -> Row {
    let task = &one.task;
    let id = task.id;
    let mut about = Vec::new();
    let agent = task.taken_by.filter(|_| !task.is_waiting()).or(task.agent);
    about.push(agent.map_or("Any agent", |a| a.display_name()).to_owned());
    about.extend(
        task.folder
            .file_name()
            .map(|n| n.to_string_lossy().into_owned()),
    );
    let session = task.pane().and_then(|pane| view.session(pane));
    let mark = match (&task.stage, session) {
        (Stage::Running { .. }, Some(s)) if s.status.is_waiting() => {
            about.push(s.status_detail.clone());
            Tone::Warn
        }
        (Stage::Running { .. }, _) => {
            about.push(format!("Started {}", ago(task.changed, now)));
            Tone::Busy
        }
        (Stage::Done { checks_failed }, _) => {
            about.push(format!("Ended {}", ago(task.changed, now)));
            if *checks_failed {
                about.push("Checks failed".into());
            }
            if *checks_failed {
                Tone::Warn
            } else {
                Tone::Good
            }
        }
        (Stage::Stopped { why }, _) => {
            about.push(why.clone());
            Tone::Bad
        }
        _ => {
            let hold = one.hold.clone();
            let ready = hold.is_none() && !task.held;
            let held = task.held.then(|| "Only when you start it".to_owned());
            about.push(held.or(hold).unwrap_or_else(|| "Ready".into()));
            if ready { Tone::Good } else { Tone::Secondary }
        }
    };
    let mut row = Row::item(mark, task.title.clone()).note(about.join("  ·  "));
    row = match task.priority {
        Priority::High => row.side("High"),
        Priority::Low => row.side("Low"),
        Priority::Normal => row,
    };
    let edit = |change| Do::EditTask { id, change };
    match &task.stage {
        Stage::Running { pane_id, .. } => {
            let go = Do::Run(Command::FocusSession(pane_id.clone()));
            row = row.button(Button::new("Go There", go));
        }
        Stage::Done { .. } => {
            row = row.button(Button::new("Remove", edit(Change::Remove)));
        }
        Stage::Stopped { .. } => {
            let again = edit(Change::Done { done: false });
            row = row.button(Button::new("Wait Again", again));
            row = row.button(Button::new("It Is Done", edit(Change::Done { done: true })));
        }
        _ => {
            let label = if one.hold.is_some() {
                "Start Anyway"
            } else {
                "Start"
            };
            row = row.button(Button::new(label, Do::StartTask(id)));
        }
    }
    if matches!(task.stage, Stage::Waiting | Stage::Stopped { .. }) {
        let label = if open { "Close" } else { "Change" };
        row = row.button(Button::new(label, Do::ShowTask(id)));
    }
    row
}

/// The one after `now` in `all`, and then the first again.
fn following<T: PartialEq + Clone>(all: &[T], now: &T) -> T {
    let at = all.iter().position(|one| one == now);
    all[at.map_or(0, |at| (at + 1) % all.len())].clone()
}

/// What the user can change in a task: a button shows a choice, and a click takes the next one.
fn task_choices(task: &Task, queue: &Queue, view: &WorkspaceView) -> Vec<Row> {
    let id = task.id;
    let choice = |title: &str, now: String, change| {
        let row = Row::item(Tone::Muted, title).indented(1);
        row.button(Button::new(now, Do::EditTask { id, change }))
    };
    let mut rows = vec![Row::Text(task.text.clone(), Tone::Secondary)];

    let there = rulo_core::compat::AGENTS.into_iter();
    let there = there.filter(|a| !view.missing_agents.contains(a));
    let agents: Vec<_> = std::iter::once(None).chain(there.map(Some)).collect();
    let name = task.agent.map_or("Any agent", |a| a.display_name());
    let agent = following(&agents, &task.agent);
    rows.push(choice("Agent", name.into(), Change::Agent { agent }));

    let used = queue.models.iter().filter(|(a, _)| Some(*a) == task.agent);
    let mut models: Vec<_> = used.map(|(_, name)| Some(name.clone())).collect();
    if !models.is_empty() {
        models.insert(0, None);
        let name = task
            .model
            .clone()
            .unwrap_or_else(|| "The one it has set".into());
        let model = following(&models, &task.model);
        rows.push(choice("Model", name, Change::Model { model }));
    }

    let all = [Priority::Normal, Priority::High, Priority::Low];
    let priority = following(&all, &task.priority);
    let name = format!("{:?}", task.priority);
    rows.push(choice("Priority", name, Change::Priority { priority }));

    let held = !task.held;
    let name = if task.held { "No" } else { "Yes" };
    rows.push(choice(
        "May start by itself",
        name.into(),
        Change::Held { held },
    ));

    let others = queue.tasks.iter().map(|t| &t.task);
    let others = others.filter(|t| t.id != id);
    let others =
        others.filter(|t| task.after.contains(&t.id) || !matches!(t.stage, Stage::Done { .. }));
    for other in others.take(OTHERS_SHOWN) {
        let wait = !task.after.contains(&other.id);
        let name = if wait { "No" } else { "Yes" };
        let title = format!("Waits for “{}”", other.title);
        let change = Change::After { id: other.id, wait };
        rows.push(choice(&title, name.into(), change));
    }
    let change = Change::Remove;
    let remove = Button::danger("Remove", Do::EditTask { id, change });
    rows.push(
        Row::item(Tone::Muted, "This task")
            .indented(1)
            .button(remove),
    );
    rows
}

fn agent_rows(panel: &Panel, view: &WorkspaceView, now: At) -> Vec<Row> {
    let Some((agents, _)) = &panel.known.agents else {
        let wait = "Asking each agent for its version…";
        return vec![Row::Text(wait.into(), Tone::Muted)];
    };
    let mut rows = Vec::new();
    let (there, gone): (Vec<_>, Vec<_>) = agents.iter().partition(|a| a.installed);
    for one in there {
        let name = one.agent.display_name();
        rows.push(Row::AgentHeading(
            one.agent,
            match &one.version {
                Some(version) => format!("{name} {version}"),
                None => name.to_owned(),
            },
        ));
        if let Some((before, at)) = &one.changed {
            let title = format!("It was {before} until {}", ago(*at, now));
            rows.push(Row::item(Tone::Secondary, title));
        }
        if !one.still_running.is_empty() {
            let title = format!("A session still runs {}", one.still_running.join(", "));
            let note = "It takes the new version when you start it again";
            rows.push(Row::item(Tone::Secondary, title).note(note));
        }
        for finding in &one.findings {
            let mark = match finding.standing {
                Standing::Works => Tone::Good,
                Standing::Partly => Tone::Warn,
                _ => Tone::Muted,
            };
            let row = Row::item(mark, finding.ability.label()).note(finding.how.clone());
            rows.push(row.side(finding.standing.label()));
        }
    }
    if !gone.is_empty() {
        let names: Vec<_> = gone.iter().map(|a| a.agent.display_name()).collect();
        let text = format!("Not installed: {}", names.join(", "));
        rows.push(Row::Text(text, Tone::Muted));
    }
    rows.push(Row::Heading("Something does not work?".into()));
    let copy = Button::new("Copy Diagnostics", Do::CopyDiagnostics);
    let about = "Versions and what works, for a report about the problem";
    rows.push(
        Row::item(Tone::Secondary, "Diagnostics")
            .note(about)
            .button(copy),
    );
    if let Some(s) = view
        .session(&panel.pane_id)
        .filter(|s| s.agent.is_ai_agent())
    {
        let copy = Button::new("Copy Screen", Do::CopyScreen);
        let about = format!("What “{}” shows now, when RULO misreads it", s.title);
        rows.push(
            Row::item(Tone::Secondary, "Screen")
                .note(about)
                .button(copy),
        );
    }
    let about = "Your name, folders, addresses and the usual shapes of secrets are taken out. \
                 RULO cannot know everything that is private in a screen, so read it before you \
                 share it. Nothing is sent anywhere.";
    rows.push(Row::Text(about.into(), Tone::Muted));
    rows
}

fn usage_rows(known: Option<&[AgentUsage]>, view: &WorkspaceView, now: At) -> Vec<Row> {
    let Some(known) = known else {
        return vec![Row::Text("Adding up…".into(), Tone::Muted)];
    };
    let mut rows = Vec::new();
    for usage in known {
        let agent = usage.agent;
        rows.push(Row::AgentHeading(agent, agent.display_name().into()));
        let quota = view.quota(agent);
        for (name, window) in [("5-hour", &quota.five_hour), ("Weekly", &quota.weekly)] {
            let Some(window) = window else { continue };
            let left = (100.0 - window.used_percent).clamp(0.0, 100.0);
            let mark = match left {
                l if l < 10.0 => Tone::Bad,
                l if l < 30.0 => Tone::Warn,
                _ => Tone::Good,
            };
            let mut row = Row::item(mark, format!("{name} quota  ·  {left:.0}% left"));
            if let Some(at) = window.resets_at.filter(|at| *at > now) {
                row = row.side(format!("resets in {}", format_remaining(at - now)));
            } else if let Some(text) = &window.resets_in {
                row = row.side(format!("resets in {text}"));
            }
            rows.push(row.note("Told by the provider").quota(Some(left)));
        }
        if let Some(pace) = &usage.pace {
            let mut title = format!("About {:.0} points an hour", pace.per_hour);
            if let Some(left) = pace.left {
                title.push_str(&format!(", lasts {}", format_remaining(left)));
            }
            let mark = match pace.risk {
                Some(Risk::High) => Tone::Bad,
                Some(Risk::Medium) => Tone::Warn,
                _ => Tone::Secondary,
            };
            let mut row = Row::item(mark, title).note("Estimated from the last hour");
            if let Some(risk) = pace.risk {
                row = row.side(format!("{} risk of running out", risk.label()));
            }
            rows.push(row);
            if let Some((points, minutes)) = pace.sudden {
                let title = format!("Unusual: {points} points went in {minutes} minutes");
                let note = "Several times what usually goes in that long";
                rows.push(Row::item(Tone::Warn, title).note(note));
            }
            if pace.risk == Some(Risk::High) {
                let others = known.iter().map(|u| u.agent).filter(|a| *a != agent);
                let others = others.filter_map(|a| Some((a, remaining(view, a)?)));
                let best = others.max_by(|a, b| a.1.total_cmp(&b.1));
                if let Some((other, left)) = best.filter(|(_, left)| *left >= 30.0) {
                    let title = format!("{} has {left:.0}% left", other.display_name());
                    rows.push(Row::item(Tone::Good, title).note("You could continue there"));
                }
            }
        }
        for (pane, count) in usage.sessions.iter().take(5) {
            let title = view.session(pane).map(|s| s.display_title().to_owned());
            let title = title.unwrap_or_else(|| "A closed session".into());
            let row = Row::item(Tone::Secondary, title).note("Counted in its transcript");
            rows.push(row.side(format!("{} tokens in the last hour", tokens(*count))));
        }
        let mut spans = Vec::new();
        for span in &usage.spans {
            let mut told = Vec::new();
            if let Some(points) = span.week_points.filter(|p| *p > 0.0) {
                told.push(format!("{points:.0} points of the weekly quota"));
            }
            if span.tokens > 0 {
                told.push(format!("{} tokens", tokens(span.tokens)));
            }
            if !told.is_empty() {
                let name = match span.hours {
                    24 => "Last day",
                    168 => "Last week",
                    _ => "Last month",
                };
                spans.push(format!("{name}: {}", told.join(", ")));
            }
        }
        for (name, list) in [("By project", &usage.projects), ("By model", &usage.models)] {
            let list = list.iter().filter(|(n, _)| !n.is_empty()).take(5);
            let list: Vec<_> = list.map(|(n, c)| format!("{n} {}", tokens(*c))).collect();
            if !list.is_empty() {
                spans.push(format!("{name}, last week: {}", list.join(", ")));
            }
        }
        if !spans.is_empty() {
            rows.push(Row::Text(spans.join("\n"), Tone::Secondary));
        }
    }
    let since = known.iter().map(|u| u.since).min();
    let about = match since {
        None => "Nothing is known yet. The quotas come from the providers, and the tokens from \
                 the transcripts of Claude Code and Codex."
            .to_owned(),
        Some(since) => format!(
            "The percentages are the provider's own, the tokens are counted in the transcripts of \
             Claude Code and Codex on this computer without those read from a cache, and the \
             rates are estimates. How tokens turn into quota is not public, so they are not \
             converted. Records since {}.",
            ago(since, now)
        ),
    };
    rows.push(Row::Text(about, Tone::Muted));
    rows
}

/// The agents that can take over a task of `agent`, the ones with most quota left first.
fn successors(view: &WorkspaceView, agent: AgentKind) -> Vec<(AgentKind, Option<f32>)> {
    let all = [
        AgentKind::Claude,
        AgentKind::Codex,
        AgentKind::Agy,
        AgentKind::Gemini,
        AgentKind::OpenCode,
    ];
    let there = |a: &AgentKind| *a != agent && !view.missing_agents.contains(a);
    let others = all.into_iter().filter(there);
    let mut others: Vec<_> = others.map(|a| (a, remaining(view, a))).collect();
    others.sort_by(|a, b| b.1.unwrap_or(-1.0).total_cmp(&a.1.unwrap_or(-1.0)));
    others
}

/// Another agent has quota for a task that stopped at a limit.
pub fn can_hand_off(view: &WorkspaceView, agent: AgentKind) -> bool {
    let others = successors(view, agent);
    others
        .iter()
        .any(|(_, left)| left.is_some_and(|l| l >= 20.0))
}

fn context_rows(panel: &Panel, view: &WorkspaceView, now: At) -> Vec<Row> {
    let Some(s) = view.session(&panel.pane_id) else {
        return vec![Row::Text("This session was closed".into(), Tone::Muted)];
    };
    if !s.agent.is_ai_agent() {
        let none = "There is no agent in this session.";
        return vec![Row::Text(none.into(), Tone::Muted)];
    }
    let told = panel.known.context.as_ref();
    let Some(told) = told.filter(|t| t.pane_id == panel.pane_id) else {
        let wait = "Gathering what it was told and did…";
        return vec![Row::Text(wait.into(), Tone::Muted)];
    };
    let context = &told.context;
    let mut rows = Vec::new();
    if let Some(at) = context.compacted {
        let title = format!("Context compacted {}", ago(at, now));
        let note = "Add a reminder to the prompt. Press Enter to send.";
        let button = Button::new("Remind agent", Do::Remind);
        rows.push(Row::item(Tone::Warn, title).note(note).button(button));
    }
    let choices = successors(view, s.agent);
    if choices.is_empty() {
        rows.push(Row::Text(
            "No other agents installed. Copy the context below to share it.".into(),
            Tone::Secondary,
        ));
    } else {
        rows.push(Row::Heading("Continue with another agent".into()));
    }
    for &(agent, left) in &choices {
        let (mark, label) = match left {
            None => (Tone::Secondary, "Unknown".to_owned()),
            Some(0.0) => (Tone::Bad, "At limit".to_owned()),
            Some(left) if left < 1.0 => (Tone::Warn, "<1% left".to_owned()),
            Some(left) if left < 20.0 => (Tone::Warn, format!("{left:.0}% left")),
            Some(left) => (Tone::Good, format!("{left:.0}% left")),
        };
        let row = Row::item(mark, agent.display_name())
            .side(label)
            .quota(left);
        rows.push(row.button(Button::new("Continue", Do::HandOff(agent))));
    }
    if !choices.is_empty() {
        rows.push(Row::Text(
            "Opens in the same folder. Review the prompt and press Enter to send.".into(),
            Tone::Muted,
        ));
    }
    if context.hidden > 0 {
        rows.push(Row::Text(
            format!(
                "{} hidden. Check for anything the filter missed.",
                counted(context.hidden, "possible secret"),
            ),
            Tone::Warn,
        ));
    }
    let copy = Button::new("Copy as Markdown", Do::CopyContext);
    let out = context.points.iter().filter(|p| p.left_out).count();
    let going = counted(context.points.len() - out, "point");
    let later = Button::new("Add to Tasks", Do::QueueContext);
    let all = Row::item(Tone::Primary, format!("{going} selected"));
    let mut all = all.button(later).button(copy);
    if out > 0 {
        all = all.side(format!("{out} left out"));
    }
    rows.push(all);

    let mut section = None;
    for point in &context.points {
        if section != Some(point.section) {
            section = Some(point.section);
            rows.push(Row::Heading(point.section.label().into()));
        }
        let first = first_line(&point.text);
        let whole = first.trim() == point.text.trim() && first.chars().count() <= LONG_POINT;
        let shown = panel.known.shown_point == Some(point.id);
        let mark = if point.left_out {
            Tone::Muted
        } else {
            Tone::Secondary
        };
        let mut row = Row::item(mark, first);
        if point.left_out {
            row = row.note("Left out");
        } else if point.own {
            row = row.note("You added it");
        }
        if !whole {
            let label = if shown { "Hide" } else { "Show" };
            row = row.button(Button::new(label, Do::ShowPoint(point.id)));
        }
        let keep = Do::KeepPoint {
            id: point.id,
            keep: point.left_out,
        };
        let label = match (point.left_out, point.own) {
            (true, _) => "Put Back",
            (_, true) => "Remove",
            _ => "Leave Out",
        };
        rows.push(row.button(Button::new(label, keep)));
        if shown && !whole {
            rows.push(Row::Text(point.text.clone(), Tone::Secondary));
        }
    }
    rows.push(Row::Field {
        value: panel.draft.clone(),
        placeholder: "Add an instruction it must not lose",
        typing: panel.typing,
    });
    if !context.unknown.is_empty() {
        rows.push(Row::Heading("What is not known".into()));
        rows.push(Row::Text(context.unknown.join("\n"), Tone::Muted));
    }
    rows
}

fn check_rows(panel: &Panel, now: At) -> Vec<Row> {
    let known = panel.known.checks.as_ref();
    let Some((_, folder, found)) = known.filter(|(pane, _, _)| *pane == panel.pane_id) else {
        return vec![Row::Text(
            "Looking for the checks of the project…".into(),
            Tone::Muted,
        )];
    };
    let (tone, title, why) = match found.level {
        None => (
            Tone::Muted,
            "Nothing to verify",
            "The agent edited no files lately.",
        ),
        Some(Level::Verified) => (
            Tone::Good,
            "Verified",
            "Every check passed over the files as they are now.",
        ),
        Some(Level::Failed) => (
            Tone::Bad,
            "Checks failed",
            "Something did not pass, whatever the agent says.",
        ),
        Some(Level::Outdated) => (
            Tone::Warn,
            "Outdated",
            "The checks passed, and files changed after them.",
        ),
        Some(Level::ReviewNeeded) if found.rewrote.is_some() => (
            Tone::Warn,
            "Review needed",
            "The checks passed, but the agent edited a file that decides what they do.",
        ),
        Some(Level::ReviewNeeded) => (
            Tone::Warn,
            "Review needed",
            "This project has no checks that RULO knows.",
        ),
        Some(_) => (Tone::Warn, "Unverified", "Not every check has passed yet."),
    };
    let mut status = Row::item(tone, title).note(why);
    if found.files > 0 {
        status = status.side(format!("{} edited", counted(found.files as usize, "file")));
    }
    if found.running.is_some() {
        status = status.button(Button::new("Stop", Do::StopChecks));
    } else if !found.checks.is_empty() {
        status = status.button(Button::new("Run All", Do::RunChecks(None)));
    }
    let mut rows = vec![status];
    if let Some(path) = &found.rewrote {
        rows.push(Row::item(
            Tone::Warn,
            format!("It edited {}", short(path, folder)),
        ));
    }
    rows.push(Row::Heading(format!("Checks of {}", short_home(folder))));
    let commands: Vec<String> = found
        .checks
        .iter()
        .map(|c| c.check.command.clone())
        .collect();
    for (at, checked) in found.checks.iter().enumerate() {
        let command = &checked.check.command;
        let running = found.running.as_ref() == Some(command);
        let (tone, note) = match &checked.proof {
            _ if running => (Tone::Busy, "Running…".to_owned()),
            None => (Tone::Muted, "Not run since the agent began".to_owned()),
            Some(proof) => {
                let who = if proof.by_agent { "the agent" } else { "you" };
                let how = if proof.passed { "Passed" } else { "Failed" };
                let mut note = format!("{how}  ·  {}  ·  run by {who}", ago(proof.at, now));
                if proof.partial {
                    note.push_str(&format!("  ·  only a part: {}", proof.command));
                }
                if proof.outdated {
                    note.push_str("  ·  files changed since");
                }
                let tone = match proof {
                    p if !p.passed => Tone::Bad,
                    p if p.partial || p.outdated => Tone::Warn,
                    _ => Tone::Good,
                };
                (tone, note)
            }
        };
        let title = format!("{}  ·  {command}", checked.check.proves.label());
        let mut row = Row::item(tone, title).note(note);
        if found.running.is_none() {
            row = row.button(Button::new("Run", Do::RunChecks(Some(command.clone()))));
        }
        let mut others = commands.clone();
        others.remove(at);
        rows.push(row.button(Button::new("Remove", Do::ChooseChecks(Some(others)))));
        if let Some(proof) = checked.proof.as_ref().filter(|p| !p.passed && !running) {
            let lines: Vec<&str> = proof.output.lines().collect();
            let end = lines[lines.len().saturating_sub(OUTPUT_SHOWN)..].join("\n");
            rows.push(Row::Text(end, Tone::Secondary));
        }
    }
    rows.push(Row::Field {
        value: panel.draft.clone(),
        placeholder: "Add a command that checks this project",
        typing: panel.typing,
    });
    if found.chosen {
        let row = Row::item(Tone::Muted, "These are your own checks");
        let act = Do::ChooseChecks(None);
        rows.push(row.button(Button::new("Use the Detected Ones", act)));
    }
    let limits = "A check only tells what it looks at. That the task was understood, or that a \
                  screen looks right, is still for you to see. RULO runs a check only when you \
                  ask, with your shell, in the folder of the project.";
    rows.push(Row::Text(limits.into(), Tone::Muted));
    rows
}

fn short_home(path: &Path) -> String {
    match path.strip_prefix(rulo_core::home_dir()) {
        Ok(inside) => format!("~/{}", inside.display()),
        Err(_) => path.display().to_string(),
    }
}

fn checkpoint_title(c: &Checkpoint) -> String {
    match c.kind {
        Kind::Before => format!("Before {} began to work", c.agent),
        Kind::After if c.label.is_empty() => format!("After {}", c.agent),
        Kind::After => c.label.clone(),
        _ if c.label.is_empty() => "Checkpoint".into(),
        _ => c.label.clone(),
    }
}

fn checkpoint_rows(pane_id: &str, known: &Known, now: At) -> Vec<Row> {
    let Some(kept) = known.checkpoints.as_ref().filter(|k| k.pane_id == pane_id) else {
        return vec![Row::Text("Looking for checkpoints…".into(), Tone::Muted)];
    };
    if let Some(problem) = &kept.problem {
        return vec![Row::Text(problem.clone(), Tone::Muted)];
    }
    let about = "Copies of this repository from before and after each turn of an agent. They are \
                 kept apart from your Git history, without files that hold secrets or are over 5 MB. \
                 Going back keeps what there is now as one more checkpoint.";
    let now_row = Row::item(Tone::Secondary, "Now");
    let take = Button::new("Save Checkpoint", Do::TakeCheckpoint);
    let mut rows = vec![Row::Text(about.into(), Tone::Muted), now_row.button(take)];
    for c in &kept.list {
        let tone = match c.kind {
            Kind::After => Tone::Good,
            Kind::Safety => Tone::Warn,
            _ => Tone::Secondary,
        };
        let mut note = vec![ago(c.at, now)];
        note.extend((c.kind == Kind::After).then(|| c.agent.clone()));
        note.extend(c.branch.clone());
        if c.files > 0 {
            let files = counted(c.files as usize, "file");
            note.push(format!("{files} +{} -{}", c.added, c.removed));
        }
        if c.left_out > 0 {
            note.push(format!("{} left out", counted(c.left_out as usize, "file")));
        }
        let open = known.files.as_ref().filter(|(id, _)| *id == c.id);
        let label = if open.is_some() {
            "Hide Files"
        } else {
            "Files"
        };
        let all = Do::Restore {
            id: c.id,
            path: None,
        };
        let row = Row::item(tone, checkpoint_title(c)).note(note.join("  ·  "));
        rows.push(
            row.button(Button::new(label, Do::ShowFiles(c.id)))
                .button(Button::new("Compare", Do::CompareCheckpoint(c.id)))
                .button(Button::new("New Branch", Do::BranchFrom(c.id)))
                .button(Button::danger("Restore All", all)),
        );
        let Some((_, files)) = open else { continue };
        match files {
            None => rows.push(Row::Text("Comparing it with now…".into(), Tone::Muted)),
            Some(files) if files.is_empty() => {
                rows.push(Row::Text("Nothing changed since then".into(), Tone::Muted));
            }
            Some(files) => {
                for file in files.iter().take(CHANGES_SHOWN) {
                    let (tone, label) = match (file.new, file.deleted) {
                        (true, _) => (Tone::Good, "Remove File"),
                        (_, true) => (Tone::Bad, "Bring Back"),
                        _ => (Tone::Secondary, "Restore File"),
                    };
                    let act = Do::Restore {
                        id: c.id,
                        path: Some(file.path.clone()),
                    };
                    let row = Row::item(tone, &file.path).indented(1);
                    let row = row.side(format!("+{} -{}", file.added, file.removed));
                    rows.push(row.button(Button::danger(label, act)));
                }
                if files.len() > CHANGES_SHOWN {
                    let more = format!("and {} more", files.len() - CHANGES_SHOWN);
                    rows.push(Row::Text(more, Tone::Muted));
                }
            }
        }
    }
    if kept.list.is_empty() {
        let none = "There are none yet. The next turn of an agent in this repository makes one.";
        rows.push(Row::Text(none.into(), Tone::Secondary));
    }
    rows
}

/// What happened, short enough for the sidebar.
pub fn conflict_title(conflict: &Conflict) -> String {
    let name = |path: &Path| {
        let name = path.file_name().unwrap_or(path.as_os_str());
        name.to_string_lossy().into_owned()
    };
    match &conflict.what {
        What::SameFile { path } => {
            format!("{} agents edited {}", conflict.panes.len(), name(path))
        }
        What::EditedOutside { path } => format!("{} changed outside its agent", name(path)),
        What::BranchChanged { to, .. } => format!("The branch changed to {to}"),
        What::SamePort { port } => format!("Port {port} is taken by another session"),
        What::SameFolder { root } => {
            format!("{} agents work in {}", conflict.panes.len(), name(root))
        }
        What::PendingChanges { files, .. } => {
            let files = counted(*files as usize, "file");
            format!("Another agent left {files} without committing")
        }
        What::WorktreesOverlap { path, files } => match files {
            0 | 1 => format!("Two worktrees edit {}", name(path)),
            n => format!("Two worktrees edit {} and {} more", name(path), n - 1),
        },
        What::Unknown => "Something this version cannot describe".into(),
    }
}

fn conflict_rows(view: &WorkspaceView, now: At) -> Vec<Row> {
    if view.conflicts.is_empty() {
        let nothing = "No agent is in the way of another. RULO tells you when two of them edit \
                       the same file, when the branch changes under one, or when they want the \
                       same port.";
        return vec![Row::Text(nothing.into(), Tone::Muted)];
    }
    let mut rows = Vec::new();
    for conflict in &view.conflicts {
        let panes = conflict.panes.iter();
        let who: Vec<_> = panes.filter_map(|p| view.session(p)).collect();
        rows.push(Row::Heading(conflict_title(conflict)));
        let why = match &conflict.what {
            What::SameFile { path } => {
                format!(
                    "{}: one agent may undo what the other wrote.",
                    path.display()
                )
            }
            What::EditedOutside { path } => format!(
                "{} was changed after the agent's last edit, by something no transcript names: an \
                 editor, a script or another program.",
                path.display()
            ),
            What::BranchChanged { from, .. } => {
                format!("The agent began its work on {from} and did not change the branch itself.")
            }
            What::SamePort { .. } => "Its command failed because the port was in use.".into(),
            What::SameFolder { root } => format!(
                "They share {}. That is fine while they touch different files.",
                root.display()
            ),
            What::PendingChanges { .. } => {
                "Commit or review them first, so the work of both does not end in one change."
                    .into()
            }
            What::WorktreesOverlap { .. } => {
                "Nothing is lost now, but the changes will meet when the branches are merged."
                    .into()
            }
            What::Unknown => "Update RULO to know more.".into(),
        };
        rows.push(Row::Text(why, Tone::Secondary));
        for s in &who {
            let title = format!("{}  ·  {}", s.agent.display_name(), s.display_title());
            let working = s.status == AgentStatus::Working;
            let tone = if working { Tone::Busy } else { Tone::Muted };
            let compare = Do::Run(Command::ReviewSession(s.pane_id.clone()));
            let go = Do::Run(Command::FocusSession(s.pane_id.clone()));
            let row = Row::item(tone, title).note(s.display_status_detail());
            // Their files have nothing to do with a port.
            let row = match conflict.what {
                What::SamePort { .. } => row,
                _ => row.button(Button::new("Compare Changes", compare)),
            };
            rows.push(row.button(Button::new("Go", go)));
        }
        let mut row = Row::item(Tone::Secondary, "What now?").side(ago(conflict.at, now));
        let same_place = !matches!(
            conflict.what,
            What::SamePort { .. } | What::WorktreesOverlap { .. }
        );
        if let Some(s) = who.last().filter(|_| same_place) {
            let tree = Do::Run(Command::NewWorktree(s.pane_id.clone()));
            row = row.button(Button::new("Create Worktree", tree));
        }
        rows.push(row.button(Button::new("Continue", Do::DismissConflict(conflict.id))));
    }
    rows
}

fn process_row(p: &ProcessInfo) -> Row {
    let mark = match p.kind {
        _ if p.growing => Tone::Warn,
        ProcessKind::Shell | ProcessKind::Helper => Tone::Muted,
        ProcessKind::Agent => Tone::Primary,
        ProcessKind::Server => Tone::Good,
        _ => Tone::Secondary,
    };
    let mut note = vec![p.kind.label().to_owned()];
    for port in &p.ports {
        note.push(format!("port {port}"));
    }
    if p.growing {
        note.push("its memory keeps growing".into());
    }
    if p.shared {
        note.push("shared, so RULO leaves it alone".into());
    }
    note.push(p.command.chars().take(160).collect());
    let mut side = bytes(p.rss_bytes);
    if p.cpu_percent > 0 {
        side = format!("{}%  ·  {side}", p.cpu_percent);
    }
    let row = Row::item(mark, &p.name).note(note.join("  ·  ")).side(side);
    if !p.may_close() {
        return row;
    }
    let act = Do::CloseProcess {
        pid: p.pid,
        started: p.started.clone(),
    };
    row.button(Button::danger("Close", act))
}

fn process_rows(processes: Option<&Processes>, view: &WorkspaceView) -> Vec<Row> {
    let Some(found) = processes else {
        return vec![Row::Text("Looking at the processes…".into(), Tone::Muted)];
    };
    let mut rows = Vec::new();
    match found.pressure {
        Pressure::Normal => {}
        Pressure::High => rows.push(Row::item(Tone::Warn, "This computer is low on memory")),
        Pressure::Critical => {
            rows.push(Row::item(
                Tone::Bad,
                "This computer is almost out of memory",
            ));
        }
    }
    if !found.left_behind.is_empty() {
        rows.push(Row::Heading("Left behind".into()));
        let why = "They were started in a session of RULO and run on without it.";
        rows.push(Row::Text(why.into(), Tone::Muted));
        for left in &found.left_behind {
            let whose = if left.session_open {
                format!("detached from {}", left.project)
            } else {
                format!("its session in {} was closed", left.project)
            };
            let Row::Item { note, .. } = process_row(&left.process) else {
                continue;
            };
            rows.push(process_row(&left.process).note(format!("{whose}  ·  {note}")));
        }
    }
    if !found.repeated.is_empty() {
        rows.push(Row::Heading("Repeated MCP servers".into()));
        for r in &found.repeated {
            let mark = if r.same_session {
                Tone::Warn
            } else {
                Tone::Secondary
            };
            let note = if r.same_session {
                "One session runs it more than once. Its agent may have it configured twice."
            } else {
                "Each agent starts its own copy."
            };
            let row = Row::item(mark, format!("{} ×{}", r.name, r.copies)).note(note);
            rows.push(row.side(bytes(r.rss_bytes)));
        }
    }
    let mut sessions: Vec<(&SessionView, &Vec<ProcessInfo>, u64)> = view
        .sessions
        .iter()
        .filter_map(|s| {
            let processes = found.panes.get(&s.pane_id)?;
            Some((s, processes, processes.iter().map(|p| p.rss_bytes).sum()))
        })
        .collect();
    sessions.sort_by_key(|(_, _, rss)| std::cmp::Reverse(*rss));
    for (s, processes, rss) in sessions {
        let title = format!("{}  ·  {}  ·  {}", s.project, s.display_title(), bytes(rss));
        rows.push(Row::Heading(title));
        rows.extend(
            processes
                .iter()
                .map(|p| process_row(p).indented(p.depth.min(5))),
        );
    }
    if rows.is_empty() {
        rows.push(Row::Text("No processes to show".into(), Tone::Muted));
    }
    rows
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use rulo_core::journal::{Ask, CommandRun, FileTouch, Tokens};
    use rulo_core::process_table::{LeftBehind, Repeated};

    pub(crate) fn journal() -> Journal {
        let run = |command: &str, at, outcome, error: &str| CommandRun {
            command: command.into(),
            cwd: "/Users/dev/gateway-api".into(),
            at,
            ended: at + 9,
            outcome,
            error: error.into(),
        };
        let touch = |last, edits, created| FileTouch {
            first: last - 60,
            last,
            edits,
            created,
        };
        Journal {
            asks: vec![
                Ask {
                    text: "Refresh expired sessions instead of logging the user out.\nDo not touch the mobile client.".into(),
                    at: 1000,
                },
                Ask {
                    text: "Also cover the case without a token".into(),
                    at: 4000,
                },
            ],
            files: [
                ("/Users/dev/gateway-api/src/auth/session.rs".into(), touch(4600, 7, false)),
                ("/Users/dev/gateway-api/src/auth/tokens.rs".into(), touch(4200, 2, true)),
                ("/Users/dev/gateway-api/tests/refresh.rs".into(), touch(4400, 3, true)),
            ]
            .into(),
            commands: vec![
                run("cargo test -p auth", 4300, Outcome::Failed, "test refresh_without_token ... FAILED\nerror: test failed, to rerun pass `-p auth`"),
                run("cargo clippy", 4500, Outcome::Passed, ""),
            ],
            compactions: vec![3000],
            last_message: "The refresh works. One test still fails.".into(),
            tokens: Tokens {
                used: 480_000,
                context: 151_000,
                window: None,
            },
            last_event: 4600,
            turn_started: 4000,
            ..Journal::default()
        }
    }

    pub(crate) fn usage() -> Vec<AgentUsage> {
        use rulo_core::usage::{Pace, Span};
        let span = |hours, points, tokens| Span {
            hours,
            week_points: Some(points),
            tokens,
        };
        let claude = AgentUsage {
            agent: AgentKind::Claude,
            pace: Some(Pace {
                per_hour: 12.0,
                left: Some(10_200),
                risk: Some(Risk::High),
                sudden: Some((18, 12)),
            }),
            spans: vec![span(24, 14.0, 820_000), span(168, 61.0, 4_100_000)],
            projects: vec![
                ("gateway-api".into(), 3_000_000),
                ("storefront".into(), 1_100_000),
            ],
            models: vec![("claude-opus-5-6".into(), 4_100_000)],
            sessions: vec![("p1".into(), 240_000)],
            since: 1000,
        };
        let codex = AgentUsage {
            agent: AgentKind::Codex,
            pace: None,
            spans: vec![span(24, 0.0, 0)],
            projects: Vec::new(),
            models: Vec::new(),
            sessions: Vec::new(),
            since: 1000,
        };
        vec![claude, codex]
    }

    pub(crate) fn told() -> Told {
        use rulo_core::context::{Point, Section};
        let point = |id, section, text: &str| Point {
            id,
            section,
            text: text.into(),
            left_out: id == 4,
            own: id == 5,
        };
        let points = vec![
            point(
                1,
                Section::Objective,
                "Refactor the session store so that it survives a restart\nKeep the public API.",
            ),
            point(2, Section::Rules, "Do not change the public API"),
            point(3, Section::Rules, "Never push"),
            point(4, Section::Rules, "No new dependencies"),
            point(5, Section::Rules, "Ask before a migration"),
            point(6, Section::Decisions, "Which store? → SQLite"),
            point(7, Section::Done, "Move the store behind a trait"),
            point(8, Section::Next, "Migrate the old sessions"),
            point(9, Section::Files, "+212 -96 src/session/store.rs"),
        ];
        Told {
            pane_id: "p1".into(),
            context: Context {
                points,
                compacted: Some(4700),
                unknown: vec![
                    "The conversation was compacted, so the agent may have lost details".into(),
                ],
                hidden: 1,
            },
            handoff: "# Continue".into(),
            reminder: "Your conversation was compacted".into(),
        }
    }

    #[test]
    fn handoff_keeps_unknown_quota_distinct_from_an_exhausted_limit() {
        let mut view = crate::test_workspace::sample_view();
        view.quotas
            .entry(AgentKind::Codex)
            .or_default()
            .rate_limited = true;
        let mut panel = Panel::new(Page::Context, "p1".into());
        panel.known.context = Some(told());
        panel.rebuild(&view, 5000);
        let choices: Vec<_> = panel
            .rows
            .iter()
            .filter_map(|row| {
                let Row::Item { buttons, side, .. } = row else {
                    return None;
                };
                let Do::HandOff(agent) = buttons.first()?.act else {
                    return None;
                };
                Some((agent, side.as_str()))
            })
            .collect();
        assert_eq!(
            choices,
            [
                (AgentKind::Agy, "80% left"),
                (AgentKind::Codex, "At limit"),
                (AgentKind::Gemini, "Unknown"),
                (AgentKind::OpenCode, "Unknown"),
            ]
        );
    }

    #[test]
    fn the_context_can_be_read_and_changed_before_it_goes_anywhere() {
        let mut panel = Panel::new(Page::Context, "p1".into());
        let view = crate::test_workspace::sample_view();
        panel.rebuild(&view, 5000);
        assert!(
            matches!(&panel.rows[0], Row::Text(..)),
            "nothing is known yet"
        );
        panel.known.context = Some(told());
        panel.rebuild(&view, 5000);
        let acts = |panel: &Panel| -> Vec<Do> {
            let buttons = panel.rows.iter().flat_map(|r| r.buttons());
            buttons.map(|b| b.act.clone()).collect()
        };
        let all = acts(&panel);
        assert_eq!(all[0], Do::Remind);
        assert!(all.contains(&Do::HandOff(AgentKind::Codex)));
        assert!(
            !all.contains(&Do::HandOff(AgentKind::Claude)),
            "its own agent"
        );
        assert!(all.contains(&Do::KeepPoint { id: 3, keep: false }));
        assert!(all.contains(&Do::KeepPoint { id: 4, keep: true }));
        let whole = |panel: &Panel| {
            let mut rows = panel.rows.iter();
            rows.any(|r| matches!(r, Row::Text(t, _) if t.contains("Keep the public API.")))
        };
        assert!(!whole(&panel) && all.contains(&Do::ShowPoint(1)));
        panel.known.shown_point = Some(1);
        panel.rebuild(&view, 5000);
        assert!(whole(&panel));
        panel.write("Use tabs");
        assert_eq!(panel.submit(), Some(Do::AddPoint("Use tabs".into())));
    }

    pub(crate) fn queue() -> Queue {
        let task = |id, title: &str, agent, stage, hold: Option<&str>| TaskView {
            task: Task {
                id,
                title: title.into(),
                text: format!("{title}, and keep the public API"),
                folder: "/w/gateway-api".into(),
                agent,
                model: None,
                priority: Priority::Normal,
                after: Vec::new(),
                held: false,
                stage,
                taken_by: agent,
                changed: 4000,
            },
            hold: hold.map(str::to_owned),
        };
        let running = Stage::Running {
            pane_id: "p2".into(),
            told: Some(4000),
            worked: true,
            quiet: None,
        };
        let done = Stage::Done {
            checks_failed: false,
        };
        let stopped = Stage::Stopped {
            why: "Its session was closed".into(),
        };
        let (claude, codex) = (Some(AgentKind::Claude), Some(AgentKind::Codex));
        let limit = "Waiting for quota of Claude Code, resets in 2h 5m";
        let mut tasks = vec![
            task(2, "Review the tests", codex, running, None),
            task(
                1,
                "Make the renderer faster",
                claude,
                Stage::Waiting,
                Some(limit),
            ),
            task(3, "Update the documentation", None, Stage::Waiting, None),
            task(
                4,
                "Review the implementation",
                claude,
                Stage::Waiting,
                Some("Waiting for “Make the renderer faster”"),
            ),
            task(5, "Measure the memory", codex, stopped, None),
            task(6, "Fix the login", codex, done, None),
        ];
        tasks[1].task.priority = Priority::High;
        tasks[3].task.after = vec![1];
        Queue {
            tasks,
            alone: false,
            models: vec![(AgentKind::Claude, "claude-opus-5-6".into())],
        }
    }

    #[test]
    fn the_tasks_page_tells_what_each_waits_for_and_changes_it() {
        let view = crate::test_workspace::sample_view();
        let mut panel = Panel::new(Page::Tasks, "p1".into());
        panel.known.tasks = Some(queue());
        panel.rebuild(&view, 5000);
        let shown = format!("{:?}", panel.rows);
        for text in [
            "Tasks wait until you start them",
            "Waiting for quota of Claude Code, resets in 2h 5m",
            "Any agent  ·  gateway-api  ·  Ready",
            "Its session was closed",
            "Start Anyway",
        ] {
            assert!(shown.contains(text), "{text} in {shown}");
        }
        let press = |panel: &mut Panel, label: &str| {
            let at = panel.rows.iter().enumerate().find_map(|(row, r)| {
                let at = r.buttons().iter().position(|b| b.label == label)?;
                Some((row, at))
            });
            panel.press(at.unwrap_or_else(|| panic!("no button {label}")))
        };
        assert_eq!(press(&mut panel, "Let Them Start"), None, "it asks again");
        assert_eq!(
            press(&mut panel, "Let Them Start"),
            Some(Do::StartAlone(true))
        );

        panel.known.shown_task = Some(1);
        panel.rebuild(&view, 5000);
        let edit = |change| Some(Do::EditTask { id: 1, change });
        let agent = Some(AgentKind::Codex);
        assert_eq!(
            press(&mut panel, "Claude Code"),
            edit(Change::Agent { agent })
        );
        let model = Some("claude-opus-5-6".to_owned());
        assert_eq!(
            press(&mut panel, "The one it has set"),
            edit(Change::Model { model })
        );
        let priority = Priority::Low;
        assert_eq!(
            press(&mut panel, "High"),
            edit(Change::Priority { priority })
        );

        panel.draft = "  A new one ".into();
        assert_eq!(panel.submit(), Some(Do::AddTask("A new one".into())));
    }

    /// What works with three agents, one of them after an update and one that is not there.
    pub(crate) fn agents() -> Vec<AgentCompat> {
        use rulo_core::compat::{Ability, Finding};
        let finding = |ability, standing, how: &str| Finding {
            ability,
            standing,
            how: how.into(),
        };
        let one = |agent, version: Option<&str>, findings| AgentCompat {
            agent,
            installed: version.is_some(),
            version: version.map(str::to_owned),
            changed: None,
            still_running: Vec::new(),
            findings,
        };
        use Standing::{NotSeen, Partly, Works};
        let mut claude = one(
            AgentKind::Claude,
            Some("2.1.358"),
            vec![
                finding(Ability::Status, Works, "It tells RULO its own state"),
                finding(Ability::Questions, Works, "You can answer them from RULO"),
                finding(Ability::Quota, NotSeen, "It worked in 2.1.350"),
            ],
        );
        claude.changed = Some(("2.1.350".into(), 1000));
        claude.still_running = vec!["2.1.350".into()];
        let codex = one(
            AgentKind::Codex,
            Some("0.180.0"),
            vec![finding(
                Ability::Status,
                Partly,
                "It tells its state, but not always the right one. RULO checks it against the screen",
            )],
        );
        vec![claude, codex, one(AgentKind::Gemini, None, Vec::new())]
    }

    #[test]
    fn the_agents_page_tells_versions_and_what_works() {
        let mut view = crate::test_workspace::sample_view();
        let mut panel = Panel::new(Page::Agents, "p1".into());
        panel.rebuild(&view, 5000);
        assert_eq!(panel.rows.len(), 1, "it is still asking");
        panel.known.agents = Some((agents(), "RULO".into()));
        panel.rebuild(&view, 5000);
        let shown = format!("{:?}", panel.rows);
        for text in [
            "Claude Code 2.1.358",
            "It was 2.1.350 until 1h ago",
            "A session still runs 2.1.350",
            "It worked in 2.1.350",
            "Not installed: Gemini",
            "Copy Screen",
        ] {
            assert!(shown.contains(text), "{text} in {shown}");
        }
        view.missing_agents = vec![AgentKind::Gemini];
        let others = successors(&view, AgentKind::Claude);
        assert!(others.iter().all(|(a, _)| *a != AgentKind::Gemini));
    }

    #[test]
    fn usage_says_where_each_number_comes_from() {
        let mut view = crate::test_workspace::sample_view();
        let codex = view.quotas.get_mut(&AgentKind::Codex).unwrap();
        for window in [&mut codex.five_hour, &mut codex.weekly] {
            window.as_mut().unwrap().used_percent = 20.0;
        }
        let mut panel = Panel::new(Page::Usage, "p1".into());
        panel.known.usage = Some(usage());
        panel.rebuild(&view, 5000);
        let shown = format!("{:?}", panel.rows);
        for text in [
            "Told by the provider",
            "Estimated from the last hour",
            "Counted in its transcript",
            "lasts 2h 50m",
            "18 points went in 12 minutes",
            "Codex has 80% left",
            "gateway-api 3",
        ] {
            assert!(shown.contains(text), "{text}: {shown}");
        }
        panel.known.usage = Some(Vec::new());
        panel.rebuild(&view, 5000);
        assert!(format!("{:?}", panel.rows).contains("Nothing is known yet"));
    }

    pub(crate) fn processes() -> Processes {
        let process = |pid, depth, name: &str, command: &str, mib: u64| ProcessInfo {
            pid,
            started: "Thu Dec 25 10:00:00 2026".into(),
            kind: rulo_core::process_table::classify(command),
            name: name.into(),
            command: command.into(),
            rss_bytes: mib * 1024 * 1024,
            cpu_percent: if name == "vite" { 12 } else { 0 },
            depth,
            ports: if name == "vite" {
                vec![5173]
            } else {
                Vec::new()
            },
            growing: name == "vite",
            shared: false,
        };
        Processes {
            panes: [(
                "p1".to_owned(),
                vec![
                    process(10, 0, "zsh", "-zsh", 6),
                    process(11, 1, "claude", "claude", 262),
                    process(12, 2, "context7-mcp", "node /x/.bin/context7-mcp", 41),
                    process(
                        13,
                        2,
                        "vite",
                        "node /Users/dev/gateway-api/node_modules/.bin/vite --port 5173",
                        1600,
                    ),
                ],
            )]
            .into(),
            left_behind: vec![LeftBehind {
                process: process(40, 0, "next-server", "next-server (v16.1.0)", 420),
                project: "web".into(),
                session_open: false,
            }],
            repeated: vec![Repeated {
                name: "context7-mcp".into(),
                copies: 3,
                rss_bytes: 124 * 1024 * 1024,
                same_session: false,
            }],
            pressure: Pressure::High,
        }
    }

    fn titles(rows: &[Row]) -> Vec<String> {
        rows.iter()
            .map(|r| match r {
                Row::Heading(t) | Row::AgentHeading(_, t) => format!("# {t}"),
                Row::Text(t, _) => t.clone(),
                Row::Item { title, .. } => title.clone(),
                Row::Field { value, .. } => value.clone(),
            })
            .collect()
    }

    pub(crate) fn kept() -> Kept {
        let checkpoint = |id, at, kind, label: &str, (files, added, removed)| Checkpoint {
            id,
            at,
            kind,
            agent: "Claude Code".into(),
            label: label.into(),
            branch: Some("feat/session-store".into()),
            files,
            added,
            removed,
            left_out: 1,
            tree: String::new(),
            commit: String::new(),
        };
        let ask = "Also cover the case without a token";
        let back = format!("Before going back to “{ask}”");
        let list = vec![
            checkpoint(4, 4800, Kind::Safety, &back, (2, 12, 3)),
            checkpoint(3, 4600, Kind::After, ask, (3, 96, 14)),
            checkpoint(2, 4000, Kind::Before, "", (0, 0, 0)),
        ];
        Kept {
            pane_id: "p1".into(),
            list,
            problem: None,
        }
    }

    pub(crate) fn changed() -> Vec<Changed> {
        let changed = |path: &str, added, removed, new, deleted| Changed {
            path: path.into(),
            added,
            removed,
            new,
            deleted,
        };
        vec![
            changed("src/auth/session.rs", 41, 9, false, false),
            changed("src/auth/tokens.rs", 55, 0, true, false),
            changed("tests/old.rs", 0, 12, false, true),
        ]
    }

    #[test]
    fn a_checkpoint_shows_its_files_and_asks_before_going_back() {
        let mut known = Known::default();
        let labels = |known: &Known| -> Vec<(String, bool)> {
            let rows = checkpoint_rows("p1", known, 5000);
            let buttons = rows.iter().flat_map(|r| r.buttons());
            buttons.map(|b| (b.label.clone(), b.danger)).collect()
        };
        assert!(labels(&known).is_empty());
        known.checkpoints = Some(kept());
        let all = labels(&known);
        assert_eq!(all.len(), 1 + 3 * 4);
        assert!(
            all.iter()
                .all(|(label, danger)| *danger == label.starts_with("Restore"))
        );
        known.files = Some((3, Some(changed())));
        let all = labels(&known);
        for label in ["Restore File", "Remove File", "Bring Back"] {
            assert!(all.contains(&(label.to_owned(), true)), "{label}");
        }
        // Those of another repository are not shown.
        assert!(checkpoint_rows("p2", &known, 5000)[0].buttons().is_empty());
    }

    pub(crate) fn verification() -> Verification {
        use rulo_core::checks::{Check, Checked, Proof};
        let proof = |command: &str, passed, partial, outdated| Proof {
            command: command.into(),
            by_agent: partial,
            at: 4700,
            passed,
            partial,
            outdated,
            output: if passed {
                ""
            } else {
                "test refresh_without_token ... FAILED\nerror: test failed"
            }
            .into(),
        };
        let checked = |command: &str, proof| Checked {
            check: Check::new(command),
            proof,
        };
        Verification {
            level: Some(Level::Failed),
            files: 3,
            checks: vec![
                checked(
                    "cargo test",
                    Some(proof("cargo test -p auth", false, true, false)),
                ),
                checked(
                    "cargo clippy",
                    Some(proof("cargo clippy", true, false, true)),
                ),
                checked("cargo fmt --all --check", None),
            ],
            running: None,
            chosen: false,
            rewrote: None,
        }
    }

    #[test]
    fn checks_tell_exactly_what_was_verified_and_run_only_when_asked() {
        let mut panel = Panel::new(Page::Checks, "p1".into());
        let view = crate::test_workspace::sample_view();
        panel.known.checks = Some(("p1".into(), "/w".into(), verification()));
        panel.rebuild(&view, 5000);
        let notes: Vec<&str> = panel
            .rows
            .iter()
            .filter_map(|r| match r {
                Row::Item { note, .. } => Some(note.as_str()),
                _ => None,
            })
            .collect();
        assert!(
            notes[1].contains("only a part: cargo test -p auth"),
            "{notes:?}"
        );
        assert!(
            notes[2].contains("run by you") && notes[2].contains("changed since"),
            "{notes:?}"
        );
        assert!(notes[3].starts_with("Not run"));
        let acts = |panel: &Panel| -> Vec<Do> {
            let buttons = panel.rows.iter().flat_map(|r| r.buttons());
            buttons.map(|b| b.act.clone()).collect()
        };
        assert_eq!(acts(&panel)[0], Do::RunChecks(None));
        assert_eq!(acts(&panel)[1], Do::RunChecks(Some("cargo test".into())));

        // A check of the user's own.
        assert!(panel.has_field());
        panel.write("make\nverify\u{7}");
        let Some(Do::ChooseChecks(Some(all))) = panel.submit() else {
            panic!("a list of checks");
        };
        assert_eq!(all[2..], ["cargo fmt --all --check", "make verify"]);
        assert!(panel.submit().is_none(), "nothing written");

        panel.known.checks.as_mut().unwrap().2.running = Some("cargo test".into());
        panel.rebuild(&view, 5000);
        assert_eq!(acts(&panel)[0], Do::StopChecks);
        assert!(!acts(&panel).iter().any(|a| matches!(a, Do::RunChecks(_))));
    }

    pub(crate) fn conflicts() -> Vec<Conflict> {
        let conflict = |id, what, panes: &[&str]| Conflict {
            id,
            what,
            panes: panes.iter().map(|p| p.to_string()).collect(),
            at: 4900,
        };
        let path = "/Users/dev/gateway-api/src/auth/session.rs".into();
        vec![
            conflict(1, What::SameFile { path }, &["p1", "p2"]),
            conflict(2, What::SamePort { port: 3000 }, &["p1", "p4"]),
        ]
    }

    #[test]
    fn a_conflict_offers_to_compare_to_separate_and_to_go_on() {
        let mut view = crate::test_workspace::sample_view();
        assert_eq!(
            conflict_rows(&view, 5000).len(),
            1,
            "it says that all is well"
        );
        view.conflicts = conflicts();
        let rows = conflict_rows(&view, 5000);
        assert_eq!(titles(&rows)[0], "# 2 agents edited session.rs");
        let buttons = rows.iter().flat_map(|r| r.buttons());
        let labels: Vec<_> = buttons.map(|b| &*b.label).collect();
        let both = ["Compare Changes", "Go"];
        assert_eq!(labels[..4], [both, both].concat());
        assert_eq!(
            labels[4..],
            ["Create Worktree", "Continue", "Go", "Go", "Continue"]
        );
        // A session of a conflict may have closed already.
        view.sessions.clear();
        assert!(!conflict_rows(&view, 5000).is_empty());
    }

    #[test]
    fn the_processes_page_only_offers_to_close_what_can_be_closed() {
        let view = crate::test_workspace::sample_view();
        let rows = process_rows(Some(&processes()), &view);
        let closable: Vec<&str> = rows
            .iter()
            .filter_map(|r| match r {
                Row::Item { title, buttons, .. } if !buttons.is_empty() => {
                    assert!(buttons[0].danger, "it asks first");
                    Some(title.as_str())
                }
                _ => None,
            })
            .collect();
        assert_eq!(closable, ["next-server", "context7-mcp", "vite"]);
        assert_eq!(titles(&rows)[0], "This computer is low on memory");
    }

    #[test]
    fn a_dangerous_button_needs_a_second_click_on_the_same_place() {
        let mut panel = Panel::new(Page::Processes, "p1".into());
        panel.known.processes = Some(processes());
        let view = crate::test_workspace::sample_view();
        panel.rebuild(&view, 5000);
        assert!(panel.step(1));
        let first = panel.focus.unwrap();
        assert!(panel.press(first).is_none());
        assert!(panel.is_armed(first));
        panel.step(1);
        let second = panel.focus.unwrap();
        assert!(panel.press(second).is_none(), "another button starts over");
        // The list changed under the pointer.
        panel.known.processes.as_mut().unwrap().left_behind.clear();
        panel.rebuild(&view, 5000);
        assert!(!panel.is_armed(second));
        let at = panel
            .rows
            .iter()
            .position(|r| !r.buttons().is_empty())
            .unwrap();
        assert!(panel.press((at, 0)).is_none());
        assert!(matches!(
            panel.press((at, 0)),
            Some(Do::CloseProcess { pid: 12, .. })
        ));
    }

    #[test]
    fn the_session_page_tells_what_the_agent_did_or_why_it_cannot() {
        let view = crate::test_workspace::sample_view();
        let mut known = Known::default();
        let rows = session_rows("p1", &known, &view, 5000);
        assert!(titles(&rows).contains(&"Reading what it did…".to_owned()));
        known.journal = Some(("p1".into(), Some(Box::new(journal()))));
        let shown = titles(&session_rows("p1", &known, &view, 5000));
        for want in [
            "# Objective",
            "Last asked: Also cover the case without a token",
            "# Commands that still fail",
            "cargo test -p auth",
            "# Files it edited (3)",
            "src/auth/session.rs",
        ] {
            assert!(shown.contains(&want.to_owned()), "{want} in {shown:#?}");
        }
        assert!(!shown.contains(&"cargo clippy".to_owned()));
        known.journal = Some(("p1".into(), None));
        let shown = titles(&session_rows("p1", &known, &view, 5000)).join("\n");
        assert!(shown.contains("keeps no transcript"), "{shown}");
        assert_eq!(
            titles(&session_rows("gone", &known, &view, 5000)),
            ["This session was closed"]
        );
    }

    #[test]
    fn amounts_read_like_a_person_says_them() {
        assert_eq!(
            (ago(100, 130), ago(100, 400)),
            ("just now".into(), "5m ago".into())
        );
        assert_eq!(
            (ago(0, 7300), ago(0, 200_000)),
            ("2h ago".into(), "2d ago".into())
        );
        assert_eq!(
            (bytes(1 << 20), bytes(3 << 30)),
            ("1.0 MB".into(), "3.0 GB".into())
        );
        assert_eq!(
            (tokens(900), tokens(151_000), tokens(1_250_000)),
            ("900".into(), "151k".into(), "1.2M".into())
        );
    }

    #[test]
    fn the_supervisor_tour_walks_pages_and_restores_where_it_started() {
        let mut panel = Panel::new(Page::Conflicts, "p1".into());
        assert!(panel.tour.is_none());

        panel.start_tour();
        assert_eq!(panel.tour, Some(Tour::start(Page::Conflicts)));
        assert_eq!(panel.page, Page::Session);
        assert!(!panel.retreat_tour(), "cannot move before step 0");

        let mut seen_pages = vec![panel.page];
        while panel.advance_tour() {
            seen_pages.push(panel.page);
        }
        assert!(panel.tour.is_none(), "finishes after the last step");
        assert_eq!(panel.page, Page::Conflicts, "restores the starting page");
        assert_eq!(seen_pages.len(), TOUR_STEPS.len());
        assert!(seen_pages.contains(&Page::Session));
        assert!(seen_pages.contains(&Page::Context));
        assert!(seen_pages.contains(&Page::Checks));
        assert!(seen_pages.contains(&Page::Conflicts));

        // Skipping early also restores the starting page.
        panel.open_page(Page::Usage);
        panel.start_tour();
        assert_eq!(panel.page, Page::Session);
        assert!(panel.set_tour_step(2));
        assert_eq!(panel.page, Page::Context);
        assert!(panel.retreat_tour());
        assert_eq!(panel.tour.unwrap().step, 1);
        panel.finish_tour();
        assert!(panel.tour.is_none());
        assert_eq!(panel.page, Page::Usage);
    }
}
