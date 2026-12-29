//! What RULO knows about the work of its agents beyond their screens. A thread of the daemon
//! gathers it with files and Git, away from the lock that the terminals need.

use crate::briefing::Briefing;
use crate::checkpoints::{Changed, Checkpoint, Checkpoints, Kind, Limits};
use crate::checks::{self, Checks, Level, Newest, Verification};
use crate::compat;
use crate::compat::{AgentCompat, Compat, Finder, Observed};
use crate::conflicts::{Conflict, Detector, Party};
use crate::context::{Context, Contexts, Sources};
use crate::git::{git_cmd, resolve_git_repo_root};
use crate::journal::{At, Journal, Outcome, Reader, normalize, transcript};
use crate::process_table::{
    self, Ledger, LeftBehind, Pressure, ProcessInfo, ProcessKind, Repeated, Root,
};
use crate::resume::AgentHomes;
use crate::tasks::{Change, TaskView};
use crate::usage::AgentUsage;
use parking_lot::Mutex;
use rulo_agents::{AgentKind, AgentStatus};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Goes with every state, so that a client knows what it may ask for.
pub const SUPERVISION: u32 = 1;
/// A chat without a transcript is looked for again after this long.
const LOOK_AGAIN: Duration = Duration::from_secs(15);
/// Files may change without any agent noting it down.
const JUDGE_AGAIN: Duration = Duration::from_secs(10);

/// What a client asks of the supervisor. A kind that this build does not know is ignored
/// instead of ending the connection.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Supervise {
    /// Everything known about the work of one pane.
    Work {
        pane_id: String,
    },
    /// The processes of every session and the ones left behind.
    Processes,
    /// Ends a process that RULO's sessions started. Only after the user confirmed it.
    CloseProcess {
        pid: i32,
        started: String,
    },
    /// The user knows about a conflict and goes on.
    DismissConflict {
        id: u64,
    },
    /// The checkpoints of the repository a session is in.
    Checkpoints {
        pane_id: String,
    },
    TakeCheckpoint {
        pane_id: String,
    },
    /// The files that changed since a checkpoint.
    CheckpointFiles {
        pane_id: String,
        id: u64,
    },
    /// Everything that changed since a checkpoint, line by line.
    CheckpointDiff {
        pane_id: String,
        id: u64,
    },
    /// Goes back to a checkpoint; only with `paths` when there are any. Only after the user
    /// confirmed it.
    RestoreCheckpoint {
        pane_id: String,
        id: u64,
        #[serde(default)]
        paths: Vec<String>,
    },
    /// What the quotas and the tokens did over time.
    Usage,
    /// The installed agents and what works with each.
    Agents,
    /// The screen of a session as a sample for a report, without what tells whose it is.
    Sample {
        pane_id: String,
    },
    /// What the agent of a session must not lose.
    Context {
        pane_id: String,
    },
    /// Leaves a point out of the context, or puts it back.
    KeepPoint {
        pane_id: String,
        id: u64,
        keep: bool,
    },
    AddPoint {
        pane_id: String,
        text: String,
    },
    /// Opens `to` in the folder of a session with `text`, which the user has seen, written in
    /// its prompt. Nothing is sent until the user does it.
    HandOff {
        pane_id: String,
        to: AgentKind,
        cols: usize,
        rows: usize,
        text: String,
    },
    /// The tasks that wait for their turn.
    Tasks,
    /// Adds one for the folder of a session.
    AddTask {
        pane_id: String,
        #[serde(default)]
        title: String,
        text: String,
        #[serde(default)]
        agent: Option<AgentKind>,
    },
    EditTask {
        id: u64,
        change: Change,
    },
    /// Opens the agent of a task and sends it. Only when the user asks.
    StartTask {
        id: u64,
        cols: usize,
        rows: usize,
    },
    /// Whether nobody can see the window of this client: covered, minimized or on another desktop.
    /// It then gets what changes in the sessions, but not their screens.
    Hidden {
        hidden: bool,
    },
    /// The user read what happened meanwhile in a session.
    DismissBriefing {
        pane_id: String,
    },
    /// The checks of the project of a session, and what is known about each.
    Checks {
        pane_id: String,
    },
    /// Runs one check, or all of them. Only when the user asks.
    RunChecks {
        pane_id: String,
        #[serde(default)]
        command: Option<String>,
    },
    StopChecks {
        pane_id: String,
    },
    /// Uses these checks instead of the ones RULO found, or those again when there are none.
    ChooseChecks {
        pane_id: String,
        #[serde(default)]
        commands: Option<Vec<String>>,
    },
    BranchFromCheckpoint {
        pane_id: String,
        id: u64,
    },
    #[serde(other)]
    Unknown,
}

/// The answer to a [`Supervise`].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Report {
    Work {
        pane_id: String,
        journal: Option<Box<Journal>>,
    },
    Processes(Processes),
    Usage {
        agents: Vec<AgentUsage>,
    },
    Agents {
        agents: Vec<AgentCompat>,
        /// All of it in words, for a report about a problem.
        diagnostics: String,
    },
    Sample {
        text: String,
    },
    Tasks {
        tasks: Vec<TaskView>,
        /// Whether they start by themselves.
        alone: bool,
        /// The models each agent used lately.
        #[serde(default)]
        models: Vec<(AgentKind, String)>,
    },
    Checkpoints {
        pane_id: String,
        list: Vec<Checkpoint>,
        /// Why there are none.
        #[serde(default)]
        problem: Option<String>,
    },
    CheckpointFiles {
        pane_id: String,
        id: u64,
        files: Vec<Changed>,
    },
    CheckpointDiff {
        pane_id: String,
        id: u64,
        diff: String,
    },
    Context {
        pane_id: String,
        context: Context,
        /// The text for another agent, and the one for this one.
        handoff: String,
        reminder: String,
    },
    Checks {
        pane_id: String,
        folder: PathBuf,
        verification: Verification,
    },
    /// How something the user asked for ended, in words for them.
    Outcome {
        ok: bool,
        text: String,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Processes {
    pub panes: HashMap<String, Vec<ProcessInfo>>,
    pub left_behind: Vec<LeftBehind>,
    pub repeated: Vec<Repeated>,
    pub pressure: Pressure,
}

/// What it takes to answer a [`Supervise`].
pub enum Answer {
    Now(Report),
    /// It takes a while, so it is worked out away from every lock.
    Later(Box<dyn FnOnce() -> Report + Send>),
    Nothing,
}

/// Looks at the processes right now and says which session each one belongs to.
pub fn processes(ledger: &Mutex<Ledger>, roots: &[Root]) -> Processes {
    let table = process_table::read_table();
    let mut found = {
        let mut ledger = ledger.lock();
        ledger.observe(&table, roots, Instant::now());
        Processes {
            panes: ledger.panes.clone(),
            left_behind: ledger.left_behind.clone(),
            repeated: ledger.repeated_servers(),
            pressure: process_table::memory_pressure(),
        }
    };
    let listeners = found.panes.values_mut().flatten();
    let mut listeners: Vec<_> = listeners
        .chain(found.left_behind.iter_mut().map(|l| &mut l.process))
        .collect();
    let pids: Vec<i32> = listeners.iter().map(|p| p.pid).collect();
    let mut ports = process_table::listening_ports(&pids);
    for process in &mut listeners {
        process.ports = ports.remove(&process.pid).unwrap_or_default();
        // Whatever it is called, something that listens for connections serves.
        if !process.ports.is_empty()
            && matches!(process.kind, ProcessKind::Other | ProcessKind::Build)
        {
            process.kind = ProcessKind::Server;
        }
    }
    found
}

impl Report {
    /// What came of something the user asked for.
    pub fn outcome(result: Result<String, String>) -> Self {
        Self::Outcome {
            ok: result.is_ok(),
            text: result.unwrap_or_else(|err| err),
        }
    }
}

/// Answers what is asked about the checkpoints of the repository `cwd` is in.
pub fn checkpoint(all: &Checkpoints, cwd: &Path, limits: Limits, ask: Supervise) -> Report {
    let list = |pane_id| {
        let (list, problem) = match all.list(cwd) {
            Ok(list) => (list, None),
            Err(err) => (Vec::new(), Some(err)),
        };
        Report::Checkpoints {
            pane_id,
            list,
            problem,
        }
    };
    let told = match ask {
        Supervise::Checkpoints { pane_id } => Ok(list(pane_id)),
        Supervise::TakeCheckpoint { .. } => {
            let taken = all.take(cwd, Kind::Manual, ("", "Checkpoint"), limits);
            taken.map(|new| Report::Outcome {
                ok: true,
                text: match new {
                    Some(_) => "Checkpoint saved".into(),
                    None => "Nothing changed since the last checkpoint".into(),
                },
            })
        }
        Supervise::CheckpointFiles { pane_id, id } => {
            let files = all.changes(cwd, id);
            files.map(|files| Report::CheckpointFiles { pane_id, id, files })
        }
        Supervise::CheckpointDiff { pane_id, id } => {
            let diff = all.diff(cwd, id);
            diff.map(|diff| Report::CheckpointDiff { pane_id, id, diff })
        }
        Supervise::RestoreCheckpoint { id, paths, .. } => {
            all.restore(cwd, id, &paths, limits).map(|done| {
                let mut text = match done.files {
                    0 => "Everything was as in the checkpoint already".to_owned(),
                    1 => "Restored 1 file".to_owned(),
                    n => format!("Restored {n} files"),
                };
                if let [first, more @ ..] = &done.skipped[..] {
                    text.push_str(&format!(". Left alone: {first}"));
                    if !more.is_empty() {
                        text.push_str(&format!(" and {} more", more.len()));
                    }
                }
                Report::Outcome { ok: true, text }
            })
        }
        Supervise::BranchFromCheckpoint { id, .. } => {
            let name = all.branch(cwd, id);
            name.map(|name| Report::outcome(Ok(format!("Created the branch {name}"))))
        }
        _ => Ok(Report::Unknown),
    };
    told.unwrap_or_else(|err| Report::outcome(Err(err)))
}

pub fn close_process(ledger: &Mutex<Ledger>, pid: i32, started: &str) -> Report {
    let name = ledger.lock().closable(pid, started).map(|p| p.name.clone());
    let closed = name
        .map_err(str::to_owned)
        .and_then(|name| process_table::close(pid, started).map(|_| name));
    match closed {
        Ok(name) => Report::Outcome {
            ok: true,
            text: format!("Closed {name}"),
        },
        Err(err) => Report::Outcome {
            ok: false,
            text: format!("Not closed: {err}"),
        },
    }
}

/// The work of an agent in a few numbers, for the lists of sessions.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct WorkBrief {
    /// First line of what the user asked for in the first place.
    pub objective: String,
    pub files: u32,
    /// Commands whose last run failed.
    pub failing: u32,
    /// Tokens of the conversation, and what fits when the agent says it.
    pub context: u64,
    #[serde(default)]
    pub window: Option<u64>,
    /// When the agent last replaced its conversation with a summary.
    #[serde(default)]
    pub compacted: Option<At>,
    /// How far its finished work was verified.
    #[serde(default)]
    pub verified: Option<Level>,
    /// The check that runs right now.
    #[serde(default)]
    pub checking: Option<String>,
    /// How many instructions and decisions it may have lost in a compaction.
    #[serde(default)]
    pub at_risk: Option<u32>,
    #[serde(default)]
    pub away: Option<Briefing>,
}

impl WorkBrief {
    pub fn of(journal: &Journal) -> Self {
        let first = journal.objective().and_then(|o| o.lines().next());
        Self {
            objective: first.unwrap_or_default().chars().take(160).collect(),
            files: journal.files.len() as u32,
            failing: journal.failing().len() as u32,
            context: journal.tokens.context,
            window: journal.tokens.window,
            compacted: journal.compactions.last().copied(),
            verified: None,
            checking: None,
            at_risk: None,
            away: None,
        }
    }
}

/// What is known about the work of one pane.
pub struct PaneWork {
    pub journal: Arc<Journal>,
    pub brief: WorkBrief,
}

impl PaneWork {
    pub fn new(journal: Arc<Journal>) -> Self {
        Self {
            brief: WorkBrief::of(&journal),
            journal,
        }
    }
}

impl Journal {
    /// Commands that failed and were not run again with success.
    pub fn failing(&self) -> Vec<&crate::journal::CommandRun> {
        let mut last: HashMap<(&str, &std::path::Path), &crate::journal::CommandRun> =
            HashMap::new();
        for run in &self.commands {
            if matches!(run.outcome, Outcome::Passed | Outcome::Failed) {
                last.insert((&run.command, &run.cwd), run);
            }
        }
        let mut failing: Vec<_> = last
            .into_values()
            .filter(|run| run.outcome == Outcome::Failed)
            .collect();
        failing.sort_by_key(|run| run.at);
        failing
    }
}

/// What the supervisor needs to know about a pane, copied under the lock.
#[derive(Debug, Clone)]
pub struct Facts {
    pub pane_id: String,
    pub agent: AgentKind,
    pub status: AgentStatus,
    pub chat: Option<String>,
    pub cwd: PathBuf,
    pub branch: Option<String>,
    /// Its repository has uncommitted changes.
    pub dirty: bool,
    /// When the agent started.
    pub since: At,
    /// Whether what it tells agrees with its screen, and whether RULO can offer the answers of
    /// its question.
    pub agrees: Option<bool>,
    pub answerable: Option<bool>,
}

/// A session whose context is asked for.
pub struct About {
    pub pane_id: String,
    /// Whose choices apply: the chat, or the pane of an agent without one.
    pub chat: String,
    pub agent: AgentKind,
    pub cwd: PathBuf,
    pub branch: Option<String>,
    pub screen: String,
}

/// Answers what is asked about the context of a session.
pub fn context(
    all: &Mutex<Contexts>,
    about: About,
    journal: Option<&Journal>,
    ask: Supervise,
) -> Report {
    let now = unix_now();
    let changed = match ask {
        Supervise::KeepPoint { id, keep, .. } => all.lock().keep(&about.chat, id, keep, now),
        Supervise::AddPoint { text, .. } => all.lock().add(&about.chat, &text, now),
        _ => Ok(()),
    };
    if let Err(err) = changed {
        return Report::outcome(Err(err));
    }
    let root = resolve_git_repo_root(&about.cwd).map(|(root, _)| root);
    let sources = Sources {
        journal,
        cwd: root.as_deref().unwrap_or(&about.cwd),
        changes: root.as_deref().map(changes).unwrap_or_default(),
        screen: about.screen,
    };
    let mut all = all.lock();
    if let Some(compaction) = journal.and_then(|j| j.compactions.last()) {
        all.saw(&about.chat, *compaction, now);
    }
    let context = all.of(&about.chat, &sources);
    Report::Context {
        handoff: context.handoff(about.agent, &about.cwd, about.branch.as_deref()),
        reminder: context.reminder(),
        pane_id: about.pane_id,
        context,
    }
}

/// Looks at what is installed now and tells what works with it.
pub fn agents(all: &Mutex<Compat>, finder: &Mutex<Finder>) -> Report {
    look_for_agents(all, finder);
    let agents = all.lock().report();
    Report::Agents {
        diagnostics: compat::diagnostics(env!("CARGO_PKG_VERSION"), &agents, unix_now()),
        agents,
    }
}

pub fn look_for_agents(all: &Mutex<Compat>, finder: &Mutex<Finder>) {
    let found = finder.lock().look();
    if let Some(found) = found {
        all.lock().installed(&found, unix_now());
    }
}

/// What the sessions show of their agents right now.
pub fn observe_agents(
    all: &Mutex<Compat>,
    facts: &[Facts],
    journals: &HashMap<String, Arc<Journal>>,
) {
    let sessions: Vec<Observed> = facts
        .iter()
        .map(|f| {
            let journal = journals.get(&f.pane_id);
            Observed {
                pane_id: &f.pane_id,
                agent: f.agent,
                status: f.status,
                running: journal.map(|j| &*j.version).filter(|v| !v.is_empty()),
                since: f.since,
                agrees: f.agrees,
                answerable: f.answerable,
                record: journal.is_some_and(|j| j.last_event > 0),
                chat: f.chat.is_some(),
            }
        })
        .collect();
    all.lock().observe(&sessions, unix_now());
}

/// The files that differ from the last commit, as `+12 -3 src/a.rs`.
fn changes(root: &Path) -> Vec<String> {
    let git = |args: &[&str]| {
        let mut cmd = git_cmd();
        cmd.arg("--no-optional-locks")
            .args(["-c", "core.fsmonitor=false", "-c", "core.quotePath=false"])
            .arg("-C")
            .arg(root)
            .args(args);
        let output = cmd.stdin(Stdio::null()).stderr(Stdio::null()).output();
        let output = output.map(|o| o.stdout).unwrap_or_default();
        String::from_utf8_lossy(&output).into_owned()
    };
    let known = git(&["diff", "--numstat", "--no-renames", "--no-ext-diff", "HEAD"]);
    let mut list: Vec<String> = known
        .lines()
        .filter_map(|line| {
            let mut parts = line.splitn(3, '\t');
            let (added, removed) = (parts.next()?, parts.next()?);
            Some(format!("+{added} -{removed} {}", parts.next()?))
        })
        .collect();
    let new = git(&["ls-files", "--others", "--exclude-standard"]);
    list.extend(new.lines().map(|name| format!("new file {name}")));
    list
}

/// Answers what is asked about the checks of the project in `folder`.
pub fn check(all: &Checks, folder: &Path, journal: &Journal, ask: Supervise) -> Report {
    let known = |pane_id| Report::Checks {
        pane_id,
        folder: folder.to_owned(),
        verification: verification(all, folder, journal, Newest::of(folder)),
    };
    match ask {
        Supervise::Checks { pane_id } => known(pane_id),
        Supervise::RunChecks { command, .. } => {
            let commands = all.of(folder).0.into_iter().map(|c| c.command);
            // Only what the user can see in the list.
            let wanted = commands.filter(|c| command.as_ref().is_none_or(|only| only == c));
            Report::outcome(all.run(folder, &wanted.collect::<Vec<_>>()))
        }
        Supervise::StopChecks { pane_id } => {
            all.stop(folder);
            known(pane_id)
        }
        Supervise::ChooseChecks { pane_id, commands } => match all.choose(folder, commands) {
            Ok(()) => known(pane_id),
            Err(err) => Report::outcome(Err(err)),
        },
        _ => Report::Unknown,
    }
}

fn verification(all: &Checks, folder: &Path, journal: &Journal, newest: Newest) -> Verification {
    let (known, chosen) = all.of(folder);
    let (runs, running) = all.runs(folder);
    let mut found = checks::verify(journal, folder, known, chosen, &runs, newest, unix_now());
    found.running = running;
    found
}

fn unix_now() -> At {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |d| d.as_secs())
}

/// What the supervisor found out about the work of a pane.
#[derive(Debug, Clone, Default)]
pub struct Verdict {
    pub level: Option<Level>,
    pub checking: Option<String>,
    pub at_risk: Option<u32>,
}

/// What was found out about the work of a pane the last time.
struct Judged {
    journal: Arc<Journal>,
    version: u64,
    at: Instant,
    level: Option<Level>,
    running: Option<String>,
}

struct Followed {
    chat: String,
    reader: Option<Reader>,
    looked: Instant,
    journal: Arc<Journal>,
}

pub struct Supervisor {
    homes: AgentHomes,
    chats: HashMap<String, Followed>,
    detector: Detector,
    judged: HashMap<String, Judged>,
}

/// `.git/worktrees/name` belongs to `.git`.
fn common_dir(git_dir: &Path) -> &Path {
    let parent = git_dir.parent();
    let of_worktree = parent.filter(|p| p.file_name().is_some_and(|n| n == "worktrees"));
    of_worktree.and_then(Path::parent).unwrap_or(git_dir)
}

impl Supervisor {
    pub fn new(homes: AgentHomes) -> Self {
        Self {
            homes,
            chats: HashMap::new(),
            detector: Detector::default(),
            judged: HashMap::new(),
        }
    }

    /// Agents that get in each other's way, given what each one did.
    pub fn conflicts(
        &mut self,
        facts: &[Facts],
        journals: &HashMap<String, Arc<Journal>>,
        dismissed: &[u64],
        ledger: &Mutex<Ledger>,
    ) -> Vec<Conflict> {
        for id in dismissed {
            self.detector.dismiss(*id);
        }
        let parties: Vec<Party> = facts
            .iter()
            .map(|f| (f, resolve_git_repo_root(&f.cwd)))
            .map(|(f, git)| Party {
                pane_id: f.pane_id.clone(),
                agent: f.agent,
                status: f.status,
                root: git.as_ref().map(|(root, _)| normalize(root)),
                repo: git.as_ref().map(|(_, dir)| normalize(common_dir(dir))),
                branch: f.branch.clone(),
                dirty: f.dirty,
                journal: journals.get(&f.pane_id).cloned(),
            })
            .collect();
        self.detector.detect(&parties, unix_now(), |port| {
            let owners: Vec<(i32, String)> = {
                let ledger = ledger.lock();
                let panes = ledger.panes.iter();
                panes
                    .flat_map(|(pane, found)| found.iter().map(|p| (p.pid, pane.clone())))
                    .collect()
            };
            let pids: Vec<i32> = owners.iter().map(|(pid, _)| *pid).collect();
            let ports = process_table::listening_ports(&pids);
            let mut owners = owners.into_iter();
            owners
                .find(|(pid, _)| ports.get(pid).is_some_and(|p| p.contains(&port)))
                .map(|(_, pane)| pane)
        })
    }

    /// How far the finished work of each agent was verified, and the check that runs.
    pub fn verified(
        &mut self,
        facts: &[Facts],
        journals: &HashMap<String, Arc<Journal>>,
        all: &Checks,
        now: Instant,
    ) -> HashMap<String, Verdict> {
        let version = all.version();
        self.judged.retain(|pane, _| journals.contains_key(pane));
        let mut newest_by_folder: HashMap<PathBuf, Newest> = HashMap::new();
        for fact in facts {
            let Some(journal) = journals.get(&fact.pane_id) else {
                continue;
            };
            // Nobody waits for a verdict on work in progress.
            if matches!(fact.status, AgentStatus::Working | AgentStatus::Blocked) {
                self.judged.remove(&fact.pane_id);
                continue;
            }
            let known = self.judged.get(&fact.pane_id).is_some_and(|j| {
                Arc::ptr_eq(&j.journal, journal) && j.version == version && now < j.at + JUDGE_AGAIN
            });
            if known {
                continue;
            }
            let (level, running) = if journal.files.is_empty() {
                (None, None)
            } else {
                let folder = checks::project_folder(&fact.cwd);
                let newest = newest_by_folder
                    .entry(folder.clone())
                    .or_insert_with(|| Newest::of(&folder))
                    .clone();
                let found = verification(all, &folder, journal, newest);
                (found.level, found.running)
            };
            let judged = Judged {
                journal: Arc::clone(journal),
                version,
                at: now,
                level,
                running,
            };
            self.judged.insert(fact.pane_id.clone(), judged);
        }
        let judged = self.judged.iter();
        judged
            .map(|(pane, j)| {
                let verdict = Verdict {
                    level: j.level,
                    checking: j.running.clone(),
                    at_risk: None,
                };
                (pane.clone(), verdict)
            })
            .collect()
    }

    /// Reads what the agents added to their transcripts. A pane without one is left out.
    pub fn journals(&mut self, facts: &[Facts], now: Instant) -> HashMap<String, Arc<Journal>> {
        self.chats
            .retain(|pane, _| facts.iter().any(|f| f.pane_id == *pane && f.chat.is_some()));
        for fact in facts {
            let Some(chat) = &fact.chat else { continue };
            let known = self.chats.get(&fact.pane_id).is_some_and(|c| {
                c.chat == *chat && (c.reader.is_some() || now < c.looked + LOOK_AGAIN)
            });
            if !known {
                let path = transcript(&self.homes, fact.agent, &fact.cwd, chat);
                let reader = path.map(|p| Reader::new(fact.agent, p, fact.cwd.clone()));
                let followed = Followed {
                    chat: chat.clone(),
                    reader,
                    looked: now,
                    journal: Arc::default(),
                };
                self.chats.insert(fact.pane_id.clone(), followed);
            }
            if let Some(followed) = self.chats.get_mut(&fact.pane_id)
                && let Some(reader) = &mut followed.reader
                && reader.read()
            {
                followed.journal = Arc::new(reader.journal().clone());
            }
        }
        self.chats
            .iter()
            .filter(|(_, c)| c.reader.is_some())
            .map(|(pane, c)| (pane.clone(), Arc::clone(&c.journal)))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kind_from_a_newer_client_is_ignored() {
        let newer = r#"{"kind":"teleport","pane_id":"p"}"#;
        assert_eq!(
            serde_json::from_str::<Supervise>(newer).unwrap(),
            Supervise::Unknown
        );
        let ask = Supervise::Work {
            pane_id: "p".into(),
        };
        let text = serde_json::to_string(&ask).unwrap();
        assert_eq!(serde_json::from_str::<Supervise>(&text).unwrap(), ask);
    }

    #[test]
    fn a_pane_is_followed_from_chat_to_chat() {
        let home = std::env::temp_dir().join(format!("rulo-supervise-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let project = home.join("projects/-w-app");
        std::fs::create_dir_all(&project).unwrap();
        let chat = |id: &str, text: &str| {
            let line = serde_json::json!({
                "type": "user", "timestamp": "2026-12-25T10:00:00.000Z",
                "origin": { "kind": "human" }, "message": { "content": text },
            });
            std::fs::write(project.join(format!("{id}.jsonl")), format!("{line}\n")).unwrap();
        };
        chat("one", "Fix the login\nand its tests");
        let mut supervisor = Supervisor::new(AgentHomes {
            claude: home.clone(),
            codex: home.join("none"),
        });
        let fact = |chat: &str| Facts {
            pane_id: "p".into(),
            agent: AgentKind::Claude,
            status: AgentStatus::Working,
            chat: Some(chat.into()),
            cwd: "/w/app".into(),
            branch: None,
            dirty: false,
            since: 0,
            agrees: None,
            answerable: None,
        };
        let now = Instant::now();
        let brief = |journals: HashMap<String, Arc<Journal>>| {
            journals.get("p").map(|j| WorkBrief::of(j).objective)
        };
        let first = brief(supervisor.journals(&[fact("one")], now));
        assert_eq!(first.as_deref(), Some("Fix the login"));
        // The transcript of a new chat appears with its first message.
        assert_eq!(brief(supervisor.journals(&[fact("two")], now)), None);
        chat("two", "Add a cache");
        let later = now + LOOK_AGAIN;
        let second = brief(supervisor.journals(&[fact("two")], later));
        assert_eq!(second.as_deref(), Some("Add a cache"));
        assert!(supervisor.journals(&[], later).is_empty());
        let _ = std::fs::remove_dir_all(&home);
    }
}
