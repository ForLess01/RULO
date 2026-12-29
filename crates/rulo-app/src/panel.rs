//! The Supervisor: one sheet whose pages tell what the agents did and what they left running.
//! A page is a list of rows made from data, so it can be tested without drawing anything.

use crate::command::Command;
use crate::orbital::format_remaining;
use rulo_agents::AgentKind;
use rulo_agents::{AgentStatus, HealthState};
use rulo_core::checkpoints::{Changed, Checkpoint, Kind};
use rulo_core::checks::{Level, Proves, Verification};
use rulo_core::compat::{Ability, AgentCompat, Standing};
use rulo_core::conflicts::{Conflict, What};
use rulo_core::context::{Context, Section};
use rulo_core::journal::{At, Journal, Outcome};
use rulo_core::process_table::{Pressure, ProcessInfo, ProcessKind};
use rulo_core::supervise::Processes;
use rulo_core::tasks::{Change, Priority, Stage, Task, TaskView};
use rulo_core::usage::{AgentUsage, Risk};
use rulo_core::workspace::Rect;
use rulo_core::{SessionView, WorkspaceView, is_es, tr, translate_status_text};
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
            Self::Session => tr("Session", "Sesión"),
            Self::Checks => tr("Checks", "Verificaciones"),
            Self::Context => tr("Context", "Contexto"),
            Self::Checkpoints => tr("Checkpoints", "Puntos de control"),
            Self::Conflicts => tr("Conflicts", "Conflictos"),
            Self::Processes => tr("Processes", "Procesos"),
            Self::Usage => tr("Usage", "Uso"),
            Self::Agents => tr("Agents", "Agentes"),
            Self::Tasks => tr("Tasks", "Tareas"),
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
    /// Drawn as a switch that is on or off, and the label only names it.
    pub switch: Option<bool>,
}

impl Button {
    pub fn new(label: impl Into<String>, act: Do) -> Self {
        Self {
            label: label.into(),
            act,
            danger: false,
            switch: None,
        }
    }

    pub fn switch(label: impl Into<String>, on: bool, act: Do) -> Self {
        Self {
            switch: Some(on),
            ..Self::new(label, act)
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
        /// `side` is a status that needs action, not just a value.
        alert: bool,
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
            alert: false,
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

    /// A value: a time, an amount or a size.
    pub fn side(mut self, text: impl Into<String>) -> Self {
        if let Self::Item { side, .. } = &mut self {
            *side = text.into();
        }
        self
    }

    /// What the mark means in words. It stands out only when it is a warning or a failure.
    pub fn status(mut self, text: impl Into<String>) -> Self {
        if let Self::Item {
            mark, side, alert, ..
        } = &mut self
        {
            *side = text.into();
            *alert = matches!(mark, Some(Tone::Warn | Tone::Bad));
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
    pub title_es: &'static str,
    pub body: &'static str,
    pub body_es: &'static str,
}

impl TourStep {
    pub fn title_text(self) -> &'static str {
        tr(self.title, self.title_es)
    }

    pub fn body_text(self) -> &'static str {
        tr(self.body, self.body_es)
    }
}

pub const TOUR_STEPS: &[TourStep] = &[
    TourStep {
        target: TourTarget::SessionTools,
        page: Some(Page::Session),
        title: "One agent at a time",
        title_es: "Un agente a la vez",
        body: "These four pages inspect a single session: what the agent did, its context, project checks, and file checkpoints. Pick any open session below to switch.",
        body_es: "Estas cuatro páginas inspeccionan una sola sesión: lo que hizo el agente, su contexto, las verificaciones del proyecto y los puntos de control de archivos. Elige cualquier sesión abierta abajo para cambiar.",
    },
    TourStep {
        target: TourTarget::Body,
        page: Some(Page::Session),
        title: "What the agent actually did",
        title_es: "Lo que realmente hizo el agente",
        body: "Read the objective, failing commands, edited files, and context usage straight from the transcript. Action buttons sit on the right of each row.",
        body_es: "Consulta el objetivo, los comandos fallidos, los archivos editados y el uso del contexto directamente desde la transcripción. Los botones de acción están a la derecha de cada fila.",
    },
    TourStep {
        target: TourTarget::ContextPage,
        page: Some(Page::Context),
        title: "Keep or hand off context",
        title_es: "Conservar o transferir el contexto",
        body: "When an agent compacts or hits a quota limit, choose which points to keep, remind it, copy as Markdown, or continue the work in another agent.",
        body_es: "Cuando un agente compacta o alcanza un límite de cuota, elige qué puntos conservar, recuérdaselos, cópialos como Markdown o continúa el trabajo en otro agente.",
    },
    TourStep {
        target: TourTarget::ChecksAndCheckpoints,
        page: Some(Page::Checks),
        title: "Verify and roll back safely",
        title_es: "Verificar y revertir con seguridad",
        body: "Checks runs your tests to prove edits passed. Checkpoints saves snapshots before and after each turn so you can compare or restore files anytime.",
        body_es: "Verificaciones ejecuta tus pruebas para confirmar que los cambios pasaron. Puntos de control guarda instantáneas antes y después de cada turno para comparar o restaurar archivos cuando quieras.",
    },
    TourStep {
        target: TourTarget::WorkspaceTools,
        page: Some(Page::Conflicts),
        title: "Watch the whole workspace",
        title_es: "Supervisar todo el espacio de trabajo",
        body: "Catch file or port conflicts, close leftover processes, track quota pace, queue tasks, and inspect installed agents.",
        body_es: "Detecta conflictos de archivos o puertos, cierra procesos residuales, sigue el ritmo de cuota, pon tareas en cola e inspecciona los agentes instalados.",
    },
    TourStep {
        target: TourTarget::GuideButton,
        page: None,
        title: "Replay this guide anytime",
        title_es: "Vuelve a ver esta guía cuando quieras",
        body: "Use ← → to switch pages, ↑ ↓ and Enter for actions, or Esc to close. Click Guide here or press ? whenever you want to see these tips again.",
        body_es: "Usa ← → para cambiar de página, ↑ ↓ y Enter para acciones, o Esc para cerrar. Haz clic en Guía aquí o pulsa ? siempre que quieras volver a ver estos consejos.",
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
    if is_es() {
        match now.saturating_sub(at) {
            0..60 => "ahora mismo".into(),
            s @ 60..3600 => format!("hace {}m", s / 60),
            s @ 3600..86_400 => format!("hace {}h", s / 3600),
            s => format!("hace {}d", s / 86_400),
        }
    } else {
        match now.saturating_sub(at) {
            0..60 => "just now".into(),
            s @ 60..3600 => format!("{}m ago", s / 60),
            s @ 3600..86_400 => format!("{}h ago", s / 3600),
            s => format!("{}d ago", s / 86_400),
        }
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

fn counted_tr(n: usize, one_en: &str, one_es: &str, many_es: &str) -> String {
    if is_es() {
        let word = if n == 1 { one_es } else { many_es };
        format!("{n} {word}")
    } else {
        counted(n, one_en)
    }
}

fn ability_label(ability: Ability) -> &'static str {
    match ability {
        Ability::Status => tr("Status", "Estado"),
        Ability::Questions => tr("Questions", "Preguntas"),
        Ability::Quota => tr("Quota", "Cuota"),
        Ability::Activity => tr("What it did", "Qué hizo"),
        Ability::Reopen => tr("Reopening its conversation", "Reabrir su conversación"),
        Ability::Unknown => tr("Something else", "Otra función"),
    }
}

fn standing_label(standing: Standing) -> &'static str {
    match standing {
        Standing::Works => tr("Works", "Funciona"),
        Standing::Partly => tr("Partly", "Parcial"),
        Standing::NotSeen => tr("Not seen yet", "Aún no visto"),
        Standing::Missing => tr("Not offered", "No disponible"),
        Standing::Unknown => "",
    }
}

fn section_label(section: Section) -> &'static str {
    match section {
        Section::Objective => tr("Objective", "Objetivo"),
        Section::Rules => tr("Instructions and limits", "Instrucciones y límites"),
        Section::Decisions => tr("Decisions", "Decisiones"),
        Section::Requests => tr("Latest requests", "Últimas peticiones"),
        Section::Done => tr("Done", "Completado"),
        Section::Next => tr("Next steps", "Próximos pasos"),
        Section::Files => tr("Changed files", "Archivos modificados"),
        Section::Checks => tr("Checks that were run", "Verificaciones ejecutadas"),
        Section::Failing => tr("Commands that still fail", "Comandos que siguen fallando"),
        Section::Status => tr("Where the agent left it", "Dónde lo dejó el agente"),
        Section::Screen => tr("Last lines of its screen", "Últimas líneas de su pantalla"),
        Section::Unknown => tr("Other", "Otros"),
    }
}

fn proves_label(proves: Proves) -> &'static str {
    match proves {
        Proves::Tests => tr("Tests", "Pruebas"),
        Proves::Types => tr("Types", "Tipos"),
        Proves::Lint => tr("Lint", "Lint"),
        Proves::Format => tr("Format", "Formato"),
        Proves::Build => tr("Build", "Compilación"),
        Proves::Other => tr("Check", "Verificación"),
    }
}

fn process_kind_label(kind: ProcessKind) -> &'static str {
    match kind {
        ProcessKind::Shell => tr("Shell", "Terminal"),
        ProcessKind::Agent => tr("Agent", "Agente"),
        ProcessKind::Mcp => tr("MCP server", "Servidor MCP"),
        ProcessKind::Server => tr("Development server", "Servidor de desarrollo"),
        ProcessKind::Build => tr("Build or tests", "Compilación o pruebas"),
        ProcessKind::Helper => tr("Helper", "Auxiliar"),
        ProcessKind::Other => tr("Process", "Proceso"),
    }
}

fn translate_compat_how(text: &str) -> String {
    if !is_es() {
        return text.to_owned();
    }
    match text {
        "It shows once a session uses it" => "Se muestra en cuanto una sesión lo usa".into(),
        "It tells its state, but not always the right one. RULO checks it against the screen" => {
            "Informa su estado, pero no siempre el correcto. RULO lo comprueba con la pantalla"
                .into()
        }
        "It tells RULO its own state" => "Informa su propio estado a RULO".into(),
        "It does not tell it. RULO reads it from the screen" => {
            "No lo informa. RULO lo lee de la pantalla".into()
        }
        "You can answer them from RULO" => "Puedes responderlas desde RULO".into(),
        "You can answer most from RULO and some only in the session" => {
            "Puedes responder la mayoría desde RULO y algunas solo en la sesión".into()
        }
        "RULO sees them, but you answer in the session" => {
            "RULO las detecta, pero respondes en la sesión".into()
        }
        "Told by its provider or by the agent" => {
            "Informada por su proveedor o por el agente".into()
        }
        "RULO cannot read its record of the conversation, so it uses Git and the screen" => {
            "RULO no puede leer su registro de conversación, así que usa Git y la pantalla".into()
        }
        "Read from its record of the conversation" => {
            "Leído desde su registro de conversación".into()
        }
        "It does not tell which conversation is open" => {
            "No indica qué conversación está abierta".into()
        }
        "Its conversation comes back after a restart" => {
            "Su conversación vuelve tras un reinicio".into()
        }
        _ => {
            if let Some(ver) = text.strip_prefix("It worked in ") {
                return format!("Funcionó en {ver}");
            }
            if let Some(rest) = text.strip_prefix("It told its state in ")
                && let Some(ver) =
                    rest.strip_suffix(" and no longer does. RULO reads it from the screen")
            {
                return format!(
                    "Informaba su estado en {ver} y ya no lo hace. RULO lo lee de la pantalla"
                );
            }
            if let Some(ver) = text.strip_prefix("Not told since the update from ") {
                return format!("No se informa desde la actualización desde {ver}");
            }
            if let Some(rest) = text.strip_prefix("Its record could be read in ")
                && let Some(ver) = rest.strip_suffix(" and not since. RULO uses Git and the screen")
            {
                return format!(
                    "Su registro se podía leer en {ver} y desde entonces no. RULO usa Git y la pantalla"
                );
            }
            if let Some(rest) = text.strip_prefix("Which conversation is open was known in ")
                && let Some(ver) = rest.strip_suffix(" and not since")
            {
                return format!(
                    "En {ver} se sabía qué conversación estaba abierta y desde entonces no"
                );
            }
            text.to_owned()
        }
    }
}

fn translate_task_note(text: &str) -> String {
    if !is_es() {
        return text.to_owned();
    }
    match text {
        "RULO was closed while it ran" => "RULO se cerró mientras se ejecutaba".into(),
        "Its session was closed" => "Su sesión se cerró".into(),
        "Its agent was closed" => "Su agente se cerró".into(),
        "It was interrupted" => "Se interrumpió".into(),
        "It ended with an error" => "Terminó con un error".into(),
        "Its folder is gone" => "Su carpeta ya no existe".into(),
        "Waiting for quota of any agent" => "Esperando cuota de algún agente".into(),
        "Waiting for free memory" => "Esperando memoria libre".into(),
        "Waiting for another task to finish" => "Esperando a que termine otra tarea".into(),
        _ => {
            if let Some(name) = text.strip_suffix(" is not installed") {
                return format!("{name} no está instalado");
            }
            if let Some(rest) = text.strip_prefix("Waiting for quota of ") {
                if let Some((name, resets)) = rest.split_once(", resets in ") {
                    return format!("Esperando cuota de {name}, se restablece en {resets}");
                }
                return format!("Esperando cuota de {rest}");
            }
            if let Some(rest) = text.strip_prefix("The checks failed after “")
                && let Some(title) = rest.strip_suffix('”')
            {
                return format!("Las verificaciones fallaron tras «{title}»");
            }
            if let Some(rest) = text.strip_prefix('“')
                && let Some(title) = rest.strip_suffix("” did not finish")
            {
                return format!("«{title}» no terminó");
            }
            if let Some(rest) = text.strip_prefix("Waiting for “")
                && let Some(title) = rest.strip_suffix('”')
            {
                return format!("Esperando a «{title}»");
            }
            if let Some(who) = text.strip_suffix(" is working in the same folder") {
                return format!("{who} está trabajando en la misma carpeta");
            }
            if let Some(rest) = text.strip_prefix('“')
                && let Some(title) = rest.strip_suffix("” runs in the same folder")
            {
                return format!("«{title}» se ejecuta en la misma carpeta");
            }
            translate_status_text(text).into_owned()
        }
    }
}

fn translate_context_unknown(text: &str) -> String {
    if !is_es() {
        return text.to_owned();
    }
    match text {
        "This agent keeps no transcript that RULO can read: the objective, the instructions and the decisions are not known" => {
            "Este agente no guarda una transcripción que RULO pueda leer: no se conocen el objetivo, las instrucciones ni las decisiones"
                .into()
        }
        "Parts of the oldest conversation were left out" => {
            "Se omitieron partes de la conversación más antigua".into()
        }
        "The conversation was compacted, so the agent may have lost details" => {
            "La conversación se compactó, por lo que el agente pudo haber perdido detalles".into()
        }
        "The agent kept no list of steps, so what is left is not certain" => {
            "El agente no llevó una lista de pasos, así que no es seguro qué queda pendiente".into()
        }
        "One changed file that may hold secrets is not listed" => {
            "No se lista un archivo modificado que podría contener secretos".into()
        }
        _ => {
            if let Some(n) = text.strip_suffix(" changed files that may hold secrets are not listed")
            {
                return format!(
                    "No se listan {n} archivos modificados que podrían contener secretos"
                );
            }
            text.to_owned()
        }
    }
}

pub(crate) fn translate_outcome(text: &str) -> String {
    // The button says "End Process", so its result uses the same verb.
    if let Some(name) = text.strip_prefix("Closed ") {
        return if is_es() {
            format!("Proceso terminado: {name}")
        } else {
            format!("Ended {name}")
        };
    }
    if let Some(err) = text.strip_prefix("Not closed: ") {
        return if is_es() {
            format!("No se pudo terminar el proceso: {err}")
        } else {
            format!("Could not end the process: {err}")
        };
    }
    if !is_es() {
        return text.to_owned();
    }
    match text {
        "Checkpoint saved" => "Punto de control guardado".into(),
        "Nothing changed since the last checkpoint" => {
            "No hubo cambios desde el último punto de control".into()
        }
        "Everything was as in the checkpoint already" => {
            "Todo ya estaba igual que en el punto de control".into()
        }
        "Restored 1 file" => "Se restauró 1 archivo".into(),
        "The session was closed" => "La sesión se cerró".into(),
        "The task says nothing" => "La tarea está vacía".into(),
        "The task is too long" => "La tarea es demasiado larga".into(),
        "There are too many tasks. Remove some first" => {
            "Hay demasiadas tareas. Elimina algunas primero".into()
        }
        "This task is gone" => "Esta tarea ya no existe".into(),
        "It is running already" => "Ya está en ejecución".into(),
        "They would wait for each other" => "Se esperarían mutuamente".into(),
        "That is not the name of a model" => "Ese no es el nombre de un modelo".into(),
        "Git has discarded a part of this checkpoint, so nothing was changed" => {
            "Git descartó parte de este punto de control, así que no se modificó nada".into()
        }
        _ => {
            if let Some(name) = text.strip_prefix("Created the branch ") {
                return format!("Se creó la rama {name}");
            }
            if let Some(agent) =
                text.strip_suffix(" is working in this repository. Stop it before going back")
            {
                return format!(
                    "{agent} está trabajando en este repositorio. Detenlo antes de volver atrás"
                );
            }
            if let Some(rest) = text.strip_prefix("There is a branch named ")
                && let Some(name) = rest.strip_suffix(" already")
            {
                return format!("Ya existe una rama llamada {name}");
            }
            if let Some(rest) = text.strip_prefix("Restored ") {
                if let Some((head, tail)) = rest.split_once(". Left alone: ") {
                    let count_es = if head == "1 file" {
                        "Se restauró 1 archivo".to_owned()
                    } else if let Some(n) = head.strip_suffix(" files") {
                        format!("Se restauraron {n} archivos")
                    } else {
                        format!("Se restauró {head}")
                    };
                    let tail_es = if let Some((first, more)) = tail.split_once(" and ")
                        && let Some(n) = more.strip_suffix(" more")
                    {
                        format!("{first} y {n} más")
                    } else {
                        tail.to_owned()
                    };
                    return format!("{count_es}. Sin cambios: {tail_es}");
                }
                if let Some(n) = rest.strip_suffix(" files") {
                    return format!("Se restauraron {n} archivos");
                }
            }
            translate_task_note(text)
        }
    }
}

fn first_line(text: &str) -> &str {
    text.lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .trim()
}

/// `path` as seen from the folder of the session (canonicalized `cwd` passed in so callers in
/// loops do not run `realpath` on every item).
fn short_with_canonical(path: &Path, canonical_cwd: &Path, home: &Path) -> String {
    if let Ok(inside) = path.strip_prefix(canonical_cwd) {
        return inside.display().to_string();
    }
    match path.strip_prefix(home) {
        Ok(inside) => format!("~/{}", inside.display()),
        Err(_) => path.display().to_string(),
    }
}

/// `path` as seen from the folder of the session.
fn short(path: &Path, cwd: &Path) -> String {
    let cwd = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
    let home = rulo_core::home_dir();
    short_with_canonical(path, &cwd, &home)
}

/// What the agent is doing, in the words the evidence allows.
pub(crate) fn session_status(s: &SessionView) -> (Tone, &'static str) {
    match (s.status, s.health.map(|h| h.state)) {
        (AgentStatus::Working, Some(HealthState::Quiet)) => {
            (Tone::Warn, tr("Possibly stalled", "Posiblemente detenido"))
        }
        (AgentStatus::Working, Some(HealthState::Retrying)) => {
            (Tone::Warn, tr("Reconnecting", "Reconectando"))
        }
        (AgentStatus::Working, Some(HealthState::Thinking)) => {
            (Tone::Busy, tr("Thinking", "Pensando"))
        }
        (AgentStatus::Working, _) => (Tone::Busy, tr("Working", "Trabajando")),
        (AgentStatus::Blocked, _) => (Tone::Warn, tr("Waiting for you", "Esperándote")),
        (AgentStatus::Failed, _) => (Tone::Bad, tr("Failed", "Falló")),
        (AgentStatus::RateLimited, _) => (
            Tone::Warn,
            tr("Stopped at its limit", "Detenido en su límite"),
        ),
        (AgentStatus::Done, _) => (Tone::Good, tr("Done", "Listo")),
        (AgentStatus::Idle, _) => (Tone::Muted, tr("Idle", "Inactivo")),
    }
}

fn state_row(s: &SessionView) -> Row {
    let (tone, title) = session_status(s);
    let mut note = translate_status_text(s.display_status_detail()).into_owned();
    if let Some(h) = s.health.filter(|h| h.state != HealthState::Active) {
        if h.command {
            note.push_str(tr(
                ", a command is running",
                ", hay un comando en ejecución",
            ));
        }
        if h.retries > 0 {
            note.push_str(&format!(
                ", {}",
                counted_tr(
                    h.retries as usize,
                    "reconnection",
                    "reconexión",
                    "reconexiones"
                )
            ));
        }
    }
    let row = Row::item(tone, title).note(note);
    let go = Do::Run(Command::FocusSession(s.pane_id.clone()));
    row.button(Button::new(tr("Go to Session", "Ir a la sesión"), go))
}

fn session_rows(pane_id: &str, known: &Known, view: &WorkspaceView, now: At) -> Vec<Row> {
    let Some(s) = view.session(pane_id) else {
        return vec![Row::Text(
            tr("This session was closed", "Esta sesión se cerró").into(),
            Tone::Muted,
        )];
    };
    let mut rows = vec![Row::Heading(tr("Now", "Ahora").into()), state_row(s)];
    if s.git_added + s.git_deleted > 0 {
        let title = if is_es() {
            format!("+{} -{} líneas sin confirmar", s.git_added, s.git_deleted)
        } else {
            format!("+{} -{} uncommitted lines", s.git_added, s.git_deleted)
        };
        let review = Do::Run(Command::ReviewSession(s.pane_id.clone()));
        rows.push(
            Row::item(Tone::Secondary, title)
                .button(Button::new(tr("Review Changes", "Revisar cambios"), review)),
        );
    }
    let journal = match &known.journal {
        Some((of, journal)) if of == pane_id => journal.as_deref(),
        _ if s.agent.is_ai_agent() => {
            rows.push(Row::Text(
                tr("Reading what it did…", "Leyendo lo que hizo…").into(),
                Tone::Muted,
            ));
            return rows;
        }
        _ => None,
    };
    let Some(journal) = journal else {
        let why = if s.agent.is_ai_agent() {
            if is_es() {
                format!(
                    "{} no guarda una transcripción que RULO pueda leer, así que solo su pantalla y Git muestran lo que hace.",
                    s.agent.display_name()
                )
            } else {
                format!(
                    "{} keeps no transcript that RULO can read, so only its screen and Git tell what it does.",
                    s.agent.display_name()
                )
            }
        } else {
            tr(
                "There is no agent in this session.",
                "No hay ningún agente en esta sesión.",
            )
            .into()
        };
        rows.push(Row::Text(why, Tone::Muted));
        return rows;
    };
    if let Some(objective) = journal.objective() {
        rows.push(Row::Heading(tr("Objective", "Objetivo").into()));
        let text: String = objective.chars().take(700).collect();
        rows.push(Row::Text(text, Tone::Primary));
        if let Some(last) = journal.asks.last().filter(|_| journal.asks.len() > 1) {
            let title = if is_es() {
                format!("Última petición: {}", first_line(&last.text))
            } else {
                format!("Last asked: {}", first_line(&last.text))
            };
            rows.push(Row::item(Tone::Secondary, title).side(ago(last.at, now)));
        }
    }
    let failing = journal.failing();
    if !failing.is_empty() {
        rows.push(Row::Heading(
            tr("Commands that still fail", "Comandos que siguen fallando").into(),
        ));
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
        rows.push(Row::Heading(if is_es() {
            format!("Archivos editados ({})", journal.files.len())
        } else {
            format!("Files it edited ({})", journal.files.len())
        }));
        let mut files: Vec<_> = journal.files.iter().collect();
        files.sort_by_key(|(_, f)| std::cmp::Reverse(f.last));
        let canonical_cwd = std::fs::canonicalize(&s.cwd).unwrap_or_else(|_| s.cwd.clone());
        let home = rulo_core::home_dir();
        for (path, f) in files.iter().take(FILES_SHOWN) {
            let note = if f.created {
                tr("new, ", "nuevo, ")
            } else {
                ""
            };
            let side = format!(
                "{note}{}, {}",
                counted_tr(f.edits as usize, "edit", "edición", "ediciones"),
                ago(f.last, now)
            );
            rows.push(
                Row::item(
                    Tone::Secondary,
                    short_with_canonical(path, &canonical_cwd, &home),
                )
                .side(side),
            );
        }
        if files.len() > FILES_SHOWN {
            let more = if is_es() {
                format!("y {} más", files.len() - FILES_SHOWN)
            } else {
                format!("and {} more", files.len() - FILES_SHOWN)
            };
            rows.push(Row::Text(more, Tone::Muted));
        }
    }
    rows.push(Row::Heading(tr("Conversation", "Conversación").into()));
    let ended = |o| journal.commands.iter().filter(|c| c.outcome == o).count();
    let failed = ended(Outcome::Failed);
    let mut facts = vec![if is_es() {
        let failed_word = if failed == 1 { "fallido" } else { "fallidos" };
        format!(
            "{}, {} {failed_word}",
            counted_tr(journal.commands.len(), "command", "comando", "comandos"),
            failed
        )
    } else {
        format!(
            "{}, {} failed",
            counted(journal.commands.len(), "command"),
            failed
        )
    }];
    if journal.tokens.context > 0 {
        facts.push(match journal.tokens.window {
            Some(window) => {
                let used = journal.tokens.context * 100 / window.max(1);
                if is_es() {
                    format!("{used}% de su contexto en uso")
                } else {
                    format!("{used}% of its context in use")
                }
            }
            None => {
                if is_es() {
                    format!("{} tokens en su contexto", tokens(journal.tokens.context))
                } else {
                    format!("{} tokens in its context", tokens(journal.tokens.context))
                }
            }
        });
    }
    if let Some(last) = journal.compactions.last() {
        let times = counted_tr(journal.compactions.len(), "time", "vez", "veces");
        let when = ago(*last, now);
        facts.push(if is_es() {
            format!("Compactado {times}, {when}")
        } else {
            format!("Compacted {times}, {when}")
        });
    }
    if journal.partial {
        facts.push(
            tr(
                "Some of the oldest parts are left out",
                "Se omiten algunas de las partes más antiguas",
            )
            .into(),
        );
    }
    rows.push(Row::Text(facts.join("\n"), Tone::Secondary));
    let mut outputs: Vec<_> = journal.outputs.iter().filter(|(_, n)| **n > 0).collect();
    outputs.sort_by_key(|(_, n)| std::cmp::Reverse(**n));
    if !outputs.is_empty() {
        let largest = outputs.iter().take(4);
        let largest: Vec<_> = largest
            .map(|(t, n)| format!("{t} {}", bytes(**n)))
            .collect();
        let text = if is_es() {
            format!(
                "Herramientas que más escribieron en él: {}",
                largest.join(", ")
            )
        } else {
            format!("Tools that wrote most into it: {}", largest.join(", "))
        };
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
        return vec![Row::Text(
            tr("Looking at the tasks…", "Revisando las tareas…").into(),
            Tone::Muted,
        )];
    };
    let mut rows = Vec::new();
    let (mark, title, note, button) = if queue.alone {
        let stop = Button::new(tr("Stop That", "Detener"), Do::StartAlone(false));
        let note = tr(
            "When their agent has quota and nothing is in their way",
            "Cuando su agente tiene cuota y nada se lo impide",
        );
        (
            Tone::Good,
            tr(
                "Tasks start by themselves",
                "Las tareas inician automáticamente",
            ),
            note,
            stop,
        )
    } else {
        let start = Button::danger(
            tr("Let Them Start", "Permitir inicio automático"),
            Do::StartAlone(true),
        );
        let note = tr(
            "It spends quota and lets agents change files without you",
            "Consume cuota y permite a los agentes modificar archivos sin ti",
        );
        (
            Tone::Muted,
            tr(
                "Tasks wait until you start them",
                "Las tareas esperan hasta que las inicies",
            ),
            note,
            start,
        )
    };
    rows.push(Row::item(mark, title).note(note).button(button));
    rows.push(Row::Field {
        value: panel.draft.clone(),
        placeholder: tr(
            "Write a task and press Enter",
            "Escribe una tarea y pulsa Enter",
        ),
        typing: panel.typing,
    });
    if let Some(s) = view.session(&panel.pane_id) {
        let about = if is_es() {
            format!(
                "Las tareas nuevas son para {}, el proyecto de esta sesión.",
                s.project
            )
        } else {
            format!(
                "New tasks are for {}, the project of this session.",
                s.project
            )
        };
        rows.push(Row::Text(about, Tone::Muted));
    }
    let mut group = "";
    for one in &queue.tasks {
        let task = &one.task;
        let name = match task.stage {
            Stage::Running { .. } => tr("Running", "En ejecución"),
            Stage::Done { .. } => tr("Done", "Finalizadas"),
            _ => tr("Waiting", "En espera"),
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
        let none = tr(
            "There are none. A task waits here for an agent with quota, for another task \
             or for its folder to be free, without a session of its own.",
            "No hay tareas. Una tarea espera aquí a un agente con cuota, a otra tarea \
             o a que su carpeta quede libre, sin abrir una sesión propia.",
        );
        rows.push(Row::Text(none.into(), Tone::Secondary));
    }
    rows
}

fn task_row(one: &TaskView, open: bool, view: &WorkspaceView, now: At) -> Row {
    let task = &one.task;
    let id = task.id;
    let agent = task.taken_by.filter(|_| !task.is_waiting()).or(task.agent);
    let mut who = agent
        .map_or(tr("Any agent", "Cualquier agente"), |a| a.display_name())
        .to_owned();
    if let Some(folder) = task.folder.file_name() {
        who.push_str(tr(" in ", " en "));
        who.push_str(&folder.to_string_lossy());
    }
    let mut about = Vec::new();
    let session = task.pane().and_then(|pane| view.session(pane));
    let mark = match (&task.stage, session) {
        (Stage::Running { .. }, Some(s)) if s.status.is_waiting() => {
            about.push(translate_status_text(&s.status_detail).into_owned());
            Tone::Warn
        }
        (Stage::Running { .. }, _) => {
            about.push(if is_es() {
                format!("Iniciada {}", ago(task.changed, now))
            } else {
                format!("Started {}", ago(task.changed, now))
            });
            Tone::Busy
        }
        (Stage::Done { checks_failed }, _) => {
            about.push(if is_es() {
                format!("Finalizada {}", ago(task.changed, now))
            } else {
                format!("Ended {}", ago(task.changed, now))
            });
            if *checks_failed {
                about.push(tr("checks failed", "pruebas fallidas").into());
            }
            if *checks_failed {
                Tone::Warn
            } else {
                Tone::Good
            }
        }
        (Stage::Stopped { why }, _) => {
            about.push(translate_task_note(why));
            Tone::Bad
        }
        _ => {
            let hold = one.hold.as_deref().map(translate_task_note);
            let ready = hold.is_none() && !task.held;
            let held = task
                .held
                .then(|| tr("Only when you start it", "Solo cuando la inicies").to_owned());
            about.push(held.or(hold).unwrap_or_else(|| tr("Ready", "Lista").into()));
            if ready { Tone::Good } else { Tone::Secondary }
        }
    };
    let mut row = Row::item(mark, task.title.clone()).note(format!("{who}. {}", about.join(", ")));
    row = match task.priority {
        Priority::High => row.side(tr("High", "Alta")),
        Priority::Low => row.side(tr("Low", "Baja")),
        Priority::Normal => row,
    };
    let edit = |change| Do::EditTask { id, change };
    match &task.stage {
        Stage::Running { pane_id, .. } => {
            let go = Do::Run(Command::FocusSession(pane_id.clone()));
            row = row.button(Button::new(tr("Go to Session", "Ir a la sesión"), go));
        }
        Stage::Done { .. } => {
            row = row.button(Button::new(tr("Remove", "Eliminar"), edit(Change::Remove)));
        }
        Stage::Stopped { .. } => {
            let again = edit(Change::Done { done: false });
            row = row.button(Button::new(tr("Wait Again", "Volver a esperar"), again));
            row = row.button(Button::new(
                tr("It Is Done", "Marcar lista"),
                edit(Change::Done { done: true }),
            ));
        }
        _ => {
            let label = if one.hold.is_some() {
                tr("Start Anyway", "Iniciar de todos modos")
            } else {
                tr("Start", "Iniciar")
            };
            row = row.button(Button::new(label, Do::StartTask(id)));
        }
    }
    if matches!(task.stage, Stage::Waiting | Stage::Stopped { .. }) {
        let label = if open {
            tr("Hide", "Ocultar")
        } else {
            tr("Change", "Cambiar")
        };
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
    let name = task
        .agent
        .map_or(tr("Any agent", "Cualquier agente"), |a| a.display_name());
    let agent = following(&agents, &task.agent);
    rows.push(choice(
        tr("Agent", "Agente"),
        name.into(),
        Change::Agent { agent },
    ));

    let used = queue.models.iter().filter(|(a, _)| Some(*a) == task.agent);
    let mut models: Vec<_> = used.map(|(_, name)| Some(name.clone())).collect();
    if !models.is_empty() {
        models.insert(0, None);
        let name = task
            .model
            .clone()
            .unwrap_or_else(|| tr("The one it has set", "El configurado por defecto").into());
        let model = following(&models, &task.model);
        rows.push(choice(tr("Model", "Modelo"), name, Change::Model { model }));
    }

    let all = [Priority::Normal, Priority::High, Priority::Low];
    let priority = following(&all, &task.priority);
    let name = match task.priority {
        Priority::High => tr("High", "Alta"),
        Priority::Normal => tr("Normal", "Normal"),
        Priority::Low => tr("Low", "Baja"),
    };
    rows.push(choice(
        tr("Priority", "Prioridad"),
        name.into(),
        Change::Priority { priority },
    ));

    let switch = |title: &str, on: bool, change| {
        let row = Row::item(Tone::Muted, title).indented(1);
        row.button(Button::switch(title, on, Do::EditTask { id, change }))
    };
    rows.push(switch(
        tr("May start by itself", "Puede iniciar automáticamente"),
        !task.held,
        Change::Held { held: !task.held },
    ));

    let others = queue.tasks.iter().map(|t| &t.task);
    let others = others.filter(|t| t.id != id);
    let others =
        others.filter(|t| task.after.contains(&t.id) || !matches!(t.stage, Stage::Done { .. }));
    for other in others.take(OTHERS_SHOWN) {
        let wait = !task.after.contains(&other.id);
        let title = if is_es() {
            format!("Espera a «{}»", other.title)
        } else {
            format!("Waits for “{}”", other.title)
        };
        let change = Change::After { id: other.id, wait };
        rows.push(switch(&title, !wait, change));
    }
    let change = Change::Remove;
    let remove = Button::danger(tr("Remove", "Eliminar"), Do::EditTask { id, change });
    rows.push(
        Row::item(Tone::Muted, tr("This task", "Esta tarea"))
            .indented(1)
            .button(remove),
    );
    rows
}

fn agent_rows(panel: &Panel, view: &WorkspaceView, now: At) -> Vec<Row> {
    let Some((agents, _)) = &panel.known.agents else {
        let wait = tr(
            "Asking each agent for its version…",
            "Consultando la versión de cada agente…",
        );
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
            let title = if is_es() {
                format!("Era {before} hasta {}", ago(*at, now))
            } else {
                format!("It was {before} until {}", ago(*at, now))
            };
            rows.push(Row::item(Tone::Secondary, title));
        }
        if !one.still_running.is_empty() {
            let title = if is_es() {
                format!("Una sesión aún ejecuta {}", one.still_running.join(", "))
            } else {
                format!("A session still runs {}", one.still_running.join(", "))
            };
            let note = tr(
                "It takes the new version when you start it again",
                "Usará la versión nueva cuando la inicies de nuevo",
            );
            rows.push(Row::item(Tone::Secondary, title).note(note));
        }
        for finding in &one.findings {
            let mark = match finding.standing {
                Standing::Works => Tone::Good,
                Standing::Partly => Tone::Warn,
                _ => Tone::Muted,
            };
            let row = Row::item(mark, ability_label(finding.ability))
                .note(translate_compat_how(&finding.how));
            rows.push(row.status(standing_label(finding.standing)));
        }
    }
    if !gone.is_empty() {
        let names: Vec<_> = gone.iter().map(|a| a.agent.display_name()).collect();
        let text = if is_es() {
            format!("No instalados: {}", names.join(", "))
        } else {
            format!("Not installed: {}", names.join(", "))
        };
        rows.push(Row::Text(text, Tone::Muted));
    }
    rows.push(Row::Heading(
        tr("Something does not work?", "¿Algo no funciona?").into(),
    ));
    let copy = Button::new(
        tr("Copy Diagnostics", "Copiar diagnóstico"),
        Do::CopyDiagnostics,
    );
    let about = tr(
        "Versions and what works, for a report about the problem",
        "Versiones y qué funciona, para un informe del problema",
    );
    rows.push(
        Row::item(Tone::Secondary, tr("Diagnostics", "Diagnóstico"))
            .note(about)
            .button(copy),
    );
    if let Some(s) = view
        .session(&panel.pane_id)
        .filter(|s| s.agent.is_ai_agent())
    {
        let copy = Button::new(tr("Copy Screen", "Copiar pantalla"), Do::CopyScreen);
        let about = if is_es() {
            format!(
                "Lo que muestra «{}» ahora, si RULO lo interpreta mal",
                s.title
            )
        } else {
            format!("What “{}” shows now, when RULO misreads it", s.title)
        };
        rows.push(
            Row::item(Tone::Secondary, tr("Screen", "Pantalla"))
                .note(about)
                .button(copy),
        );
    }
    let about = tr(
        "Your name, folders, addresses and the usual shapes of secrets are taken out. \
         RULO cannot know everything that is private in a screen, so read it before you \
         share it. Nothing is sent anywhere.",
        "Se eliminan tu nombre, carpetas, direcciones y los formatos habituales de secretos. \
         RULO no puede saber todo lo que es privado en una pantalla, así que revísala antes de \
         compartirla. No se envía nada a ningún sitio.",
    );
    rows.push(Row::Text(about.into(), Tone::Muted));
    rows
}

fn usage_rows(known: Option<&[AgentUsage]>, view: &WorkspaceView, now: At) -> Vec<Row> {
    let Some(known) = known else {
        return vec![Row::Text(
            tr("Adding up…", "Calculando…").into(),
            Tone::Muted,
        )];
    };
    let mut rows = Vec::new();
    for usage in known {
        let agent = usage.agent;
        rows.push(Row::AgentHeading(agent, agent.display_name().into()));
        let quota = view.quota(agent);
        for (name, window) in [
            (tr("5-hour quota", "Cuota de 5 horas"), &quota.five_hour),
            (tr("Weekly quota", "Cuota semanal"), &quota.weekly),
        ] {
            let Some(window) = window else { continue };
            let left = (100.0 - window.used_percent).clamp(0.0, 100.0);
            let mark = match left {
                l if l < 10.0 => Tone::Bad,
                l if l < 30.0 => Tone::Warn,
                _ => Tone::Good,
            };
            let resets = window.resets_at.filter(|at| *at > now);
            let resets = resets
                .map(|at| format_remaining(at - now))
                .or_else(|| window.resets_in.clone());
            let mut row = Row::item(mark, name)
                .side(if is_es() {
                    format!("{left:.0}% restante")
                } else {
                    format!("{left:.0}% left")
                })
                .quota(Some(left));
            if let Some(time) = resets {
                row = row.note(if is_es() {
                    format!("Se restablece en {time}")
                } else {
                    format!("Resets in {time}")
                });
            }
            rows.push(row);
        }
        if let Some(pace) = &usage.pace {
            let mut title = if is_es() {
                format!("Aproximadamente {:.0} puntos por hora", pace.per_hour)
            } else {
                format!("About {:.0} points an hour", pace.per_hour)
            };
            if let Some(left) = pace.left {
                if is_es() {
                    title.push_str(&format!(", dura {}", format_remaining(left)));
                } else {
                    title.push_str(&format!(", lasts {}", format_remaining(left)));
                }
            }
            let mark = match pace.risk {
                Some(Risk::High) => Tone::Bad,
                Some(Risk::Medium) => Tone::Warn,
                _ => Tone::Secondary,
            };
            let mut row = Row::item(mark, title).note(tr(
                "Estimated from the last hour",
                "Estimado a partir de la última hora",
            ));
            if let Some(risk) = pace.risk {
                let side = if is_es() {
                    let label = match risk {
                        Risk::Low => "Riesgo bajo",
                        Risk::Medium => "Riesgo medio",
                        Risk::High => "Riesgo alto",
                    };
                    format!("{label} de agotarse")
                } else {
                    format!("{} risk of running out", risk.label())
                };
                row = row.status(side);
            }
            rows.push(row);
            if let Some((points, minutes)) = pace.sudden {
                let title = if is_es() {
                    format!("Inusual: se consumieron {points} puntos en {minutes} minutos")
                } else {
                    format!("Unusual: {points} points went in {minutes} minutes")
                };
                let note = tr(
                    "Several times what usually goes in that long",
                    "Varias veces más de lo habitual en ese tiempo",
                );
                rows.push(Row::item(Tone::Warn, title).note(note));
            }
            if pace.risk == Some(Risk::High) {
                let others = known.iter().map(|u| u.agent).filter(|a| *a != agent);
                let others = others.filter_map(|a| Some((a, remaining(view, a)?)));
                let best = others.max_by(|a, b| a.1.total_cmp(&b.1));
                if let Some((other, left)) = best.filter(|(_, left)| *left >= 30.0) {
                    let title = if is_es() {
                        format!("{} tiene {left:.0}% restante", other.display_name())
                    } else {
                        format!("{} has {left:.0}% left", other.display_name())
                    };
                    rows.push(
                        Row::item(Tone::Good, title)
                            .note(tr("You could continue there", "Podrías continuar allí")),
                    );
                }
            }
        }
        for (pane, count) in usage.sessions.iter().take(5) {
            let title = view.session(pane).map(|s| s.display_title().to_owned());
            let title =
                title.unwrap_or_else(|| tr("A closed session", "Una sesión cerrada").into());
            let row = Row::item(Tone::Secondary, title);
            let side = if is_es() {
                format!("{} tokens en la última hora", tokens(*count))
            } else {
                format!("{} tokens in the last hour", tokens(*count))
            };
            rows.push(row.side(side));
        }
        let mut spans = Vec::new();
        for span in &usage.spans {
            let mut told = Vec::new();
            if let Some(points) = span.week_points.filter(|p| *p > 0.0) {
                told.push(if is_es() {
                    format!("{points:.0} puntos de la cuota semanal")
                } else {
                    format!("{points:.0} points of the weekly quota")
                });
            }
            if span.tokens > 0 {
                told.push(format!("{} tokens", tokens(span.tokens)));
            }
            if !told.is_empty() {
                let name = match span.hours {
                    24 => tr("Last day", "Último día"),
                    168 => tr("Last week", "Última semana"),
                    _ => tr("Last month", "Último mes"),
                };
                spans.push(format!("{name}: {}", told.join(", ")));
            }
        }
        for (name, list) in [
            (tr("By project", "Por proyecto"), &usage.projects),
            (tr("By model", "Por modelo"), &usage.models),
        ] {
            let list = list.iter().filter(|(n, _)| !n.is_empty()).take(5);
            let list: Vec<_> = list.map(|(n, c)| format!("{n} {}", tokens(*c))).collect();
            if !list.is_empty() {
                spans.push(if is_es() {
                    format!("{name}, última semana: {}", list.join(", "))
                } else {
                    format!("{name}, last week: {}", list.join(", "))
                });
            }
        }
        if !spans.is_empty() {
            rows.push(Row::Text(spans.join("\n"), Tone::Secondary));
        }
    }
    let since = known.iter().map(|u| u.since).min();
    let about = match since {
        None => tr(
            "Nothing is known yet. The quotas come from the providers, and the tokens from \
             the transcripts of Claude Code and Codex.",
            "Todavía no hay datos. Las cuotas provienen de los proveedores y los tokens de \
             las transcripciones de Claude Code y Codex.",
        )
        .to_owned(),
        Some(since) => {
            if is_es() {
                format!(
                    "Los porcentajes son del propio proveedor, los tokens se cuentan en las transcripciones de \
                     Claude Code y Codex en este equipo sin los leídos de caché, y los ritmos son estimaciones. \
                     Cómo se convierten los tokens en cuota no es público, así que no se convierten. Registros desde {}.",
                    ago(since, now)
                )
            } else {
                format!(
                    "The percentages are the provider's own, the tokens are counted in the transcripts of \
                     Claude Code and Codex on this computer without those read from a cache, and the \
                     rates are estimates. How tokens turn into quota is not public, so they are not \
                     converted. Records since {}.",
                    ago(since, now)
                )
            }
        }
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
        return vec![Row::Text(
            tr("This session was closed", "Esta sesión se cerró").into(),
            Tone::Muted,
        )];
    };
    if !s.agent.is_ai_agent() {
        let none = tr(
            "There is no agent in this session.",
            "No hay ningún agente en esta sesión.",
        );
        return vec![Row::Text(none.into(), Tone::Muted)];
    }
    let told = panel.known.context.as_ref();
    let Some(told) = told.filter(|t| t.pane_id == panel.pane_id) else {
        let wait = tr(
            "Gathering what it was told and did…",
            "Recopilando lo que se le indicó y lo que hizo…",
        );
        return vec![Row::Text(wait.into(), Tone::Muted)];
    };
    let context = &told.context;
    let mut rows = Vec::new();
    if let Some(at) = context.compacted {
        let title = if is_es() {
            format!("Contexto compactado {}", ago(at, now))
        } else {
            format!("Context compacted {}", ago(at, now))
        };
        let note = tr(
            "Add a reminder to the prompt. Press Enter to send.",
            "Añade un recordatorio al prompt. Pulsa Enter para enviar.",
        );
        let button = Button::new(tr("Remind agent", "Recordar al agente"), Do::Remind);
        rows.push(Row::item(Tone::Warn, title).note(note).button(button));
    }
    let choices = successors(view, s.agent);
    if choices.is_empty() {
        rows.push(Row::Text(
            tr(
                "No other agents installed. Copy the context below to share it.",
                "No hay otros agentes instalados. Copia el contexto de abajo para compartirlo.",
            )
            .into(),
            Tone::Secondary,
        ));
    } else {
        rows.push(Row::Heading(
            tr("Continue with another agent", "Continuar con otro agente").into(),
        ));
    }
    for &(agent, left) in &choices {
        let (mark, label) = match left {
            None => (Tone::Secondary, tr("Unknown", "Desconocida").to_owned()),
            Some(0.0) => (Tone::Bad, tr("At limit", "En el límite").to_owned()),
            Some(left) if left < 1.0 => (Tone::Warn, tr("<1% left", "<1% restante").to_owned()),
            Some(left) if left < 20.0 => (
                Tone::Warn,
                if is_es() {
                    format!("{left:.0}% restante")
                } else {
                    format!("{left:.0}% left")
                },
            ),
            Some(left) => (
                Tone::Good,
                if is_es() {
                    format!("{left:.0}% restante")
                } else {
                    format!("{left:.0}% left")
                },
            ),
        };
        let row = Row::item(mark, agent.display_name()).quota(left);
        let row = if left == Some(0.0) {
            row.status(label)
        } else {
            row.side(label)
        };
        rows.push(row.button(Button::new(tr("Continue", "Continuar"), Do::HandOff(agent))));
    }
    if !choices.is_empty() {
        rows.push(Row::Text(
            tr(
                "Opens in the same folder. Review the prompt and press Enter to send.",
                "Se abre en la misma carpeta. Revisa el prompt y pulsa Enter para enviar.",
            )
            .into(),
            Tone::Muted,
        ));
    }
    if context.hidden > 0 {
        rows.push(Row::Text(
            if is_es() {
                let count = counted_tr(
                    context.hidden,
                    "possible secret",
                    "posible secreto",
                    "posibles secretos",
                );
                let hidden_word = if context.hidden == 1 {
                    "oculto"
                } else {
                    "ocultos"
                };
                format!("{count} {hidden_word}. Revisa si el filtro pasó algo por alto.")
            } else {
                format!(
                    "{} hidden. Check for anything the filter missed.",
                    counted(context.hidden, "possible secret"),
                )
            },
            Tone::Warn,
        ));
    }
    let copy = Button::new(
        tr("Copy as Markdown", "Copiar como Markdown"),
        Do::CopyContext,
    );
    let out = context.points.iter().filter(|p| p.left_out).count();
    let kept = context.points.len() - out;
    let going = counted_tr(kept, "point", "punto", "puntos");
    let later = Button::new(tr("Add to Tasks", "Añadir a tareas"), Do::QueueContext);
    let selected_title = if is_es() {
        let word = if kept == 1 {
            "seleccionado"
        } else {
            "seleccionados"
        };
        format!("{going} {word}")
    } else {
        format!("{going} selected")
    };
    let all = Row::item(Tone::Primary, selected_title);
    let mut all = all.button(later).button(copy);
    if out > 0 {
        all = all.side(if is_es() {
            let word = if out == 1 { "omitido" } else { "omitidos" };
            format!("{out} {word}")
        } else {
            format!("{out} left out")
        });
    }
    rows.push(all);

    let mut section = None;
    for point in &context.points {
        if section != Some(point.section) {
            section = Some(point.section);
            rows.push(Row::Heading(section_label(point.section).into()));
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
            row = row.note(tr("Left out", "Omitido"));
        } else if point.own {
            row = row.note(tr("You added it", "Añadido por ti"));
        }
        if !whole {
            let label = if shown {
                tr("Hide", "Ocultar")
            } else {
                tr("Show", "Mostrar")
            };
            row = row.button(Button::new(label, Do::ShowPoint(point.id)));
        }
        let keep = Do::KeepPoint {
            id: point.id,
            keep: point.left_out,
        };
        let label = match (point.left_out, point.own) {
            (true, _) => tr("Put Back", "Incluir"),
            (_, true) => tr("Remove", "Eliminar"),
            _ => tr("Leave Out", "Omitir"),
        };
        rows.push(row.button(Button::new(label, keep)));
        if shown && !whole {
            rows.push(Row::Text(point.text.clone(), Tone::Secondary));
        }
    }
    rows.push(Row::Field {
        value: panel.draft.clone(),
        placeholder: tr(
            "Add an instruction it must not lose",
            "Añade una instrucción que no debe perder",
        ),
        typing: panel.typing,
    });
    if !context.unknown.is_empty() {
        rows.push(Row::Heading(
            tr("What is not known", "Lo que no se sabe").into(),
        ));
        let unknown: Vec<String> = context
            .unknown
            .iter()
            .map(|u| translate_context_unknown(u))
            .collect();
        rows.push(Row::Text(unknown.join("\n"), Tone::Muted));
    }
    rows
}

fn check_rows(panel: &Panel, now: At) -> Vec<Row> {
    let known = panel.known.checks.as_ref();
    let Some((_, folder, found)) = known.filter(|(pane, _, _)| *pane == panel.pane_id) else {
        return vec![Row::Text(
            tr(
                "Looking for the checks of the project…",
                "Buscando las verificaciones del proyecto…",
            )
            .into(),
            Tone::Muted,
        )];
    };
    let (tone, title, why) = match found.level {
        None => (
            Tone::Muted,
            tr("Nothing to verify", "Nada que verificar"),
            tr(
                "The agent edited no files lately.",
                "El agente no editó archivos recientemente.",
            ),
        ),
        Some(Level::Verified) => (
            Tone::Good,
            tr("Verified", "Verificado"),
            tr(
                "Every check passed over the files as they are now.",
                "Todas las verificaciones pasaron con los archivos actuales.",
            ),
        ),
        Some(Level::Failed) => (Tone::Bad, tr("Checks failed", "Pruebas fallidas"), ""),
        Some(Level::Outdated) => (
            Tone::Warn,
            tr("Outdated", "Desactualizado"),
            tr(
                "The checks passed, and files changed after them.",
                "Las verificaciones pasaron, pero hubo cambios después.",
            ),
        ),
        Some(Level::ReviewNeeded) if found.rewrote.is_some() => (
            Tone::Warn,
            tr("Review needed", "Requiere revisión"),
            tr(
                "The checks passed, but the agent edited a file that decides what they do.",
                "Las verificaciones pasaron, pero el agente editó un archivo que define qué hacen.",
            ),
        ),
        Some(Level::ReviewNeeded) => (
            Tone::Warn,
            tr("Review needed", "Requiere revisión"),
            tr(
                "This project has no checks that RULO knows.",
                "Este proyecto no tiene verificaciones que RULO reconozca.",
            ),
        ),
        Some(_) => (
            Tone::Warn,
            tr("Unverified", "Sin verificar"),
            tr(
                "Not every check has passed yet.",
                "Aún no han pasado todas las verificaciones.",
            ),
        ),
    };
    let mut status = Row::item(tone, title).note(why);
    if found.files > 0 {
        status = status.side(if is_es() {
            let files = counted_tr(found.files as usize, "file", "archivo", "archivos");
            let word = if found.files == 1 {
                "editado"
            } else {
                "editados"
            };
            format!("{files} {word}")
        } else {
            format!("{} edited", counted(found.files as usize, "file"))
        });
    }
    if found.running.is_some() {
        status = status.button(Button::new(tr("Stop", "Detener"), Do::StopChecks));
    } else if !found.checks.is_empty() {
        status = status.button(Button::new(
            tr("Run All", "Ejecutar todas"),
            Do::RunChecks(None),
        ));
    }
    let mut rows = vec![status];
    if let Some(path) = &found.rewrote {
        rows.push(Row::item(
            Tone::Warn,
            if is_es() {
                format!("Editó {}", short(path, folder))
            } else {
                format!("It edited {}", short(path, folder))
            },
        ));
    }
    rows.push(Row::Heading(if is_es() {
        format!("Verificaciones de {}", short_home(folder))
    } else {
        format!("Checks of {}", short_home(folder))
    }));
    let commands: Vec<String> = found
        .checks
        .iter()
        .map(|c| c.check.command.clone())
        .collect();
    for (at, checked) in found.checks.iter().enumerate() {
        let command = &checked.check.command;
        let running = found.running.as_ref() == Some(command);
        let (tone, note) = match &checked.proof {
            _ if running => (Tone::Busy, tr("Running…", "Ejecutando…").to_owned()),
            None => (
                Tone::Muted,
                tr(
                    "Not run since the agent began",
                    "Sin ejecutar desde que empezó el agente",
                )
                .to_owned(),
            ),
            Some(proof) => {
                let who = if proof.by_agent {
                    tr("the agent", "el agente")
                } else {
                    tr("you", "ti")
                };
                let how = if proof.passed {
                    tr("Passed", "Pasó")
                } else {
                    tr("Failed", "Falló")
                };
                let mut note = if is_es() {
                    format!("{how} {}, ejecutado por {who}", ago(proof.at, now))
                } else {
                    format!("{how} {}, run by {who}", ago(proof.at, now))
                };
                if proof.outdated {
                    note.push_str(tr(
                        ". Files changed since",
                        ". Archivos modificados después",
                    ));
                }
                // The command goes last, because it is what may not fit.
                if proof.partial {
                    if is_es() {
                        note.push_str(&format!(". Solo una parte: {}", proof.command));
                    } else {
                        note.push_str(&format!(". Only a part: {}", proof.command));
                    }
                }
                let tone = match proof {
                    p if !p.passed => Tone::Bad,
                    p if p.partial || p.outdated => Tone::Warn,
                    _ => Tone::Good,
                };
                (tone, note)
            }
        };
        let title = format!("{}: {command}", proves_label(checked.check.proves));
        let mut row = Row::item(tone, title).note(note);
        if found.running.is_none() {
            row = row.button(Button::new(
                tr("Run", "Ejecutar"),
                Do::RunChecks(Some(command.clone())),
            ));
        }
        let mut others = commands.clone();
        others.remove(at);
        rows.push(row.button(Button::new(
            tr("Remove", "Eliminar"),
            Do::ChooseChecks(Some(others)),
        )));
        if let Some(proof) = checked.proof.as_ref().filter(|p| !p.passed && !running) {
            let lines: Vec<&str> = proof.output.lines().collect();
            let end = lines[lines.len().saturating_sub(OUTPUT_SHOWN)..].join("\n");
            rows.push(Row::Text(end, Tone::Secondary));
        }
    }
    rows.push(Row::Field {
        value: panel.draft.clone(),
        placeholder: tr(
            "Add a command that checks this project",
            "Añade un comando para verificar este proyecto",
        ),
        typing: panel.typing,
    });
    if found.chosen {
        let row = Row::item(
            Tone::Muted,
            tr(
                "These are your own checks",
                "Estas son tus propias verificaciones",
            ),
        );
        let act = Do::ChooseChecks(None);
        rows.push(row.button(Button::new(
            tr("Use the Detected Ones", "Usar las detectadas"),
            act,
        )));
    }
    let limits = tr(
        "A check only tells what it looks at. That the task was understood, or that a \
         screen looks right, is still for you to see. RULO runs a check only when you \
         ask, with your shell, in the folder of the project.",
        "Una verificación solo comprueba aquello que inspecciona. Comprobar que la tarea \
         se entendió o que una pantalla se ve bien sigue dependiendo de ti. RULO ejecuta \
         una verificación solo cuando lo pides, con tu shell, en la carpeta del proyecto.",
    );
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
        Kind::Before => {
            if is_es() {
                format!("Antes de que {} empezara", c.agent)
            } else {
                format!("Before {} began to work", c.agent)
            }
        }
        Kind::After if c.label.is_empty() => {
            if is_es() {
                format!("Después de {}", c.agent)
            } else {
                format!("After {}", c.agent)
            }
        }
        Kind::After => c.label.clone(),
        _ if c.label.is_empty() => tr("Checkpoint", "Punto de control").into(),
        _ if is_es() && c.label == "Checkpoint" => "Punto de control".into(),
        _ if is_es() => {
            if let Some(rest) = c.label.strip_prefix("Before going back to “")
                && let Some(ask) = rest.strip_suffix('”')
            {
                format!("Antes de volver a «{ask}»")
            } else {
                c.label.clone()
            }
        }
        _ => c.label.clone(),
    }
}

fn checkpoint_rows(pane_id: &str, known: &Known, now: At) -> Vec<Row> {
    let Some(kept) = known.checkpoints.as_ref().filter(|k| k.pane_id == pane_id) else {
        return vec![Row::Text(
            tr("Looking for checkpoints…", "Buscando puntos de control…").into(),
            Tone::Muted,
        )];
    };
    if let Some(problem) = &kept.problem {
        return vec![Row::Text(translate_outcome(problem), Tone::Muted)];
    }
    let about = tr(
        "Copies of this repository from before and after each turn of an agent. They are \
         kept apart from your Git history, without files that hold secrets or are over 5 MB. \
         Going back keeps what there is now as one more checkpoint.",
        "Copias de este repositorio antes y después de cada turno de un agente. Se guardan \
         aparte del historial de Git, sin archivos que contengan secretos o superen los 5 MB. \
         Al volver atrás, el estado actual se guarda como un punto de control adicional.",
    );
    let now_row = Row::item(Tone::Secondary, tr("Now", "Ahora"));
    let take = Button::new(
        tr("Save Checkpoint", "Guardar punto de control"),
        Do::TakeCheckpoint,
    );
    let mut rows = vec![Row::Text(about.into(), Tone::Muted), now_row.button(take)];
    for c in &kept.list {
        let tone = match c.kind {
            Kind::After => Tone::Good,
            _ => Tone::Secondary,
        };
        let mut note = vec![ago(c.at, now)];
        note.extend((c.kind == Kind::After).then(|| c.agent.clone()));
        note.extend(c.branch.clone());
        if c.files > 0 {
            let files = counted_tr(c.files as usize, "file", "archivo", "archivos");
            note.push(format!("{files} +{} -{}", c.added, c.removed));
        }
        if c.left_out > 0 {
            note.push(if is_es() {
                let files = counted_tr(c.left_out as usize, "file", "archivo", "archivos");
                let word = if c.left_out == 1 {
                    "omitido"
                } else {
                    "omitidos"
                };
                format!("{files} {word}")
            } else {
                format!("{} left out", counted(c.left_out as usize, "file"))
            });
        }
        let open = known.files.as_ref().filter(|(id, _)| *id == c.id);
        let label = if open.is_some() {
            tr("Hide Files", "Ocultar archivos")
        } else {
            tr("Files", "Archivos")
        };
        let all = Do::Restore {
            id: c.id,
            path: None,
        };
        let row = Row::item(tone, checkpoint_title(c)).note(note.join(", "));
        rows.push(
            row.button(Button::new(label, Do::ShowFiles(c.id)))
                .button(Button::new(
                    tr("Compare", "Comparar"),
                    Do::CompareCheckpoint(c.id),
                ))
                .button(Button::new(
                    tr("New Branch", "Nueva rama"),
                    Do::BranchFrom(c.id),
                ))
                .button(Button::danger(tr("Restore All", "Restaurar todo"), all)),
        );
        let Some((_, files)) = open else { continue };
        match files {
            None => rows.push(Row::Text(
                tr("Comparing it with now…", "Comparando con el estado actual…").into(),
                Tone::Muted,
            )),
            Some(files) if files.is_empty() => {
                rows.push(Row::Text(
                    tr(
                        "Nothing changed since then",
                        "No cambió nada desde entonces",
                    )
                    .into(),
                    Tone::Muted,
                ));
            }
            Some(files) => {
                for file in files.iter().take(CHANGES_SHOWN) {
                    let (what, label) = match (file.new, file.deleted) {
                        (true, _) => (
                            tr("new, ", "nuevo, "),
                            tr("Remove File", "Eliminar archivo"),
                        ),
                        (_, true) => (
                            tr("deleted, ", "eliminado, "),
                            tr("Bring Back", "Recuperar"),
                        ),
                        _ => ("", tr("Restore File", "Restaurar archivo")),
                    };
                    let act = Do::Restore {
                        id: c.id,
                        path: Some(file.path.clone()),
                    };
                    let row = Row::item(Tone::Secondary, &file.path).indented(1);
                    let row = row.side(format!("{what}+{} -{}", file.added, file.removed));
                    rows.push(row.button(Button::danger(label, act)));
                }
                if files.len() > CHANGES_SHOWN {
                    let more = if is_es() {
                        format!("y {} más", files.len() - CHANGES_SHOWN)
                    } else {
                        format!("and {} more", files.len() - CHANGES_SHOWN)
                    };
                    rows.push(Row::Text(more, Tone::Muted));
                }
            }
        }
    }
    if kept.list.is_empty() {
        let none = tr(
            "There are none yet. The next turn of an agent in this repository makes one.",
            "Todavía no hay ninguno. El próximo turno de un agente en este repositorio creará uno.",
        );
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
            if is_es() {
                format!("{} agentes editaron {}", conflict.panes.len(), name(path))
            } else {
                format!("{} agents edited {}", conflict.panes.len(), name(path))
            }
        }
        What::EditedOutside { path } => {
            if is_es() {
                format!("{} cambió fuera de su agente", name(path))
            } else {
                format!("{} changed outside its agent", name(path))
            }
        }
        What::BranchChanged { to, .. } => {
            if is_es() {
                format!("La rama cambió a {to}")
            } else {
                format!("The branch changed to {to}")
            }
        }
        What::SamePort { port } => {
            if is_es() {
                format!("El puerto {port} está ocupado por otra sesión")
            } else {
                format!("Port {port} is taken by another session")
            }
        }
        What::SameFolder { root } => {
            if is_es() {
                format!(
                    "{} agentes trabajan en {}",
                    conflict.panes.len(),
                    name(root)
                )
            } else {
                format!("{} agents work in {}", conflict.panes.len(), name(root))
            }
        }
        What::PendingChanges { files, .. } => {
            if is_es() {
                let files = counted_tr(*files as usize, "file", "archivo", "archivos");
                format!("Otro agente dejó {files} sin confirmar")
            } else {
                let files = counted(*files as usize, "file");
                format!("Another agent left {files} without committing")
            }
        }
        What::WorktreesOverlap { path, files } => match files {
            0 | 1 => {
                if is_es() {
                    format!("Dos worktrees editan {}", name(path))
                } else {
                    format!("Two worktrees edit {}", name(path))
                }
            }
            n => {
                if is_es() {
                    format!("Dos worktrees editan {} y {} más", name(path), n - 1)
                } else {
                    format!("Two worktrees edit {} and {} more", name(path), n - 1)
                }
            }
        },
        What::Unknown => tr(
            "Something this version cannot describe",
            "Algo que esta versión no puede describir",
        )
        .into(),
    }
}

fn conflict_rows(view: &WorkspaceView, now: At) -> Vec<Row> {
    if view.conflicts.is_empty() {
        let nothing = tr(
            "No agent is in the way of another. RULO tells you when two of them edit \
             the same file, when the branch changes under one, or when they want the \
             same port.",
            "Ningún agente interfiere con otro. RULO te avisa cuando dos editan el mismo \
             archivo, cuando cambia la rama bajo uno de ellos o cuando quieren usar el \
             mismo puerto.",
        );
        return vec![Row::Text(nothing.into(), Tone::Muted)];
    }
    let mut rows = Vec::new();
    for conflict in &view.conflicts {
        let panes = conflict.panes.iter();
        let who: Vec<_> = panes.filter_map(|p| view.session(p)).collect();
        rows.push(Row::Heading(conflict_title(conflict)));
        let why = match &conflict.what {
            What::SameFile { path } => {
                if is_es() {
                    format!(
                        "{}: un agente podría deshacer lo que escribió el otro.",
                        path.display()
                    )
                } else {
                    format!(
                        "{}: one agent may undo what the other wrote.",
                        path.display()
                    )
                }
            }
            What::EditedOutside { path } => {
                if is_es() {
                    format!(
                        "{} se modificó después de la última edición del agente por algo que no \
                         aparece en ninguna transcripción: un editor, un script u otro programa.",
                        path.display()
                    )
                } else {
                    format!(
                        "{} was changed after the agent's last edit, by something no transcript names: an \
                         editor, a script or another program.",
                        path.display()
                    )
                }
            }
            What::BranchChanged { from, .. } => {
                if is_es() {
                    format!(
                        "El agente empezó su trabajo en {from} y no cambió la rama por sí mismo."
                    )
                } else {
                    format!(
                        "The agent began its work on {from} and did not change the branch itself."
                    )
                }
            }
            What::SamePort { .. } => tr(
                "Its command failed because the port was in use.",
                "Su comando falló porque el puerto estaba en uso.",
            )
            .into(),
            What::SameFolder { root } => {
                if is_es() {
                    format!(
                        "Comparten {}. No hay problema mientras toquen archivos distintos.",
                        root.display()
                    )
                } else {
                    format!(
                        "They share {}. That is fine while they touch different files.",
                        root.display()
                    )
                }
            }
            What::PendingChanges { .. } => tr(
                "Commit or review them first, so the work of both does not end in one change.",
                "Confírmalos o revísalos primero para que el trabajo de ambos no se mezcle en un solo cambio.",
            )
            .into(),
            What::WorktreesOverlap { .. } => tr(
                "Nothing is lost now, but the changes will meet when the branches are merged.",
                "No se pierde nada ahora, pero los cambios chocarán al fusionar las ramas.",
            )
            .into(),
            What::Unknown => tr(
                "Update RULO to know more.",
                "Actualiza RULO para ver más detalles.",
            )
            .into(),
        };
        rows.push(Row::Text(why, Tone::Secondary));
        for s in &who {
            let title = format!("{}: {}", s.agent.display_name(), s.display_title());
            let working = s.status == AgentStatus::Working;
            let tone = if working { Tone::Busy } else { Tone::Muted };
            let compare = Do::Run(Command::ReviewSession(s.pane_id.clone()));
            let go = Do::Run(Command::FocusSession(s.pane_id.clone()));
            let row = Row::item(tone, title).note(translate_status_text(s.display_status_detail()));
            // Their files have nothing to do with a port.
            let row = match conflict.what {
                What::SamePort { .. } => row,
                _ => row.button(Button::new(
                    tr("Compare Changes", "Comparar cambios"),
                    compare,
                )),
            };
            rows.push(row.button(Button::new(tr("Go to Session", "Ir a la sesión"), go)));
        }
        let when = ago(conflict.at, now);
        let mut row = Row::item(
            Tone::Secondary,
            if is_es() {
                format!("Detectado {when}")
            } else {
                format!("Detected {when}")
            },
        );
        let same_place = !matches!(
            conflict.what,
            What::SamePort { .. } | What::WorktreesOverlap { .. }
        );
        if let Some(s) = who.last().filter(|_| same_place) {
            let tree = Do::Run(Command::NewWorktree(s.pane_id.clone()));
            row = row.button(Button::new(tr("Create Worktree", "Crear worktree"), tree));
        }
        rows.push(row.button(Button::new(
            tr("Dismiss", "Descartar"),
            Do::DismissConflict(conflict.id),
        )));
    }
    rows
}

fn process_row(p: &ProcessInfo) -> Row {
    let mark = match p.kind {
        _ if p.growing => Tone::Warn,
        ProcessKind::Shell | ProcessKind::Helper => Tone::Muted,
        ProcessKind::Agent => Tone::Primary,
        _ => Tone::Secondary,
    };
    let mut note = vec![process_kind_label(p.kind).to_owned()];
    for port in &p.ports {
        note.push(if is_es() {
            format!("puerto {port}")
        } else {
            format!("port {port}")
        });
    }
    if p.growing {
        note.push(tr("its memory keeps growing", "su memoria sigue creciendo").into());
    }
    if p.shared {
        note.push(
            tr(
                "shared, so RULO leaves it alone",
                "compartido, así que RULO no lo toca",
            )
            .into(),
        );
    }
    note.push(p.command.chars().take(160).collect());
    let mut side = bytes(p.rss_bytes);
    if p.cpu_percent > 0 {
        side = format!("{}% CPU, {side}", p.cpu_percent);
    }
    let row = Row::item(mark, &p.name).note(note.join(", ")).side(side);
    if !p.may_close() {
        return row;
    }
    let act = Do::CloseProcess {
        pid: p.pid,
        started: p.started.clone(),
    };
    row.button(Button::danger(tr("End Process", "Terminar proceso"), act))
}

fn process_rows(processes: Option<&Processes>, view: &WorkspaceView) -> Vec<Row> {
    let Some(found) = processes else {
        return vec![Row::Text(
            tr("Looking at the processes…", "Revisando los procesos…").into(),
            Tone::Muted,
        )];
    };
    let mut rows = Vec::new();
    match found.pressure {
        Pressure::Normal => {}
        Pressure::High => rows.push(Row::item(
            Tone::Warn,
            tr(
                "This computer is low on memory",
                "Este equipo tiene poca memoria",
            ),
        )),
        Pressure::Critical => {
            rows.push(Row::item(
                Tone::Bad,
                tr(
                    "This computer is almost out of memory",
                    "Este equipo está casi sin memoria",
                ),
            ));
        }
    }
    if !found.left_behind.is_empty() {
        rows.push(Row::Heading(
            tr("Left behind", "Procesos residuales").into(),
        ));
        let why = tr(
            "They were started in a session of RULO and run on without it.",
            "Se iniciaron en una sesión de RULO y siguen ejecutándose sin ella.",
        );
        rows.push(Row::Text(why.into(), Tone::Muted));
        for left in &found.left_behind {
            let whose = if left.session_open {
                if is_es() {
                    format!("Desvinculado de {}", left.project)
                } else {
                    format!("Detached from {}", left.project)
                }
            } else if is_es() {
                format!("Su sesión en {} se cerró", left.project)
            } else {
                format!("Its session in {} was closed", left.project)
            };
            let Row::Item { note, .. } = process_row(&left.process) else {
                continue;
            };
            rows.push(process_row(&left.process).note(format!("{whose}. {note}")));
        }
    }
    if !found.repeated.is_empty() {
        rows.push(Row::Heading(
            tr("Repeated MCP servers", "Servidores MCP repetidos").into(),
        ));
        for r in &found.repeated {
            let mark = if r.same_session {
                Tone::Warn
            } else {
                Tone::Secondary
            };
            let note = if r.same_session {
                tr(
                    "One session runs it more than once. Its agent may have it configured twice.",
                    "Una sesión lo ejecuta más de una vez. Puede que su agente lo tenga configurado dos veces.",
                )
            } else {
                tr(
                    "Each agent starts its own copy.",
                    "Cada agente inicia su propia copia.",
                )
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
        let title = format!("{}: {}, {}", s.project, s.display_title(), bytes(rss));
        rows.push(Row::Heading(title));
        rows.extend(
            processes
                .iter()
                .map(|p| process_row(p).indented(p.depth.min(5))),
        );
    }
    if rows.is_empty() {
        rows.push(Row::Text(
            tr("No processes to show", "No hay procesos para mostrar").into(),
            Tone::Muted,
        ));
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
            "Any agent in gateway-api. Ready",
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
            "The percentages are the provider's own",
            "Estimated from the last hour",
            "counted in the transcripts",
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
            notes[1].contains("Only a part: cargo test -p auth"),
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
        let both = ["Compare Changes", "Go to Session"];
        assert_eq!(labels[..4], [both, both].concat());
        assert_eq!(
            labels[4..],
            [
                "Create Worktree",
                "Dismiss",
                "Go to Session",
                "Go to Session",
                "Dismiss"
            ]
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

    /// Everything the pages can show at once.
    pub(crate) fn known() -> Known {
        Known {
            journal: Some(("p1".into(), Some(Box::new(journal())))),
            processes: Some(processes()),
            checkpoints: Some(kept()),
            usage: Some(usage()),
            tasks: Some(queue()),
            shown_task: Some(1),
            agents: Some((agents(), String::new())),
            context: Some(told()),
            checks: Some(("p1".into(), "/Users/dev/gateway-api".into(), verification())),
            files: Some((3, Some(changed()))),
            ..Known::default()
        }
    }

    fn every_page() -> Vec<(Page, Vec<Row>)> {
        let mut view = crate::test_workspace::sample_view();
        view.conflicts = conflicts();
        let rows = |page| {
            let mut panel = Panel::new(page, "p1".into());
            panel.known = known();
            panel.rebuild(&view, 5000);
            panel.rows
        };
        Page::ALL.into_iter().map(|p| (p, rows(p))).collect()
    }

    #[test]
    fn no_page_chains_its_facts_with_dots() {
        for (page, rows) in every_page() {
            for row in &rows {
                let shown = format!("{row:?}");
                assert!(!shown.contains('·'), "{page:?}: {shown}");
            }
        }
    }

    #[test]
    fn an_action_has_the_same_name_on_every_page() {
        let mut seen = Vec::new();
        for (page, rows) in every_page() {
            for button in rows.iter().flat_map(|r| r.buttons()) {
                let want = match &button.act {
                    Do::Run(Command::FocusSession(_)) => "Go to Session",
                    Do::DismissConflict(_) => "Dismiss",
                    Do::CloseProcess { .. } => "End Process",
                    Do::ShowTask(1) => "Hide",
                    _ => continue,
                };
                assert_eq!(button.label, want, "{page:?}");
                seen.push(want);
            }
        }
        for want in ["Go to Session", "Dismiss", "End Process", "Hide"] {
            assert!(seen.contains(&want), "{want} is on no page");
        }
    }

    #[test]
    fn a_new_file_or_a_server_is_not_marked_as_a_success() {
        for (page, rows) in every_page() {
            for row in &rows {
                let Row::Item { mark, title, .. } = row else {
                    continue;
                };
                if ["src/auth/tokens.rs", "tests/refresh.rs", "next-server"]
                    .contains(&title.as_str())
                {
                    assert_ne!(*mark, Some(Tone::Good), "{page:?}: {title}");
                }
            }
        }
    }

    #[test]
    fn rows_do_not_repeat_the_footnote_or_their_own_title() {
        for (page, rows) in every_page() {
            let shown = format!("{rows:?}");
            for text in [
                "Told by the provider",
                "Counted in its transcript",
                "Something did not pass",
            ] {
                assert!(!shown.contains(text), "{page:?}: {text}");
            }
            if page == Page::Usage {
                // The footnote is the only place left that says it.
                assert!(shown.contains("The percentages are the provider's own"));
                assert!(shown.contains("counted in the transcripts"));
            }
        }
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
