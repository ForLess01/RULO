use crate::briefing::{self, Briefing, LONG_ENOUGH};
use crate::checkpoints::{Checkpoints, Limits, Moment, Turns};
use crate::checks::Checks;
use crate::compat::{self, Compat, Finder, LOOK_EVERY, Sample};
use crate::conflicts::Conflict;
use crate::context::Contexts;
use crate::ipc::{
    ClientRequest, CompactPaneSnapshot, DaemonMessage, IPC_PROTOCOL_VERSION, MirrorView, QuotaView,
    SessionView, TabView, WorkspaceView, default_socket_path, default_state_dir, read_frame,
    write_frame,
};
use crate::journal::Journal;
use crate::process::{compute_cpu_percent, sample_pid_usage};
use crate::process_table::{Ledger, Pressure, Root, read_table};
use crate::push::PushNote;
use crate::remote_control::{RemoteControlManager, store_path_beside};
use crate::resume::AgentHomes;
use crate::saved_workspace::{ClosedSaver, WorkspaceSaver};
use crate::size_policy::{ClientId, PaneSize, PaneSizePolicy};
use crate::supervise::{
    self, About, Answer, Facts, PaneWork, Report, SUPERVISION, Supervise, Supervisor, Verdict,
    WorkBrief,
};
use crate::tasks::{self, PaneNow, TaskView, Tasks, World};
use crate::terminal::{PtyInput, TerminalPane};
use crate::theme::Theme;
use crate::transport::{IpcListener, IpcStream};
use crate::usage::{ChatTokens, Pace, Usage};
use crate::workspace::Workspace;
use parking_lot::{Condvar, Mutex};
use rulo_agents::quota::AgentQuota;
use rulo_agents::{
    AgentKind, AgentMonitor, AgentNotificationEvent, AgentStatus, MonitorEffect,
    NotificationTransition, QuotaTracker, infer_agent_status,
};
use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

struct WakeSignal {
    flag: Mutex<bool>,
    cv: Condvar,
    /// The counter of changes of the pane that the user typed in, and what it said then.
    echo: Mutex<Option<(Arc<AtomicU64>, u64)>>,
}

/// The agents whose quota some source reports.
const WITH_QUOTA: [AgentKind; 5] = [
    AgentKind::Claude,
    AgentKind::Codex,
    AgentKind::Agy,
    AgentKind::OpenCode,
    AgentKind::Gemini,
];
/// An agent draws its prompt before it reads from it.
const PROMPT_AFTER: Duration = Duration::from_secs(4);
/// How long a pasted task may take to show in the agent's prompt before RULO gives up on it.
const PROMPT_SHOWS: Duration = Duration::from_secs(30);
const PROMPT_WAITS: Duration = Duration::from_secs(15 * 60);
const PACE_EVERY: Duration = Duration::from_secs(30);
/// An older quota is the memory of one, not a new reading.
const QUOTA_IS_NEW: Duration = Duration::from_secs(5 * 60);

fn unix_now() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |d| d.as_secs())
}

/// What the chat of a pane used, as its journal counts it.
fn chat_tokens<'a>(
    fact: &'a Facts,
    journals: &'a HashMap<String, Arc<Journal>>,
) -> Option<ChatTokens<'a>> {
    let journal = journals.get(&fact.pane_id)?;
    Some(ChatTokens {
        pane_id: &fact.pane_id,
        chat: fact.chat.as_deref()?,
        agent: fact.agent,
        project: fact.cwd.file_name()?.to_str()?,
        began: journal.asks.first().map_or(0, |a| a.at),
        models: &journal.models,
    })
}

impl WakeSignal {
    fn new() -> Self {
        Self {
            flag: Mutex::new(false),
            cv: Condvar::new(),
            echo: Mutex::new(None),
        }
    }

    /// The user typed in a pane, so its next change must not wait behind the output of others.
    fn typed(&self, changes: Arc<AtomicU64>) {
        let before = changes.load(Ordering::Acquire);
        *self.echo.lock() = Some((changes, before));
        // Under the lock, so that `cool_down` cannot miss it between looking and waiting.
        let _flag = self.flag.lock();
        self.cv.notify_all();
    }

    fn echoed(&self) -> Option<bool> {
        let echo = self.echo.lock();
        let (changes, before) = echo.as_ref()?;
        Some(changes.load(Ordering::Acquire) != *before)
    }

    /// Waits until the gap after the broadcast of `last` is over, or a typed key shows.
    fn cool_down(&self, last: Instant) {
        if let Some(rest) = TYPED_BROADCAST_GAP.checked_sub(last.elapsed()) {
            thread::sleep(rest);
        }
        while let Some(rest) = broadcast_cooldown(last.elapsed()) {
            let mut flag = self.flag.lock();
            let pause = match self.echoed() {
                Some(true) => break,
                Some(false) => rest.min(Duration::from_millis(1)),
                None => rest,
            };
            self.cv.wait_for(&mut flag, pause);
        }
        if self.echoed() == Some(true) {
            *self.echo.lock() = None;
        }
    }

    fn notify(&self) {
        let mut f = self.flag.lock();
        if !*f {
            *f = true;
            self.cv.notify_one();
        }
    }

    fn clear(&self) {
        *self.flag.lock() = false;
    }

    fn wait(&self, shutdown: &AtomicBool) -> bool {
        let mut f = self.flag.lock();
        while !*f && !shutdown.load(Ordering::Acquire) {
            self.cv.wait(&mut f);
        }
        let was_dirty = *f;
        *f = false;
        was_dirty && !shutdown.load(Ordering::Acquire)
    }
}

struct ClientWriter {
    id: u64,
    stream: Mutex<IpcStream>,
    last_sent_gens: Mutex<HashMap<String, u64>>,
    /// Sequence number of the newest state frame written to this client. Only read or
    /// written while holding `stream`, so delivery order per client is total.
    sent_seq: AtomicU64,
    /// Client accepts semantic color tags (`alpha == 0`) in `CompactPaneSnapshot` and resolves
    /// them against its own active theme (or SGR default/ANSI codes in `rulo mirror`).
    semantic_colors: AtomicBool,
    /// It can read `NotificationTransition::Stalled`.
    knows_stalled: AtomicBool,
    /// Nobody can see its window, so it is sent no screens.
    hidden: AtomicBool,
    /// Handshake completed (`ClientRequest::Attach` accepted). Prevents pre-attach broadcasts
    /// with default flags (`semantic_colors = false`) or out-of-order initial state overwrites.
    attached: AtomicBool,
}

impl ClientWriter {
    fn is_hidden(&self) -> bool {
        self.hidden.load(Ordering::Acquire)
    }

    fn is_attached(&self) -> bool {
        self.attached.load(Ordering::Acquire)
    }
}

/// What is known about a client that attached with `rulo mirror`.
struct Mirror {
    /// `None` for one older than device names, which does not know `Disconnected` either.
    device: Option<String>,
    since: u64,
}

impl Mirror {
    fn new(device: Option<String>) -> Self {
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        Self {
            device: device.map(|name| {
                let printable = name.chars().filter(|c| !c.is_control());
                printable.take(MAX_DEVICE_CHARS).collect()
            }),
            since: now.map_or(0, |d| d.as_secs()),
        }
    }

    fn goodbye(&self) -> DaemonMessage {
        match self.device {
            Some(_) => DaemonMessage::Disconnected,
            None => DaemonMessage::ShutdownEmpty,
        }
    }
}

/// A state frame prepared under the `DaemonState` lock and written outside it.
struct StateDelivery {
    client: Arc<ClientWriter>,
    msg: DaemonMessage,
    next_gens: HashMap<String, u64>,
    seq: u64,
}

/// A message queued under the `DaemonState` lock for the clients connected at that moment;
/// written to their sockets only after the lock is released.
struct PendingBroadcast {
    clients: Vec<Arc<ClientWriter>>,
    msg: DaemonMessage,
}

type DetachedNotifyCallback = Arc<dyn Fn(&AgentNotificationEvent) + Send + Sync>;

/// Whether an agent seems to ask something only because of `text`, which RULO put in its prompt: a
/// numbered list there looks like a menu.
fn only_our_text_asks(agent: AgentKind, screen: &str, text: &str) -> bool {
    let read = |screen: &str| infer_agent_status(agent, screen, false, AgentStatus::Idle);
    let plain = |s: &str| -> String { s.chars().filter(|c| !c.is_whitespace()).collect() };
    let text = plain(text);
    let border = |c: char| matches!(c, '│' | '┃' | '|' | '❯' | '›' | '>') || c.is_whitespace();
    let others = screen
        .lines()
        .filter(|line| !text.contains(&plain(line.trim_matches(border))));
    let others: Vec<&str> = others.collect();
    read(screen) == AgentStatus::Blocked && read(&others.join("\n")) != AgentStatus::Blocked
}

/// Text for an agent that is still starting.
struct FirstPrompt {
    agent: AgentKind,
    text: String,
    since: Instant,
    /// The user already asked for it to be sent.
    send: bool,
    /// When it was pasted. Only one that is to be sent waits after that.
    pasted: Option<Instant>,
}

/// Whether `text` is in the prompt that a screen shows, or what an agent puts there for a long one.
/// A question that opened meanwhile shows neither, and an Enter would answer it.
fn shows_text(screen: &str, text: &str) -> bool {
    let plain = |s: &str| -> String {
        let border = |c: &char| !c.is_whitespace() && !matches!(c, '│' | '┃' | '|');
        s.chars().filter(border).collect()
    };
    let (text, screen) = (plain(text), plain(screen));
    let start: String = text.chars().take(20).collect();
    let end = text.chars().count().saturating_sub(20);
    // A long one scrolls in a small prompt.
    let end: String = text.chars().skip(end).collect();
    screen.contains(&start) || screen.contains(&end) || screen.to_lowercase().contains("[pasted")
}

struct DaemonState {
    workspace: Workspace,
    monitor: AgentMonitor,
    quotas: QuotaTracker,
    theme: Theme,
    clients: Vec<Arc<ClientWriter>>,
    pending: Vec<PendingBroadcast>,
    state_seq: u64,
    next_client_id: u64,
    gui_frontmost: bool,
    /// Clients that attached as terminal clients (`rulo mirror`) instead of the GUI.
    remote_clients: HashMap<u64, Mirror>,
    /// Which client owns the PTY sizes: the one that attached or interacted last.
    pane_sizes: PaneSizePolicy,
    wake_signal: Arc<WakeSignal>,
    shutdown: Arc<AtomicBool>,
    /// The last pane closed because its shell ended, not because a client closed it.
    panes_ended: bool,
    last_broadcast_fingerprint: u64,
    daemon_rss_bytes: u64,
    daemon_cpu_percent: f32,
    daemon_last_cpu_ns: u64,
    daemon_last_res_sample: Instant,
    on_detached_notify: Option<DetachedNotifyCallback>,
    /// Detached notifications queued under `DaemonState` lock and dispatched after release.
    pending_detached: Vec<AgentNotificationEvent>,
    /// Whether events also go to the user's phone; tests never send any.
    pushes: bool,
    pending_pushes: Vec<PushNote>,
    /// When someone last used a desktop window, as opposed to leaving it open.
    gui_used: Option<Instant>,
    /// Hidden `claude remote-control` services, one per enabled project. Not part of the
    /// workspace: they have no tab and no session.
    remote_control: RemoteControlManager,
    /// What the supervisor knows about the agents, by pane.
    work: HashMap<String, PaneWork>,
    /// Its own lock: reading the processes must not hold up the terminals.
    ledger: Arc<Mutex<Ledger>>,
    checkpoints: Arc<Checkpoints>,
    checks: Arc<Checks>,
    usage: Arc<Mutex<Usage>>,
    contexts: Arc<Mutex<Contexts>>,
    /// Text for the prompt of an agent that is still starting, and since when it waits.
    first_prompts: HashMap<String, FirstPrompt>,
    tasks: Tasks,
    /// Whether tasks start by themselves, and how many at once.
    starts_tasks: bool,
    tasks_at_once: usize,
    pressure: fn() -> Pressure,
    /// What the clients know of the tasks.
    tasks_seen: u64,
    /// When the user last looked at each pane.
    looked: HashMap<String, u64>,
    /// What happened while the user was away, and when they came back.
    away: HashMap<String, (Briefing, Instant)>,
    /// Whether to tell it.
    briefs: bool,
    /// The last time someone used a mirror.
    mirror_used: Option<Instant>,
    paces: HashMap<AgentKind, Pace>,
    /// Not known until the settings are read.
    limits: Option<Limits>,
    /// Whether the turns of the agents get checkpoints by themselves.
    keeps_checkpoints: bool,
    left_behind: u32,
    /// What was seen to work with each agent.
    compat: Arc<Mutex<Compat>>,
    finder: Arc<Mutex<Finder>>,
    missing_agents: Vec<AgentKind>,
    conflicts: Vec<Conflict>,
    /// Waiting for the supervisor to hear about them.
    dismissed_conflicts: Vec<u64>,
}

/// How often the transcripts of the agents are read.
const SUPERVISE_EVERY: Duration = Duration::from_secs(2);
/// How often the processes of the sessions are noted down, to know later whose they were.
const PROCESSES_EVERY: Duration = Duration::from_secs(10);
const SWEEP_EVERY: Duration = Duration::from_secs(6 * 3600);
/// Longest device name a mirror can give itself.
const MAX_DEVICE_CHARS: usize = 60;
/// How long after its last use the desktop window still has the user in front of it.
const AT_DESKTOP: Duration = Duration::from_secs(120);
/// Longest text of a program that is passed on to a mirror's clipboard.
const MAX_COPIED_BYTES: usize = 256 * 1024;
/// Shortest gap between PTY-driven state broadcasts: one 60 Hz frame. Each broadcast snapshots
/// and serializes whole panes, and the GUI cannot show more states than it draws frames.
const MIN_BROADCAST_GAP: Duration = Duration::from_millis(16);

/// Shortest gap when what changed is the pane that the user types in.
const TYPED_BROADCAST_GAP: Duration = Duration::from_millis(4);

/// How long to coalesce further output before broadcasting again; `None` once the gap has
/// passed, so the first update after a quiet moment (a typed key's echo) goes out at once.
fn broadcast_cooldown(since_last: Duration) -> Option<Duration> {
    MIN_BROADCAST_GAP
        .checked_sub(since_last)
        .filter(|rest| !rest.is_zero())
}

fn elapsed_display_bucket(secs: f64) -> u64 {
    let s = secs.max(0.0) as u64;
    if s < 60 {
        s
    } else if s < 3600 {
        60 + (s / 60)
    } else {
        120 + (s / 3600)
    }
}

impl DaemonState {
    /// Screens the clients show, which from now on are the ones that wake them.
    fn visible_pane_gens(&self) -> HashMap<String, u64> {
        let mut gens = HashMap::new();
        let watched = self.clients.is_empty() || self.clients.iter().any(|c| !c.is_hidden());
        if let Some(tab) = self.workspace.active_tab() {
            let ids = if tab.zoomed {
                vec![tab.focused_pane.clone()]
            } else {
                tab.root.pane_ids()
            };
            for s in &self.workspace.sessions {
                s.pane.set_on_screen(watched && ids.contains(&s.pane_id));
            }
            for pid in ids {
                if let Some(s) = self.workspace.session(&pid) {
                    gens.insert(pid, s.pane.dirty_gen());
                }
            }
        }
        gens
    }

    /// Computes a lightweight hash of everything visually represented in WorkspaceView
    /// so the monitor thread NEVER broadcasts redundant identical frames when idle!
    fn visual_fingerprint(&self) -> u64 {
        let mut h = DefaultHasher::new();
        self.workspace.active_tab.hash(&mut h);
        self.workspace.tabs.len().hash(&mut h);
        self.workspace.closed.is_empty().hash(&mut h);
        for t in &self.workspace.tabs {
            t.id.hash(&mut h);
            t.space_id.hash(&mut h);
            t.focused_pane.hash(&mut h);
            t.zoomed.hash(&mut h);
        }
        self.workspace.sessions.len().hash(&mut h);
        self.left_behind.hash(&mut h);
        self.missing_agents.hash(&mut h);
        self.tasks_seen.hash(&mut h);
        for conflict in &self.conflicts {
            conflict.id.hash(&mut h);
        }
        for s in &self.workspace.sessions {
            s.pane_id.hash(&mut h);
            s.tab_id.hash(&mut h);
            s.title.hash(&mut h);
            s.project.hash(&mut h);
            (s.agent as u8).hash(&mut h);
            (s.status as u8).hash(&mut h);
            s.status_detail.hash(&mut h);
            s.health.map(|x| x.state).hash(&mut h);
            self.work.get(&s.pane_id).map(|w| &w.brief).hash(&mut h);
            self.away.get(&s.pane_id).map(|(told, _)| told).hash(&mut h);
            s.turn_tokens.hash(&mut h);
            s.background_tasks.hash(&mut h);
            s.background_detail.hash(&mut h);
            s.prompt.hash(&mut h);
            s.archived.hash(&mut h);
            s.git_branch.hash(&mut h);
            s.git_added.hash(&mut h);
            s.git_deleted.hash(&mut h);
            (s.rss_bytes / (1024 * 1024)).hash(&mut h);
            ((s.cpu_percent * 2.0).round() as u32).hash(&mut h);
            if !s.archived && s.agent.is_ai_agent() {
                elapsed_display_bucket(s.elapsed_secs()).hash(&mut h);
            }
        }
        self.remote_control.hash_visible_state(&mut h);
        (self.daemon_rss_bytes / (1024 * 1024)).hash(&mut h);
        ((self.daemon_cpu_percent * 2.0).round() as u32).hash(&mut h);
        self.remote_clients.len().hash(&mut h);
        if let Some(tab) = self.workspace.active_tab() {
            let ids = if tab.zoomed {
                vec![tab.focused_pane.clone()]
            } else {
                tab.root.pane_ids()
            };
            for pid in ids {
                if let Some(s) = self.workspace.session(&pid) {
                    pid.hash(&mut h);
                    s.pane.dirty_gen().hash(&mut h);
                }
            }
        }
        for agent in WITH_QUOTA {
            let pace = self.paces.get(&agent);
            // The numbers move all the time; what is read from them does not.
            let told = pace.map(|p| (p.per_hour as u32, p.left.map(|s| s / 600), p.risk, p.sudden));
            told.hash(&mut h);
            let q = self.quotas.get(agent);
            q.used_percent.map(|v| (v * 10.0) as i32).hash(&mut h);
            q.resets_in.hash(&mut h);
            q.rate_limited.hash(&mut h);
        }
        h.finish()
    }

    fn build_base_view(&self) -> WorkspaceView {
        let sessions: Vec<SessionView> = self
            .workspace
            .sessions
            .iter()
            .map(|s| SessionView {
                pane_id: s.pane_id.clone(),
                tab_id: s.tab_id.clone(),
                title: s.title.clone(),
                project: s.project.clone(),
                cwd: s.cwd.clone(),
                agent: s.agent,
                status: s.status,
                status_detail: s.status_detail.clone(),
                turn_tokens: s.turn_tokens.clone(),
                elapsed_secs: s.elapsed_secs(),
                archived: s.archived,
                git_branch: s.git_branch.clone(),
                git_added: s.git_added,
                git_deleted: s.git_deleted,
                rss_bytes: s.rss_bytes,
                cpu_percent: s.cpu_percent,
                background_tasks: s.background_tasks,
                background_detail: s.background_detail.clone(),
                prompt: s.prompt.clone(),
                continues_after_limit: s.continue_state(self.workspace.continue_after_limit),
                health: s.health,
                work: self.work.get(&s.pane_id).map(|w| WorkBrief {
                    away: self.away.get(&s.pane_id).map(|(told, _)| told.clone()),
                    ..w.brief.clone()
                }),
            })
            .collect();

        let tabs: Vec<TabView> = self
            .workspace
            .tabs
            .iter()
            .map(|t| TabView {
                id: t.id.clone(),
                space_id: t.space_id.clone(),
                root: t.root.clone(),
                focused_pane: t.focused_pane.clone(),
                zoomed: t.zoomed,
            })
            .collect();

        let pane_gens = self.visible_pane_gens();

        let mut quotas = HashMap::new();
        for agent in WITH_QUOTA {
            let mut quota = QuotaView::from_quota(&self.quotas.get(agent));
            quota.pace = self.paces.get(&agent).cloned();
            quotas.insert(agent, quota);
        }

        WorkspaceView {
            protocol_version: IPC_PROTOCOL_VERSION,
            sessions,
            tabs,
            active_tab: self.workspace.active_tab,
            visible_panes: HashMap::new(),
            pane_gens,
            quotas,
            daemon_rss_bytes: self.daemon_rss_bytes,
            daemon_cpu_percent: self.daemon_cpu_percent,
            remote_controls: self.remote_control.views(),
            mirror_clients: self.remote_clients.len(),
            mirrors: self.mirror_views(),
            supervision: SUPERVISION,
            reopens: !self.workspace.closed.is_empty(),
            left_behind: self.left_behind,
            missing_agents: self.missing_agents.clone(),
            tasks_seen: self.tasks_seen,
            conflicts: self.conflicts.clone(),
        }
    }

    fn supervise(&mut self, ask: Supervise) -> Answer {
        match ask {
            Supervise::Work { pane_id } => Answer::Now(Report::Work {
                journal: self
                    .work
                    .get(&pane_id)
                    .map(|w| Box::new(Journal::clone(&w.journal))),
                pane_id,
            }),
            Supervise::Processes => {
                let (ledger, roots) = (Arc::clone(&self.ledger), self.roots());
                Answer::Later(Box::new(move || {
                    Report::Processes(supervise::processes(&ledger, &roots))
                }))
            }
            Supervise::Usage => {
                let usage = Arc::clone(&self.usage);
                Answer::Later(Box::new(move || Report::Usage {
                    agents: usage.lock().report(unix_now()),
                }))
            }
            Supervise::Agents => {
                let (all, finder) = (Arc::clone(&self.compat), Arc::clone(&self.finder));
                Answer::Later(Box::new(move || supervise::agents(&all, &finder)))
            }
            Supervise::Tasks => Answer::Now(self.tasks_report()),
            Supervise::AddTask {
                pane_id,
                title,
                text,
                agent,
            } => {
                let Some(s) = self.workspace.session(&pane_id) else {
                    return Answer::Now(Report::outcome(Err("The session was closed".into())));
                };
                let folder = crate::tasks::root_of(&s.cwd);
                let added = self.tasks.add(&title, &text, folder, agent, unix_now());
                Answer::Now(match added {
                    Ok(_) => self.tasks_report(),
                    Err(err) => Report::outcome(Err(err)),
                })
            }
            Supervise::EditTask { id, change } => {
                Answer::Now(match self.tasks.edit(id, change, unix_now()) {
                    Ok(()) => self.tasks_report(),
                    Err(err) => Report::outcome(Err(err)),
                })
            }
            Supervise::StartTask { id, cols, rows } => {
                let started = self.start_task(id, &self.world(), (cols, rows), true);
                Answer::Now(Report::outcome(started))
            }
            Supervise::Sample { pane_id } => {
                let Some(s) = self.workspace.session(&pane_id) else {
                    return Answer::Nothing;
                };
                let running = self.work.get(&pane_id).map(|w| w.journal.version.clone());
                let from = Sample {
                    agent: s.agent,
                    version: running.filter(|v| !v.is_empty()),
                    status: s.status,
                    told: s.told.clone(),
                    screen: s.pane.extract_screen_text(),
                    cwd: s.cwd.clone(),
                };
                Answer::Now(Report::Sample {
                    text: compat::sample(&from),
                })
            }
            Supervise::CloseProcess { pid, started } => {
                let ledger = Arc::clone(&self.ledger);
                Answer::Later(Box::new(move || {
                    supervise::close_process(&ledger, pid, &started)
                }))
            }
            Supervise::DismissConflict { id } => {
                self.conflicts.retain(|c| c.id != id);
                self.dismissed_conflicts.push(id);
                self.wake_signal.notify();
                Answer::Nothing
            }
            Supervise::Checkpoints { ref pane_id }
            | Supervise::TakeCheckpoint { ref pane_id }
            | Supervise::CheckpointFiles { ref pane_id, .. }
            | Supervise::CheckpointDiff { ref pane_id, .. }
            | Supervise::RestoreCheckpoint { ref pane_id, .. }
            | Supervise::BranchFromCheckpoint { ref pane_id, .. } => {
                let Some(s) = self.workspace.session(pane_id) else {
                    return Answer::Nothing;
                };
                let cwd = s.cwd.clone();
                if matches!(ask, Supervise::RestoreCheckpoint { .. })
                    && let Some(agent) = self.agent_at_work_in(&cwd)
                {
                    let text =
                        format!("{agent} is working in this repository. Stop it before going back");
                    return Answer::Now(Report::outcome(Err(text)));
                }
                let all = Arc::clone(&self.checkpoints);
                let Some(limits) = self.limits else {
                    return Answer::Nothing;
                };
                Answer::Later(Box::new(move || {
                    supervise::checkpoint(&all, &cwd, limits, ask)
                }))
            }
            Supervise::Context { ref pane_id }
            | Supervise::KeepPoint { ref pane_id, .. }
            | Supervise::AddPoint { ref pane_id, .. } => {
                let Some(s) = self.workspace.session(pane_id) else {
                    return Answer::Nothing;
                };
                let journal = self.work.get(pane_id).map(|w| Arc::clone(&w.journal));
                let screen = s.pane.extract_screen_text();
                let lines: Vec<&str> = screen.lines().filter(|l| !l.trim().is_empty()).collect();
                let about = About {
                    pane_id: pane_id.clone(),
                    chat: match &s.chat {
                        Some((_, id)) => id.clone(),
                        None => pane_id.clone(),
                    },
                    agent: s.agent,
                    cwd: s.cwd.clone(),
                    branch: s.git_branch.clone(),
                    screen: lines[lines.len().saturating_sub(40)..].join("\n"),
                };
                let all = Arc::clone(&self.contexts);
                Answer::Later(Box::new(move || {
                    supervise::context(&all, about, journal.as_deref(), ask)
                }))
            }
            Supervise::HandOff {
                pane_id,
                to,
                cols,
                rows,
                text,
            } => Answer::Now(Report::outcome(self.hand_off(
                &pane_id,
                to,
                (cols, rows),
                text,
            ))),
            Supervise::DismissBriefing { pane_id } => {
                self.away.remove(&pane_id);
                self.wake_signal.notify();
                Answer::Nothing
            }
            Supervise::Checks { ref pane_id }
            | Supervise::RunChecks { ref pane_id, .. }
            | Supervise::StopChecks { ref pane_id }
            | Supervise::ChooseChecks { ref pane_id, .. } => {
                let Some(s) = self.workspace.session(pane_id) else {
                    return Answer::Nothing;
                };
                let cwd = s.cwd.clone();
                let journal = self.work.get(pane_id).map(|w| Arc::clone(&w.journal));
                let all = Arc::clone(&self.checks);
                Answer::Later(Box::new(move || {
                    let folder = crate::checks::project_folder(&cwd);
                    supervise::check(&all, &folder, &journal.unwrap_or_default(), ask)
                }))
            }
            // About the client that asks, so where it is known takes it.
            Supervise::Hidden { .. } | Supervise::Unknown => Answer::Nothing,
        }
    }

    /// An agent in the middle of its work in the same working copy as `cwd`.
    fn agent_at_work_in(&self, cwd: &Path) -> Option<&'static str> {
        let root = |cwd: &Path| crate::git::resolve_git_repo_root(cwd).map(|(root, _)| root);
        let here = root(cwd)?;
        let sessions = self.workspace.sessions.iter();
        sessions
            .filter(|s| s.agent.is_ai_agent())
            .filter(|s| matches!(s.status, AgentStatus::Working | AgentStatus::Blocked))
            .find(|s| root(&s.cwd).as_ref() == Some(&here))
            .map(|s| s.agent.display_name())
    }

    /// The shell of every session.
    fn roots(&self) -> Vec<Root> {
        let sessions = self.workspace.sessions.iter();
        sessions
            .filter_map(|s| {
                Some(Root {
                    pane_id: s.pane_id.clone(),
                    project: s.project.clone(),
                    pid: s.pane.child_pid()? as i32,
                })
            })
            .collect()
    }

    fn supervision_facts(&self) -> Vec<Facts> {
        let agents = self.workspace.sessions.iter();
        agents
            .filter(|s| s.agent.is_ai_agent())
            .map(|s| Facts {
                pane_id: s.pane_id.clone(),
                agent: s.agent,
                status: s.status,
                chat: s.chat.as_ref().map(|(_, id)| id.clone()),
                cwd: s.cwd.clone(),
                branch: s.git_branch.clone(),
                dirty: s.git_added + s.git_deleted > 0,
                since: s
                    .agent_since
                    .duration_since(UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs()),
                agrees: s.agrees,
                answerable: (s.status == AgentStatus::Blocked).then_some(s.prompt.is_some()),
            })
            .collect()
    }

    /// Opens another agent next to a session and leaves the context for its prompt.
    fn hand_off(
        &mut self,
        pane_id: &str,
        to: AgentKind,
        (cols, rows): (usize, usize),
        text: String,
    ) -> Result<String, String> {
        let gone = || "The session was closed".to_owned();
        let s = self.workspace.session(pane_id).ok_or_else(gone)?;
        let (cwd, tab) = (s.cwd.clone(), s.tab_id.clone());
        let tab = self.workspace.tabs.iter().find(|t| t.id == tab);
        let space = tab.map(|t| t.space_id.clone());
        let (cols, rows) = (cols.clamp(20, 1000), rows.clamp(5, 1000));
        let pane = self
            .workspace
            .spawn_tab_in_space(space, cwd, Some(to), cols, rows)?;
        let prompt = FirstPrompt {
            agent: to,
            text,
            since: Instant::now(),
            send: false,
            pasted: None,
        };
        self.first_prompts.insert(pane, prompt);
        self.wake_signal.notify();
        Ok(format!(
            "{} gets the context in its prompt. Press Enter there to start",
            to.display_name()
        ))
    }

    /// What decides whether a task may start.
    fn world(&self) -> World {
        let now = unix_now();
        let agents = self.workspace.sessions.iter().filter(|s| {
            s.agent.is_ai_agent() && matches!(s.status, AgentStatus::Working | AgentStatus::Blocked)
        });
        let ours: Vec<_> = self.tasks.running().filter_map(|t| t.pane()).collect();
        World {
            quota: WITH_QUOTA
                .into_iter()
                .filter_map(|a| Some((a, tasks::quota_left(&self.quotas.get(a), now)?)))
                .collect(),
            missing: self.missing_agents.clone(),
            busy: agents
                .filter(|s| !ours.contains(&s.pane_id.as_str()))
                .map(|s| (tasks::root_of(&s.cwd), s.agent.display_name().to_owned()))
                .collect(),
            pressure: (self.pressure)(),
            at_once: self.tasks_at_once,
        }
    }

    fn tasks_report(&mut self) -> Report {
        let world = self.world();
        let tasks = self.tasks.views(&world);
        self.note_tasks(&tasks);
        let used = self.usage.lock().report(unix_now());
        Report::Tasks {
            tasks,
            alone: self.starts_tasks,
            models: used
                .into_iter()
                .filter(|u| tasks::takes_model(u.agent))
                .flat_map(|u| u.models.into_iter().map(move |(name, _)| (u.agent, name)))
                .collect(),
        }
    }

    fn note_tasks(&mut self, tasks: &[TaskView]) {
        let mut h = DefaultHasher::new();
        tasks.hash(&mut h);
        self.tasks_seen = h.finish();
    }

    /// Follows the running tasks and, when the user allowed it, starts the next one.
    fn run_tasks(&mut self) {
        if self.tasks.is_empty() {
            self.tasks_seen = 0;
            return;
        }
        let now = unix_now();
        let mut panes = HashMap::new();
        for task in self.tasks.running() {
            let Some(s) = task.pane().and_then(|id| self.workspace.session(id)) else {
                continue;
            };
            let work = self.work.get(&s.pane_id);
            let screen = &s.cached_screen_text;
            let lines: Vec<&str> = screen.lines().filter(|l| !l.trim().is_empty()).collect();
            let end = &lines[lines.len().saturating_sub(12)..];
            let shown = PaneNow {
                agent: Some(s.agent),
                status: Some(s.status),
                untold: self.first_prompts.contains_key(&s.pane_id),
                interrupted: end.iter().any(|l| l.contains("nterrupted")),
                level: work.and_then(|w| w.brief.verified),
            };
            panes.insert(s.pane_id.clone(), shown);
        }
        self.tasks.follow(&panes, now);
        let mut world = self.world();
        if self.starts_tasks
            && self.tasks.any_waiting()
            && let Some(id) = self.tasks.next(&world)
        {
            let started = self.start_task(id, &world, (120, 36), false);
            tracing::info!("task {id}: {started:?}");
            world = self.world();
        }
        let tasks = self.tasks.views(&world);
        self.note_tasks(&tasks);
    }

    fn start_task(
        &mut self,
        id: u64,
        world: &World,
        (cols, rows): (usize, usize),
        asked: bool,
    ) -> Result<String, String> {
        let task = self.tasks.get(id).ok_or("This task is gone")?.clone();
        let agent = match self.tasks.agent_for(&task, world) {
            Ok(agent) => agent,
            // The user knows better than an estimate whether it still answers.
            Err(why) => {
                let wanted = task.agent.filter(|a| asked && !world.missing.contains(a));
                wanted.ok_or(why)?
            }
        };
        if !task.folder.is_dir() {
            return Err("Its folder is gone".into());
        }
        let model = task.model.as_deref().filter(|_| task.agent == Some(agent));
        let command = tasks::command(agent, model).ok_or("This agent cannot be opened")?;
        // Noted before anything opens, so that no failure makes it start twice.
        self.tasks.begin(id, agent, unix_now())?;
        let size = (cols.clamp(20, 1000), rows.clamp(5, 1000));
        let opened = self
            .workspace
            .spawn_agent_behind(task.folder, agent, &command, size);
        self.tasks.opened(id, opened.clone());
        let prompt = FirstPrompt {
            agent,
            text: task.text,
            since: Instant::now(),
            send: true,
            pasted: None,
        };
        self.first_prompts.insert(opened?, prompt);
        self.wake_signal.notify();
        let name = agent.display_name();
        Ok(format!("{name} starts with “{}”", task.title))
    }

    /// The prompts whose agent is ready to take them.
    fn ready_prompts(&mut self, now: Instant) -> Vec<(PtyInput, Vec<u8>)> {
        let mut ready = Vec::new();
        let (workspace, tasks) = (&mut self.workspace, &mut self.tasks);
        self.first_prompts.retain(|pane, prompt| {
            let Some(s) = workspace.session_mut(pane) else {
                return false;
            };
            let waited = now.saturating_duration_since(prompt.since);
            let settled = matches!(s.status, AgentStatus::Idle | AgentStatus::Done)
                && s.status_detail != "Starting..."
                && s.pane.takes_paste();
            // A question of the agent, such as whether to trust the folder, comes first, and so
            // does what the user writes meanwhile.
            // A shell would run it as a command, so the agent must be what listens right now.
            let listens = || {
                let command = s.pane.live_process_info().command_line;
                rulo_agents::detect_agent_kind(&command, "", "") == prompt.agent
            };
            if let Some(pasted) = prompt.pasted {
                // The user sent it, cleared it or goes on writing: from here on it is theirs.
                if !s.draft || s.last_user_typing.is_some_and(|typed| typed > pasted) {
                    return false;
                }
                let screen = s.pane.extract_screen_text();
                let settled = settled
                    || s.status == AgentStatus::Blocked
                        && only_our_text_asks(prompt.agent, &screen, &prompt.text);
                if settled && shows_text(&screen, &prompt.text) && listens() {
                    s.draft = false;
                    ready.push((s.pane.input(), b"\r".to_vec()));
                    return false;
                }
                let waits = now.saturating_duration_since(pasted) < PROMPT_SHOWS;
                if !waits {
                    tasks.unheard(pane, unix_now());
                }
                return waits;
            }
            if waited < PROMPT_AFTER || !settled || s.draft || !listens() {
                let waits = waited < PROMPT_WAITS;
                if !waits && prompt.send {
                    tasks.unheard(pane, unix_now());
                }
                return waits;
            }
            s.draft = true;
            ready.push((s.pane.input(), s.pane.prepare_paste_bytes(&prompt.text)));
            prompt.pasted = Some(now);
            prompt.send
        });
        ready
    }

    /// Follows what the user looks at, and tells what they missed when they come back to it.
    fn notice_return(&mut self, now: u64, instant: Instant) {
        let open = |pane: &String| self.workspace.session(pane).is_some();
        self.looked.retain(|pane, _| open(pane));
        self.away.retain(|pane, (_, shown)| {
            // Whoever writes in the session knows already.
            let s = self.workspace.session(pane);
            s.is_some_and(|s| s.last_user_typing.is_none_or(|typed| typed < *shown))
        });
        let recent = |used: Option<Instant>| {
            used.is_some_and(|at| instant.saturating_duration_since(at) < AT_DESKTOP)
        };
        if !self.user_at_desktop(instant) && !recent(self.mirror_used) {
            return;
        }
        let Some(pane) = self.workspace.focused_pane_id().map(str::to_owned) else {
            return;
        };
        let before = self.looked.insert(pane.clone(), now);
        let Some(from) = before.filter(|at| at + LONG_ENOUGH <= now && self.briefs) else {
            return;
        };
        let (Some(s), Some(work)) = (self.workspace.session(&pane), self.work.get(&pane)) else {
            return;
        };
        let attention = match (s.status, &s.prompt) {
            (AgentStatus::Blocked, Some(prompt)) => prompt.lines.last().map(|l| l.text.clone()),
            (status, _) if status.is_waiting() => Some(s.status_detail.clone()),
            _ => None,
        };
        if let Some(told) = briefing::since(&work.journal, &s.cwd, from, now, attention) {
            self.away.insert(pane, (told, instant));
        }
    }

    /// The quotas that a provider told lately, and not what is remembered of one.
    fn fresh_quotas(&self) -> Vec<(AgentKind, AgentQuota)> {
        let all = WITH_QUOTA.map(|agent| (agent, self.quotas.get(agent)));
        let fresh = |q: &AgentQuota| q.updated_at.is_some_and(|at| at.elapsed() < QUOTA_IS_NEW);
        all.into_iter().filter(|(_, q)| fresh(q)).collect()
    }

    /// Keeps what the supervisor found and lets the health of each agent count it.
    fn accept_journals(
        &mut self,
        journals: HashMap<String, Arc<Journal>>,
        mut verified: HashMap<String, Verdict>,
    ) {
        for s in &mut self.workspace.sessions {
            s.recorded = journals.get(&s.pane_id).map(|j| j.last_event);
        }
        self.work.retain(|pane, _| journals.contains_key(pane));
        for (pane, journal) in journals {
            let known = self.work.get(&pane);
            if !known.is_some_and(|w| Arc::ptr_eq(&w.journal, &journal)) {
                self.work.insert(pane.clone(), PaneWork::new(journal));
            }
            if let Some(work) = self.work.get_mut(&pane) {
                let found = verified.remove(&pane).unwrap_or_default();
                work.brief.verified = found.level;
                work.brief.checking = found.checking;
                work.brief.at_risk = found.at_risk;
            }
        }
    }

    fn mirror_views(&self) -> Vec<MirrorView> {
        let owner = self.pane_sizes.owner();
        let mut views: Vec<_> = self
            .remote_clients
            .iter()
            .map(|(&id, mirror)| MirrorView {
                id,
                name: mirror.device.clone().unwrap_or_default(),
                since: mirror.since,
                sizes_panes: owner == Some(id),
            })
            .collect();
        views.sort_by_key(|v| v.id);
        views
    }

    fn build_full_view(&self, semantic_colors: bool) -> WorkspaceView {
        let mut view = self.build_base_view();
        for pid in view.pane_gens.keys() {
            if let Some(s) = self.workspace.session(pid) {
                let snap = if semantic_colors {
                    screen_of(s)
                } else {
                    s.pane.snapshot_compact(&self.theme)
                };
                view.visible_panes.insert(pid.clone(), snap);
            }
        }
        view
    }

    /// Queues `msg` for every connected client. Never touches a socket: the caller drains
    /// `take_pending` and calls `flush_pending` after releasing the `DaemonState` lock.
    fn queue_broadcast(&mut self, msg: DaemonMessage) {
        let mut clients: Vec<Arc<ClientWriter>> = self
            .clients
            .iter()
            .filter(|c| c.is_attached())
            .cloned()
            .collect();
        // An older client cannot read this one, and would connect again each time.
        if matches!(&msg, DaemonMessage::Notify(e) if e.transition == NotificationTransition::Stalled)
        {
            clients.retain(|c| c.knows_stalled.load(Ordering::Acquire));
        }
        if clients.is_empty() {
            return;
        }
        self.pending.push(PendingBroadcast { clients, msg });
    }

    /// Whether a desktop GUI (not only `rulo mirror` terminals) is attached.
    /// Turns the Remote Control service of `root` on or off. Only absolute roots count; an
    /// existing directory is keyed by its canonical path, so a symlink and its target are
    /// one service, and an enabled root whose directory is gone can still be turned off.
    fn toggle_remote_control(&mut self, root: &Path, now: Instant) {
        if !root.is_absolute() {
            return;
        }
        match std::fs::canonicalize(root).ok().filter(|p| p.is_dir()) {
            Some(dir) => self.remote_control.toggle(&dir, now),
            None if self.remote_control.is_enabled(root) => self.remote_control.toggle(root, now),
            None => {}
        }
    }

    fn gui_attached(&self) -> bool {
        self.clients
            .iter()
            .any(|c| !self.remote_clients.contains_key(&c.id))
    }

    /// The desktop window is in front and someone used it a moment ago. A window left in front
    /// of an empty chair does not count: that is when the phone matters.
    fn user_at_desktop(&self, now: Instant) -> bool {
        self.gui_frontmost
            && self
                .gui_used
                .is_some_and(|used| now.saturating_duration_since(used) < AT_DESKTOP)
    }

    /// Sends an agent notification to the GUI, or queues it for detached delivery when no GUI
    /// is attached (terminal clients do not show notifications). Detached callbacks always run
    /// after releasing the `DaemonState` lock so config I/O and sound spawns never stall IPC.
    fn deliver_notify(&mut self, ev: AgentNotificationEvent) {
        if self.pushes && !self.user_at_desktop(Instant::now()) {
            let session = self.workspace.session(&ev.pane_id);
            self.pending_pushes.push(PushNote {
                agent: ev.agent,
                transition: ev.transition,
                project: session.map(|s| s.project.clone()).unwrap_or_default(),
            });
        }
        if self.gui_attached() {
            self.queue_broadcast(DaemonMessage::Notify(ev));
        } else if self.on_detached_notify.is_some() {
            self.pending_detached.push(ev);
        }
    }

    /// What programs copied, addressed to the mirror in use. A program that copies while the
    /// user is at another client, or from a pane out of view, reaches no clipboard.
    fn take_copied(&mut self) -> Vec<PendingBroadcast> {
        let on_screen = self.workspace.tabs.get(self.workspace.active_tab);
        let mut copied = None;
        for s in &self.workspace.sessions {
            if let Some(text) = s.pane.take_copied()
                && on_screen.is_some_and(|tab| tab.id == s.tab_id)
                && text.len() <= MAX_COPIED_BYTES
            {
                copied = Some(text);
            }
        }
        let owner = self.pane_sizes.owner();
        let mirror = self
            .clients
            .iter()
            .find(|c| Some(c.id) == owner && self.remote_clients.contains_key(&c.id));
        copied
            .zip(mirror)
            .map(|(text, client)| PendingBroadcast {
                clients: vec![Arc::clone(client)],
                msg: DaemonMessage::Selection { text },
            })
            .into_iter()
            .collect()
    }

    fn take_pending(&mut self) -> Vec<PendingBroadcast> {
        std::mem::take(&mut self.pending)
    }

    fn take_detached_notifications(
        &mut self,
    ) -> (Option<DetachedNotifyCallback>, Vec<AgentNotificationEvent>) {
        if self.pending_detached.is_empty() {
            return (None, Vec::new());
        }
        (
            self.on_detached_notify.clone(),
            std::mem::take(&mut self.pending_detached),
        )
    }

    /// Removes panes whose shell has exited through the regular close path, so clients get
    /// the new state. Queues `Dismiss`/`ShutdownEmpty` like an explicit close would.
    fn reap_exited_panes(&mut self) {
        for id in self.workspace.exited_pane_ids() {
            if let Some(MonitorEffect::Dismiss(pid)) = self.monitor.remove_pane(&id) {
                self.queue_broadcast(DaemonMessage::Dismiss(pid));
            }
            if self.workspace.close_pane(&id) {
                self.panes_ended = true;
                self.queue_broadcast(DaemonMessage::ShutdownEmpty);
                self.shutdown.store(true, Ordering::Release);
                self.wake_signal.notify();
                break;
            }
        }
    }

    /// Builds per-client delta `DaemonMessage::State` frames under the lock so all socket
    /// writes can execute completely outside the `DaemonState` mutex.
    fn prepare_state_broadcast(&mut self) -> Vec<StateDelivery> {
        let attached: Vec<Arc<ClientWriter>> = self
            .clients
            .iter()
            .filter(|c| c.is_attached())
            .cloned()
            .collect();
        if attached.is_empty() {
            return Vec::new();
        }
        self.state_seq += 1;
        let seq = self.state_seq;
        self.workspace.sync_cached_git_stats();
        let base_view = self.build_base_view();
        self.last_broadcast_fingerprint = self.visual_fingerprint();

        // Snapshot only visible panes that at least one client does not yet have at the current gen!
        let mut fresh_snaps: HashMap<String, CompactPaneSnapshot> = HashMap::new();
        for (pid, &pane_gen) in &base_view.pane_gens {
            let needed = attached
                .iter()
                .filter(|c| !c.is_hidden())
                .any(|c| c.last_sent_gens.lock().get(pid).copied() != Some(pane_gen));
            if needed {
                if let Some(s) = self.workspace.session(pid) {
                    fresh_snaps.insert(pid.clone(), screen_of(s));
                }
            }
        }

        // Fast path for the common single-GUI-client case: move base_view & snapshots with ZERO cloning!
        if attached.len() == 1 {
            let client = attached.into_iter().next().unwrap();
            let wants_semantic = client.semantic_colors.load(Ordering::Acquire);
            let mut view = base_view;
            let sent_gens = client.last_sent_gens.lock();
            for (pid, snap) in fresh_snaps {
                if sent_gens.get(&pid).copied() != view.pane_gens.get(&pid).copied() {
                    let delivered = if wants_semantic {
                        snap
                    } else {
                        snap.resolve_legacy(&self.theme)
                    };
                    view.visible_panes.insert(pid, delivered);
                }
            }
            let next_gens = if client.is_hidden() {
                sent_gens.clone()
            } else {
                view.pane_gens.clone()
            };
            drop(sent_gens);
            return vec![StateDelivery {
                client,
                msg: DaemonMessage::State(view),
                next_gens,
                seq,
            }];
        }

        let mut deliveries = Vec::with_capacity(attached.len());
        for client in &attached {
            let wants_semantic = client.semantic_colors.load(Ordering::Acquire);
            let mut view = base_view.clone();
            let hidden = client.is_hidden();
            let sent_gens = client.last_sent_gens.lock();
            for (pid, &pane_gen) in &base_view.pane_gens {
                if !hidden && sent_gens.get(pid).copied() != Some(pane_gen) {
                    if let Some(snap) = fresh_snaps.get(pid) {
                        let delivered = if wants_semantic {
                            snap.clone()
                        } else {
                            snap.resolve_legacy(&self.theme)
                        };
                        view.visible_panes.insert(pid.clone(), delivered);
                    }
                }
            }
            let next_gens = if hidden {
                sent_gens.clone()
            } else {
                base_view.pane_gens.clone()
            };
            drop(sent_gens);
            deliveries.push(StateDelivery {
                client: Arc::clone(client),
                msg: DaemonMessage::State(view),
                next_gens,
                seq,
            });
        }
        deliveries
    }

    /// Resizes panes to sizes chosen by the size policy; returns whether any pane exists to
    /// resize (so the caller can broadcast the new geometry right away).
    fn apply_pane_sizes(&mut self, sizes: Vec<(String, PaneSize)>) -> bool {
        let mut applied = false;
        for (pane_id, (cols, rows)) in sizes {
            if let Some(s) = self.workspace.session(&pane_id) {
                s.pane.resize(cols, rows);
                applied = true;
            }
        }
        let workspace = &self.workspace;
        self.pane_sizes
            .retain_panes(|pane_id| workspace.session(pane_id).is_some());
        if applied {
            // Every client should see the new geometry now, even if the program in the
            // pane does not repaint on SIGWINCH.
            self.wake_signal.notify();
        }
        applied
    }

    /// Makes `client` the most recently active one; when it takes over the sizes, its own
    /// pane sizes are applied (the mirror follows whoever is typing).
    fn mark_client_active(&mut self, client: ClientId) -> bool {
        let before = self.pane_sizes.owner();
        let sizes = self.pane_sizes.activate(client);
        if before != self.pane_sizes.owner() && !self.remote_clients.is_empty() {
            // Clients show who owns the sizes, even when that changes none of them.
            self.wake_signal.notify();
        }
        self.apply_pane_sizes(sizes)
    }

    fn remove_client(&mut self, id: u64) {
        self.clients.retain(|c| c.id != id);
        if self.remote_clients.remove(&id).is_some() {
            self.wake_signal.notify();
        }
        let handed_over = self.pane_sizes.remove(id);
        self.apply_pane_sizes(handed_over);
        // Only a GUI client can be frontmost: with none left, desktop notifications resume.
        if !self.gui_attached() {
            self.gui_frontmost = false;
        }
        if self.clients.is_empty() {
            tracing::info!(
                "GUI client detached — keeping {} session(s) alive in background daemon",
                self.workspace.sessions.len()
            );
        }
    }
}

/// Writes one frame to a client. On failure (write timeout, broken pipe) the socket is
/// shut down: the client is about to be dropped from `clients`, and without the shutdown
/// the GUI would keep blocking in `read` on a half-written frame and never reconnect.
fn write_or_disconnect(client: &ClientWriter, msg: &DaemonMessage) -> std::io::Result<()> {
    let mut stream = client.stream.lock();
    write_locked(&mut stream, msg)
}

fn write_locked(stream: &mut IpcStream, msg: &DaemonMessage) -> std::io::Result<()> {
    let res = write_frame(&mut *stream, msg);
    if res.is_err() {
        let _ = stream.shutdown();
    }
    res
}

/// Dispatches detached notifications after the `DaemonState` mutex has been released.
fn flush_detached_notifications(
    detached: (Option<DetachedNotifyCallback>, Vec<AgentNotificationEvent>),
) {
    if let (Some(cb), events) = detached {
        for ev in &events {
            cb(ev);
        }
    }
}

/// Writes queued broadcasts to client sockets. Must be called WITHOUT the `DaemonState` lock
/// held; clients whose write fails are dropped from the state afterwards.
fn flush_pending(state: &Arc<Mutex<DaemonState>>, pending: Vec<PendingBroadcast>) {
    if pending.is_empty() {
        return;
    }
    let mut dead_ids = Vec::new();
    for p in &pending {
        for client in &p.clients {
            if dead_ids.contains(&client.id) {
                continue;
            }
            if write_or_disconnect(client, &p.msg).is_err() {
                dead_ids.push(client.id);
            }
        }
    }
    drop_dead_clients(state, &dead_ids);
}

fn drop_dead_clients(state: &Arc<Mutex<DaemonState>>, dead_ids: &[u64]) {
    if dead_ids.is_empty() {
        return;
    }
    let mut st = state.lock();
    for &id in dead_ids {
        st.remove_client(id);
    }
}

/// Writes one prepared state frame unless a newer one already reached this client. The
/// sequence check and the write share the stream lock, so an older frame that lost the
/// race can never land after (and overwrite) a newer one.
fn write_state_frame(d: &StateDelivery) -> std::io::Result<()> {
    let mut stream = d.client.stream.lock();
    if d.seq <= d.client.sent_seq.load(Ordering::Acquire) {
        return Ok(());
    }
    write_locked(&mut stream, &d.msg)?;
    d.client.sent_seq.store(d.seq, Ordering::Release);
    *d.client.last_sent_gens.lock() = d.next_gens.clone();
    Ok(())
}

/// Writes prepared `DaemonMessage::State` frames to client sockets completely outside the
/// `DaemonState` mutex so slow or stalled clients never block PTY input or other daemon threads.
fn deliver_state_broadcast(state: &Arc<Mutex<DaemonState>>, deliveries: Vec<StateDelivery>) {
    if deliveries.is_empty() {
        return;
    }
    let mut dead_ids = Vec::new();
    for d in &deliveries {
        if write_state_frame(d).is_err() {
            dead_ids.push(d.client.id);
        }
    }
    drop_dead_clients(state, &dead_ids);
}

/// Takes the checkpoints of the agents' turns on a thread of its own: a large repository takes a
/// while, and nothing else should wait for it.
fn keep_checkpoints(state: Arc<Mutex<DaemonState>>) -> mpsc::Sender<Moment> {
    let (sender, moments) = mpsc::channel::<Moment>();
    let spawned = thread::Builder::new()
        .name("rulo-daemon-checkpoints".to_string())
        .spawn(move || {
            let mut swept: Option<Instant> = None;
            for moment in moments {
                let (all, limits, on) = {
                    let st = state.lock();
                    (Arc::clone(&st.checkpoints), st.limits, st.keeps_checkpoints)
                };
                let Some(limits) = limits else { continue };
                if swept.is_none_or(|at| at.elapsed() >= SWEEP_EVERY) {
                    swept = Some(Instant::now());
                    all.sweep(limits);
                }
                if !on || crate::git::resolve_git_repo_root(&moment.cwd).is_none() {
                    continue;
                }
                let who = (moment.agent.display_name(), &*moment.label);
                if let Err(err) = all.take(&moment.cwd, moment.kind, who, limits) {
                    tracing::warn!("no checkpoint: {err}");
                }
            }
        });
    if let Err(err) = spawned {
        tracing::warn!("failed to spawn the checkpoints thread: {err}");
    }
    sender
}

/// Runs a daemon on `socket_path`. `outside_services` starts the live provider quota polling,
/// which launches the external `codexbar` CLI, and allows pushes to the user's phone; tests
/// pass `false`.
pub fn run_daemon_at(
    socket_path: &Path,
    on_detached_notify: Option<DetachedNotifyCallback>,
    outside_services: bool,
) -> Result<(), String> {
    if let Some(parent) = socket_path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("failed to create state dir: {e}"))?;
    }

    // If an active daemon already owns this socket, exit cleanly.
    if socket_path.exists() {
        if IpcStream::connect(socket_path).is_ok() {
            tracing::info!("RULO daemon already running at {:?}", socket_path);
            return Ok(());
        }
        let _ = fs::remove_file(socket_path);
    }

    let listener = IpcListener::bind(socket_path)
        .map_err(|e| format!("failed to bind daemon socket {:?}: {e}", socket_path))?;
    tracing::info!("RULO persistent daemon listening at {:?}", socket_path);

    let wake_signal = Arc::new(WakeSignal::new());
    let shutdown = Arc::new(AtomicBool::new(false));

    let wake_sig = Arc::clone(&wake_signal);
    let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        wake_sig.notify();
    });

    let mut quotas = QuotaTracker::new();
    if outside_services {
        quotas.start(|| crate::AppConfig::load().sidebar_quotas);
    }

    let state = Arc::new(Mutex::new(DaemonState {
        workspace: Workspace::new(wake),
        monitor: AgentMonitor::new(),
        quotas,
        theme: Theme::default(),
        clients: Vec::new(),
        pending: Vec::new(),
        state_seq: 0,
        next_client_id: 1,
        gui_frontmost: false,
        remote_clients: HashMap::new(),
        pane_sizes: PaneSizePolicy::default(),
        wake_signal: Arc::clone(&wake_signal),
        shutdown: Arc::clone(&shutdown),
        panes_ended: false,
        last_broadcast_fingerprint: 0,
        daemon_rss_bytes: 0,
        daemon_cpu_percent: 0.0,
        daemon_last_cpu_ns: 0,
        daemon_last_res_sample: Instant::now() - Duration::from_secs(10),
        on_detached_notify,
        pending_detached: Vec::new(),
        pushes: outside_services,
        pending_pushes: Vec::new(),
        gui_used: None,
        remote_control: RemoteControlManager::new(socket_path.parent().map(store_path_beside)),
        work: HashMap::new(),
        ledger: Arc::default(),
        checkpoints: Arc::new(Checkpoints::new(
            socket_path.parent().unwrap_or(Path::new(".")),
        )),
        checks: Arc::new(Checks::new(socket_path.parent().unwrap_or(Path::new(".")))),
        usage: Arc::new(Mutex::new(Usage::open(
            socket_path.parent().unwrap_or(Path::new(".")),
            unix_now(),
        ))),
        contexts: Arc::new(Mutex::new(Contexts::open(
            socket_path.parent().unwrap_or(Path::new(".")),
        ))),
        first_prompts: HashMap::new(),
        tasks: Tasks::open(socket_path.parent().unwrap_or(Path::new("."))),
        starts_tasks: false,
        tasks_at_once: 1,
        pressure: crate::process_table::memory_pressure,
        tasks_seen: 0,
        looked: HashMap::new(),
        away: HashMap::new(),
        briefs: false,
        mirror_used: None,
        paces: HashMap::new(),
        limits: None,
        keeps_checkpoints: false,
        left_behind: 0,
        compat: Arc::new(Mutex::new(Compat::open(
            socket_path.parent().unwrap_or(Path::new(".")),
        ))),
        finder: Arc::default(),
        missing_agents: Vec::new(),
        conflicts: Vec::new(),
        dismissed_conflicts: Vec::new(),
    }));
    // Named after the socket, so a daemon on a scratch one never touches the user's tabs.
    let mut saver = WorkspaceSaver::new(socket_path.with_extension("sessions.json"));
    let mut closed_saver = ClosedSaver::new(socket_path.with_extension("closed.json"));
    {
        let mut st = state.lock();
        st.remote_control.restore(Instant::now());
        if !crate::AppConfig::load().restore_sessions {
            saver.forget();
            closed_saver.forget();
        } else {
            if let Some(saved) = saver.load() {
                st.workspace.restore(saved, &AgentHomes::current());
            }
            st.workspace.set_closed(closed_saver.load());
        }
    }
    let saver = Arc::new(Mutex::new((saver, closed_saver)));

    // 1. Event-driven PTY wake broadcaster: ZERO idle wakeups (Condvar), instant first frame after
    //    idle (0ms interactive typing latency), and one broadcast per 16ms during heavy output.
    {
        let state = Arc::clone(&state);
        let wake_signal = Arc::clone(&wake_signal);
        let shutdown = Arc::clone(&shutdown);
        thread::Builder::new()
            .name("rulo-daemon-broadcaster".to_string())
            .spawn(move || {
                let mut last_broadcast = Instant::now() - Duration::from_secs(1);
                while wake_signal.wait(&shutdown) {
                    wake_signal.cool_down(last_broadcast);
                    wake_signal.clear();
                    let (deliveries, copied) = {
                        let mut st = state.lock();
                        (st.prepare_state_broadcast(), st.take_copied())
                    };
                    last_broadcast = Instant::now();
                    deliver_state_broadcast(&state, deliveries);
                    flush_pending(&state, copied);
                }
            })
            .ok();
    }

    // 2. Adaptive background agent detector, quota tracker & notification engine
    //    (250ms while agents are working/settling; backs off to 1500ms when idle;
    //     ONLY broadcasts to GUI when visual state actually changes!)
    {
        let state = Arc::clone(&state);
        let shutdown = Arc::clone(&shutdown);
        let saver = Arc::clone(&saver);
        thread::Builder::new()
            .name("rulo-daemon-monitor".to_string())
            .spawn(move || {
                let mut next_sleep = Duration::from_millis(250);
                let mut last_disk_poll: Option<Instant> = None;
                let mut keep_sessions = true;
                let mut continue_after_limit = false;
                let mut stall_after = None;
                let (mut limits, mut keeps_checkpoints, mut briefs) = (None, false, false);
                let (mut starts_tasks, mut tasks_at_once) = (false, 1);
                while !shutdown.load(Ordering::Acquire) {
                    thread::sleep(next_sleep);
                    if shutdown.load(Ordering::Acquire) {
                        break;
                    }
                    let now = Instant::now();
                    // Poll local Codex JSONL telemetry OFF the DaemonState mutex!
                    let disk_codex_q = if last_disk_poll
                        .map(|t| now.saturating_duration_since(t) >= Duration::from_secs(10))
                        .unwrap_or(true)
                    {
                        last_disk_poll = Some(now);
                        let config = crate::AppConfig::load();
                        keep_sessions = config.restore_sessions;
                        continue_after_limit = config.continue_after_limit;
                        stall_after = config.stall_after();
                        limits = Some(config.limits());
                        keeps_checkpoints = config.checkpoints;
                        briefs = config.briefing;
                        starts_tasks = config.start_tasks;
                        tasks_at_once = usize::from(config.tasks_at_once);
                        QuotaTracker::read_disk_codex_quota(now)
                    } else {
                        None
                    };

                    // Reap panes whose shell exited (explicit `exit`, crash) through the normal close path.
                    let reaped = {
                        let mut st = state.lock();
                        st.reap_exited_panes();
                        st.take_pending()
                    };
                    flush_pending(&state, reaped);
                    if shutdown.load(Ordering::Acquire) {
                        break;
                    }

                    let (pending, detached, pushes, deliveries, workspace) = {
                        let mut st = state.lock();
                        if let Some(codex_q) = disk_codex_q {
                            st.quotas.apply_disk_codex_quota(now, codex_q);
                        }
                        // Before the empty-sessions early continue: the services run (and
                        // die) independently of any tab.
                        st.remote_control.tick(now);
                        if st.workspace.sessions.is_empty() {
                            next_sleep = Duration::from_millis(1000);
                            continue;
                        }
                        let has_clients = !st.clients.is_empty();
                        st.workspace.continue_after_limit = continue_after_limit;
                        st.workspace.stall_after = stall_after;
                        st.limits = limits;
                        st.keeps_checkpoints = keeps_checkpoints;
                        st.briefs = briefs;
                        st.starts_tasks = starts_tasks;
                        st.tasks_at_once = tasks_at_once;
                        let snapshots = st.workspace.refresh_agent_states(has_clients);
                        for pane in st.workspace.continue_after_limits() {
                            tracing::info!("the usage limit reset; told {pane} to continue");
                        }
                        if has_clients
                            && now.saturating_duration_since(st.daemon_last_res_sample)
                                >= Duration::from_secs(2)
                        {
                            let usage = sample_pid_usage(std::process::id() as i32);
                            let elapsed = now
                                .saturating_duration_since(st.daemon_last_res_sample)
                                .as_secs_f64();
                            st.daemon_cpu_percent = if st.daemon_last_cpu_ns > 0 {
                                compute_cpu_percent(
                                    st.daemon_last_cpu_ns,
                                    usage.cpu_time_ns,
                                    elapsed,
                                )
                            } else {
                                0.0
                            };
                            st.daemon_rss_bytes = usage.rss_bytes;
                            st.daemon_last_cpu_ns = usage.cpu_time_ns;
                            st.daemon_last_res_sample = now;
                        }
                        let frontmost = has_clients && st.gui_frontmost;
                        let focused_pane = st.workspace.focused_pane_id().map(str::to_string);

                        let mut effects = Vec::new();
                        for snap in &snapshots {
                            st.quotas
                                .observe_pane(snap.agent, snap.status, &snap.screen_text, now);
                            let actively_viewed =
                                frontmost && focused_pane.as_deref() == Some(snap.pane_id.as_str());
                            effects.extend(st.monitor.evaluate_pane(snap, actively_viewed, now));
                        }

                        for effect in effects {
                            match effect {
                                MonitorEffect::Notify(ev) => st.deliver_notify(ev),
                                MonitorEffect::Dismiss(pid) => {
                                    if !st.clients.is_empty() {
                                        st.queue_broadcast(DaemonMessage::Dismiss(pid));
                                    }
                                }
                            }
                        }

                        let state_deliveries = if !st.clients.is_empty() {
                            st.workspace.sync_cached_git_stats();
                            let fp = st.visual_fingerprint();
                            if fp != st.last_broadcast_fingerprint {
                                st.prepare_state_broadcast()
                            } else {
                                Vec::new()
                            }
                        } else {
                            Vec::new()
                        };

                        next_sleep = if st.workspace.has_active_work()
                            || st.remote_control.is_transitioning()
                        {
                            Duration::from_millis(250)
                        } else {
                            Duration::from_millis(1500)
                        };
                        (
                            st.take_pending(),
                            st.take_detached_notifications(),
                            std::mem::take(&mut st.pending_pushes),
                            state_deliveries,
                            (st.workspace.saved(), st.workspace.closed.clone()),
                        )
                    };
                    {
                        let (saver, closed_saver) = &mut *saver.lock();
                        if keep_sessions {
                            saver.observe(&workspace.0, now);
                            closed_saver.save(&workspace.1);
                        } else {
                            saver.forget();
                            closed_saver.forget();
                        }
                    }
                    flush_pending(&state, pending);
                    flush_detached_notifications(detached);
                    if !pushes.is_empty() {
                        // The network can be slow; the monitor must not wait for it.
                        thread::spawn(move || crate::push::deliver(&pushes));
                    }
                    deliver_state_broadcast(&state, deliveries);
                }
            })
            .ok();
    }

    // What the agents did, from their transcripts. Files can be slow, so it has its own thread.
    {
        let (state, shutdown) = (Arc::clone(&state), Arc::clone(&shutdown));
        let _ = thread::Builder::new()
            .name("rulo-daemon-supervisor".to_string())
            .spawn(move || {
                let mut supervisor = Supervisor::new(AgentHomes::current());
                let ledger = Arc::clone(&state.lock().ledger);
                let checks = Arc::clone(&state.lock().checks);
                let mut last_table: Option<Instant> = None;
                let usage = Arc::clone(&state.lock().usage);
                let contexts = Arc::clone(&state.lock().contexts);
                let (compat, finder) = {
                    let st = state.lock();
                    (Arc::clone(&st.compat), Arc::clone(&st.finder))
                };
                let mut last_look: Option<Instant> = None;
                let mut last_pace: Option<Instant> = None;
                let mut turns = Turns::default();
                let moments = keep_checkpoints(Arc::clone(&state));
                while !shutdown.load(Ordering::Acquire) {
                    thread::sleep(SUPERVISE_EVERY);
                    let (facts, dismissed) = {
                        let mut st = state.lock();
                        let dismissed = std::mem::take(&mut st.dismissed_conflicts);
                        (st.supervision_facts(), dismissed)
                    };
                    let journals = supervisor.journals(&facts, Instant::now());
                    supervise::observe_agents(&compat, &facts, &journals);
                    if outside_services && last_look.is_none_or(|at| at.elapsed() >= LOOK_EVERY) {
                        last_look = Some(Instant::now());
                        let (compat, finder) = (Arc::clone(&compat), Arc::clone(&finder));
                        // They take a while to answer.
                        thread::spawn(move || supervise::look_for_agents(&compat, &finder));
                    }
                    let agents = facts.iter().map(|f| {
                        let works = matches!(f.status, AgentStatus::Working | AgentStatus::Blocked);
                        let journal = journals.get(&f.pane_id);
                        let ask = journal.and_then(|j| j.asks.last());
                        let ask = ask.map(|a| a.text.clone()).unwrap_or_default();
                        (&*f.pane_id, &*f.cwd, f.agent, works, ask)
                    });
                    for moment in turns.moments(agents) {
                        let _ = moments.send(moment);
                    }
                    let mut verified =
                        supervisor.verified(&facts, &journals, &checks, Instant::now());
                    for fact in &facts {
                        let journal = journals.get(&fact.pane_id);
                        let journal = journal.filter(|j| !j.compactions.is_empty());
                        if let (Some(journal), Some(chat)) = (journal, &fact.chat) {
                            let at_risk = contexts.lock().at_risk(chat, journal);
                            verified.entry(fact.pane_id.clone()).or_default().at_risk = at_risk;
                        }
                    }
                    let conflicts = supervisor.conflicts(&facts, &journals, &dismissed, &ledger);
                    let prompts;
                    let now = unix_now();
                    for fact in &facts {
                        if let Some(chat) = chat_tokens(fact, &journals) {
                            usage.lock().tokens(&chat, now);
                        }
                    }
                    if last_pace.is_none_or(|at| at.elapsed() >= PACE_EVERY) {
                        last_pace = Some(Instant::now());
                        let quotas = state.lock().fresh_quotas();
                        let told: Vec<_> = quotas.iter().map(|(a, _)| *a).collect();
                        compat.lock().quotas(&told, now);
                        let missing = compat.lock().missing();
                        let mut usage = usage.lock();
                        for (agent, q) in &quotas {
                            usage.quota(*agent, q.five_hour.as_ref(), q.weekly.as_ref(), now);
                        }
                        let paces = WITH_QUOTA.map(|a| usage.pace(a, now).map(|p| (a, p)));
                        drop(usage);
                        let mut st = state.lock();
                        st.paces = paces.into_iter().flatten().collect();
                        st.missing_agents = missing;
                    }
                    let roots = {
                        let mut st = state.lock();
                        st.accept_journals(journals, verified);
                        st.notice_return(unix_now(), Instant::now());
                        prompts = st.ready_prompts(Instant::now());
                        st.run_tasks();
                        // One dismissed meanwhile must not come back for a moment.
                        let dismissed = st.dismissed_conflicts.clone();
                        st.conflicts = conflicts;
                        st.conflicts.retain(|c| !dismissed.contains(&c.id));
                        st.roots()
                    };
                    for (input, bytes) in prompts {
                        input.send(&bytes);
                    }
                    if last_table.is_none_or(|at| at.elapsed() >= PROCESSES_EVERY) {
                        last_table = Some(Instant::now());
                        let table = read_table();
                        ledger.lock().observe(&table, &roots, Instant::now());
                        let left = ledger.lock().left_behind.len() as u32;
                        state.lock().left_behind = left;
                    }
                }
            });
    }

    // 3. Poll-based accept loop (eliminates busy-sleep wakeups on Unix; bounded poll on Windows)
    while !shutdown.load(Ordering::Acquire) {
        if !listener.wait_readable(1500) {
            continue;
        }
        match listener.accept() {
            Ok(stream) => {
                let _ = stream.set_nonblocking(false);
                let Ok(write_clone) = stream.try_clone() else {
                    continue;
                };
                // Bound socket writes so a frozen/stalled GUI client can never block daemon threads.
                let _ = write_clone.set_write_timeout(Some(Duration::from_millis(250)));
                let client_id = {
                    let mut st = state.lock();
                    let id = st.next_client_id;
                    st.next_client_id += 1;
                    st.clients.push(Arc::new(ClientWriter {
                        id,
                        stream: Mutex::new(write_clone),
                        last_sent_gens: Mutex::new(HashMap::new()),
                        sent_seq: AtomicU64::new(0),
                        knows_stalled: AtomicBool::new(false),
                        hidden: AtomicBool::new(false),
                        semantic_colors: AtomicBool::new(false),
                        attached: AtomicBool::new(false),
                    }));
                    id
                };
                let state_clone = Arc::clone(&state);
                thread::Builder::new()
                    .name(format!("rulo-client-{client_id}"))
                    .spawn(move || {
                        handle_client_connection(client_id, stream, state_clone);
                    })
                    .ok();
            }
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(err) => {
                tracing::warn!("daemon accept error: {}", err);
                thread::sleep(Duration::from_millis(100));
            }
        }
    }

    wake_signal.notify();
    // Everything was closed. If the panes ended by themselves with agents in them, the system is
    // shutting down and they are wanted back.
    let (saver, closed_saver) = &mut *saver.lock();
    let st = state.lock();
    if !(st.panes_ended && saver.saved_an_agent()) {
        saver.forget();
    }
    if crate::AppConfig::load().restore_sessions {
        closed_saver.save(&st.workspace.closed);
    }
    drop(st);
    let _ = fs::remove_file(socket_path);
    Ok(())
}

pub fn run_default_daemon(
    on_detached_notify: Option<DetachedNotifyCallback>,
) -> Result<(), String> {
    let _ = fs::create_dir_all(default_state_dir());
    let sock = default_socket_path();
    run_daemon_at(&sock, on_detached_notify, true)
}

/// A client may attach with protocol version 0 (unknown, accepted); any other value must
/// match the daemon's exactly.
fn protocol_mismatch(client_version: u32) -> bool {
    client_version != 0 && client_version != IPC_PROTOCOL_VERSION
}

/// Requests that show the user is driving this client right now, so its sizes win. Layout
/// reports, focus changes and read-only queries never steal the sizes from another client.
fn counts_as_activity(req: &ClientRequest) -> bool {
    !matches!(
        req,
        ClientRequest::Attach { .. }
            | ClientRequest::ResizePane { .. }
            | ClientRequest::FocusChanged { .. }
            | ClientRequest::SetClientFocus { .. }
            | ClientRequest::ExtractSelection { .. }
            | ClientRequest::ExtractLines { .. }
            | ClientRequest::Supervise(_)
            | ClientRequest::ToggleRemoteControl { .. }
            | ClientRequest::DisconnectMirror { .. }
    )
}

/// What a pane shows. Only agents get spare rows: a shell leaves rows empty when it is cleared.
fn screen_of(s: &crate::workspace::SessionMeta) -> CompactPaneSnapshot {
    if s.agent.is_ai_agent() {
        s.pane.snapshot_compact_with_spare_rows()
    } else {
        s.pane.snapshot_compact_semantic()
    }
}

fn handle_client_connection(client_id: u64, mut reader: IpcStream, state: Arc<Mutex<DaemonState>>) {
    loop {
        let req: ClientRequest = match read_frame(&mut reader) {
            Ok(r) => r,
            Err(_) => break,
        };

        let mut st = state.lock();
        let mut need_broadcast = true;
        let mut stop_after = false;
        let mut direct_reply: Option<DaemonMessage> = None;
        let mut direct_state: Option<StateDelivery> = None;
        let mut wake_after_reply: Option<Arc<WakeSignal>> = None;
        let mut deferred_pty_write: Option<(PtyInput, Vec<u8>)> = None;
        let mut deferred_report: Option<(Arc<ClientWriter>, Box<dyn FnOnce() -> Report + Send>)> =
            None;
        let mut deferred_submit: Option<(Arc<TerminalPane>, PtyInput, Vec<u8>)> = None;
        let mut deferred_named_keys: Option<(PtyInput, Vec<String>)> = None;
        let active = counts_as_activity(&req);
        if active && !st.remote_clients.contains_key(&client_id) {
            st.gui_used = Some(Instant::now());
        } else if active {
            st.mirror_used = Some(Instant::now());
        }
        let sizes_changed = active && st.mark_client_active(client_id);

        match req {
            ClientRequest::Attach {
                initial_cwd,
                protocol_version,
                remote,
                resume,
                semantic_colors,
                knows_stalled,
                device,
            } => {
                if protocol_mismatch(protocol_version) {
                    tracing::warn!(
                        "refusing client with IPC protocol v{}, daemon running v{}",
                        protocol_version,
                        IPC_PROTOCOL_VERSION
                    );
                    // Answer with an empty state carrying the daemon's version so the client
                    // can tell why it is being refused, then close the connection.
                    direct_reply = Some(DaemonMessage::State(st.build_base_view()));
                    need_broadcast = false;
                    stop_after = true;
                } else {
                    if st.workspace.tabs.is_empty() {
                        let cwd = if initial_cwd.is_dir() {
                            initial_cwd
                        } else {
                            crate::home_dir()
                        };
                        let _ = st.workspace.spawn_tab(cwd, None, 120, 36);
                    }
                    if remote {
                        st.remote_clients.insert(client_id, Mirror::new(device));
                    } else {
                        st.gui_frontmost = true;
                    }
                    if resume {
                        // Back from a dropped connection: whoever was active keeps the sizes.
                        st.pane_sizes.join(client_id);
                    } else {
                        // The newest client imposes its size (its ResizePane requests follow).
                        st.mark_client_active(client_id);
                    }
                    if let Some(client) = st.clients.iter().find(|c| c.id == client_id).cloned() {
                        client
                            .semantic_colors
                            .store(semantic_colors, Ordering::Release);
                        client.knows_stalled.store(knows_stalled, Ordering::Release);
                        client.attached.store(true, Ordering::Release);
                        st.state_seq += 1;
                        let seq = st.state_seq;
                        let full_view = st.build_full_view(semantic_colors);
                        let next_gens = full_view.pane_gens.clone();
                        st.last_broadcast_fingerprint = st.visual_fingerprint();
                        direct_state = Some(StateDelivery {
                            client,
                            msg: DaemonMessage::State(full_view),
                            next_gens,
                            seq,
                        });
                    }
                    need_broadcast = false;
                    if remote && st.clients.len() > 1 {
                        // Wake other attached clients (e.g. desktop GUI) right after the new
                        // mirror client receives its initial full state so `mirror_clients` lights
                        // up immediately on connect.
                        wake_after_reply = Some(Arc::clone(&st.wake_signal));
                    }
                }
            }
            ClientRequest::SpawnTab {
                cwd,
                agent,
                cols,
                rows,
                setup,
            } => {
                let target_cwd = cwd
                    .or_else(|| st.workspace.focused_session().map(|s| s.cwd.clone()))
                    .unwrap_or_else(crate::home_dir);
                let _ = match (agent, setup) {
                    (None, Some(setup)) => st
                        .workspace
                        .spawn_tab_with_setup(target_cwd, &setup, cols, rows),
                    _ => st.workspace.spawn_tab(target_cwd, agent, cols, rows),
                };
            }
            ClientRequest::SpawnTabInSpace {
                space_id,
                agent,
                cols,
                rows,
            } => {
                let target_cwd = st
                    .workspace
                    .space_cwd(&space_id)
                    .or_else(|| st.workspace.focused_session().map(|s| s.cwd.clone()))
                    .unwrap_or_else(crate::home_dir);
                let _ =
                    st.workspace
                        .spawn_tab_in_space(Some(space_id), target_cwd, agent, cols, rows);
            }
            ClientRequest::NewSpace {
                cwd,
                agent,
                cols,
                rows,
            } => {
                let target_cwd = cwd
                    .or_else(|| st.workspace.focused_session().map(|s| s.cwd.clone()))
                    .unwrap_or_else(crate::home_dir);
                let _ = st.workspace.spawn_new_space(target_cwd, agent, cols, rows);
            }
            ClientRequest::SelectSpace { space_id } => {
                st.workspace.select_space(&space_id);
            }
            ClientRequest::SelectSpaceRelative { delta } => {
                st.workspace.select_space_relative(delta);
            }
            ClientRequest::SplitFocused {
                direction,
                agent,
                cols,
                rows,
            } => {
                let _ = st.workspace.split_focused(direction, agent, cols, rows);
            }
            ClientRequest::ReopenClosed => {
                st.workspace.reopen_closed(&AgentHomes::current());
            }
            ClientRequest::ClosePane { pane_id } => {
                st.workspace
                    .remember_closing(std::slice::from_ref(&pane_id));
                if let Some(MonitorEffect::Dismiss(pid)) = st.monitor.remove_pane(&pane_id) {
                    st.queue_broadcast(DaemonMessage::Dismiss(pid));
                }
                let empty = st.workspace.close_pane(&pane_id);
                if empty {
                    st.queue_broadcast(DaemonMessage::ShutdownEmpty);
                    st.shutdown.store(true, Ordering::Release);
                    st.wake_signal.notify();
                    stop_after = true;
                }
            }
            ClientRequest::CloseTab { tab_idx } => {
                if let Some(tab) = st.workspace.tabs.get(tab_idx).cloned() {
                    let mut empty = false;
                    st.workspace.remember_closing(&tab.root.pane_ids());
                    for id in tab.root.pane_ids() {
                        if let Some(MonitorEffect::Dismiss(pid)) = st.monitor.remove_pane(&id) {
                            st.queue_broadcast(DaemonMessage::Dismiss(pid));
                        }
                        if st.workspace.close_pane(&id) {
                            empty = true;
                            break;
                        }
                    }
                    if empty {
                        st.queue_broadcast(DaemonMessage::ShutdownEmpty);
                        st.shutdown.store(true, Ordering::Release);
                        st.wake_signal.notify();
                        stop_after = true;
                    }
                }
            }
            ClientRequest::KillProjectProcesses { space_id } => {
                let pane_ids = st.workspace.pane_ids_for_space(&space_id);
                for id in pane_ids {
                    if let Some(s) = st.workspace.session(&id) {
                        let _ = s.pane.kill_child_processes();
                    }
                }
            }
            ClientRequest::CloseProject { space_id } => {
                let pane_ids = st.workspace.pane_ids_for_space(&space_id);
                st.workspace.remember_closing(&pane_ids);
                let mut empty = false;
                for id in pane_ids {
                    if let Some(s) = st.workspace.session(&id) {
                        let _ = s.pane.kill_child_processes();
                        #[cfg(unix)]
                        s.pane.kill_if_alive_after(Duration::from_millis(400));
                    }
                    if let Some(MonitorEffect::Dismiss(pid)) = st.monitor.remove_pane(&id) {
                        st.queue_broadcast(DaemonMessage::Dismiss(pid));
                    }
                    if st.workspace.close_pane(&id) {
                        empty = true;
                        break;
                    }
                }
                if empty {
                    st.queue_broadcast(DaemonMessage::ShutdownEmpty);
                    st.shutdown.store(true, Ordering::Release);
                    st.wake_signal.notify();
                    stop_after = true;
                }
            }
            ClientRequest::FocusPane { pane_id } => {
                need_broadcast = st.workspace.focus_pane(&pane_id);
            }
            ClientRequest::SelectTab { index } => {
                need_broadcast = st.workspace.select_tab(index);
            }
            ClientRequest::MoveTab { from, to } => {
                st.workspace.move_tab(from, to);
            }
            ClientRequest::MoveSession {
                pane_id,
                target_pane_id,
            } => {
                st.workspace.move_session(&pane_id, &target_pane_id);
            }
            ClientRequest::SelectTabRelative { delta } => {
                st.workspace.select_tab_relative(delta);
            }
            ClientRequest::CycleFocusInTab { delta } => {
                st.workspace.cycle_focus_in_tab(delta);
            }
            ClientRequest::FocusSpatial { dir, main_rect } => {
                st.workspace.focus_spatial(dir, main_rect);
            }
            ClientRequest::FocusNextAgent { delta } => {
                st.workspace.focus_next_agent(delta);
            }
            ClientRequest::FocusNextWaitingAgent => {
                st.workspace.focus_next_waiting_agent();
            }
            ClientRequest::ToggleZoom => {
                st.workspace.toggle_zoom_focused();
            }
            ClientRequest::EqualizeSplits => {
                st.workspace.equalize_splits();
            }
            ClientRequest::SetDividerRatio { path, ratio } => {
                st.workspace.set_divider_ratio(&path, ratio);
            }
            ClientRequest::ResizeFocusedSplit { dir, step } => {
                st.workspace.resize_focused_split(dir, step);
            }
            ClientRequest::ContinueAfterLimit { pane_id, on } => {
                if let Some(s) = st.workspace.session_mut(&pane_id) {
                    s.choose_to_continue(on);
                    // Its status line names the choice.
                    s.last_proc_check = Instant::now() - Duration::from_secs(10);
                }
            }
            ClientRequest::ArchivePane { pane_id } => {
                st.workspace.archive_pane(&pane_id);
            }
            ClientRequest::ResizePane {
                pane_id,
                cols,
                rows,
            } => {
                if let Some(size) = st.pane_sizes.request(client_id, &pane_id, (cols, rows))
                    && let Some(s) = st.workspace.session(&pane_id)
                {
                    let before = s.pane.dirty_gen();
                    s.pane.resize(size.0, size.1);
                    if s.pane.dirty_gen() != before {
                        st.wake_signal.notify();
                    }
                }
                need_broadcast = false;
            }
            ClientRequest::WriteBytes { pane_id, bytes } => {
                if let Some(s) = st.workspace.session_mut(&pane_id) {
                    if s.pane.display_offset() > 0 {
                        s.pane.scroll_to_bottom();
                    }
                    // When launching an inline AI CLI from a shell prompt, save the shell buffer
                    // and open a clean full-scrollback overlay buffer for the AI TUI (restored on exit).
                    if bytes == b"\r" {
                        s.pane.enter_ai_overlay_if_launching();
                    }
                    s.note_typed(&bytes);
                    let changes = s.pane.dirty_counter();
                    deferred_pty_write = Some((s.pane.input(), bytes));
                    st.wake_signal.typed(changes);
                }
                need_broadcast = false;
            }
            ClientRequest::SendText { pane_id, text } => {
                if let Some(s) = st.workspace.session_mut(&pane_id) {
                    s.note_typed(text.as_bytes());
                    deferred_pty_write = Some((s.pane.input(), text.into_bytes()));
                }
                need_broadcast = false;
            }
            ClientRequest::PasteText { pane_id, text } => {
                if let Some(s) = st.workspace.session_mut(&pane_id) {
                    s.last_user_typing = Some(Instant::now());
                    s.draft = true;
                    let bytes = s.pane.prepare_paste_bytes(&text);
                    deferred_pty_write = Some((s.pane.input(), bytes));
                }
                need_broadcast = false;
            }
            ClientRequest::SubmitText { pane_id, text } => {
                if let Some(s) = st.workspace.session_mut(&pane_id) {
                    s.draft = false;
                    if s.pane.display_offset() > 0 {
                        s.pane.scroll_to_bottom();
                    }
                    s.pane.note_submitted_command(&text);
                    let bytes = s.pane.prepare_paste_bytes(&text);
                    deferred_submit = Some((Arc::clone(&s.pane), s.pane.input(), bytes));
                }
                need_broadcast = false;
            }
            ClientRequest::SendNamedKeys {
                pane_id,
                keys,
                menu_choice,
            } => {
                if let Some(s) = st.workspace.session(&pane_id) {
                    let live_keys = match menu_choice {
                        Some((id, hash))
                            if !s.archived && s.status == rulo_agents::AgentStatus::Blocked =>
                        {
                            rulo_agents::detector::live_menu_keys(
                                s.agent,
                                &s.pane.extract_screen_text(),
                                &id,
                                hash,
                            )
                        }
                        Some(_) => None,
                        None => Some(keys),
                    };
                    if let Some(keys) = live_keys {
                        deferred_named_keys = Some((s.pane.input(), keys));
                    }
                }
                need_broadcast = false;
            }
            ClientRequest::ScrollLines {
                pane_id,
                delta,
                col,
                row,
                mods,
            } => {
                if let Some(s) = st.workspace.session(&pane_id) {
                    let (local_changed, pty_bytes) = s.pane.scroll_at(delta, col, row, mods);
                    if let Some(bytes) = pty_bytes {
                        deferred_pty_write = Some((s.pane.input(), bytes));
                        need_broadcast = false;
                    } else {
                        need_broadcast = local_changed;
                    }
                } else {
                    need_broadcast = false;
                }
            }
            ClientRequest::MouseEvent {
                pane_id,
                button,
                action,
                col,
                row,
                mods,
            } => {
                if let Some(s) = st.workspace.session(&pane_id) {
                    if let Some(bytes) = s.pane.prepare_mouse_event(button, action, col, row, mods)
                    {
                        deferred_pty_write = Some((s.pane.input(), bytes));
                    }
                }
                need_broadcast = false;
            }
            ClientRequest::FocusChanged { pane_id, focused } => {
                if let Some(s) = st.workspace.session(&pane_id) {
                    if let Some(bytes) = s.pane.prepare_focus_bytes(focused) {
                        deferred_pty_write = Some((s.pane.input(), bytes));
                    }
                }
                need_broadcast = false;
            }
            ClientRequest::ScrollToBottom { pane_id } => {
                if let Some(s) = st.workspace.session(&pane_id) {
                    s.pane.scroll_to_bottom();
                }
            }
            ClientRequest::ExtractSelection {
                pane_id,
                start,
                end,
            } => {
                let text = st
                    .workspace
                    .session(&pane_id)
                    .map(|s| s.pane.extract_selection_text(start, end))
                    .unwrap_or_default();
                direct_reply = Some(DaemonMessage::Selection { text });
                need_broadcast = false;
            }
            ClientRequest::ExtractLines {
                pane_id,
                start,
                end,
            } => {
                let session = st.workspace.session(&pane_id);
                let text = session.map(|s| s.pane.extract_lines(start, end));
                direct_reply = Some(DaemonMessage::Selection {
                    text: text.unwrap_or_default(),
                });
                need_broadcast = false;
            }
            // The broadcast after it brings the screens up to date, or stops their output from waking
            // anyone.
            ClientRequest::Supervise(Supervise::Hidden { hidden }) => {
                if let Some(client) = st.clients.iter().find(|c| c.id == client_id) {
                    client.hidden.store(hidden, Ordering::Release);
                }
            }
            ClientRequest::Supervise(ask) => {
                need_broadcast = false;
                match st.supervise(ask) {
                    Answer::Now(report) => direct_reply = Some(DaemonMessage::Report(report)),
                    Answer::Later(work) => {
                        let client = st.clients.iter().find(|c| c.id == client_id).cloned();
                        deferred_report = client.map(|client| (client, work));
                    }
                    Answer::Nothing => {}
                }
            }
            ClientRequest::SetClientFocus { frontmost } => {
                st.gui_frontmost = frontmost;
                need_broadcast = false;
            }
            ClientRequest::ToggleRemoteControl { root } => {
                st.toggle_remote_control(&root, Instant::now());
            }
            ClientRequest::DisconnectMirror { id } => {
                let client = st.clients.iter().find(|c| c.id == id).cloned();
                if let Some(client) = client
                    && let Some(goodbye) = st.remote_clients.get(&id).map(Mirror::goodbye)
                {
                    st.remove_client(id);
                    // Its own thread: a phone in the background may not be reading.
                    thread::spawn(move || {
                        if write_or_disconnect(&client, &goodbye).is_ok() {
                            let _ = client.stream.lock().shutdown();
                        }
                    });
                }
            }
            // Any activity makes a client the owner of the sizes, and this is one.
            ClientRequest::UseMySize => {}
        }

        let reply_target = if direct_reply.is_some() {
            st.clients.iter().find(|c| c.id == client_id).cloned()
        } else {
            None
        };
        let state_deliveries = if (need_broadcast || sizes_changed) && !stop_after {
            st.wake_signal.clear();
            st.prepare_state_broadcast()
        } else {
            Vec::new()
        };
        let pending = st.take_pending();
        // Release DaemonState lock BEFORE performing socket writes, PTY writes, or keystroke sleeps
        // so the broadcaster & monitor threads are never stalled by I/O backpressure.
        drop(st);

        if let Some(delivery) = direct_state {
            if write_state_frame(&delivery).is_err() {
                break;
            }
        }
        if let (Some(reply), Some(client)) = (direct_reply, reply_target) {
            if write_or_disconnect(&client, &reply).is_err() {
                break;
            }
        }
        if let Some((client, work)) = deferred_report {
            // Its own thread, so that what the user types meanwhile is not held up.
            thread::spawn(move || {
                let _ = write_or_disconnect(&client, &DaemonMessage::Report(work()));
            });
        }
        if let Some(wake) = wake_after_reply {
            wake.notify();
        }
        flush_pending(&state, pending);
        deliver_state_broadcast(&state, state_deliveries);
        if stop_after {
            break;
        }

        if let Some((writer, bytes)) = deferred_pty_write {
            writer.send(&bytes);
        }
        if let Some((pane, writer, bytes)) = deferred_submit {
            // Sequenced on the pane's writer thread so the pause and the AI overlay switch
            // happen after the text actually reached the child, however large it is.
            writer.send(&bytes);
            writer.pause(Duration::from_millis(35));
            let pane = Arc::downgrade(&pane);
            writer.then(move || {
                if let Some(pane) = pane.upgrade() {
                    pane.enter_ai_overlay_if_launching();
                }
            });
            writer.send(b"\r");
        }
        if let Some((writer, keys)) = deferred_named_keys {
            for key in keys {
                let seq: &[u8] = match key.to_ascii_lowercase().as_str() {
                    "enter" | "return" => b"\r",
                    "up" => b"\x1b[A",
                    "down" => b"\x1b[B",
                    "right" => b"\x1b[C",
                    "left" => b"\x1b[D",
                    "esc" | "escape" => b"\x1b",
                    "tab" => b"\t",
                    "space" => b" ",
                    "backspace" => b"\x7f",
                    "ctrl+c" => b"\x03",
                    other => {
                        writer.send(other.as_bytes());
                        continue;
                    }
                };
                writer.send(seq);
                writer.pause(Duration::from_millis(20));
            }
        }
    }

    state.lock().remove_client(client_id);
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::remote_control::RestartPolicy;
    use crate::workspace::StatusAge;
    use rulo_agents::AgentStatus;
    use std::io::Read;
    use std::os::unix::net::UnixStream;
    use std::time::SystemTime;

    #[test]
    fn sustained_output_broadcasts_at_most_once_per_frame() {
        let ms = Duration::from_millis;
        assert_eq!(broadcast_cooldown(ms(0)), Some(ms(16)));
        assert_eq!(broadcast_cooldown(ms(10)), Some(ms(6)));
    }

    #[test]
    fn a_typed_key_does_not_wait_behind_the_output_of_another_pane() {
        let signal = Arc::new(WakeSignal::new());
        let changes = Arc::new(AtomicU64::new(7));
        let wait = |signal: &WakeSignal| {
            let last = Instant::now();
            signal.cool_down(last);
            last.elapsed()
        };
        signal.notify();
        assert!(wait(&signal) >= MIN_BROADCAST_GAP, "other output waits");

        signal.typed(Arc::clone(&changes));
        assert!(wait(&signal) >= MIN_BROADCAST_GAP, "nothing shows yet");
        // More than once, because a busy computer can make any of them late.
        let sooner = (0..50).any(|_| {
            signal.typed(Arc::clone(&changes));
            changes.fetch_add(1, Ordering::Release);
            let took = wait(&signal);
            assert!(took >= TYPED_BROADCAST_GAP, "keys cannot flood either");
            assert!(signal.echo.lock().is_none(), "one key, one hurry");
            took < MIN_BROADCAST_GAP
        });
        assert!(sooner);
        assert!(wait(&signal) >= MIN_BROADCAST_GAP);
    }

    #[test]
    fn first_output_after_a_quiet_moment_is_broadcast_immediately() {
        assert_eq!(broadcast_cooldown(Duration::from_millis(16)), None);
        assert_eq!(broadcast_cooldown(Duration::from_secs(5)), None);
    }

    #[test]
    fn stalled_client_is_disconnected_so_it_sees_eof() {
        let (daemon_side, mut gui_side) = UnixStream::pair().unwrap();
        daemon_side
            .set_write_timeout(Some(Duration::from_millis(20)))
            .unwrap();
        let client = ClientWriter {
            id: 1,
            stream: Mutex::new(IpcStream::from(daemon_side)),
            last_sent_gens: Mutex::new(HashMap::new()),
            sent_seq: AtomicU64::new(0),
            knows_stalled: AtomicBool::new(false),
            hidden: AtomicBool::new(false),
            semantic_colors: AtomicBool::new(true),
            attached: AtomicBool::new(true),
        };
        // The GUI never reads, so a large frame fills the socket buffer and times out.
        let big = DaemonMessage::Selection {
            text: "x".repeat(8 * 1024 * 1024),
        };

        assert!(write_or_disconnect(&client, &big).is_err());

        gui_side
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut drained = Vec::new();
        gui_side
            .read_to_end(&mut drained)
            .expect("GUI side must reach EOF instead of blocking forever");
    }

    fn test_state() -> DaemonState {
        let wake_signal = Arc::new(WakeSignal::new());
        let wake_sig = Arc::clone(&wake_signal);
        DaemonState {
            workspace: Workspace::new(Arc::new(move || wake_sig.notify())),
            monitor: AgentMonitor::new(),
            quotas: QuotaTracker::new(),
            theme: Theme::default(),
            clients: Vec::new(),
            pending: Vec::new(),
            state_seq: 0,
            next_client_id: 1,
            gui_frontmost: false,
            remote_clients: HashMap::new(),
            pane_sizes: PaneSizePolicy::default(),
            wake_signal,
            shutdown: Arc::new(AtomicBool::new(false)),
            panes_ended: false,
            last_broadcast_fingerprint: 0,
            daemon_rss_bytes: 0,
            daemon_cpu_percent: 0.0,
            daemon_last_cpu_ns: 0,
            daemon_last_res_sample: Instant::now(),
            on_detached_notify: None,
            pending_detached: Vec::new(),
            pushes: false,
            pending_pushes: Vec::new(),
            gui_used: None,
            work: HashMap::new(),
            ledger: Arc::default(),
            checkpoints: Arc::new(Checkpoints::new(&std::env::temp_dir().join("rulo-test"))),
            checks: Arc::new(Checks::new(&std::env::temp_dir().join("rulo-test"))),
            usage: Arc::new(Mutex::new(Usage::open(
                &std::env::temp_dir().join("rulo-test"),
                0,
            ))),
            contexts: Arc::new(Mutex::new(Contexts::open(
                &std::env::temp_dir().join("rulo-test"),
            ))),
            first_prompts: HashMap::new(),
            tasks: Tasks::open(&std::env::temp_dir().join("rulo-test")),
            starts_tasks: false,
            tasks_at_once: 1,
            pressure: || Pressure::Normal,
            tasks_seen: 0,
            looked: HashMap::new(),
            away: HashMap::new(),
            briefs: true,
            mirror_used: None,
            paces: HashMap::new(),
            limits: None,
            keeps_checkpoints: false,
            left_behind: 0,
            compat: Arc::new(Mutex::new(Compat::open(
                &std::env::temp_dir().join("rulo-test"),
            ))),
            finder: Arc::default(),
            missing_agents: Vec::new(),
            conflicts: Vec::new(),
            dismissed_conflicts: Vec::new(),
            remote_control: RemoteControlManager::with_launcher(
                None,
                Arc::new(|_, _| "sleep 30".to_string()),
                RestartPolicy::default(),
            ),
        }
    }

    fn client_pair(id: u64) -> (Arc<ClientWriter>, UnixStream) {
        let (daemon_side, gui_side) = UnixStream::pair().unwrap();
        daemon_side
            .set_write_timeout(Some(Duration::from_millis(50)))
            .unwrap();
        let client = Arc::new(ClientWriter {
            id,
            stream: Mutex::new(IpcStream::from(daemon_side)),
            last_sent_gens: Mutex::new(HashMap::new()),
            sent_seq: AtomicU64::new(0),
            knows_stalled: AtomicBool::new(false),
            hidden: AtomicBool::new(false),
            semantic_colors: AtomicBool::new(true),
            attached: AtomicBool::new(true),
        });
        (client, gui_side)
    }

    #[test]
    fn an_older_client_is_not_sent_the_notice_it_cannot_read() {
        let mut st = test_state();
        let (new, _new_end) = client_pair(1);
        let (old, _old_end) = client_pair(2);
        new.knows_stalled.store(true, Ordering::Release);
        st.clients.extend([new, old]);
        let event = |transition| {
            let mut event = sample_notification();
            event.transition = transition;
            DaemonMessage::Notify(event)
        };
        st.queue_broadcast(event(NotificationTransition::Stalled));
        st.queue_broadcast(event(NotificationTransition::Complete));
        let sent: Vec<_> = st.take_pending().iter().map(|p| p.clients.len()).collect();
        assert_eq!(sent, [1, 2]);
    }

    #[test]
    fn a_window_nobody_sees_gets_no_screens_until_it_shows_again() {
        let mut st = test_state();
        st.workspace
            .spawn_tab(std::env::temp_dir(), None, 80, 24)
            .unwrap();
        let (window, _window_end) = client_pair(1);
        let (phone, _phone_end) = client_pair(2);
        st.clients.push(Arc::clone(&window));
        let pane = Arc::clone(&st.workspace.sessions[0].pane);
        let screens = |st: &mut DaemonState| -> Vec<usize> {
            let sent = st.prepare_state_broadcast();
            sent.iter()
                .map(|d| {
                    *d.client.last_sent_gens.lock() = d.next_gens.clone();
                    match &d.msg {
                        DaemonMessage::State(view) => view.visible_panes.len(),
                        _ => panic!("a state"),
                    }
                })
                .collect()
        };
        assert_eq!(screens(&mut st), [1]);
        assert!(pane.is_on_screen());

        window.hidden.store(true, Ordering::Release);
        pane.dirty_counter().fetch_add(1, Ordering::Release);
        assert_eq!(
            screens(&mut st),
            [0],
            "it still learns what the sessions do"
        );
        assert!(!pane.is_on_screen(), "output wakes nobody");

        st.clients.push(phone);
        assert_eq!(screens(&mut st), [0, 1], "the phone sees it");
        assert!(pane.is_on_screen());
        st.clients.pop();

        window.hidden.store(false, Ordering::Release);
        assert_eq!(screens(&mut st), [1], "what it missed comes at once");
    }

    #[test]
    fn broadcast_is_queued_without_touching_client_sockets() {
        let mut st = test_state();
        let (client, mut gui_side) = client_pair(1);
        st.clients.push(Arc::clone(&client));

        // Holding `client.stream` would deadlock queue_broadcast if it wrote to the socket.
        let _held = client.stream.lock();
        st.queue_broadcast(DaemonMessage::Dismiss("pane-1".to_string()));
        drop(_held);

        gui_side.set_nonblocking(true).unwrap();
        let mut buf = [0u8; 8];
        assert_eq!(
            gui_side.read(&mut buf).unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock,
            "nothing may be written while the state lock is held"
        );

        let pending = st.take_pending();
        assert_eq!(pending.len(), 1);
        assert!(st.take_pending().is_empty());

        let state = Arc::new(Mutex::new(st));
        flush_pending(&state, pending);
        gui_side.set_nonblocking(false).unwrap();
        gui_side
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        match read_frame::<_, DaemonMessage>(&mut gui_side).unwrap() {
            DaemonMessage::Dismiss(id) => assert_eq!(id, "pane-1"),
            _ => panic!("unexpected message"),
        }
    }

    #[test]
    fn detached_notify_is_queued_and_never_invoked_under_state_lock() {
        let mut st = test_state();
        let called = Arc::new(AtomicU64::new(0));
        let called_cb = Arc::clone(&called);
        st.on_detached_notify = Some(Arc::new(move |_| {
            called_cb.fetch_add(1, Ordering::SeqCst);
        }));

        let ev = AgentNotificationEvent {
            pane_id: "pane-1".into(),
            agent: AgentKind::Claude,
            transition: rulo_agents::NotificationTransition::Complete,
            title: "Claude Code".into(),
            subtitle: "Done".into(),
            body: "Ready".into(),
            plan: rulo_agents::PromptPlan::non_interactive(),
            duration_secs: Some(3.0),
            sound_only: false,
        };
        st.deliver_notify(ev);
        assert_eq!(
            called.load(Ordering::SeqCst),
            0,
            "callback must not run while DaemonState lock is held"
        );
        let (cb, events) = st.take_detached_notifications();
        assert_eq!(events.len(), 1);
        assert!(st.take_detached_notifications().1.is_empty());
        if let Some(cb) = cb {
            for e in &events {
                cb(e);
            }
        }
        assert_eq!(called.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn stale_state_frame_never_lands_after_a_newer_one() {
        let (client, mut gui_side) = client_pair(1);
        let gens = |n: u64| HashMap::from([("p".to_string(), n)]);
        let delivery = |seq: u64| StateDelivery {
            client: Arc::clone(&client),
            msg: DaemonMessage::Dismiss(format!("frame-{seq}")),
            next_gens: gens(seq),
            seq,
        };
        // Two threads raced: the newer frame (seq 2) is written first, the older one afterwards.
        write_state_frame(&delivery(2)).unwrap();
        write_state_frame(&delivery(1)).unwrap();

        assert_eq!(*client.last_sent_gens.lock(), gens(2));
        gui_side
            .set_read_timeout(Some(Duration::from_millis(300)))
            .unwrap();
        match read_frame::<_, DaemonMessage>(&mut gui_side).unwrap() {
            DaemonMessage::Dismiss(id) => assert_eq!(id, "frame-2"),
            _ => panic!("unexpected message"),
        }
        assert!(
            read_frame::<_, DaemonMessage>(&mut gui_side).is_err(),
            "the stale frame must have been skipped"
        );
    }

    #[test]
    fn in_order_state_frames_are_all_delivered() {
        let (client, mut gui_side) = client_pair(1);
        for seq in 1..=2u64 {
            write_state_frame(&StateDelivery {
                client: Arc::clone(&client),
                msg: DaemonMessage::Dismiss(format!("frame-{seq}")),
                next_gens: HashMap::new(),
                seq,
            })
            .unwrap();
        }
        gui_side
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        for seq in 1..=2u64 {
            match read_frame::<_, DaemonMessage>(&mut gui_side).unwrap() {
                DaemonMessage::Dismiss(id) => assert_eq!(id, format!("frame-{seq}")),
                _ => panic!("unexpected message"),
            }
        }
    }

    #[test]
    fn protocol_zero_is_accepted_and_other_mismatches_are_refused() {
        assert!(!protocol_mismatch(0));
        assert!(!protocol_mismatch(IPC_PROTOCOL_VERSION));
        assert!(protocol_mismatch(IPC_PROTOCOL_VERSION + 1));
    }

    #[test]
    fn daemon_refuses_client_with_mismatched_protocol_version() {
        let sock =
            std::env::temp_dir().join(format!("rulo-proto-test-{}.sock", std::process::id()));
        let _ = fs::remove_file(&sock);
        let sock_srv = sock.clone();
        thread::spawn(move || {
            let _ = run_daemon_at(&sock_srv, None, false);
        });
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut stream = loop {
            match IpcStream::connect(&sock) {
                Ok(s) => break s,
                Err(e) if Instant::now() >= deadline => panic!("connect: {e}"),
                Err(_) => thread::sleep(Duration::from_millis(20)),
            }
        };
        write_frame(
            &mut stream,
            &ClientRequest::Attach {
                initial_cwd: std::env::temp_dir(),
                protocol_version: IPC_PROTOCOL_VERSION + 7,
                knows_stalled: true,
                remote: false,
                resume: false,
                semantic_colors: true,
                device: None,
            },
        )
        .unwrap();
        let reply: DaemonMessage = read_frame(&mut stream).unwrap();
        match reply {
            DaemonMessage::State(v) => {
                assert_eq!(v.protocol_version, IPC_PROTOCOL_VERSION);
                assert!(
                    v.tabs.is_empty(),
                    "a refused client must not get a workspace"
                );
            }
            _ => panic!("expected a State frame naming the daemon's protocol version"),
        }
        assert!(
            read_frame::<_, DaemonMessage>(&mut stream).is_err(),
            "daemon must close the refused connection"
        );
        let _ = fs::remove_file(&sock);
    }

    #[cfg(unix)]
    #[test]
    fn a_question_reaches_the_client_and_only_its_own_answer_reaches_the_agent() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("rulo-answer-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        // Stands in for the agent: asks, then writes down the keys it gets.
        let agent = dir.join("claude");
        let keys = dir.join("keys");
        let script = format!(
            "#!/bin/sh\nstty raw -echo\nprintf 'Do you want to proceed?\\r\\n❯ 1. Yes\\r\\n  2. No\\r\\n\\r\\nesc to cancel'\nhead -c 4 > '{}.part'\nmv '{}.part' '{}'\nsleep 30\n",
            keys.display(),
            keys.display(),
            keys.display()
        );
        fs::write(&agent, script).unwrap();
        fs::set_permissions(&agent, fs::Permissions::from_mode(0o755)).unwrap();

        let sock = dir.join("d.sock");
        let sock_srv = sock.clone();
        thread::spawn(move || {
            let _ = run_daemon_at(&sock_srv, None, false);
        });
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut stream = loop {
            match IpcStream::connect(&sock) {
                Ok(s) => break s,
                Err(e) if Instant::now() >= deadline => panic!("connect: {e}"),
                Err(_) => thread::sleep(Duration::from_millis(20)),
            }
        };
        let attach = ClientRequest::Attach {
            initial_cwd: dir.clone(),
            protocol_version: IPC_PROTOCOL_VERSION,
            remote: false,
            resume: false,
            semantic_colors: true,
            knows_stalled: true,
            device: None,
        };
        write_frame(&mut stream, &attach).unwrap();

        let mut next_session = |ready: &dyn Fn(&crate::ipc::SessionView) -> bool| loop {
            assert!(Instant::now() < deadline, "the session never got there");
            if let DaemonMessage::State(v) = read_frame(&mut stream).unwrap()
                && let Some(s) = v.sessions.into_iter().find(|s| ready(s))
            {
                break (s, stream.try_clone().unwrap());
            }
        };
        let (session, mut out) = next_session(&|_| true);
        let pane_id = session.pane_id;
        assert_eq!(session.prompt, None);
        let start = ClientRequest::SubmitText {
            pane_id: pane_id.clone(),
            text: format!("exec '{}'", agent.display()),
        };
        write_frame(&mut out, &start).unwrap();
        let (session, _) = next_session(&|s| s.prompt.is_some());
        let prompt = session.prompt.unwrap();
        assert_eq!(prompt.options[1].label, "No");

        let mut answer = |menu| {
            let request = ClientRequest::SendNamedKeys {
                pane_id: pane_id.clone(),
                keys: vec!["enter".into(); 4],
                menu_choice: Some((prompt.options[1].id.clone(), menu)),
            };
            write_frame(&mut out, &request).unwrap();
        };
        answer(prompt.menu.wrapping_add(1));
        thread::sleep(Duration::from_millis(400));
        assert!(!keys.exists(), "an answer to another question was sent");
        answer(prompt.menu);
        while !keys.exists() {
            assert!(Instant::now() < deadline, "the answer never arrived");
            thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(fs::read(&keys).unwrap(), b"\x1b[B\r");
        write_frame(&mut out, &ClientRequest::ClosePane { pane_id }).unwrap();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn remote_client_never_keeps_the_gui_frontmost() {
        let mut st = test_state();
        let (gui, _gui_side) = client_pair(1);
        let (phone, _phone_side) = client_pair(2);
        st.clients.push(gui);
        st.clients.push(phone);
        st.remote_clients.insert(2, Mirror::new(None));
        st.gui_frontmost = true;

        // The GUI quits while the phone stays attached: notifications must resume.
        st.remove_client(1);
        assert!(!st.gui_frontmost);
        assert_eq!(st.clients.len(), 1);
    }

    fn counting_notify(st: &mut DaemonState) -> Arc<AtomicU64> {
        let fired = Arc::new(AtomicU64::new(0));
        let counter = Arc::clone(&fired);
        st.on_detached_notify = Some(Arc::new(move |_| {
            counter.fetch_add(1, Ordering::SeqCst);
        }));
        fired
    }

    fn sample_notification() -> AgentNotificationEvent {
        AgentNotificationEvent {
            pane_id: "p1".to_string(),
            agent: AgentKind::Claude,
            transition: rulo_agents::NotificationTransition::Complete,
            title: "done".to_string(),
            subtitle: String::new(),
            body: String::new(),
            plan: rulo_agents::PromptPlan::non_interactive(),
            duration_secs: None,
            sound_only: false,
        }
    }

    #[test]
    fn notification_fires_on_the_mac_when_only_remote_clients_are_attached() {
        let mut st = test_state();
        let fired = counting_notify(&mut st);
        let (phone, _phone_side) = client_pair(2);
        st.clients.push(phone);
        st.remote_clients.insert(2, Mirror::new(None));

        st.deliver_notify(sample_notification());
        assert_eq!(fired.load(Ordering::SeqCst), 0);
        flush_detached_notifications(st.take_detached_notifications());
        assert_eq!(fired.load(Ordering::SeqCst), 1);
        assert!(st.take_pending().is_empty());
    }

    #[test]
    fn the_phone_gets_a_push_unless_someone_is_using_the_window() {
        let mut st = test_state();
        let pushes = |st: &mut DaemonState| {
            st.deliver_notify(sample_notification());
            std::mem::take(&mut st.pending_pushes).len()
        };
        assert_eq!(pushes(&mut st), 0, "off until the daemon allows it");
        st.pushes = true;
        assert_eq!(pushes(&mut st), 1);

        let now = Instant::now();
        st.gui_frontmost = true;
        st.gui_used = Some(now);
        assert_eq!(pushes(&mut st), 0);
        // The window stayed in front, but nobody has touched it for a while.
        assert!(!st.user_at_desktop(now + AT_DESKTOP));
        st.gui_frontmost = false;
        assert_eq!(pushes(&mut st), 1);
    }

    #[test]
    fn notification_goes_to_the_gui_when_it_is_attached() {
        let mut st = test_state();
        let fired = counting_notify(&mut st);
        let (gui, _gui_side) = client_pair(1);
        let (phone, _phone_side) = client_pair(2);
        st.clients.push(gui);
        st.clients.push(phone);
        st.remote_clients.insert(2, Mirror::new(None));

        st.deliver_notify(sample_notification());
        flush_detached_notifications(st.take_detached_notifications());
        assert_eq!(fired.load(Ordering::SeqCst), 0);
        assert_eq!(st.take_pending().len(), 1);
    }

    #[test]
    fn notification_fires_on_the_mac_with_no_client_attached() {
        let mut st = test_state();
        let fired = counting_notify(&mut st);

        st.deliver_notify(sample_notification());
        assert_eq!(fired.load(Ordering::SeqCst), 0);
        flush_detached_notifications(st.take_detached_notifications());
        assert_eq!(fired.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn remote_client_leaving_keeps_the_gui_frontmost() {
        let mut st = test_state();
        let (gui, _gui_side) = client_pair(1);
        let (phone, _phone_side) = client_pair(2);
        st.clients.push(gui);
        st.clients.push(phone);
        st.remote_clients.insert(2, Mirror::new(None));
        st.gui_frontmost = true;

        st.remove_client(2);
        assert!(st.gui_frontmost);
        assert!(st.remote_clients.is_empty());
    }

    #[test]
    fn exited_shell_pane_is_reaped_through_the_close_path() {
        let mut st = test_state();
        let (client, _gui) = client_pair(1);
        st.clients.push(client);
        let tmp = std::env::temp_dir();
        st.workspace.spawn_tab(tmp.clone(), None, 80, 24).unwrap();
        st.workspace.spawn_tab(tmp, None, 80, 24).unwrap();
        let ids: Vec<String> = st
            .workspace
            .sessions
            .iter()
            .map(|s| s.pane_id.clone())
            .collect();
        let writer = st.workspace.session(&ids[0]).unwrap().pane.input();

        st.reap_exited_panes();
        assert_eq!(
            st.workspace.sessions.len(),
            2,
            "live panes are never reaped"
        );

        writer.send(b"exit\r");
        let deadline = Instant::now() + Duration::from_secs(10);
        while st.workspace.sessions.len() == 2 {
            assert!(Instant::now() < deadline, "exited pane was never reaped");
            thread::sleep(Duration::from_millis(50));
            st.reap_exited_panes();
        }
        assert_eq!(st.workspace.sessions.len(), 1);
        assert_eq!(st.workspace.sessions[0].pane_id, ids[1]);
        assert!(
            !st.shutdown.load(Ordering::Acquire),
            "a pane remains, daemon stays up"
        );
    }

    #[test]
    fn applying_pane_sizes_wakes_clients_even_without_pane_output() {
        let mut st = test_state();
        // Pane output must not be what wakes the clients here.
        st.workspace = Workspace::new(Arc::new(|| {}));
        st.workspace
            .spawn_tab(std::env::temp_dir(), None, 80, 24)
            .unwrap();
        let id = st.workspace.sessions[0].pane_id.clone();
        st.wake_signal.clear();

        assert!(st.apply_pane_sizes(vec![(id, (60, 20))]));
        assert!(*st.wake_signal.flag.lock());
    }

    #[test]
    fn only_panes_on_screen_wake_the_clients() {
        let mut st = test_state();
        for _ in 0..2 {
            st.workspace
                .spawn_tab(std::env::temp_dir(), None, 80, 24)
                .unwrap();
        }
        let ids: Vec<String> = st
            .workspace
            .sessions
            .iter()
            .map(|s| s.pane_id.clone())
            .collect();
        let print = |st: &DaemonState, id: &str| {
            let pane = &st.workspace.session(id).unwrap().pane;
            let before = pane.dirty_gen();
            pane.write_bytes(b"echo hi\r");
            let deadline = Instant::now() + Duration::from_secs(10);
            while pane.dirty_gen() == before {
                assert!(Instant::now() < deadline, "the shell printed nothing");
                std::thread::sleep(Duration::from_millis(10));
            }
            std::thread::sleep(Duration::from_millis(100));
        };
        for shown in [1, 0] {
            st.workspace.select_tab(shown);
            st.build_base_view();
            st.wake_signal.clear();
            print(&st, &ids[1 - shown]);
            // The shell of the tab on screen may still be printing its own prompt.
            print(&st, &ids[shown]);
            assert!(*st.wake_signal.flag.lock(), "tab {shown} on screen");
        }
        st.workspace.sessions[0].pane.set_on_screen(false);
        st.workspace.sessions[1].pane.set_on_screen(false);
        st.wake_signal.clear();
        print(&st, &ids[0]);
        print(&st, &ids[1]);
        assert!(!*st.wake_signal.flag.lock(), "hidden panes");
    }

    #[test]
    fn sizes_for_panes_that_are_gone_do_not_wake_clients() {
        let mut st = test_state();
        st.wake_signal.clear();
        assert!(!st.apply_pane_sizes(vec![("gone".to_string(), (60, 20))]));
        assert!(!*st.wake_signal.flag.lock());
    }

    #[test]
    fn reaping_the_last_pane_announces_shutdown_empty() {
        let mut st = test_state();
        let (client, _gui) = client_pair(1);
        st.clients.push(client);
        st.workspace
            .spawn_tab(std::env::temp_dir(), None, 80, 24)
            .unwrap();
        let id = st.workspace.sessions[0].pane_id.clone();
        let writer = st.workspace.session(&id).unwrap().pane.input();
        writer.send(b"exit\r");
        let deadline = Instant::now() + Duration::from_secs(10);
        while !st.shutdown.load(Ordering::Acquire) {
            assert!(
                Instant::now() < deadline,
                "last exited pane was never reaped"
            );
            thread::sleep(Duration::from_millis(50));
            st.reap_exited_panes();
        }
        assert!(st.workspace.sessions.is_empty());
        assert!(
            st.take_pending()
                .iter()
                .any(|p| matches!(p.msg, DaemonMessage::ShutdownEmpty))
        );
    }

    #[test]
    fn agents_show_their_status_age_and_shells_their_last_output() {
        let mut st = test_state();
        st.workspace
            .spawn_tab(std::env::temp_dir(), None, 80, 24)
            .unwrap();
        let s = &mut st.workspace.sessions[0];
        s.agent = AgentKind::Claude;
        s.status = AgentStatus::Done;
        s.status_age = StatusAge::new(
            s.agent,
            s.status,
            SystemTime::now() - Duration::from_secs(1_200),
        );
        // A letter typed in the finished chat just changed the screen.
        s.last_activity = Instant::now();
        let shown = st.build_base_view().sessions[0].elapsed_secs;
        assert!((1_200.0..1_260.0).contains(&shown), "{shown}");

        // The next minute reaches the clients even if nothing else changes.
        let before = st.visual_fingerprint();
        let s = &mut st.workspace.sessions[0];
        s.status_age = StatusAge::new(
            s.agent,
            s.status,
            SystemTime::now() - Duration::from_secs(1_290),
        );
        assert_ne!(st.visual_fingerprint(), before);

        st.workspace.sessions[0].agent = AgentKind::Shell;
        let shown = st.build_base_view().sessions[0].elapsed_secs;
        assert!(shown < 60.0, "{shown}");
    }

    #[test]
    fn remote_control_state_reaches_the_view_and_the_fingerprint() {
        let dir = std::env::temp_dir().join(format!("rulo-rc-daemon-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut st = test_state();
        assert!(st.build_base_view().remote_controls.is_empty());
        let before = st.visual_fingerprint();

        st.remote_control.toggle(&dir, Instant::now());

        let view = st.build_base_view();
        assert_eq!(view.remote_controls.len(), 1);
        assert_eq!(view.remote_controls[0].root, dir);
        assert_ne!(st.visual_fingerprint(), before, "toggling must broadcast");

        st.remote_control.toggle(&dir, Instant::now());
        assert!(st.build_base_view().remote_controls.is_empty());
        assert_eq!(st.visual_fingerprint(), before);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn toggle_requests_key_services_by_canonical_root_and_ignore_bogus_roots() {
        let base = std::env::temp_dir().join(format!("rulo-rc-toggle-{}", std::process::id()));
        let real = base.join("proj");
        std::fs::create_dir_all(&real).unwrap();
        std::fs::write(base.join("file.txt"), b"x").unwrap();
        let canonical = std::fs::canonicalize(&real).unwrap();
        let roots = |st: &DaemonState| -> Vec<std::path::PathBuf> {
            st.build_base_view()
                .remote_controls
                .into_iter()
                .map(|v| v.root)
                .collect()
        };
        let now = Instant::now();
        let mut st = test_state();

        st.toggle_remote_control(Path::new("."), now);
        st.toggle_remote_control(&base.join("missing"), now);
        st.toggle_remote_control(&base.join("file.txt"), now);
        assert!(
            roots(&st).is_empty(),
            "relative, missing and file roots are ignored"
        );

        let link = base.join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        st.toggle_remote_control(&link, now);
        assert_eq!(roots(&st), vec![canonical.clone()]);
        st.toggle_remote_control(&real, now);
        assert!(
            roots(&st).is_empty(),
            "a symlink and its target are one service"
        );

        st.toggle_remote_control(&real, now);
        std::fs::remove_dir_all(&real).unwrap();
        st.toggle_remote_control(&canonical, now);
        assert!(
            roots(&st).is_empty(),
            "a deleted project can still be turned off"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn toggling_remote_control_does_not_steal_the_pane_sizes() {
        assert!(!counts_as_activity(&ClientRequest::ToggleRemoteControl {
            root: std::path::PathBuf::from("/p"),
        }));
    }

    #[cfg(unix)]
    #[test]
    fn daemon_delivers_semantic_snapshots_to_new_clients_and_concrete_to_legacy() {
        let mut st = test_state();
        st.workspace
            .spawn_tab(std::env::temp_dir(), None, 40, 10)
            .expect("spawn tab");
        let (semantic_client, _rx_sem) = client_pair(1);
        semantic_client
            .semantic_colors
            .store(true, Ordering::Release);
        let (legacy_client, _rx_leg) = client_pair(2);
        legacy_client
            .semantic_colors
            .store(false, Ordering::Release);
        st.clients.push(semantic_client);
        st.clients.push(legacy_client);

        let deliveries = st.prepare_state_broadcast();
        assert_eq!(deliveries.len(), 2);

        let sem_view = match &deliveries[0].msg {
            DaemonMessage::State(v) => v,
            other => panic!("expected State, got {other:?}"),
        };
        let leg_view = match &deliveries[1].msg {
            DaemonMessage::State(v) => v,
            other => panic!("expected State, got {other:?}"),
        };

        let sem_snap = sem_view.visible_panes.values().next().expect("pane snap");
        let leg_snap = leg_view.visible_panes.values().next().expect("pane snap");
        assert!(sem_snap.semantic_colors);
        assert!(!leg_snap.semantic_colors);
        assert_eq!(
            sem_snap.cells.last().unwrap().2,
            crate::ipc::CELL_COLOR_DEFAULT_BG
        );
        assert_eq!(
            leg_snap.cells.last().unwrap().2,
            crate::ipc::pack_rgba(Theme::default().terminal_bg)
        );
    }

    #[cfg(unix)]
    #[test]
    fn remote_attach_and_resize_wake_attached_clients() {
        let state = Arc::new(Mutex::new(test_state()));
        let (gui_client, _gui_rx) = client_pair(1);
        let (remote_writer, mut remote_rx) = client_pair(2);
        let (mut remote_tx, daemon_reader) = UnixStream::pair().expect("ipc pair");
        let daemon_reader = IpcStream::from(daemon_reader);
        {
            let mut st = state.lock();
            st.workspace
                .spawn_tab(std::env::temp_dir(), None, 80, 24)
                .expect("spawn tab");
            st.clients.push(gui_client);
            st.clients.push(remote_writer);
            st.wake_signal.clear();
        }
        let pane_id = state.lock().workspace.sessions[0].pane_id.clone();

        let state_for_conn = Arc::clone(&state);
        let conn = thread::spawn(move || {
            handle_client_connection(2, daemon_reader, state_for_conn);
        });

        write_frame(
            &mut remote_tx,
            &ClientRequest::Attach {
                initial_cwd: std::env::temp_dir(),
                protocol_version: IPC_PROTOCOL_VERSION,
                remote: true,
                resume: false,
                semantic_colors: true,
                knows_stalled: true,
                device: None,
            },
        )
        .expect("send attach");
        let reply: DaemonMessage = read_frame(&mut remote_rx).expect("read attach reply");
        assert!(matches!(reply, DaemonMessage::State(v) if v.mirror_clients == 1));
        let deadline = Instant::now() + Duration::from_secs(2);
        while !*state.lock().wake_signal.flag.lock() {
            assert!(
                Instant::now() < deadline,
                "remote attach must wake existing GUI clients"
            );
            thread::sleep(Duration::from_millis(5));
        }

        // Now verify ResizePane wakes when dimensions actually change, and stays quiet on no-op.
        state.lock().wake_signal.clear();
        write_frame(
            &mut remote_tx,
            &ClientRequest::ResizePane {
                pane_id: pane_id.clone(),
                cols: 52,
                rows: 18,
            },
        )
        .expect("send resize");
        let deadline = Instant::now() + Duration::from_secs(2);
        while !*state.lock().wake_signal.flag.lock() {
            assert!(
                Instant::now() < deadline,
                "changing pane geometry must wake clients"
            );
            thread::sleep(Duration::from_millis(5));
        }

        drop(remote_tx);
        let _ = conn.join();
    }

    #[test]
    fn saved_tabs_come_back_and_closing_them_all_forgets_them() {
        let dir = std::env::temp_dir().join(format!("rulo-restore-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let sock = dir.join("d.sock");
        let mut before = Workspace::new(Arc::new(|| {}));
        before.spawn_tab(dir.clone(), None, 80, 24).unwrap();
        before.spawn_tab(dir.clone(), None, 80, 24).unwrap();
        before.active_tab = 0;
        let saved = sock.with_extension("sessions.json");
        fs::write(&saved, serde_json::to_string(&before.saved()).unwrap()).unwrap();

        let start = || {
            let sock_srv = sock.clone();
            let daemon = thread::spawn(move || run_daemon_at(&sock_srv, None, false));
            let deadline = Instant::now() + Duration::from_secs(20);
            let mut stream = loop {
                match IpcStream::connect(&sock) {
                    Ok(s) => break s,
                    Err(e) if Instant::now() >= deadline => panic!("connect: {e}"),
                    Err(_) => thread::sleep(Duration::from_millis(20)),
                }
            };
            let attach = ClientRequest::Attach {
                initial_cwd: dir.clone(),
                protocol_version: IPC_PROTOCOL_VERSION,
                remote: false,
                resume: false,
                semantic_colors: true,
                knows_stalled: true,
                device: None,
            };
            write_frame(&mut stream, &attach).unwrap();
            let DaemonMessage::State(view) = read_frame(&mut stream).unwrap() else {
                panic!("the first answer is the state");
            };
            (daemon, stream, view)
        };
        let (daemon, mut stream, view) = start();
        let shown: Vec<_> = view.tabs.iter().map(|t| &t.id).collect();
        assert_eq!(shown, before.tabs.iter().map(|t| &t.id).collect::<Vec<_>>());
        assert_eq!(view.active_tab, 0);
        assert!(!view.reopens);

        for s in &view.sessions {
            let pane_id = s.pane_id.clone();
            write_frame(&mut stream, &ClientRequest::ClosePane { pane_id }).unwrap();
        }
        daemon.join().unwrap().unwrap();
        assert!(!saved.exists(), "the user closed everything");

        // Closing the last one ends the daemon, and the next one can still reopen it.
        let (daemon, mut stream, view) = start();
        assert_eq!((view.tabs.len(), view.reopens), (1, true));
        write_frame(&mut stream, &ClientRequest::ReopenClosed).unwrap();
        let view = loop {
            match read_frame(&mut stream).unwrap() {
                DaemonMessage::State(view) if view.tabs.len() == 2 => break view,
                _ => {}
            }
        };
        assert!(view.reopens, "the other one was closed before");
        let reopened = &view.tabs[view.active_tab];
        assert!(!shown.contains(&&reopened.id));
        assert_eq!(view.focused_session().unwrap().cwd, before.sessions[1].cwd);
        for s in &view.sessions {
            let pane_id = s.pane_id.clone();
            write_frame(&mut stream, &ClientRequest::ClosePane { pane_id }).unwrap();
        }
        daemon.join().unwrap().unwrap();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn coming_back_to_a_session_tells_what_was_missed() {
        let mut st = test_state();
        let folder = std::env::temp_dir();
        st.workspace.spawn_tab(folder, None, 80, 24).unwrap();
        let pane = st.workspace.sessions[0].pane_id.clone();
        let step = crate::journal::Step {
            text: "Fewer allocations".into(),
            progress: crate::journal::Progress::Done,
            at: 5000,
        };
        let journal = Arc::new(Journal {
            plan: vec![step],
            ..Journal::default()
        });
        st.accept_journals(HashMap::from([(pane.clone(), journal)]), HashMap::new());
        let now = Instant::now();
        let told = |st: &DaemonState| st.build_base_view().sessions[0].work.clone().unwrap().away;

        st.notice_return(1000, now);
        assert!(st.looked.is_empty(), "nobody is there");
        (st.gui_frontmost, st.gui_used) = (true, Some(now));
        st.notice_return(1000, now);
        st.notice_return(1010, now);
        assert_eq!(told(&st), None, "they never left");
        let before = st.visual_fingerprint();
        st.notice_return(9010, now);
        let away = told(&st).unwrap();
        assert_eq!(
            (away.away_secs, &*away.done),
            (8000, &["Fewer allocations".to_owned()][..])
        );
        assert_ne!(st.visual_fingerprint(), before);
        st.notice_return(9012, now);
        assert!(told(&st).is_some(), "it stays until it is read");
        st.supervise(Supervise::DismissBriefing {
            pane_id: pane.clone(),
        });
        assert_eq!(told(&st), None);

        st.looked.insert(pane.clone(), 1000);
        st.notice_return(9014, now);
        assert!(told(&st).is_some());
        st.workspace.session_mut(&pane).unwrap().last_user_typing = Some(Instant::now());
        st.notice_return(9016, now);
        assert_eq!(told(&st), None, "writing there says enough");

        st.looked.insert(pane, 1000);
        st.briefs = false;
        st.notice_return(9018, now);
        assert_eq!(told(&st), None, "turned off");
    }

    /// A state whose pane runs a shell, and a program called `claude` that shows what it reads.
    #[cfg(unix)]
    fn with_an_agent(name: &str) -> (DaemonState, String, std::path::PathBuf) {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("rulo-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let agent = dir.join("claude");
        fs::write(&agent, "#!/bin/sh\ncat \"$@\"\n").unwrap();
        fs::set_permissions(&agent, fs::Permissions::from_mode(0o755)).unwrap();
        let mut st = test_state();
        st.tasks = Tasks::open(&dir);
        st.workspace.spawn_tab(dir.clone(), None, 80, 24).unwrap();
        let pane = st.workspace.sessions[0].pane_id.clone();
        (st, pane, dir)
    }

    #[cfg(unix)]
    fn wait(what: &str, ready: impl Fn() -> bool) {
        let begun = Instant::now();
        while !ready() {
            assert!(begun.elapsed() < Duration::from_secs(10), "{what}");
            thread::sleep(Duration::from_millis(20));
        }
    }

    fn prompt(text: &str, since: Instant, send: bool) -> FirstPrompt {
        FirstPrompt {
            agent: AgentKind::Claude,
            text: text.into(),
            since,
            send,
            pasted: None,
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_first_prompt_waits_for_the_agent_and_is_not_sent() {
        let (mut st, pane, dir) = with_an_agent("prompt");
        let start = Instant::now();
        let first = prompt("go on\nwith this", start, false);
        st.first_prompts.insert(pane.clone(), first);
        let later = start + PROMPT_AFTER;
        assert!(st.ready_prompts(start).is_empty(), "too early");

        let terminal = Arc::clone(&st.workspace.sessions[0].pane);
        let mut set = |status, detail: &str, draft| {
            let s = st.workspace.session_mut(&pane).unwrap();
            (s.status, s.status_detail, s.draft) = (status, detail.into(), draft);
            st.ready_prompts(later)
        };
        terminal.send_text("printf '\\033[?2004hhere'; stty -echo\r");
        wait("a shell that takes a paste", || {
            terminal.takes_paste() && terminal.extract_screen_text().contains("\nhere")
        });
        assert!(
            set(AgentStatus::Idle, "Ready", false).is_empty(),
            "a shell would run the text"
        );
        terminal.send_text("printf '\\033[?2004h'; ./claude -v\r");
        wait("the agent", || {
            let command = terminal.live_process_info().command_line;
            rulo_agents::detect_agent_kind(&command, "", "") == AgentKind::Claude
                && terminal.takes_paste()
        });
        assert!(set(AgentStatus::Idle, "Starting...", false).is_empty());
        assert!(set(AgentStatus::Blocked, "Trust this folder?", false).is_empty());
        assert!(
            set(AgentStatus::Idle, "Ready", true).is_empty(),
            "the user writes"
        );
        let ready = set(AgentStatus::Idle, "Ready", false);
        assert_eq!(
            ready[0].1, b"\x1b[200~go on\rwith this\x1b[201~",
            "no Enter after it"
        );
        assert!(st.first_prompts.is_empty(), "only once");

        let late = prompt("late", start, false);
        st.first_prompts.insert(pane, late);
        st.workspace.sessions[0].status = AgentStatus::Blocked;
        assert!(st.ready_prompts(start + PROMPT_WAITS).is_empty());
        assert!(st.first_prompts.is_empty(), "it does not wait forever");
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_task_is_sent_only_once_the_agent_shows_it() {
        let (mut st, pane, dir) = with_an_agent("send");
        let terminal = Arc::clone(&st.workspace.sessions[0].pane);
        terminal.send_text("printf '\\033[?2004h'; stty -echo -icanon; ./claude\r");
        wait("the agent", || {
            let command = terminal.live_process_info().command_line;
            rulo_agents::detect_agent_kind(&command, "", "") == AgentKind::Claude
                && terminal.takes_paste()
        });
        let start = Instant::now();
        let later = start + PROMPT_AFTER;
        let tick = |st: &mut DaemonState, now| {
            st.workspace.sessions[0].status = AgentStatus::Idle;
            st.ready_prompts(now)
        };
        let first = prompt("Faster renderer", start, true);
        st.first_prompts.insert(pane.clone(), first);
        assert_eq!(tick(&mut st, later).len(), 1, "it is pasted");
        // It was not written to the terminal, as when a question opened just then.
        assert!(tick(&mut st, later).is_empty(), "no Enter for a question");
        terminal.send_text("Faster renderer");
        wait("the text", || {
            terminal.extract_screen_text().contains("Faster renderer")
        });
        let sent = tick(&mut st, later);
        assert_eq!(sent[0].1, b"\r");
        assert!(st.first_prompts.is_empty() && !st.workspace.sessions[0].draft);

        let first = prompt("Faster renderer", start, true);
        st.first_prompts.insert(pane.clone(), first);
        assert_eq!(tick(&mut st, later).len(), 1);
        st.workspace.sessions[0].note_typed(b"x");
        st.workspace.sessions[0].last_user_typing = Some(later + Duration::from_secs(1));
        assert!(tick(&mut st, later).is_empty(), "the user goes on with it");
        assert!(st.first_prompts.is_empty());

        // A list in the prompt looks like a menu, and is still the user's own text.
        let list = "1. Add the missing tests\n2. Fix the docs\n3. Update it";
        let claude = AgentKind::Claude;
        let screen = |above: &str| {
            format!("{above}❯ 1. Add the missing tests\n  2. Fix the docs\n  3. Update it\n")
        };
        assert!(only_our_text_asks(claude, &screen(""), list));
        let question = "Do you trust this folder?\n\n❯ 1. Yes\n  2. No\n";
        assert!(!only_our_text_asks(claude, question, list));
        assert!(!only_our_text_asks(claude, &(screen("") + question), list));
        assert!(
            !only_our_text_asks(claude, "Allow this?\n", list),
            "it asks in its own report"
        );
        terminal.send_text(
            "\x1b[2J\x1b[H❯ 1. Add the missing tests\r\n  2. Fix the docs\r\n  3. Update it",
        );
        wait("the list", || {
            terminal.extract_screen_text().contains("3. Update it")
        });
        st.workspace.sessions[0].draft = false;
        st.workspace.sessions[0].last_user_typing = None;
        let first = prompt(list, start, true);
        st.first_prompts.insert(pane.clone(), first);
        assert_eq!(tick(&mut st, later).len(), 1);
        st.workspace.sessions[0].status = AgentStatus::Blocked;
        assert_eq!(st.ready_prompts(later)[0].1, b"\r");

        assert!(shows_text("│ > Fix the │\n│ login     │", "Fix the login"));
        assert!(shows_text("› [Pasted Content 1234 chars]", "x"));
        assert!(!shows_text("Do you trust this folder?", "Fix the login"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_task_starts_only_when_that_is_allowed_and_ends_if_nobody_hears_it() {
        let (mut st, pane, dir) = with_an_agent("task");
        let asked = st.supervise(Supervise::AddTask {
            pane_id: pane.clone(),
            title: String::new(),
            text: "Faster renderer".into(),
            agent: Some(AgentKind::Claude),
        });
        let Answer::Now(Report::Tasks { tasks, alone, .. }) = asked else {
            panic!("the tasks");
        };
        assert!(!alone);
        let id = tasks[0].task.id;
        assert_eq!(tasks[0].hold, None, "nothing is in its way");
        let seen = st.tasks_seen;
        st.run_tasks();
        assert_eq!(st.workspace.sessions.len(), 1, "nobody allowed it");

        st.missing_agents = vec![AgentKind::Claude];
        let refused = st.start_task(id, &st.world(), (80, 24), true);
        assert!(refused.unwrap_err().contains("not installed"));
        st.run_tasks();
        assert_ne!(st.tasks_seen, seen, "what it waits for changed");

        let start = Instant::now();
        st.tasks.begin(id, AgentKind::Claude, 1).unwrap();
        st.tasks.opened(id, Ok(pane.clone()));
        let first = prompt("Faster renderer", start, true);
        st.first_prompts.insert(pane, first);
        st.run_tasks();
        assert_eq!(st.tasks.running().count(), 1);
        st.workspace.sessions[0].status = AgentStatus::Idle;
        assert!(st.ready_prompts(start + PROMPT_WAITS).is_empty());
        assert_eq!(st.tasks.running().count(), 0, "no agent ever listened");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn what_an_agent_did_reaches_the_view_and_its_report() {
        let mut st = test_state();
        st.workspace
            .spawn_tab(std::env::temp_dir(), None, 80, 24)
            .unwrap();
        let pane_id = st.workspace.sessions[0].pane_id.clone();
        assert!(st.build_base_view().sessions[0].work.is_none());
        let before = st.visual_fingerprint();
        let mut journal = Journal::default();
        journal.asks.push(crate::journal::Ask {
            text: "Fix the login\nplease".into(),
            at: 5,
        });
        journal.last_event = 9;
        st.accept_journals(
            HashMap::from([(pane_id.clone(), Arc::new(journal.clone()))]),
            HashMap::from([(
                pane_id.clone(),
                Verdict {
                    level: Some(crate::checks::Level::Failed),
                    ..Verdict::default()
                },
            )]),
        );
        assert_ne!(
            st.visual_fingerprint(),
            before,
            "clients must hear about it"
        );
        let view = st.build_base_view();
        assert!(view.supervision > 0);
        assert_eq!(
            view.sessions[0].work.as_ref().unwrap().objective,
            "Fix the login"
        );
        let brief = view.sessions[0].work.as_ref().unwrap();
        assert_eq!(brief.verified, Some(crate::checks::Level::Failed));
        assert_eq!(st.workspace.sessions[0].recorded, Some(9));
        let ask = Supervise::Work { pane_id };
        let Answer::Now(Report::Work { journal: told, .. }) = st.supervise(ask) else {
            panic!("a report");
        };
        assert_eq!(*told.unwrap(), journal);
        assert!(matches!(st.supervise(Supervise::Unknown), Answer::Nothing));

        let before = st.visual_fingerprint();
        st.conflicts = vec![Conflict {
            id: 7,
            what: crate::conflicts::What::SamePort { port: 3000 },
            panes: Vec::new(),
            at: 1,
        }];
        assert_ne!(st.visual_fingerprint(), before);
        assert_eq!(st.build_base_view().conflicts.len(), 1);
        st.supervise(Supervise::DismissConflict { id: 7 });
        assert!(st.build_base_view().conflicts.is_empty());
        assert_eq!(st.dismissed_conflicts, [7], "the supervisor hears about it");
        st.accept_journals(HashMap::new(), HashMap::new());
        assert!(st.build_base_view().sessions[0].work.is_none());
    }

    #[test]
    fn going_back_waits_for_the_agents_of_that_repository() {
        let dir = std::env::temp_dir().join(format!("rulo-daemon-cp-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("work/sub")).unwrap();
        let work = dir.join("work");
        let git = |args: &[&str]| {
            let done = std::process::Command::new("git")
                .arg("-C")
                .arg(&work)
                .args(args)
                .output();
            assert!(done.unwrap().status.success(), "{args:?}");
        };
        git(&["init", "-q"]);
        let mut st = test_state();
        st.checkpoints = Arc::new(Checkpoints::new(&dir));
        st.limits = Some(crate::config::AppConfig::default().limits());
        for cwd in [work.clone(), work.join("sub")] {
            st.workspace.spawn_tab(cwd, None, 80, 24).unwrap();
        }
        let ids: Vec<_> = st
            .workspace
            .sessions
            .iter()
            .map(|s| s.pane_id.clone())
            .collect();
        let answer = |st: &mut DaemonState, ask| match st.supervise(ask) {
            Answer::Now(report) => report,
            Answer::Later(work) => work(),
            Answer::Nothing => panic!("no answer"),
        };
        fs::write(work.join("a"), "one").unwrap();
        let pane_id = ids[0].clone();
        let take = Supervise::TakeCheckpoint {
            pane_id: pane_id.clone(),
        };
        assert!(matches!(
            answer(&mut st, take),
            Report::Outcome { ok: true, .. }
        ));
        let ask = Supervise::Checkpoints {
            pane_id: pane_id.clone(),
        };
        let Report::Checkpoints { list, .. } = answer(&mut st, ask) else {
            panic!("a list");
        };
        assert_eq!(list.len(), 1);
        fs::write(work.join("a"), "two").unwrap();
        let back = Supervise::RestoreCheckpoint {
            pane_id,
            id: list[0].id,
            paths: Vec::new(),
        };
        // Another session, in another folder of the same repository.
        st.workspace.sessions[1].agent = rulo_agents::AgentKind::Codex;
        st.workspace.sessions[1].status = AgentStatus::Working;
        let Report::Outcome { ok, text } = answer(&mut st, back.clone()) else {
            panic!("an outcome");
        };
        assert!(!ok && text.contains("Codex"), "{text}");
        assert_eq!(fs::read_to_string(work.join("a")).unwrap(), "two");
        st.workspace.sessions[1].status = AgentStatus::Done;
        assert!(matches!(
            answer(&mut st, back),
            Report::Outcome { ok: true, .. }
        ));
        assert_eq!(fs::read_to_string(work.join("a")).unwrap(), "one");
        let _ = fs::remove_dir_all(&dir);
    }
}
