use crate::git::GitStatsCache;
use crate::limit_wait::{self, LimitWait, RETRY_GAP};
use crate::process::compute_cpu_percent;
use crate::resume::{AgentHomes, AgentProcess, claude_has_transcript, find_chat, resume_command};
use crate::saved_workspace::{ClosedTab, SavedSession, SavedTab, SavedWorkspace};
use crate::terminal::TerminalPane;
use crate::worktree::TabSetup;
use rulo_agents::detector::GENERIC_BLOCKED_DETAIL;
use rulo_agents::health::{Health, Progress, Signs};
use rulo_agents::usage_limit::usage_limit;
use rulo_agents::{
    AgentKind, AgentStatus, PaneAgentSnapshot, detect_agent_kind, detect_background_activity,
    extract_live_status_line, extract_turn_tokens, infer_agent_status, resolve_agent_status,
};
use serde::{Deserialize, Serialize};
use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, HashMap};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    pub fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && px <= self.x + self.w && py >= self.y && py <= self.y + self.h
    }

    pub fn center(&self) -> (f32, f32) {
        (self.x + self.w * 0.5, self.y + self.h * 0.5)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SplitDirection {
    /// Side-by-side panes (left | right).
    Vertical,
    /// Stacked panes (top / bottom).
    Horizontal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NavDirection {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Debug, Clone)]
pub struct SplitDivider {
    pub rect: Rect,
    pub container_rect: Rect,
    pub direction: SplitDirection,
    /// Path from SplitNode root: false = first child, true = second child.
    pub path: Vec<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum SplitNode {
    Leaf(String),
    Split {
        direction: SplitDirection,
        ratio: f32,
        first: Box<SplitNode>,
        second: Box<SplitNode>,
    },
}

impl SplitNode {
    pub fn layout(
        &self,
        bounds: Rect,
        divider_px: f32,
    ) -> (Vec<(String, Rect)>, Vec<SplitDivider>) {
        let mut panes = Vec::new();
        let mut dividers = Vec::new();
        let mut path = Vec::new();
        self.layout_inner(bounds, divider_px, &mut path, &mut panes, &mut dividers);
        (panes, dividers)
    }

    fn layout_inner(
        &self,
        bounds: Rect,
        divider_px: f32,
        path: &mut Vec<bool>,
        panes: &mut Vec<(String, Rect)>,
        dividers: &mut Vec<SplitDivider>,
    ) {
        match self {
            SplitNode::Leaf(id) => {
                panes.push((id.clone(), bounds));
            }
            SplitNode::Split {
                direction,
                ratio,
                first,
                second,
            } => {
                let r = ratio.clamp(0.15, 0.85);
                match direction {
                    SplitDirection::Vertical => {
                        let first_w = ((bounds.w - divider_px) * r).round().max(40.0);
                        let second_x = bounds.x + first_w + divider_px;
                        let second_w = (bounds.w - first_w - divider_px).max(40.0);
                        dividers.push(SplitDivider {
                            rect: Rect::new(bounds.x + first_w, bounds.y, divider_px, bounds.h),
                            container_rect: bounds,
                            direction: SplitDirection::Vertical,
                            path: path.clone(),
                        });
                        path.push(false);
                        first.layout_inner(
                            Rect::new(bounds.x, bounds.y, first_w, bounds.h),
                            divider_px,
                            path,
                            panes,
                            dividers,
                        );
                        path.pop();
                        path.push(true);
                        second.layout_inner(
                            Rect::new(second_x, bounds.y, second_w, bounds.h),
                            divider_px,
                            path,
                            panes,
                            dividers,
                        );
                        path.pop();
                    }
                    SplitDirection::Horizontal => {
                        let first_h = ((bounds.h - divider_px) * r).round().max(40.0);
                        let second_y = bounds.y + first_h + divider_px;
                        let second_h = (bounds.h - first_h - divider_px).max(40.0);
                        dividers.push(SplitDivider {
                            rect: Rect::new(bounds.x, bounds.y + first_h, bounds.w, divider_px),
                            container_rect: bounds,
                            direction: SplitDirection::Horizontal,
                            path: path.clone(),
                        });
                        path.push(false);
                        first.layout_inner(
                            Rect::new(bounds.x, bounds.y, bounds.w, first_h),
                            divider_px,
                            path,
                            panes,
                            dividers,
                        );
                        path.pop();
                        path.push(true);
                        second.layout_inner(
                            Rect::new(bounds.x, second_y, bounds.w, second_h),
                            divider_px,
                            path,
                            panes,
                            dividers,
                        );
                        path.pop();
                    }
                }
            }
        }
    }

    pub fn set_ratio_at(&mut self, path: &[bool], new_ratio: f32) {
        match (self, path.split_first()) {
            (SplitNode::Split { ratio, .. }, None) => {
                *ratio = new_ratio.clamp(0.15, 0.85);
            }
            (SplitNode::Split { first, second, .. }, Some((&go_second, rest))) => {
                if go_second {
                    second.set_ratio_at(rest, new_ratio);
                } else {
                    first.set_ratio_at(rest, new_ratio);
                }
            }
            _ => {}
        }
    }

    pub fn equalize(&mut self) {
        if let SplitNode::Split {
            ratio,
            first,
            second,
            ..
        } = self
        {
            *ratio = 0.5;
            first.equalize();
            second.equalize();
        }
    }

    pub fn contains_leaf(&self, target: &str) -> bool {
        match self {
            SplitNode::Leaf(id) => id == target,
            SplitNode::Split { first, second, .. } => {
                first.contains_leaf(target) || second.contains_leaf(target)
            }
        }
    }

    pub fn adjust_ratio_for_pane(&mut self, pane_id: &str, dir: NavDirection, step: f32) -> bool {
        let want_dir = match dir {
            NavDirection::Left | NavDirection::Right => SplitDirection::Vertical,
            NavDirection::Up | NavDirection::Down => SplitDirection::Horizontal,
        };
        let delta = match dir {
            NavDirection::Right | NavDirection::Down => step,
            NavDirection::Left | NavDirection::Up => -step,
        };

        match self {
            SplitNode::Leaf(_) => false,
            SplitNode::Split {
                direction,
                ratio,
                first,
                second,
            } => {
                if first.contains_leaf(pane_id) && first.adjust_ratio_for_pane(pane_id, dir, step) {
                    return true;
                }
                if second.contains_leaf(pane_id) && second.adjust_ratio_for_pane(pane_id, dir, step)
                {
                    return true;
                }
                if *direction == want_dir
                    && (first.contains_leaf(pane_id) || second.contains_leaf(pane_id))
                {
                    *ratio = (*ratio + delta).clamp(0.15, 0.85);
                    return true;
                }
                false
            }
        }
    }

    pub fn split_leaf(
        &mut self,
        target: &str,
        new_pane: String,
        direction: SplitDirection,
    ) -> bool {
        match self {
            SplitNode::Leaf(id) if id == target => {
                let existing = SplitNode::Leaf(id.clone());
                let added = SplitNode::Leaf(new_pane);
                *self = SplitNode::Split {
                    direction,
                    ratio: 0.5,
                    first: Box::new(existing),
                    second: Box::new(added),
                };
                true
            }
            SplitNode::Leaf(_) => false,
            SplitNode::Split { first, second, .. } => {
                first.split_leaf(target, new_pane.clone(), direction)
                    || second.split_leaf(target, new_pane, direction)
            }
        }
    }

    pub fn remove_leaf(&mut self, target: &str) -> RemoveResult {
        match self {
            SplitNode::Leaf(id) => {
                if id == target {
                    RemoveResult::RemovedSelf
                } else {
                    RemoveResult::NotFound
                }
            }
            SplitNode::Split { first, second, .. } => {
                match first.remove_leaf(target) {
                    RemoveResult::RemovedSelf => {
                        let sibling = (**second).clone();
                        *self = sibling;
                        return RemoveResult::RemovedDescendant;
                    }
                    RemoveResult::RemovedDescendant => return RemoveResult::RemovedDescendant,
                    RemoveResult::NotFound => {}
                }
                match second.remove_leaf(target) {
                    RemoveResult::RemovedSelf => {
                        let sibling = (**first).clone();
                        *self = sibling;
                        RemoveResult::RemovedDescendant
                    }
                    RemoveResult::RemovedDescendant => RemoveResult::RemovedDescendant,
                    RemoveResult::NotFound => RemoveResult::NotFound,
                }
            }
        }
    }

    fn rename_leaf(&mut self, from: &str, to: &str) {
        match self {
            SplitNode::Leaf(id) if id == from => *id = to.to_owned(),
            SplitNode::Leaf(_) => {}
            SplitNode::Split { first, second, .. } => {
                first.rename_leaf(from, to);
                second.rename_leaf(from, to);
            }
        }
    }

    pub fn first_leaf(&self) -> String {
        match self {
            SplitNode::Leaf(id) => id.clone(),
            SplitNode::Split { first, .. } => first.first_leaf(),
        }
    }

    pub fn pane_ids(&self) -> Vec<String> {
        let mut ids = Vec::new();
        self.collect_ids(&mut ids);
        ids
    }

    fn collect_ids(&self, out: &mut Vec<String>) {
        match self {
            SplitNode::Leaf(id) => out.push(id.clone()),
            SplitNode::Split { first, second, .. } => {
                first.collect_ids(out);
                second.collect_ids(out);
            }
        }
    }
}

pub enum RemoveResult {
    NotFound,
    RemovedSelf,
    RemovedDescendant,
}

#[derive(Debug, Clone)]
pub struct Tab {
    pub id: String,
    pub space_id: String,
    pub root: SplitNode,
    pub focused_pane: String,
    pub zoomed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionFilter {
    All,
    Waiting,
    Working,
}

/// When a session entered its current status. It restarts only when the status or the agent
/// changes, so typing in a finished chat or a spinner redrawing leaves it alone. It uses the wall
/// clock because `Instant` stops while a Mac sleeps.
#[derive(Debug, Clone, Copy)]
pub struct StatusAge {
    agent: AgentKind,
    status: AgentStatus,
    since: SystemTime,
}

impl StatusAge {
    pub fn new(agent: AgentKind, status: AgentStatus, now: SystemTime) -> Self {
        Self {
            agent,
            status,
            since: now,
        }
    }

    /// Records the status seen at `now`. A clock set back also restarts it, or the age would stay
    /// at zero until the clock caught up.
    pub fn observe(&mut self, agent: AgentKind, status: AgentStatus, now: SystemTime) {
        if (agent, status) != (self.agent, self.status) || now < self.since {
            *self = Self::new(agent, status, now);
        }
    }

    pub fn secs(&self, now: SystemTime) -> f64 {
        now.duration_since(self.since)
            .unwrap_or_default()
            .as_secs_f64()
    }
}

pub struct SessionMeta {
    pub pane_id: String,
    pub tab_id: String,
    pub title: String,
    pub project: String,
    pub cwd: PathBuf,
    pub agent: AgentKind,
    pub status: AgentStatus,
    pub status_age: StatusAge,
    pub status_detail: String,
    /// Tokens of the turn in progress as its agent reports them, such as `↓ 7.6k`.
    pub turn_tokens: Option<String>,
    /// Number of active background subagents, CLI tasks, or OS child process groups still running.
    pub background_tasks: u16,
    /// Compact label describing active background work (e.g. `"2 subagents"`, `"1 bg task"`).
    pub background_detail: String,
    /// Question the agent waits on, when it can be answered from outside the pane.
    pub prompt: Option<rulo_agents::PendingPrompt>,
    /// Last sampled count of distinct OS background process groups from `inspect_and_sample`.
    pub last_os_bg_procs: u16,
    pub created_at: Instant,
    pub last_activity: Instant,
    pub last_screen_hash: u64,
    pub last_screen_change: Instant,
    /// Last interactive non-submit keystroke/paste so user typing never triggers `Working`.
    pub last_user_typing: Option<Instant>,
    /// The prompt may hold text that was not sent.
    pub draft: bool,
    /// Signs of work of an agent that says it works.
    pub health: Option<Health>,
    progress: Progress,
    /// When the agent last wrote to its transcript.
    pub recorded: Option<u64>,
    /// Whether what the agent tells about itself agrees with its screen; `None` when it tells
    /// nothing.
    pub agrees: Option<bool>,
    /// The state it tells, in the words of its protocol.
    pub told: Option<String>,
    pub last_inspected_gen: u64,
    pub last_osc7_gen: u64,
    pub last_proc_check: Instant,
    pub cached_screen_text: String,
    pub archived: bool,
    /// When the agent running now was first seen.
    pub agent_since: SystemTime,
    /// The chat the agent has open, to bring it back after a restart.
    pub chat: Option<(AgentKind, String)>,
    pub last_chat_check: Option<Instant>,
    /// Usage limit the agent stopped at, while its notice is on screen.
    pub limit: Option<LimitWait>,
    /// The user's choice for this limit, over the one in the settings.
    pub continue_choice: Option<bool>,
    last_working: Option<Instant>,
    last_continued: Option<Instant>,
    pub git_branch: Option<String>,
    pub git_added: u32,
    pub git_deleted: u32,
    pub rss_bytes: u64,
    pub cpu_percent: f32,
    pub last_cpu_ns: u64,
    pub last_res_sample: Instant,
    pub pane: Arc<TerminalPane>,
}

impl SessionMeta {
    /// Keeps track of the limit the agent is stopped at.
    fn observe_limit(&mut self, status: AgentStatus) {
        if status == AgentStatus::Working {
            self.last_working = Some(Instant::now());
        }
        let found = matches!(status, AgentStatus::RateLimited | AgentStatus::Blocked)
            .then(|| usage_limit(&self.cached_screen_text))
            .flatten();
        let Some(found) = found else {
            self.limit = None;
            self.continue_choice = None;
            return;
        };
        match &mut self.limit {
            Some(limit) if limit.notice == found.notice => {
                limit.handled_by_agent = found.handled_by_agent;
            }
            _ => {
                let within = |at: Option<Instant>, time| at.is_some_and(|at| at.elapsed() < time);
                // A chat that was just opened shows notices of turns that ended long ago.
                let interrupted = within(self.last_working, TURN_END_GRACE)
                    && !within(self.last_continued, RETRY_GAP)
                    && self
                        .agent_since
                        .elapsed()
                        .is_ok_and(|age| age > AGENT_START_GRACE);
                self.limit = LimitWait::new(found, interrupted, SystemTime::now());
                self.continue_choice = None;
            }
        }
    }

    /// Whether the agent is meant to go on by itself when its limit resets.
    fn wants_to_continue(&self, by_default: bool) -> bool {
        self.limit.as_ref().is_some_and(LimitWait::may_continue)
            && self.continue_choice.unwrap_or(by_default)
            && !self.archived
    }

    /// Whether it does, as things are now: text left in the prompt would be sent too.
    fn continues(&self, by_default: bool) -> bool {
        self.wants_to_continue(by_default) && !self.draft
    }

    /// Notes what `bytes` from the user do to the text in the prompt.
    pub fn note_typed(&mut self, bytes: &[u8]) {
        // Alt+Enter starts another line of the same prompt.
        let submits = bytes != b"\x1b\r" && (bytes.contains(&b'\r') || bytes.contains(&b'\n'));
        if submits {
            self.last_user_typing = None;
            self.draft = false;
        } else if !bytes.is_empty() {
            self.last_user_typing = Some(Instant::now());
            self.draft = match bytes {
                b"\x03" => false,
                _ => self.draft || !leaves_prompt_as_it_is(bytes),
            };
        }
    }

    /// The answer to "does it continue when the limit resets?", when it is a question at all.
    pub fn continue_state(&self, by_default: bool) -> Option<bool> {
        let limit = self.limit.as_ref()?;
        let offered = self.status == AgentStatus::RateLimited
            && LimitWait {
                interrupted: true,
                ..limit.clone()
            }
            .may_continue();
        offered.then(|| self.wants_to_continue(by_default))
    }

    pub fn choose_to_continue(&mut self, on: bool) {
        if let Some(limit) = &mut self.limit {
            limit.interrupted |= on;
            self.continue_choice = Some(on);
        }
    }

    /// The time shown for the session: an agent's is how long it has been in its status, a
    /// shell's is how long ago it last printed.
    pub fn elapsed_secs(&self) -> f64 {
        if self.agent.is_ai_agent() {
            self.status_age.secs(SystemTime::now())
        } else {
            self.last_activity.elapsed().as_secs_f64()
        }
    }

    /// Keeps track of the chat the agent has open. Codex does not say which process wrote a
    /// rollout, so with several of them in one folder (`shared`) nothing new is assumed.
    fn refresh_chat(&mut self, now: Instant, homes: &AgentHomes, shared: bool) {
        if !self.agent.is_ai_agent() {
            // While a restored agent starts, its shell is all there is to see.
            if now.saturating_duration_since(self.created_at) > AGENT_START_GRACE {
                self.chat = None;
            }
            return;
        }
        let due = self
            .last_chat_check
            .is_none_or(|at| now.saturating_duration_since(at) >= CHAT_CHECK_EVERY);
        if !due {
            return;
        }
        self.last_chat_check = Some(now);
        let known = self
            .chat
            .take()
            .filter(|(agent, _)| *agent == self.agent)
            .map(|(_, id)| id);
        let reported = self.pane.reported_chat();
        let found = if self.agent == AgentKind::Codex && shared {
            known
        } else {
            find_chat(
                homes,
                &AgentProcess {
                    agent: self.agent,
                    pids: &self.pane.process_ids(),
                    command_line: &self.pane.live_process_info().command_line,
                    cwd: &self.cwd,
                    since: self.agent_since,
                    reported: reported.as_deref(),
                    known: known.as_deref(),
                },
            )
        };
        self.chat = found.map(|id| (self.agent, id));
    }
}

/// What to run in a restored pane; nothing for a shell.
fn restore_command(
    agent: AgentKind,
    chat: Option<&str>,
    cwd: &Path,
    homes: &AgentHomes,
) -> Option<String> {
    let resumable = chat
        .filter(|id| agent != AgentKind::Claude || claude_has_transcript(homes, cwd, id))
        .and_then(|id| resume_command(agent, id));
    match (resumable, agent) {
        (Some(command), _) => Some(command),
        // Its own list of the chats of this folder, instead of guessing one.
        (None, AgentKind::Codex) => Some("codex resume".to_owned()),
        (None, _) => agent.launch_command().map(str::to_owned),
    }
}

/// Escape, moving the cursor sideways, scrolling, the mouse and focus changes.
fn leaves_prompt_as_it_is(bytes: &[u8]) -> bool {
    const KEYS: [&[u8]; 9] = [
        b"\x1b", b"\x1b[C", b"\x1b[D", b"\x1bOC", b"\x1bOD", b"\x1b[I", b"\x1b[O", b"\x1b[5~",
        b"\x1b[6~",
    ];
    KEYS.contains(&bytes) || bytes.starts_with(b"\x1b[<") || bytes.starts_with(b"\x1b[M")
}

/// How often the open chat of an agent is looked up.
const CHAT_CHECK_EVERY: Duration = Duration::from_secs(5);
/// How long a restored agent may take to replace the shell that starts it.
const AGENT_START_GRACE: Duration = Duration::from_secs(20);
/// Time between the last sign of work and the notice that ended the turn.
const TURN_END_GRACE: Duration = Duration::from_secs(15);
/// What an interrupted agent is told once its limit resets.
const CONTINUE_PROMPT: &str = "continue";
/// Codex takes an Enter that comes right after the text for part of a paste.
const CONTINUE_ENTER_DELAY: Duration = Duration::from_millis(400);

/// How many times something was closed that can be reopened.
const MAX_CLOSED: usize = 20;

pub struct SessionGroup {
    pub project: String,
    pub pane_ids: Vec<String>,
}

pub struct Workspace {
    pub sessions: Vec<SessionMeta>,
    pub tabs: Vec<Tab>,
    pub active_tab: usize,
    space_last_tab: HashMap<String, String>,
    /// Project each Space held on the last regroup; see `regroup_space_ids`.
    space_projects: HashMap<String, String>,
    pub sidebar_visible: bool,
    pub sidebar_width: f32,
    pub filter: SessionFilter,
    pub search_query: String,
    pub search_focused: bool,
    pub archived_expanded: bool,
    pub sidebar_scroll: f32,
    git_cache: GitStatsCache,
    /// Whether interrupted agents go on by themselves when their limit resets.
    pub continue_after_limit: bool,
    /// Silence after which an agent at work is said to show no progress.
    pub stall_after: Option<Duration>,
    /// The tabs of each thing the user closed, the last one at the end.
    pub closed: Vec<Vec<ClosedTab>>,
    next_id: u64,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl Workspace {
    pub fn new(wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        Self {
            sessions: Vec::new(),
            tabs: Vec::new(),
            active_tab: 0,
            space_last_tab: HashMap::new(),
            space_projects: HashMap::new(),
            sidebar_visible: true,
            sidebar_width: 260.0,
            filter: SessionFilter::All,
            search_query: String::new(),
            search_focused: false,
            archived_expanded: false,
            sidebar_scroll: 0.0,
            git_cache: GitStatsCache::new(Some(Arc::clone(&wake))),
            continue_after_limit: false,
            stall_after: Some(Duration::from_secs(8 * 60)),
            closed: Vec::new(),
            next_id: 1,
            wake,
        }
    }

    fn alloc_id(&mut self, prefix: &str) -> String {
        let id = self.next_id;
        self.next_id += 1;
        format!("{prefix}-{id}")
    }

    pub fn spawn_tab(
        &mut self,
        cwd: PathBuf,
        agent_override: Option<AgentKind>,
        cols: usize,
        rows: usize,
    ) -> Result<String, String> {
        let current_space = self.active_tab().map(|t| t.space_id.clone());
        self.spawn_tab_in_space(current_space, cwd, agent_override, cols, rows)
    }

    /// Opens a tab that runs `setup` before its prompt.
    pub fn spawn_tab_with_setup(
        &mut self,
        cwd: PathBuf,
        setup: &TabSetup,
        cols: usize,
        rows: usize,
    ) -> Result<String, String> {
        let wake = Arc::clone(&self.wake);
        let pane = TerminalPane::spawn_with_setup(cwd.clone(), setup, cols, rows, wake)?;
        let space = self.active_tab().map(|t| t.space_id.clone());
        Ok(self.add_tab(space, cwd, None, Arc::new(pane)))
    }

    /// Creates a brand-new Space (Project workspace) with a fresh tab inside it — no Finder popup.
    pub fn spawn_new_space(
        &mut self,
        cwd: PathBuf,
        agent_override: Option<AgentKind>,
        cols: usize,
        rows: usize,
    ) -> Result<String, String> {
        let space_id = self.alloc_id("space");
        self.spawn_tab_in_space(Some(space_id), cwd, agent_override, cols, rows)
    }

    pub fn spawn_tab_in_space(
        &mut self,
        space_id: Option<String>,
        cwd: PathBuf,
        agent_override: Option<AgentKind>,
        cols: usize,
        rows: usize,
    ) -> Result<String, String> {
        let cmd = agent_override.and_then(|a| a.launch_command());
        let pane = Arc::new(TerminalPane::spawn(
            cwd.clone(),
            cmd,
            cols,
            rows,
            Arc::clone(&self.wake),
        )?);
        Ok(self.add_tab(space_id, cwd, agent_override, pane))
    }

    /// Opens an agent with a command of its own, and leaves the user where they are.
    pub fn spawn_agent_behind(
        &mut self,
        cwd: PathBuf,
        agent: AgentKind,
        command: &str,
        (cols, rows): (usize, usize),
    ) -> Result<String, String> {
        let wake = Arc::clone(&self.wake);
        let pane = TerminalPane::spawn(cwd.clone(), Some(command), cols, rows, wake)?;
        let before = self.active_tab().map(|t| t.id.clone());
        let id = self.add_tab(None, cwd, Some(agent), Arc::new(pane));
        if let Some(at) = before.and_then(|id| self.tabs.iter().position(|t| t.id == id)) {
            self.active_tab = at;
        }
        Ok(id)
    }

    /// Adds a tab with one pane and selects it. Returns the id of the pane.
    fn add_tab(
        &mut self,
        space_id: Option<String>,
        cwd: PathBuf,
        agent_override: Option<AgentKind>,
        pane: Arc<TerminalPane>,
    ) -> String {
        let pane_id = self.alloc_id("pane");
        let tab_id = self.alloc_id("tab");
        let space_id = space_id.unwrap_or_else(|| self.alloc_id("space"));
        self.add_session(&pane_id, &tab_id, cwd, agent_override, pane);

        self.space_last_tab.insert(space_id.clone(), tab_id.clone());
        self.tabs.push(Tab {
            id: tab_id,
            space_id,
            root: SplitNode::Leaf(pane_id.clone()),
            focused_pane: pane_id.clone(),
            zoomed: false,
        });
        self.active_tab = self.tabs.len() - 1;
        pane_id
    }

    fn add_session(
        &mut self,
        pane_id: &str,
        tab_id: &str,
        cwd: PathBuf,
        agent_override: Option<AgentKind>,
        pane: Arc<TerminalPane>,
    ) {
        let agent = agent_override.unwrap_or(AgentKind::Shell);
        let project = resolve_project_name(&cwd);
        // Always preserve the project/session name; the SVG icon identifies the active agent
        let title = project.clone();
        let now = Instant::now();
        let initial_change = now.checked_sub(Duration::from_secs(10)).unwrap_or(now);
        let git = self.git_cache.get_for_cwd(&cwd, now, true);

        self.sessions.push(SessionMeta {
            pane_id: pane_id.to_owned(),
            tab_id: tab_id.to_owned(),
            title,
            project,
            cwd,
            agent,
            status: AgentStatus::Idle,
            status_age: StatusAge::new(agent, AgentStatus::Idle, SystemTime::now()),
            status_detail: if agent.is_ai_agent() {
                "Starting...".to_string()
            } else {
                "zsh".to_string()
            },
            turn_tokens: None,
            background_tasks: 0,
            background_detail: String::new(),
            prompt: None,
            last_os_bg_procs: 0,
            created_at: now,
            last_activity: now,
            last_screen_hash: 0,
            last_screen_change: initial_change,
            last_user_typing: None,
            draft: false,
            health: None,
            progress: Progress::default(),
            recorded: None,
            agrees: None,
            told: None,
            last_inspected_gen: 0,
            last_osc7_gen: 0,
            last_proc_check: now - Duration::from_secs(10),
            cached_screen_text: String::new(),
            archived: false,
            agent_since: SystemTime::now(),
            chat: None,
            last_chat_check: None,
            limit: None,
            continue_choice: None,
            last_working: None,
            last_continued: None,
            git_branch: git.branch,
            git_added: git.added,
            git_deleted: git.deleted,
            rss_bytes: 0,
            cpu_percent: 0.0,
            last_cpu_ns: 0,
            last_res_sample: now - Duration::from_secs(10),
            pane,
        });
    }

    /// What is needed to bring this workspace back.
    pub fn saved(&self) -> SavedWorkspace {
        let tabs = self.tabs.iter().map(|t| SavedTab {
            id: t.id.clone(),
            space_id: t.space_id.clone(),
            root: t.root.clone(),
            focused_pane: t.focused_pane.clone(),
            zoomed: t.zoomed,
        });
        let sessions = self.sessions.iter().map(|s| SavedSession {
            pane_id: s.pane_id.clone(),
            tab_id: s.tab_id.clone(),
            title: s.title.clone(),
            cwd: s.cwd.clone(),
            // An agent that is still starting looks like the shell that launches it.
            agent: s.chat.as_ref().map_or(s.agent, |(agent, _)| *agent),
            chat: s.chat.as_ref().map(|(_, id)| id.clone()),
            archived: s.archived,
        });
        SavedWorkspace::new(
            self.active_tab,
            tabs.collect(),
            sessions.collect(),
            &self.space_projects,
        )
    }

    /// Opens the saved tabs again, each agent in the chat it had. A pane whose folder is gone
    /// opens in the home folder, without its chat.
    pub fn restore(&mut self, saved: SavedWorkspace, homes: &AgentHomes) {
        let used = saved
            .tabs
            .iter()
            .flat_map(|t| [&t.id, &t.space_id])
            .chain(saved.sessions.iter().map(|s| &s.pane_id));
        self.skip_ids(used);
        self.space_projects = saved.space_projects.into_iter().collect();
        self.tabs = saved
            .tabs
            .into_iter()
            .map(|t| Tab {
                id: t.id,
                space_id: t.space_id,
                root: t.root,
                focused_pane: t.focused_pane,
                zoomed: t.zoomed,
            })
            .collect();
        self.active_tab = saved.active_tab.min(self.tabs.len().saturating_sub(1));

        for s in saved.sessions {
            let pane_id = s.pane_id.clone();
            if let Err(err) = self.open_saved(s, homes) {
                tracing::warn!("could not bring back a pane: {err}");
                self.close_pane(&pane_id);
            }
        }
    }

    /// New ids will not repeat these.
    fn skip_ids<'a>(&mut self, used: impl Iterator<Item = &'a String>) {
        let last = used
            .filter_map(|id| id.rsplit('-').next()?.parse::<u64>().ok())
            .max()
            .unwrap_or(0);
        self.next_id = self.next_id.max(last.saturating_add(1));
    }

    /// Starts the program of a saved pane, whose tab is there already.
    fn open_saved(&mut self, s: SavedSession, homes: &AgentHomes) -> Result<(), String> {
        let folder_exists = s.cwd.is_dir();
        let cwd = if folder_exists {
            s.cwd
        } else {
            crate::home_dir()
        };
        let command = folder_exists
            .then(|| restore_command(s.agent, s.chat.as_deref(), &cwd, homes))
            .flatten();
        let wake = Arc::clone(&self.wake);
        let pane = TerminalPane::spawn(cwd.clone(), command.as_deref(), 120, 36, wake)?;
        let agent = command.is_some().then_some(s.agent);
        self.add_session(&s.pane_id, &s.tab_id, cwd, agent, Arc::new(pane));
        if let Some(session) = self.sessions.last_mut() {
            session.archived = s.archived;
            if folder_exists {
                session.title = s.title;
                session.chat = s.chat.map(|id| (s.agent, id));
            }
        }
        Ok(())
    }

    /// Call it before the user's request to close `panes` is carried out.
    pub fn remember_closing(&mut self, panes: &[String]) {
        let saved = self.saved();
        let closed: Vec<ClosedTab> = saved
            .tabs
            .into_iter()
            .enumerate()
            .filter_map(|(at, tab)| {
                let mut sessions = saved.sessions.clone();
                sessions.retain(|s| s.tab_id == tab.id && panes.contains(&s.pane_id));
                (!sessions.is_empty()).then_some(ClosedTab { at, tab, sessions })
            })
            .collect();
        if closed.is_empty() {
            return;
        }
        self.closed.push(closed);
        if self.closed.len() > MAX_CLOSED {
            self.closed.remove(0);
        }
    }

    /// Takes what an earlier daemon remembered.
    pub fn set_closed(&mut self, closed: Vec<Vec<ClosedTab>>) {
        let tabs = closed.iter().flatten();
        self.skip_ids(tabs.flat_map(|c| {
            let panes = c.sessions.iter().map(|s| &s.pane_id);
            [&c.tab.id, &c.tab.space_id].into_iter().chain(panes)
        }));
        self.closed = closed;
    }

    /// Opens again what the user closed last, each agent in the chat it had. Returns whether
    /// there was something to open.
    pub fn reopen_closed(&mut self, homes: &AgentHomes) -> bool {
        while let Some(tabs) = self.closed.pop() {
            let mut opened = false;
            for tab in tabs {
                opened |= self.reopen_tab(tab, homes);
            }
            if opened {
                return true;
            }
        }
        false
    }

    fn reopen_tab(&mut self, closed: ClosedTab, homes: &AgentHomes) -> bool {
        let ClosedTab {
            at,
            mut tab,
            mut sessions,
        } = closed;
        let was_closed = |id: &String| sessions.iter().any(|s| s.pane_id == *id);
        let mut others = tab.root.pane_ids();
        others.retain(|id| !was_closed(id));
        others.sort();
        // One side of a split goes back to its place, unless the rest of the tab changed.
        let place = self.tabs.iter().position(|t| {
            let mut panes = t.root.pane_ids();
            panes.sort();
            t.id == tab.id && panes == others
        });
        // The folder of a removed worktree does not come back.
        sessions.retain(|s| s.cwd.is_dir());
        if sessions.is_empty() {
            return false;
        }
        for id in tab.root.pane_ids() {
            let stays = place.is_some() && others.contains(&id);
            if !stays && !sessions.iter().any(|s| s.pane_id == id) {
                tab.root.remove_leaf(&id);
            }
        }
        if place.is_none() {
            let id = self.alloc_id("tab");
            self.rename_closed(&tab.id, &id);
            tab.id = id;
        }
        let mut opened = Vec::new();
        for mut s in sessions {
            // What is kept about a pane must not pass to another one, so it gets a new id.
            let old = std::mem::replace(&mut s.pane_id, self.alloc_id("pane"));
            let new = s.pane_id.clone();
            s.tab_id = tab.id.clone();
            if let Err(err) = self.open_saved(s, homes) {
                tracing::warn!("could not reopen a pane: {err}");
                tab.root.remove_leaf(&old);
                continue;
            }
            tab.root.rename_leaf(&old, &new);
            self.rename_closed(&old, &new);
            if tab.focused_pane == old {
                tab.focused_pane = new.clone();
            }
            opened.push(new);
        }
        let Some(first) = opened.first() else {
            return false;
        };
        if !opened.contains(&tab.focused_pane) {
            tab.focused_pane = first.clone();
        }
        let tab = Tab {
            id: tab.id,
            space_id: tab.space_id,
            zoomed: tab.zoomed && place.is_none(),
            root: tab.root,
            focused_pane: tab.focused_pane,
        };
        self.active_tab = match place {
            Some(at) => {
                // The project may have moved to another space meanwhile.
                let space_id = std::mem::take(&mut self.tabs[at].space_id);
                self.tabs[at] = Tab { space_id, ..tab };
                at
            }
            None => {
                let at = at.min(self.tabs.len());
                self.tabs.insert(at, tab);
                at
            }
        };
        let tab = &self.tabs[self.active_tab];
        self.space_last_tab
            .insert(tab.space_id.clone(), tab.id.clone());
        true
    }

    /// What was closed earlier refers to a reopened pane or tab by its new id.
    fn rename_closed(&mut self, from: &str, to: &str) {
        for closed in self.closed.iter_mut().flatten() {
            closed.tab.root.rename_leaf(from, to);
            for id in [&mut closed.tab.id, &mut closed.tab.focused_pane] {
                if id == from {
                    *id = to.to_owned();
                }
            }
            for s in &mut closed.sessions {
                if s.tab_id == from {
                    s.tab_id = to.to_owned();
                }
            }
        }
    }

    pub fn split_focused(
        &mut self,
        direction: SplitDirection,
        agent_override: Option<AgentKind>,
        cols: usize,
        rows: usize,
    ) -> Result<String, String> {
        let Some(tab) = self.tabs.get(self.active_tab) else {
            let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
            return self.spawn_tab(cwd, agent_override, cols, rows);
        };
        let target_pane = tab.focused_pane.clone();
        let tab_id = tab.id.clone();
        let cwd = self
            .session(&target_pane)
            .map(|s| s.cwd.clone())
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/")));

        let pane_id = self.alloc_id("pane");
        let cmd = agent_override.and_then(|a| a.launch_command());
        let pane = Arc::new(TerminalPane::spawn(
            cwd.clone(),
            cmd,
            cols,
            rows,
            Arc::clone(&self.wake),
        )?);

        self.add_session(&pane_id, &tab_id, cwd, agent_override, pane);

        if let Some(tab) = self.tabs.get_mut(self.active_tab) {
            tab.zoomed = false;
            tab.root
                .split_leaf(&target_pane, pane_id.clone(), direction);
            tab.focused_pane = pane_id.clone();
        }
        Ok(pane_id)
    }

    /// Panes whose shell/child process has exited and that are still listed.
    pub fn exited_pane_ids(&self) -> Vec<String> {
        self.sessions
            .iter()
            .filter(|s| !s.pane.is_alive())
            .map(|s| s.pane_id.clone())
            .collect()
    }

    /// All pane IDs across every tab belonging to `space_id` (active and archived).
    pub fn pane_ids_for_space(&self, space_id: &str) -> Vec<String> {
        let mut out = Vec::new();
        for tab in &self.tabs {
            if tab.space_id == space_id {
                out.extend(tab.root.pane_ids());
            }
        }
        out
    }

    /// Representative working directory of `space_id`, if any tab in that space still exists.
    pub fn space_cwd(&self, space_id: &str) -> Option<PathBuf> {
        for tab in &self.tabs {
            if tab.space_id == space_id
                && let Some(s) = self.session(&tab.focused_pane)
            {
                return Some(s.cwd.clone());
            }
        }
        None
    }

    pub fn close_pane(&mut self, pane_id: &str) -> bool {
        self.sessions.retain(|s| s.pane_id != pane_id);
        let active_cwds: std::collections::HashSet<PathBuf> =
            self.sessions.iter().map(|s| s.cwd.clone()).collect();
        self.git_cache.retain_cwds(&active_cwds);

        let mut remove_tab_idx = None;
        for (idx, tab) in self.tabs.iter_mut().enumerate() {
            match tab.root.remove_leaf(pane_id) {
                RemoveResult::RemovedSelf => {
                    remove_tab_idx = Some(idx);
                    break;
                }
                RemoveResult::RemovedDescendant => {
                    if tab.focused_pane == pane_id {
                        tab.focused_pane = tab.root.first_leaf();
                    }
                    if tab.root.pane_ids().len() <= 1 {
                        tab.zoomed = false;
                    }
                    break;
                }
                RemoveResult::NotFound => {}
            }
        }

        if let Some(idx) = remove_tab_idx {
            let removed = self.tabs.remove(idx);
            if !self.tabs.is_empty() {
                // Prefer staying inside the same Space when closing one of its tabs
                let same_space_tab = self
                    .tabs
                    .iter()
                    .enumerate()
                    .rev()
                    .find(|(i, t)| t.space_id == removed.space_id && *i < idx)
                    .or_else(|| {
                        self.tabs
                            .iter()
                            .enumerate()
                            .find(|(_, t)| t.space_id == removed.space_id)
                    })
                    .map(|(i, _)| i);
                if let Some(next_in_space) = same_space_tab {
                    self.active_tab = next_in_space;
                } else {
                    self.space_last_tab.remove(&removed.space_id);
                    if self.active_tab >= self.tabs.len() {
                        self.active_tab = self.tabs.len() - 1;
                    }
                }
                if let Some(active) = self.tabs.get(self.active_tab) {
                    self.space_last_tab
                        .insert(active.space_id.clone(), active.id.clone());
                }
            } else {
                self.space_last_tab.clear();
            }
        }

        self.tabs.is_empty()
    }

    pub fn toggle_zoom_focused(&mut self) {
        if let Some(tab) = self.tabs.get_mut(self.active_tab) {
            if tab.root.pane_ids().len() > 1 {
                tab.zoomed = !tab.zoomed;
            } else {
                tab.zoomed = false;
            }
        }
    }

    pub fn equalize_splits(&mut self) {
        if let Some(tab) = self.tabs.get_mut(self.active_tab) {
            tab.root.equalize();
        }
    }

    pub fn set_divider_ratio(&mut self, path: &[bool], ratio: f32) {
        if let Some(tab) = self.tabs.get_mut(self.active_tab) {
            tab.root.set_ratio_at(path, ratio);
        }
    }

    pub fn resize_focused_split(&mut self, dir: NavDirection, step: f32) {
        if let Some(tab) = self.tabs.get_mut(self.active_tab) {
            if !tab.zoomed {
                let target = tab.focused_pane.clone();
                tab.root.adjust_ratio_for_pane(&target, dir, step);
            }
        }
    }

    /// True 2D geometric focus navigation across split panes (`⌘⌥Arrows`).
    pub fn focus_spatial(&mut self, dir: NavDirection, main_rect: Rect) -> Option<String> {
        let tab = self.tabs.get_mut(self.active_tab)?;
        if tab.zoomed {
            return None;
        }
        let (rects, _) = tab.root.layout(main_rect, 1.0);
        if rects.len() <= 1 {
            return None;
        }
        let (_, cur_rect) = rects.iter().find(|(id, _)| id == &tab.focused_pane)?;
        let (cx, cy) = cur_rect.center();

        let mut best: Option<(f32, String)> = None;
        for (id, r) in &rects {
            if id == &tab.focused_pane {
                continue;
            }
            let (tx, ty) = r.center();
            let dx = tx - cx;
            let dy = ty - cy;
            let valid = match dir {
                NavDirection::Left => dx < -4.0,
                NavDirection::Right => dx > 4.0,
                NavDirection::Up => dy < -4.0,
                NavDirection::Down => dy > 4.0,
            };
            if !valid {
                continue;
            }
            // Prefer panes aligned along the primary axis
            let score = match dir {
                NavDirection::Left | NavDirection::Right => dx.abs() + dy.abs() * 2.5,
                NavDirection::Up | NavDirection::Down => dy.abs() + dx.abs() * 2.5,
            };
            if best.as_ref().map(|(s, _)| score < *s).unwrap_or(true) {
                best = Some((score, id.clone()));
            }
        }

        if let Some((_, next_id)) = best {
            tab.focused_pane = next_id.clone();
            return Some(next_id);
        }
        None
    }

    pub fn archive_pane(&mut self, pane_id: &str) {
        if let Some(s) = self.sessions.iter_mut().find(|s| s.pane_id == pane_id) {
            s.archived = !s.archived;
        }
    }

    pub fn active_tab(&self) -> Option<&Tab> {
        self.tabs.get(self.active_tab)
    }

    pub fn focused_pane_id(&self) -> Option<&str> {
        self.active_tab().map(|t| t.focused_pane.as_str())
    }

    pub fn focused_session(&self) -> Option<&SessionMeta> {
        let id = self.focused_pane_id()?;
        self.session(id)
    }

    pub fn session(&self, pane_id: &str) -> Option<&SessionMeta> {
        self.sessions.iter().find(|s| s.pane_id == pane_id)
    }

    pub fn session_mut(&mut self, pane_id: &str) -> Option<&mut SessionMeta> {
        self.sessions.iter_mut().find(|s| s.pane_id == pane_id)
    }

    pub fn focus_pane(&mut self, pane_id: &str) -> bool {
        let mut changed = false;
        if let Some(s) = self.sessions.iter_mut().find(|s| s.pane_id == pane_id) {
            if s.archived {
                s.archived = false;
                changed = true;
            }
        }
        for (idx, tab) in self.tabs.iter_mut().enumerate() {
            if tab.root.pane_ids().iter().any(|id| id == pane_id) {
                if self.active_tab != idx {
                    self.active_tab = idx;
                    changed = true;
                }
                if tab.focused_pane != pane_id {
                    tab.focused_pane = pane_id.to_string();
                    changed = true;
                }
                if changed {
                    let space_id = tab.space_id.clone();
                    let tab_id = tab.id.clone();
                    self.space_last_tab.insert(space_id, tab_id);
                }
                return changed;
            }
        }
        changed
    }

    pub fn select_tab(&mut self, index: usize) -> bool {
        if index < self.tabs.len() && self.active_tab != index {
            self.active_tab = index;
            let space_id = self.tabs[index].space_id.clone();
            let tab_id = self.tabs[index].id.clone();
            self.space_last_tab.insert(space_id, tab_id);
            return true;
        }
        false
    }

    pub fn select_space(&mut self, space_id: &str) -> bool {
        if let Some(last_tid) = self.space_last_tab.get(space_id) {
            if let Some(idx) = self
                .tabs
                .iter()
                .position(|t| t.space_id == space_id && t.id == *last_tid)
            {
                self.select_tab(idx);
                return true;
            }
        }
        if let Some(idx) = self.tabs.iter().position(|t| t.space_id == space_id) {
            self.select_tab(idx);
            return true;
        }
        false
    }

    pub fn select_space_relative(&mut self, delta: isize) -> bool {
        let mut order: Vec<String> = Vec::new();
        for t in &self.tabs {
            if !order.iter().any(|s| s == &t.space_id) {
                order.push(t.space_id.clone());
            }
        }
        if order.len() <= 1 {
            return false;
        }
        let cur_space = self.active_tab().map(|t| t.space_id.as_str()).unwrap_or("");
        let cur_idx = order.iter().position(|s| s == cur_space).unwrap_or(0) as isize;
        let next_idx = (cur_idx + delta).rem_euclid(order.len() as isize) as usize;
        let target = order[next_idx].clone();
        self.select_space(&target)
    }

    pub fn move_tab(&mut self, from: usize, to: usize) {
        let len = self.tabs.len();
        if from >= len || to >= len || from == to {
            return;
        }
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        if self.active_tab == from {
            self.active_tab = to;
        } else if from < self.active_tab && self.active_tab <= to {
            self.active_tab -= 1;
        } else if to <= self.active_tab && self.active_tab < from {
            self.active_tab += 1;
        }
    }

    pub fn move_session(&mut self, pane_id: &str, target_pane_id: &str) {
        if pane_id == target_pane_id {
            return;
        }
        let Some(from) = self.sessions.iter().position(|s| s.pane_id == pane_id) else {
            return;
        };
        let Some(to) = self
            .sessions
            .iter()
            .position(|s| s.pane_id == target_pane_id)
        else {
            return;
        };
        let item = self.sessions.remove(from);
        let insert_idx = to.min(self.sessions.len());
        self.sessions.insert(insert_idx, item);
    }

    pub fn select_tab_relative(&mut self, delta: isize) {
        if self.tabs.len() <= 1 {
            return;
        }
        let next = (self.active_tab as isize + delta).rem_euclid(self.tabs.len() as isize) as usize;
        self.active_tab = next;
    }

    pub fn cycle_focus_in_tab(&mut self, delta: isize) {
        let Some(tab) = self.tabs.get_mut(self.active_tab) else {
            return;
        };
        let ids = tab.root.pane_ids();
        if ids.len() <= 1 {
            return;
        }
        let cur = ids
            .iter()
            .position(|id| id == &tab.focused_pane)
            .unwrap_or(0) as isize;
        let next = (cur + delta).rem_euclid(ids.len() as isize) as usize;
        tab.focused_pane = ids[next].clone();
    }

    /// Jumps to the next/previous AI agent session (`⌘⌥J` / `⌘⌥K`).
    pub fn focus_next_agent(&mut self, delta: isize) -> Option<String> {
        let agent_ids: Vec<String> = self
            .sessions
            .iter()
            .filter(|s| !s.archived && s.agent.is_ai_agent())
            .map(|s| s.pane_id.clone())
            .collect();
        if agent_ids.is_empty() {
            return None;
        }
        let cur_id = self.focused_pane_id().unwrap_or("");
        let idx = agent_ids
            .iter()
            .position(|id| id == cur_id)
            .map(|i| (i as isize + delta).rem_euclid(agent_ids.len() as isize) as usize)
            .unwrap_or(0);
        let target = agent_ids[idx].clone();
        self.focus_pane(&target);
        Some(target)
    }

    /// Jumps directly to the next waiting/blocked/rate-limited agent (`⇧⌘A`).
    pub fn focus_next_waiting_agent(&mut self) -> Option<String> {
        let cur_id = self.focused_pane_id().unwrap_or("").to_string();
        let waiting: Vec<String> = self
            .sessions
            .iter()
            .filter(|s| !s.archived && s.status.is_waiting())
            .map(|s| s.pane_id.clone())
            .collect();
        if waiting.is_empty() {
            return None;
        }
        let target = waiting
            .iter()
            .find(|id| **id != cur_id)
            .cloned()
            .unwrap_or_else(|| waiting[0].clone());
        self.focus_pane(&target);
        Some(target)
    }

    pub fn counts(&self) -> (usize, usize, usize, usize) {
        let mut all = 0;
        let mut waiting = 0;
        let mut working = 0;
        let mut archived = 0;
        for s in &self.sessions {
            if s.archived {
                archived += 1;
                continue;
            }
            all += 1;
            if s.status.is_waiting() {
                waiting += 1;
            }
            if s.status.is_working() {
                working += 1;
            }
        }
        (all, waiting, working, archived)
    }

    pub fn grouped_sessions(&self) -> Vec<SessionGroup> {
        let query = self.search_query.trim().to_ascii_lowercase();
        let mut groups: BTreeMap<String, Vec<String>> = BTreeMap::new();

        for s in &self.sessions {
            if s.archived != self.archived_expanded {
                continue;
            }
            if !self.archived_expanded {
                match self.filter {
                    SessionFilter::All => {}
                    SessionFilter::Waiting if !s.status.is_waiting() => continue,
                    SessionFilter::Working if !s.status.is_working() => continue,
                    _ => {}
                }
            }
            if !query.is_empty() {
                let hay = format!(
                    "{} {} {} {}",
                    s.project,
                    s.title,
                    s.agent.display_name(),
                    s.status_detail
                )
                .to_ascii_lowercase();
                if !hay.contains(&query) {
                    continue;
                }
            }
            groups
                .entry(s.project.clone())
                .or_default()
                .push(s.pane_id.clone());
        }

        groups
            .into_iter()
            .map(|(project, pane_ids)| SessionGroup { project, pane_ids })
            .collect()
    }

    /// Returns true if any non-archived session is actively working or had recent output/screen changes.
    pub fn has_active_work(&self) -> bool {
        let now = Instant::now();
        let settle = Duration::from_secs(4);
        self.sessions.iter().any(|s| {
            !s.archived
                && (s.status == AgentStatus::Working
                    || s.background_tasks > 0
                    || s.pane.dirty_gen() != s.last_inspected_gen
                    || now.saturating_duration_since(s.last_screen_change) <= settle
                    || s.pane.is_recently_active(settle))
        })
    }

    /// Copies the latest in-memory Git stats computed by the background FSEvents worker
    /// into every session without spawning any subprocesses or hitting disk.
    pub fn sync_cached_git_stats(&mut self) -> bool {
        let mut changed = false;
        for s in &mut self.sessions {
            if let Some(git) = self.git_cache.peek_for_cwd(&s.cwd) {
                if s.git_branch != git.branch
                    || s.git_added != git.added
                    || s.git_deleted != git.deleted
                {
                    s.git_branch = git.branch;
                    s.git_added = git.added;
                    s.git_deleted = git.deleted;
                    changed = true;
                }
            }
        }
        changed
    }

    /// Scans all sessions using LIVE macOS PTY process inspection + CWD + Git stats + screen state.
    /// Skips screen extraction and process syscalls on completely idle tabs (O(active) scaling!).
    pub fn refresh_agent_states(&mut self, sample_resources: bool) -> Vec<PaneAgentSnapshot> {
        let mut snapshots = Vec::with_capacity(self.sessions.len());
        let active_window = Duration::from_millis(1800);
        let now = Instant::now();

        for s in &mut self.sessions {
            let cur_gen = s.pane.dirty_gen();
            let gen_changed = cur_gen != s.last_inspected_gen;
            let settling = s.status == AgentStatus::Working
                || now.saturating_duration_since(s.last_screen_change) <= Duration::from_secs(4);
            // Throttle OS process-tree inspection: fast (500ms) only when a Shell tab just produced
            // output (to catch launching `agy`/`claude` fast); 1.5s while an AI agent streams; 2s idle.
            let proc_interval = if !s.agent.is_ai_agent() && gen_changed {
                Duration::from_millis(500)
            } else if gen_changed || settling {
                Duration::from_millis(1500)
            } else {
                Duration::from_secs(2)
            };
            let proc_due = now.saturating_duration_since(s.last_proc_check) >= proc_interval;
            // Its CPU also tells whether an agent that works is getting anywhere.
            let res_due = (sample_resources || s.status == AgentStatus::Working)
                && now.saturating_duration_since(s.last_res_sample) >= Duration::from_secs(2);

            // Fast path: completely idle tab whose PTY hasn't changed and process check isn't due.
            if !gen_changed && !settling && !proc_due && !res_due {
                snapshots.push(PaneAgentSnapshot {
                    pane_id: s.pane_id.clone(),
                    agent: s.agent,
                    status: s.status,
                    project: s.project.clone(),
                    screen_text: s.cached_screen_text.clone(),
                    title: s.title.clone(),
                    git_branch: s.git_branch.clone(),
                    background_detail: s.background_detail.clone(),
                    health: s.health,
                });
                continue;
            }

            let proc_info_opt = if proc_due {
                let (info, usage_opt) = s.pane.live_process_and_usage(res_due);
                s.last_proc_check = now;
                if let Some(usage) = usage_opt {
                    let elapsed_secs = now
                        .saturating_duration_since(s.last_res_sample)
                        .as_secs_f64();
                    s.cpu_percent = if s.last_cpu_ns > 0 {
                        compute_cpu_percent(s.last_cpu_ns, usage.cpu_time_ns, elapsed_secs)
                    } else {
                        0.0
                    };
                    s.rss_bytes = usage.rss_bytes;
                    s.last_cpu_ns = usage.cpu_time_ns;
                    s.last_res_sample = now;
                }
                Some(info)
            } else {
                if res_due {
                    let usage = s.pane.live_resource_usage();
                    let elapsed_secs = now
                        .saturating_duration_since(s.last_res_sample)
                        .as_secs_f64();
                    s.cpu_percent = if s.last_cpu_ns > 0 {
                        compute_cpu_percent(s.last_cpu_ns, usage.cpu_time_ns, elapsed_secs)
                    } else {
                        0.0
                    };
                    s.rss_bytes = usage.rss_bytes;
                    s.last_cpu_ns = usage.cpu_time_ns;
                    s.last_res_sample = now;
                }
                None
            };

            // Apply immediate OSC 7 CWD updates from shell integration before waiting on the
            // slower OS process-tree poll. Only existing directories are accepted.
            let mut applied_osc7 = false;
            let (osc7_path, osc7_gen) = s.pane.osc7_cwd();
            if osc7_gen != s.last_osc7_gen {
                s.last_osc7_gen = osc7_gen;
                if let Some(new_cwd) = osc7_path
                    && new_cwd.is_dir()
                {
                    applied_osc7 = true;
                    if new_cwd != s.cwd {
                        let old_project = s.project.clone();
                        s.cwd = new_cwd;
                        s.project = resolve_project_name(&s.cwd);
                        if s.title == old_project || s.title.is_empty() {
                            s.title = s.project.clone();
                        }
                    }
                }
            }

            if let Some(ref proc_info) = proc_info_opt {
                s.last_os_bg_procs = proc_info.background_processes;
                if !applied_osc7
                    && let Some(ref live_cwd) = proc_info.cwd
                    && live_cwd != &s.cwd
                {
                    let old_project = s.project.clone();
                    s.cwd = live_cwd.clone();
                    s.project = resolve_project_name(&s.cwd);
                    if s.title == old_project || s.title.is_empty() {
                        s.title = s.project.clone();
                    }
                }

                // Non-blocking Git cache lookup (~5us `.git/HEAD` + async background diff worker)
                let git = self.git_cache.get_for_cwd(&s.cwd, now, sample_resources);
                s.git_branch = git.branch;
                s.git_added = git.added;
                s.git_deleted = git.deleted;
            } else if applied_osc7 {
                // Keep git branch/stats immediately in sync when OSC 7 detects a directory change.
                let git = self.git_cache.get_for_cwd(&s.cwd, now, false);
                s.git_branch = git.branch;
                s.git_added = git.added;
                s.git_deleted = git.deleted;
            }

            if gen_changed || s.cached_screen_text.is_empty() {
                s.cached_screen_text = s.pane.extract_screen_text();
                s.last_inspected_gen = cur_gen;
            }
            let screen = &s.cached_screen_text;
            let raw_title = s.pane.title();
            let previous_agent = s.agent;

            if let Some(ref proc_info) = proc_info_opt {
                let mut combined_parts = Vec::with_capacity(3);
                if !proc_info.process_name.is_empty() {
                    combined_parts.push(proc_info.process_name.as_str());
                }
                if !proc_info.command_line.is_empty() {
                    combined_parts.push(proc_info.command_line.as_str());
                }
                let cmd_hint = s.pane.command_hint();
                if !cmd_hint.is_empty() {
                    combined_parts.push(cmd_hint);
                }
                let combined_cmd = combined_parts.join(" | ");

                // Detect live foreground agent (instant on macOS via libproc/sysctl!).
                // Trust the live OS foreground process first: if the user exited an inline AI CLI
                // back to zsh/bash/fish, revert to Shell immediately instead of letting stale banner
                // text on screen keep the tab stuck as an AI agent!
                let proc_is_shell = matches!(
                    proc_info.process_name.as_str(),
                    "zsh" | "-zsh" | "bash" | "-bash" | "fish" | "sh" | "dash" | "-dash"
                );
                let proc_cmd_agent = detect_agent_kind(&proc_info.command_line, "", "");

                if proc_cmd_agent.is_ai_agent() {
                    s.agent = proc_cmd_agent;
                } else if proc_is_shell {
                    s.agent = AgentKind::Shell;
                    s.pane.restore_ai_overlay_if_at_shell();
                } else {
                    let live_proc_agent =
                        detect_agent_kind(&proc_info.command_line, &raw_title, screen);
                    if live_proc_agent.is_ai_agent() {
                        s.agent = live_proc_agent;
                    } else {
                        let fallback = detect_agent_kind(&combined_cmd, &raw_title, screen);
                        if fallback.is_ai_agent() {
                            s.agent = fallback;
                        }
                    }
                }
            }

            // Track actual visible screen-text changes (ignoring cursor-blink / identical TUI redraws!)
            if gen_changed || s.last_screen_hash == 0 {
                let mut hasher = DefaultHasher::new();
                screen.hash(&mut hasher);
                let screen_hash = hasher.finish();
                if s.last_screen_hash == 0 {
                    s.last_screen_hash = screen_hash;
                } else if screen_hash != s.last_screen_hash {
                    s.last_screen_hash = screen_hash;
                    s.last_screen_change = now;
                    s.last_activity = now;
                }
            }

            let recently_active = if s.agent.is_ai_agent() {
                let user_just_typed = s.last_user_typing.is_some_and(|t| {
                    now.saturating_duration_since(t) <= Duration::from_millis(2200)
                });
                if user_just_typed && s.status != AgentStatus::Working {
                    false
                } else {
                    now.saturating_duration_since(s.last_screen_change) <= active_window
                }
            } else {
                let pty_active = s.pane.is_recently_active(active_window);
                if pty_active {
                    s.last_activity = s.pane.last_output_instant();
                }
                pty_active
            };

            if s.agent != previous_agent {
                s.agent_since = SystemTime::now();
                s.last_chat_check = None;
            }
            // An agent's own report beats what its screen suggests.
            let reported = if s.agent.is_ai_agent() {
                s.pane.program_status()
            } else {
                // Only when it leaves: a new agent may report before it is recognized.
                if previous_agent.is_ai_agent() {
                    s.pane.clear_program_status();
                }
                None
            };
            let on_screen = infer_agent_status(s.agent, screen, recently_active, s.status);
            let dialog = rulo_agents::shows_dialog(s.agent, screen);
            let mut new_status = resolve_agent_status(reported.as_ref(), on_screen, dialog);
            // Its protocol has no word for a limit, so that is no disagreement.
            s.agrees = reported.as_ref().map(|r| {
                let word = resolve_agent_status(Some(r), AgentStatus::Idle, false);
                word == new_status || new_status == AgentStatus::RateLimited
            });
            s.told = reported
                .as_ref()
                .map(|r| format!("{:?}", r.state).to_ascii_lowercase());
            s.observe_limit(new_status);
            let screen = &s.cached_screen_text;
            let wall_now = SystemTime::now();
            let continues = s.continues(self.continue_after_limit);
            // The notice stays on screen, but the agent takes prompts again.
            if new_status == AgentStatus::RateLimited
                && !continues
                && s.limit.as_ref().is_some_and(|l| l.is_over(wall_now))
            {
                new_status = AgentStatus::Idle;
            }
            s.status = new_status;
            s.status_age.observe(s.agent, new_status, SystemTime::now());
            s.status_detail = extract_live_status_line(s.agent, new_status, screen);
            if s.status_detail == GENERIC_BLOCKED_DETAIL
                && let Some(wants) = reported.as_ref().and_then(|r| r.waiting_for())
            {
                s.status_detail = wants;
            }
            if new_status == AgentStatus::RateLimited
                && let Some(limit) = &s.limit
            {
                let at = limit_wait::clock(limit.resets_at, wall_now);
                s.status_detail = if continues {
                    format!("Continues at {at}")
                } else if s.wants_to_continue(self.continue_after_limit) {
                    format!("Limit resets {at}, unsent text stops continuing")
                } else {
                    format!("Limit resets {at}")
                };
            }
            s.turn_tokens = (new_status == AgentStatus::Working)
                .then(|| extract_turn_tokens(s.agent, screen))
                .flatten();
            s.health = if new_status == AgentStatus::Working && s.agent.is_ai_agent() {
                let signs = Signs {
                    screen,
                    tokens: s.turn_tokens.as_deref(),
                    cpu_percent: s.cpu_percent,
                    command: s.last_os_bg_procs > 0,
                    changes: (s.git_added, s.git_deleted),
                    recorded: s.recorded,
                };
                Some(s.progress.assess(&signs, self.stall_after, now))
            } else {
                s.progress.reset();
                None
            };
            if let Some(notice) = s.health.and_then(|h| h.notice()) {
                s.status_detail = notice;
            }
            let bg = detect_background_activity(s.agent, screen, s.last_os_bg_procs);
            s.background_tasks = bg.count;
            s.background_detail = bg.detail;
            s.prompt = (new_status == AgentStatus::Blocked)
                .then(|| rulo_agents::pending_prompt(screen))
                .flatten();

            // Preserve the session/project name! Only adopt an OSC title if it's a real
            // descriptive conversation title (NOT a generic shell/agent/user@host string).
            let clean_osc = strip_title_status_prefix(&raw_title);
            let osc_lower = clean_osc.to_ascii_lowercase();
            let osc_is_generic = clean_osc.is_empty()
                // A pane is titled with the command it starts until the agent sets a title.
                || clean_osc == s.pane.command_hint()
                || matches!(
                    osc_lower.as_str(),
                    "zsh"
                        | "bash"
                        | "fish"
                        | "sh"
                        | "agy"
                        | "antigravity"
                        | "claude"
                        | "claude code"
                        | "codex"
                        | "opencode"
                        | "oc"
                        | "gemini"
                )
                || clean_osc.contains('@')
                || clean_osc.starts_with('~')
                || clean_osc.starts_with('/');

            if !osc_is_generic {
                s.title = clean_osc.to_string();
            } else if s.title.is_empty() {
                s.title = s.project.clone();
            }

            snapshots.push(PaneAgentSnapshot {
                pane_id: s.pane_id.clone(),
                agent: s.agent,
                status: s.status,
                project: s.project.clone(),
                screen_text: s.cached_screen_text.clone(),
                title: s.title.clone(),
                git_branch: s.git_branch.clone(),
                background_detail: s.background_detail.clone(),
                health: s.health,
            });
        }
        self.regroup_tabs_by_project();
        let homes = AgentHomes::current();
        let mut codex_in_folder: HashMap<PathBuf, usize> = HashMap::new();
        for s in self.sessions.iter().filter(|s| s.agent == AgentKind::Codex) {
            *codex_in_folder.entry(s.cwd.clone()).or_default() += 1;
        }
        for s in &mut self.sessions {
            let shared = codex_in_folder.get(&s.cwd).is_some_and(|n| *n > 1);
            s.refresh_chat(now, &homes, shared);
        }
        snapshots
    }

    /// Tells each interrupted agent to go on, once, when its limit has reset. Returns their panes.
    pub fn continue_after_limits(&mut self) -> Vec<String> {
        let now = SystemTime::now();
        let by_default = self.continue_after_limit;
        let mut continued = Vec::new();
        for s in &mut self.sessions {
            let due = s.status == AgentStatus::RateLimited
                && s.continues(by_default)
                && s.limit.as_ref().is_some_and(|l| l.is_over(now));
            if !due {
                continue;
            }
            if let Some(limit) = &mut s.limit {
                limit.interrupted = false;
            }
            s.last_continued = Some(Instant::now());
            let writer = s.pane.input();
            writer.send(CONTINUE_PROMPT.as_bytes());
            writer.pause(CONTINUE_ENTER_DELAY);
            writer.send(b"\r");
            continued.push(s.pane_id.clone());
        }
        continued
    }

    /// Moves tabs whose project changed (a `cd` into another repo, or a tab opened on another
    /// folder) into that project's Space, so each sidebar project only lists its own tabs.
    fn regroup_tabs_by_project(&mut self) {
        let tabs: Vec<(String, Option<String>)> = self
            .tabs
            .iter()
            .map(|tab| {
                let project = std::iter::once(tab.focused_pane.clone())
                    .chain(tab.root.pane_ids())
                    .find_map(|pid| self.sessions.iter().find(|s| s.pane_id == pid))
                    .map(|s| s.project.clone());
                (tab.space_id.clone(), project)
            })
            .collect();
        let mut next_id = self.next_id;
        let (ids, space_projects) = regroup_space_ids(&tabs, &self.space_projects, || {
            let id = format!("space-{next_id}");
            next_id += 1;
            id
        });
        self.next_id = next_id;
        self.space_projects = space_projects;
        for (idx, (tab, id)) in self.tabs.iter_mut().zip(ids).enumerate() {
            if tab.space_id != id {
                tab.space_id = id;
                if idx == self.active_tab || !self.space_last_tab.contains_key(&tab.space_id) {
                    self.space_last_tab
                        .insert(tab.space_id.clone(), tab.id.clone());
                }
            }
        }
    }

    pub fn tab_display_info(&self, tab: &Tab) -> (AgentKind, String, AgentStatus, bool) {
        if let Some(s) = self.session(&tab.focused_pane) {
            return (s.agent, s.title.clone(), s.status, tab.zoomed);
        }
        (
            AgentKind::Shell,
            "Zsh".to_string(),
            AgentStatus::Idle,
            tab.zoomed,
        )
    }
}

/// Regroups tabs so every Space holds tabs of a single project.
///
/// `tabs` holds each tab's `(space_id, project)`; `space_projects` is the project each Space
/// had on the previous pass. A Space keeps its remembered project while one of its tabs is
/// still in it; otherwise it adopts its first tab's project. A project owns at most one
/// Space, and stable Spaces claim theirs first. A tab whose project differs from its
/// Space's moves to the Space owning its project, or to a new Space from `alloc`.
/// Returns each tab's new `space_id` and the project of every Space after regrouping.
fn regroup_space_ids(
    tabs: &[(String, Option<String>)],
    space_projects: &HashMap<String, String>,
    mut alloc: impl FnMut() -> String,
) -> (Vec<String>, HashMap<String, String>) {
    let mut spaces: Vec<&str> = Vec::new();
    for (space, _) in tabs {
        if !spaces.contains(&space.as_str()) {
            spaces.push(space);
        }
    }
    fn projects_in<'a>(
        tabs: &'a [(String, Option<String>)],
        space: &'a str,
    ) -> impl Iterator<Item = &'a str> {
        tabs.iter()
            .filter(move |(s, _)| s == space)
            .filter_map(|(_, p)| p.as_deref())
    }

    let mut owner: HashMap<String, String> = HashMap::new();
    let mut space_project: HashMap<String, String> = HashMap::new();
    let mut claim = |space: &str, project: &str, owner: &mut HashMap<String, String>| {
        if !owner.contains_key(project) {
            owner.insert(project.to_string(), space.to_string());
            space_project.insert(space.to_string(), project.to_string());
        }
    };
    let mut unsettled = Vec::new();
    for &space in &spaces {
        match space_projects.get(space) {
            Some(kept) if projects_in(tabs, space).any(|p| p == kept) => {
                claim(space, kept, &mut owner)
            }
            _ => unsettled.push(space),
        }
    }
    for space in unsettled {
        if let Some(first) = projects_in(tabs, space).next() {
            claim(space, first, &mut owner);
        }
    }

    let mut ids = Vec::with_capacity(tabs.len());
    for (space, project) in tabs {
        let Some(project) = project else {
            ids.push(space.clone());
            continue;
        };
        if space_project.get(space) == Some(project) {
            ids.push(space.clone());
            continue;
        }
        let target = owner.entry(project.clone()).or_insert_with(|| {
            let id = alloc();
            space_project.insert(id.clone(), project.clone());
            id
        });
        ids.push(target.clone());
    }
    space_project.retain(|space, _| ids.contains(space));
    (ids, space_project)
}

/// Canonical project root of `cwd`: the nearest ancestor holding `.git`, else `cwd` itself.
/// Its basename is what `resolve_project_name` reports, so the two always agree.
/// The project root that keys per-project services: the git root containing `cwd`, else
/// `cwd`, canonicalized so a symlinked path and its target name the same project.
pub fn resolve_project_root(cwd: &Path) -> PathBuf {
    let canonical = std::fs::canonicalize(cwd).ok();
    let cwd = canonical.as_deref().unwrap_or(cwd);
    let mut cur = Some(cwd);
    while let Some(dir) = cur {
        if dir.join(".git").exists() {
            return dir.to_path_buf();
        }
        cur = dir.parent();
    }
    cwd.to_path_buf()
}

pub fn resolve_project_name(cwd: &Path) -> String {
    let mut cur = Some(cwd);
    while let Some(dir) = cur {
        if dir.join(".git").exists() {
            if let Some(name) = dir.file_name().and_then(|n| n.to_str()) {
                return name.to_string();
            }
        }
        cur = dir.parent();
    }
    cwd.file_name()
        .and_then(|n| n.to_str())
        .map(str::to_string)
        .unwrap_or_else(|| "home".to_string())
}

/// Agents (Claude Code, Codex, OpenCode, ...) prefix their terminal title with a status glyph,
/// spinner frame (`✳`, `◐`, `⠋`), or brand prefix (`OC | `). RULO already draws the agent logo
/// and status, so those leading markers are dropped from the title it shows.
pub fn strip_title_status_prefix(title: &str) -> &str {
    let is_status_glyph = |c: char| {
        c.is_whitespace()
            || matches!(c, '*' | '·' | '•')
            // Arrows, technical, box/block, geometric shapes, misc symbols, dingbats,
            // braille spinners, misc symbols and arrows.
            || ('\u{2190}'..='\u{2BFF}').contains(&c)
            // Pictographic emoji.
            || ('\u{1F300}'..='\u{1FAFF}').contains(&c)
            || c == '\u{FE0F}'
    };
    let mut s = title.trim_start_matches(is_status_glyph).trim_end();
    // Strip OpenCode's redundant `OC | ` / `OpenCode | ` / `OpenCode - ` brand prefix.
    for sep in [" | ", "| ", " |", " - ", " — ", " · "] {
        for brand in ["OC", "oc", "OpenCode", "opencode"] {
            if let Some(rest) = s.strip_prefix(brand).and_then(|r| r.strip_prefix(sep)) {
                s = rest.trim_start_matches(is_status_glyph).trim_end();
                break;
            }
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use rulo_agents::HealthState;

    fn regroup(
        tabs: &[(&str, Option<&str>)],
        remembered: &[(&str, &str)],
    ) -> (Vec<String>, HashMap<String, String>) {
        let tabs: Vec<(String, Option<String>)> = tabs
            .iter()
            .map(|(s, p)| (s.to_string(), p.map(str::to_string)))
            .collect();
        let remembered: HashMap<String, String> = remembered
            .iter()
            .map(|(s, p)| (s.to_string(), p.to_string()))
            .collect();
        let mut next = 0;
        regroup_space_ids(&tabs, &remembered, || {
            next += 1;
            format!("new-{next}")
        })
    }

    #[test]
    fn status_age_restarts_only_when_the_status_or_the_agent_changes() {
        let start = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000);
        let at = |secs| start + Duration::from_secs(secs);
        let mut age = StatusAge::new(AgentKind::Claude, AgentStatus::Working, start);

        age.observe(AgentKind::Claude, AgentStatus::Working, at(90));
        assert_eq!(age.secs(at(90)), 90.0);

        age.observe(AgentKind::Claude, AgentStatus::Done, at(100));
        assert_eq!(age.secs(at(100)), 0.0);
        age.observe(AgentKind::Claude, AgentStatus::Done, at(1_300));
        assert_eq!(age.secs(at(1_300)), 1_200.0);

        age.observe(AgentKind::Codex, AgentStatus::Done, at(1_400));
        assert_eq!(age.secs(at(1_405)), 5.0);
    }

    #[test]
    fn status_age_survives_a_clock_set_back() {
        let start = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000);
        let earlier = start - Duration::from_secs(600);
        let mut age = StatusAge::new(AgentKind::Claude, AgentStatus::Done, start);
        assert_eq!(age.secs(earlier), 0.0);
        age.observe(AgentKind::Claude, AgentStatus::Done, earlier);
        assert_eq!(age.secs(earlier + Duration::from_secs(30)), 30.0);
    }

    #[test]
    fn tabs_matching_their_space_project_stay_put() {
        let (ids, projects) = regroup(
            &[("s1", Some("a")), ("s1", Some("a")), ("s2", Some("b"))],
            &[("s1", "a"), ("s2", "b")],
        );
        assert_eq!(ids, ["s1", "s1", "s2"]);
        assert_eq!(projects.get("s1").map(String::as_str), Some("a"));
        assert_eq!(projects.get("s2").map(String::as_str), Some("b"));
    }

    #[test]
    fn tab_that_cds_into_another_open_project_joins_that_project_space() {
        let (ids, _) = regroup(
            &[("s1", Some("a")), ("s1", Some("b")), ("s2", Some("b"))],
            &[("s1", "a"), ("s2", "b")],
        );
        assert_eq!(ids, ["s1", "s2", "s2"]);
    }

    #[test]
    fn tab_that_cds_into_an_unopened_project_gets_its_own_space() {
        let (ids, projects) = regroup(
            &[("s1", Some("a")), ("s1", Some("c")), ("s1", Some("c"))],
            &[("s1", "a")],
        );
        assert_eq!(ids, ["s1", "new-1", "new-1"]);
        assert_eq!(projects.get("new-1").map(String::as_str), Some("c"));
    }

    #[test]
    fn the_tab_that_changed_project_moves_even_when_it_is_first_in_its_space() {
        let (ids, _) = regroup(&[("s1", Some("c")), ("s1", Some("a"))], &[("s1", "a")]);
        assert_eq!(ids, ["new-1", "s1"]);
    }

    #[test]
    fn single_tab_space_follows_its_tab_into_a_new_project() {
        let (ids, projects) = regroup(&[("s1", Some("c"))], &[("s1", "a")]);
        assert_eq!(ids, ["s1"]);
        assert_eq!(projects.get("s1").map(String::as_str), Some("c"));
    }

    #[test]
    fn single_tab_space_that_cds_into_an_open_project_merges_into_it() {
        let (ids, _) = regroup(
            &[("s1", Some("b")), ("s2", Some("b"))],
            &[("s1", "a"), ("s2", "b")],
        );
        assert_eq!(ids, ["s2", "s2"]);
    }

    #[test]
    fn tabs_without_a_session_keep_their_space() {
        let (ids, _) = regroup(&[("s1", Some("a")), ("s1", None)], &[("s1", "a")]);
        assert_eq!(ids, ["s1", "s1"]);
    }

    #[test]
    fn agent_status_glyphs_are_stripped_from_osc_titles() {
        assert_eq!(
            strip_title_status_prefix("✳ Proyecto completo"),
            "Proyecto completo"
        );
        assert_eq!(
            strip_title_status_prefix("◐ Propuestas de mejora"),
            "Propuestas de mejora"
        );
        assert_eq!(strip_title_status_prefix("⠋ Fix login"), "Fix login");
        assert_eq!(strip_title_status_prefix("✶✻ * · Refactor"), "Refactor");
        // Titles without a status prefix are untouched.
        assert_eq!(strip_title_status_prefix("Fix login"), "Fix login");
        assert_eq!(strip_title_status_prefix("[WIP] Fix"), "[WIP] Fix");
        assert_eq!(strip_title_status_prefix("¿Qué hago?"), "¿Qué hago?");
        // A bare glyph becomes empty (treated as generic by the caller).
        assert_eq!(strip_title_status_prefix("✳ "), "");
        // OpenCode's `OC | ` prefix is stripped because RULO already draws its logo.
        assert_eq!(
            strip_title_status_prefix("OC | Proyecto PDF 1 en LaTeX"),
            "Proyecto PDF 1 en LaTeX"
        );
        assert_eq!(strip_title_status_prefix("OpenCode | Refactor"), "Refactor");
        assert_eq!(strip_title_status_prefix("OC | "), "");
    }

    #[test]
    fn split_tree_layouts_vertical_and_removes_cleanly() {
        let mut tree = SplitNode::Leaf("p1".to_string());
        assert!(tree.split_leaf("p1", "p2".to_string(), SplitDirection::Vertical));
        let (rects, dividers) = tree.layout(Rect::new(0.0, 0.0, 1001.0, 600.0), 1.0);
        assert_eq!(rects.len(), 2);
        assert_eq!(dividers.len(), 1);
        assert_eq!(rects[0].0, "p1");
        assert_eq!(rects[1].0, "p2");
        assert!((rects[0].1.w - 500.0).abs() < 1.5);
        assert!((rects[1].1.w - 500.0).abs() < 1.5);

        tree.set_ratio_at(&dividers[0].path, 0.7);
        let (resized, _) = tree.layout(Rect::new(0.0, 0.0, 1001.0, 600.0), 1.0);
        assert!(resized[0].1.w > 650.0);

        tree.equalize();
        let (eq, _) = tree.layout(Rect::new(0.0, 0.0, 1001.0, 600.0), 1.0);
        assert!((eq[0].1.w - 500.0).abs() < 1.5);

        assert!(matches!(
            tree.remove_leaf("p1"),
            RemoveResult::RemovedDescendant
        ));
        assert_eq!(tree.pane_ids(), vec!["p2"]);
    }

    #[test]
    fn project_root_is_the_git_root_else_the_cwd() {
        let base = std::env::temp_dir().join(format!("rulo-root-{}", std::process::id()));
        let repo = base.join("repo");
        let nested = repo.join("src").join("deep");
        let plain = base.join("plain");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::create_dir_all(&plain).unwrap();

        let canonical_repo = std::fs::canonicalize(&repo).unwrap();
        assert_eq!(resolve_project_root(&nested), canonical_repo);
        assert_eq!(resolve_project_root(&repo), canonical_repo);
        assert_eq!(
            resolve_project_root(&plain),
            std::fs::canonicalize(&plain).unwrap()
        );
        assert_eq!(resolve_project_name(&resolve_project_root(&nested)), "repo");
        #[cfg(unix)]
        {
            let link = base.join("link");
            std::os::unix::fs::symlink(&nested, &link).unwrap();
            assert_eq!(resolve_project_root(&link), canonical_repo);
        }

        let _ = std::fs::remove_dir_all(&base);
    }

    /// The agent is a process called `claude` whose screen says nothing about its state.
    #[cfg(unix)]
    #[test]
    fn an_agents_own_report_sets_its_status_until_it_leaves() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("rulo-7501-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let agent = dir.join("claude");
        let _ = std::fs::remove_file(&agent);
        std::fs::write(&agent, "#!/bin/sh\nsleep \"$@\"\n").unwrap();
        std::fs::set_permissions(&agent, std::fs::Permissions::from_mode(0o755)).unwrap();

        // Job control gives the agent the foreground, as an interactive shell does.
        let script = dir.join("shell.sh");
        let report = "printf '\\033]7501;state=blocked:kind=question\\007'";
        let run = format!("set -m\n{report}\n{} 3\nread line\n", agent.display());
        std::fs::write(&script, run).unwrap();

        let mut ws = Workspace::new(Arc::new(|| {}));
        ws.spawn_tab(dir.clone(), None, 80, 24).unwrap();
        ws.sessions[0].pane = Arc::new(
            TerminalPane::spawn_service(
                dir.clone(),
                &format!("sh {}", script.display()),
                80,
                24,
                Arc::new(|| {}),
            )
            .unwrap(),
        );
        let mut reaches = |wanted: &dyn Fn(&SessionMeta) -> bool| {
            let deadline = Instant::now() + Duration::from_secs(10);
            while Instant::now() < deadline {
                ws.sessions[0].last_proc_check = Instant::now() - Duration::from_secs(10);
                ws.refresh_agent_states(false);
                if wanted(&ws.sessions[0]) {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            false
        };
        assert!(
            reaches(&|s| s.agent == AgentKind::Claude
                && s.status == AgentStatus::Blocked
                && s.status_detail == "Waiting for a reply"),
            "the report must win over a silent screen"
        );
        assert!(
            reaches(&|s| s.agent == AgentKind::Shell && s.pane.program_status().is_none()),
            "the report must leave with the agent"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn an_agent_that_works_without_a_sign_of_it_says_so_until_it_leaves() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("rulo-stall-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let agent = dir.join("claude");
        let _ = std::fs::remove_file(&agent);
        std::fs::write(&agent, "#!/bin/sh\nsleep \"$@\"\n").unwrap();
        std::fs::set_permissions(&agent, std::fs::Permissions::from_mode(0o755)).unwrap();
        let script = dir.join("shell.sh");
        let report = "printf '\\033]7501;state=working\\007'";
        let run = format!("set -m\n{report}\n{} 3\nread line\n", agent.display());
        std::fs::write(&script, run).unwrap();

        let mut ws = Workspace::new(Arc::new(|| {}));
        ws.stall_after = Some(Duration::from_millis(300));
        let command = format!("sh {}", script.display());
        ws.spawn_tab(dir.clone(), None, 80, 24).unwrap();
        ws.sessions[0].pane = Arc::new(
            TerminalPane::spawn_service(dir.clone(), &command, 80, 24, Arc::new(|| {})).unwrap(),
        );
        let mut reaches = |wanted: &dyn Fn(&SessionMeta) -> bool| {
            let deadline = Instant::now() + Duration::from_secs(10);
            while Instant::now() < deadline {
                ws.sessions[0].last_proc_check = Instant::now() - Duration::from_secs(10);
                ws.refresh_agent_states(false);
                if wanted(&ws.sessions[0]) {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            false
        };
        assert!(reaches(&|s| s.status == AgentStatus::Working
            && s.health.is_some_and(|h| h.state == HealthState::Quiet)
            && s.status_detail == "No visible progress for 0m"));
        assert!(reaches(
            &|s| s.agent == AgentKind::Shell && s.health.is_none()
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_tab_runs_its_setup_and_then_leaves_a_shell() {
        let dir = std::env::temp_dir().join(format!("rulo-setup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut ws = Workspace::new(Arc::new(|| {}));
        let setup = TabSetup {
            command: r#"echo "$RULO_WORKTREE_PATH" > told; false # claude"#.into(),
            env: vec![("RULO_WORKTREE_PATH".into(), "/w/it's $HOME-2".into())],
        };
        ws.spawn_tab_with_setup(dir.clone(), &setup, 80, 24)
            .unwrap();
        let wait_for = |name: &str| {
            let deadline = Instant::now() + Duration::from_secs(20);
            loop {
                match std::fs::read_to_string(dir.join(name)) {
                    Ok(text) if !text.is_empty() => return text,
                    _ if Instant::now() > deadline => panic!("{name} was never written"),
                    _ => std::thread::sleep(Duration::from_millis(50)),
                }
            }
        };
        assert!(!ws.sessions[0].pane.title().contains("RULO_WORKTREE_PATH"));
        assert_eq!(wait_for("told").trim(), "/w/it's $HOME-2");
        ws.sessions[0]
            .pane
            .write_bytes(b"echo still here > shell\r");
        assert_eq!(wait_for("shell").trim(), "still here");
        assert_eq!(ws.sessions[0].agent, AgentKind::Shell);

        // However it ends, the shell is there. A script on its own is not the same as a list:
        // shells replace themselves with the last program they run.
        let script = dir.join("slow.sh");
        std::fs::write(&script, "echo x > started\nsleep 60\necho x > ended\n").unwrap();
        let slow = format!("/bin/sh '{}'", script.display());
        let setups = [
            ("/usr/bin/true", false),
            ("exec /usr/bin/true", false),
            ("echo 'open", false),
            (&slow, true),
            ("echo x > started; sleep 60; echo x > ended", true),
        ];
        for (n, (command, interrupted)) in setups.into_iter().enumerate() {
            let _ = std::fs::remove_file(dir.join("started"));
            let setup = TabSetup {
                command: command.into(),
                env: vec![],
            };
            ws.spawn_tab_with_setup(dir.clone(), &setup, 80, 24)
                .unwrap();
            let pane = Arc::clone(&ws.sessions[n + 1].pane);
            if interrupted {
                wait_for("started");
                std::thread::sleep(Duration::from_millis(200));
                pane.write_bytes(b"\x03");
            }
            std::thread::sleep(Duration::from_millis(500));
            let after = format!("after-{n}");
            pane.write_bytes(format!("echo here > {after}\r").as_bytes());
            assert_eq!(wait_for(&after).trim(), "here", "{command}");
        }
        assert!(!dir.join("ended").exists());
        drop(ws);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn an_interrupted_agent_goes_on_once_when_its_limit_resets() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("rulo-limit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let agent = dir.join("codex");
        std::fs::write(&agent, "#!/bin/sh\ntee \"$@\"\n").unwrap();
        std::fs::set_permissions(&agent, std::fs::Permissions::from_mode(0o755)).unwrap();
        let heard = dir.join("heard");
        let resets = limit_wait::clock(
            SystemTime::now() + Duration::from_secs(3 * 3600),
            SystemTime::now() + Duration::from_secs(3 * 3600),
        );
        let script = dir.join("shell.sh");
        let run = format!(
            "set -m\nprintf 'You’ve hit your usage limit. Try again at {resets}.\\n'\n{} {}\n",
            agent.display(),
            heard.display()
        );
        std::fs::write(&script, run).unwrap();

        let mut ws = Workspace::new(Arc::new(|| {}));
        ws.spawn_tab(dir.clone(), None, 80, 24).unwrap();
        let command = format!("sh {}", script.display());
        let pane = TerminalPane::spawn_service(dir.clone(), &command, 80, 24, Arc::new(|| {}));
        ws.sessions[0].pane = Arc::new(pane.unwrap());

        fn refresh(ws: &mut Workspace) {
            ws.sessions[0].last_proc_check = Instant::now() - Duration::from_secs(10);
            ws.refresh_agent_states(false);
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        while ws.sessions[0].limit.is_none() || ws.sessions[0].agent != AgentKind::Codex {
            assert!(
                Instant::now() < deadline,
                "the agent never showed its notice"
            );
            std::thread::sleep(Duration::from_millis(50));
            refresh(&mut ws);
        }
        // The notice of a chat that was just opened belongs to an older turn.
        assert!(!ws.sessions[0].limit.as_ref().unwrap().interrupted);

        // The same notice after a turn that RULO saw running.
        let s = &mut ws.sessions[0];
        s.agent_since = SystemTime::now() - Duration::from_secs(600);
        s.last_working = Some(Instant::now());
        s.limit = None;
        refresh(&mut ws);
        let s = &ws.sessions[0];
        assert_eq!(s.status, AgentStatus::RateLimited);
        assert!(
            s.status_detail.starts_with("Limit resets "),
            "{}",
            s.status_detail
        );
        assert_eq!(s.continue_state(false), Some(false), "off by default");

        ws.continue_after_limit = true;
        refresh(&mut ws);
        assert!(ws.sessions[0].status_detail.starts_with("Continues at "));
        assert!(
            ws.continue_after_limits().is_empty(),
            "not before the reset"
        );

        // From here on the limit has reset.
        let past = SystemTime::now() - Duration::from_secs(120);
        let limit = ws.sessions[0].limit.as_mut().unwrap();
        limit.resets_at = past;
        limit.seen_at = past - Duration::from_secs(3600);
        let mut refuses = |change: &dyn Fn(&mut SessionMeta), undo: &dyn Fn(&mut SessionMeta)| {
            change(&mut ws.sessions[0]);
            let sent = ws.continue_after_limits();
            undo(&mut ws.sessions[0]);
            sent.is_empty()
        };
        assert!(refuses(&|s| s.note_typed(b"wait"), &|s| s.note_typed(b"\x03")));
        // Keys that write nothing do not cancel it, and Up may bring back an older prompt.
        for (keys, writes) in [
            (&b"\x1b"[..], false),
            (b"\x1b[D", false),
            (b"\x1b[I", false),
            (b"\x1b[<0;5;10M", false),
            (b"\x1b[A", true),
            (b"\x1b[200~hi\x1b[201~", true),
            (b"\x1b\r", true),
        ] {
            let s = &mut ws.sessions[0];
            s.note_typed(keys);
            assert_eq!(s.draft, writes, "{keys:?}");
            s.note_typed(b"\x03");
        }
        let mut refuses = |change: &dyn Fn(&mut SessionMeta), undo: &dyn Fn(&mut SessionMeta)| {
            change(&mut ws.sessions[0]);
            let sent = ws.continue_after_limits();
            undo(&mut ws.sessions[0]);
            sent.is_empty()
        };
        assert!(refuses(&|s| s.archived = true, &|s| s.archived = false));
        assert!(refuses(&|s| s.status = AgentStatus::Blocked, &|s| s
            .status =
            AgentStatus::RateLimited));
        assert!(refuses(&|s| s.choose_to_continue(false), &|s| s
            .continue_choice =
            None));

        assert_eq!(ws.continue_after_limits().len(), 1);
        assert!(ws.continue_after_limits().is_empty(), "only once");
        let deadline = Instant::now() + Duration::from_secs(5);
        let said = || std::fs::read_to_string(&heard).unwrap_or_default();
        while !said().ends_with('\n') && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(said(), "continue\n");
        // The old notice is still there, but it no longer stops the agent.
        refresh(&mut ws);
        assert_eq!(ws.sessions[0].status, AgentStatus::Idle);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_restored_agent_opens_its_chat_or_starts_clean() {
        let homes = AgentHomes {
            claude: std::env::temp_dir().join(format!("rulo-homes-{}", std::process::id())),
            codex: PathBuf::from("/nonexistent"),
        };
        let cwd = Path::new("/work/app");
        let chat = "01a2a2dd-b837-7502-804e-a70fe8d536d5";
        let run = |agent, chat: Option<&str>| restore_command(agent, chat, cwd, &homes);
        assert_eq!(run(AgentKind::Shell, None), None);
        assert_eq!(
            run(AgentKind::Agy, Some(chat)).unwrap(),
            format!("agy --conversation {chat}")
        );
        assert_eq!(run(AgentKind::Codex, None).unwrap(), "codex resume");
        assert_eq!(run(AgentKind::OpenCode, Some("$(x)")).unwrap(), "opencode");
        // Nothing was said in that chat yet, so Claude Code would refuse to resume it.
        assert_eq!(run(AgentKind::Claude, Some(chat)).unwrap(), "claude");
        let transcripts = homes.claude.join("projects/-work-app");
        std::fs::create_dir_all(&transcripts).unwrap();
        std::fs::write(transcripts.join(format!("{chat}.jsonl")), "{}").unwrap();
        assert_eq!(
            run(AgentKind::Claude, Some(chat)).unwrap(),
            format!("claude --resume {chat}")
        );
        let _ = std::fs::remove_dir_all(&homes.claude);
    }

    fn quiet_workspace() -> Workspace {
        Workspace::new(Arc::new(|| {}))
    }

    /// Closes panes the way the user does.
    fn close(w: &mut Workspace, panes: &[String]) {
        w.remember_closing(panes);
        for id in panes {
            w.close_pane(id);
        }
    }

    /// The titles of each tab, and the tab in front.
    fn titles(w: &Workspace) -> (Vec<Vec<String>>, usize) {
        let title = |id: &String| w.session(id).unwrap().title.clone();
        let tabs = w.tabs.iter();
        let tabs = tabs.map(|t| t.root.pane_ids().iter().map(title).collect());
        (tabs.collect(), w.active_tab)
    }

    #[test]
    fn what_was_closed_comes_back_where_it_was_the_last_one_first() {
        let folder = std::env::temp_dir();
        let homes = AgentHomes::current();
        let mut w = quiet_workspace();
        let a = w.spawn_tab(folder.clone(), None, 80, 24).unwrap();
        let b = w.spawn_tab(folder.clone(), None, 80, 24).unwrap();
        let split = w
            .split_focused(SplitDirection::Horizontal, None, 80, 24)
            .unwrap();
        w.spawn_tab(folder.clone(), None, 80, 24).unwrap();
        for (s, title) in w.sessions.iter_mut().zip(["a", "b", "split", "c"]) {
            s.title = title.into();
        }
        w.tabs[1].root.set_ratio_at(&[], 0.7);
        let layout = |w: &Workspace| {
            let SplitNode::Split { ratio, .. } = &w.tabs[1].root else {
                panic!("not split");
            };
            (titles(w).0, *ratio)
        };
        let before = layout(&w);
        assert!(!w.reopen_closed(&homes), "nothing was closed yet");

        // One side of a split, then the rest of that tab.
        close(&mut w, std::slice::from_ref(&split));
        close(&mut w, std::slice::from_ref(&b));
        assert_eq!(titles(&w).0, [["a"], ["c"]]);
        assert!(w.reopen_closed(&homes));
        assert_eq!(
            titles(&w),
            (
                vec![vec!["a".into()], vec!["b".into()], vec!["c".into()]],
                1
            )
        );
        assert!(w.reopen_closed(&homes));
        assert_eq!(layout(&w), before);
        assert_eq!(w.focused_session().unwrap().title, "split");
        assert!(!w.reopen_closed(&homes));
        assert!(
            w.session(&split).is_none(),
            "a pane never gets the id of a closed one"
        );
        assert!(w.session(&a).is_some());
    }

    #[test]
    fn a_closed_project_comes_back_with_its_tabs_and_chats_also_after_a_restart() {
        let folder = std::env::temp_dir().join(format!("rulo-reopen-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let homes = AgentHomes::current();
        let chat = "ses_d5d2ffe8nn";
        let mut w = quiet_workspace();
        w.spawn_tab(folder.clone(), None, 80, 24).unwrap();
        w.spawn_tab(folder.clone(), None, 80, 24).unwrap();
        w.sessions[0].title = "one".into();
        w.sessions[1].title = "two".into();
        w.sessions[1].agent = AgentKind::OpenCode;
        w.sessions[1].chat = Some((AgentKind::OpenCode, chat.into()));
        let space = w.tabs[0].space_id.clone();
        let panes = w.pane_ids_for_space(&space);
        close(&mut w, &panes);
        assert!(w.tabs.is_empty());

        let two = &mut w.closed[0][1].sessions[0];
        assert_eq!(two.agent, AgentKind::OpenCode);
        assert_eq!(two.chat.as_deref(), Some(chat));
        // Without starting it here: `restore_command` has its own test.
        two.agent = AgentKind::Shell;
        let saved = serde_json::to_string(&w.closed).unwrap();
        let mut after = quiet_workspace();
        after.set_closed(serde_json::from_str(&saved).unwrap());
        after.spawn_new_space(folder.clone(), None, 80, 24).unwrap();
        after.sessions[0].title = "new".into();
        assert_ne!(after.tabs[0].space_id, space);
        assert!(after.reopen_closed(&homes));
        assert_eq!(titles(&after).0, [["one"], ["two"], ["new"]]);
        assert_eq!(after.tabs[0].space_id, after.tabs[1].space_id);

        // A folder that is gone has nothing to come back to: the one closed before it does.
        let last = after.tabs[2].root.pane_ids();
        close(&mut after, &last);
        let gone = folder.join("worktree");
        std::fs::create_dir_all(&gone).unwrap();
        let pane = after.spawn_tab(gone.clone(), None, 80, 24).unwrap();
        close(&mut after, &[pane]);
        std::fs::remove_dir_all(&gone).unwrap();
        assert!(after.reopen_closed(&homes));
        assert_eq!(after.focused_session().unwrap().title, "new");

        for _ in 0..MAX_CLOSED + 5 {
            let pane = after.focused_pane_id().unwrap().to_owned();
            after.remember_closing(&[pane]);
        }
        assert_eq!(after.closed.len(), MAX_CLOSED);
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn tabs_and_splits_come_back_as_they_were() {
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(|| {});
        let folder = std::env::temp_dir();
        let mut before = Workspace::new(Arc::clone(&wake));
        before.spawn_tab(folder.clone(), None, 80, 24).unwrap();
        before
            .split_focused(SplitDirection::Horizontal, None, 80, 24)
            .unwrap();
        before
            .spawn_new_space(folder.clone(), None, 80, 24)
            .unwrap();
        before.active_tab = 0;
        before.sessions[0].title = "Fix the login".into();
        let mut saved = before.saved();
        saved.sessions[2].cwd = folder.join("a-folder-that-is-gone");
        saved.sessions[2].agent = AgentKind::Claude;

        let mut after = Workspace::new(wake);
        after.restore(saved.clone(), &AgentHomes::current());

        let shape = |w: &SavedWorkspace| serde_json::to_value((&w.tabs, w.active_tab)).unwrap();
        assert_eq!(shape(&after.saved()), shape(&saved));
        assert_eq!(after.sessions[0].title, "Fix the login");
        assert_eq!(after.sessions[2].agent, AgentKind::Shell);
        assert_eq!(after.sessions[2].cwd, crate::home_dir());
        let ids: Vec<String> = after.sessions.iter().map(|s| s.pane_id.clone()).collect();
        let new = after.spawn_tab(folder, None, 80, 24).unwrap();
        assert!(!ids.contains(&new), "new ids must not repeat saved ones");
    }
}
