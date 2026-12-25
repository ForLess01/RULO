//! Tasks that wait for their turn: for an agent with quota, for another task, or for the folder to
//! be free. Whether one may start is decided here from what is known; the daemon opens the agent.

use crate::checks::Level;
use crate::context::write_private;
use crate::journal::At;
use crate::process_table::Pressure;
use rulo_agents::{AgentKind, AgentQuota, AgentStatus};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

const MAX_TASKS: usize = 200;
const MAX_TITLE: usize = 90;
const MAX_TEXT: usize = 40_000;
/// Finished tasks that are remembered.
const KEPT_DONE: usize = 30;
/// An agent with less of its quota left starts nothing by itself.
const ENOUGH_QUOTA: f32 = 10.0;
/// An agent goes quiet for a moment between two steps.
const QUIET_FOR: At = 8;
/// A short answer can come and go between two looks.
const QUIET_WITHOUT_WORK: At = 60;

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Priority {
    High,
    #[default]
    Normal,
    Low,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "at", rename_all = "snake_case")]
pub enum Stage {
    #[default]
    Waiting,
    Running {
        pane_id: String,
        /// When its agent got the text, and whether it was seen at work since then.
        #[serde(default)]
        told: Option<At>,
        #[serde(default)]
        worked: bool,
        #[serde(default)]
        quiet: Option<At>,
    },
    Done {
        /// The checks of the project failed over what it left.
        #[serde(default)]
        checks_failed: bool,
    },
    Stopped {
        why: String,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Task {
    pub id: u64,
    pub title: String,
    pub text: String,
    pub folder: PathBuf,
    /// `None` for whichever has more quota left.
    #[serde(default)]
    pub agent: Option<AgentKind>,
    /// The only model it may use; `None` for the one the agent has set.
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub priority: Priority,
    /// The tasks that go first.
    #[serde(default)]
    pub after: Vec<u64>,
    /// Never starts by itself.
    #[serde(default)]
    pub held: bool,
    #[serde(default)]
    pub stage: Stage,
    /// The agent that took it, and when that or its end was.
    #[serde(default)]
    pub taken_by: Option<AgentKind>,
    #[serde(default)]
    pub changed: At,
}

impl Task {
    pub fn is_waiting(&self) -> bool {
        self.stage == Stage::Waiting
    }

    pub fn pane(&self) -> Option<&str> {
        match &self.stage {
            Stage::Running { pane_id, .. } => Some(pane_id),
            _ => None,
        }
    }
}

/// Something the user changes in a task.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "what", rename_all = "snake_case")]
pub enum Change {
    Agent {
        agent: Option<AgentKind>,
    },
    Model {
        model: Option<String>,
    },
    Priority {
        priority: Priority,
    },
    /// Whether it waits for another one.
    After {
        id: u64,
        wait: bool,
    },
    Held {
        held: bool,
    },
    /// The user says that it is done, or that it is not.
    Done {
        done: bool,
    },
    Remove,
    #[serde(other)]
    Unknown,
}

/// A task and why it does not start.
#[derive(Debug, Clone, PartialEq, Hash, Serialize, Deserialize)]
pub struct TaskView {
    #[serde(flatten)]
    pub task: Task,
    #[serde(default)]
    pub hold: Option<String>,
}

/// What decides whether a task may start.
#[derive(Debug, Clone, Default)]
pub struct World {
    /// What is left of the quota of each agent, and when it comes back.
    pub quota: HashMap<AgentKind, (f32, Option<String>)>,
    pub missing: Vec<AgentKind>,
    /// Working copies where an agent is in the middle of something, and which one.
    pub busy: Vec<(PathBuf, String)>,
    pub pressure: Pressure,
    /// How many may run at once.
    pub at_once: usize,
}

/// What the pane of a running task shows.
#[derive(Debug, Clone, Default)]
pub struct PaneNow {
    pub agent: Option<AgentKind>,
    pub status: Option<AgentStatus>,
    /// The text of the task still waits for the agent to be ready.
    pub untold: bool,
    pub interrupted: bool,
    pub level: Option<Level>,
}

#[derive(Default, Serialize, Deserialize)]
struct Saved {
    next: u64,
    tasks: Vec<Task>,
}

/// The tasks of the user, kept in `<state>/tasks.json`.
pub struct Tasks {
    file: PathBuf,
    saved: Saved,
}

impl Tasks {
    /// A task that was running when the daemon ended does not start again by itself: nobody knows
    /// how far it got.
    pub fn open(state_dir: &Path) -> Self {
        let file = state_dir.join("tasks.json");
        let text = std::fs::read(&file).unwrap_or_default();
        let mut saved: Saved = serde_json::from_slice(&text).unwrap_or_else(|err| {
            if !text.is_empty() {
                // Not written over, so that they can be brought back.
                tracing::warn!("cannot read the tasks: {err}");
                let _ = std::fs::rename(&file, file.with_extension("unreadable"));
            }
            Saved::default()
        });
        for task in &mut saved.tasks {
            if matches!(task.stage, Stage::Running { .. } | Stage::Unknown) {
                task.stage = Stage::Stopped {
                    why: "RULO was closed while it ran".into(),
                };
            }
        }
        let highest = saved.tasks.iter().map(|t| t.id).max().unwrap_or(0);
        saved.next = saved.next.max(highest + 1);
        Self { file, saved }
    }

    pub fn is_empty(&self) -> bool {
        self.saved.tasks.is_empty()
    }

    pub fn get(&self, id: u64) -> Option<&Task> {
        self.saved.tasks.iter().find(|t| t.id == id)
    }

    pub fn running(&self) -> impl Iterator<Item = &Task> {
        self.saved.tasks.iter().filter(|t| t.pane().is_some())
    }

    pub fn any_waiting(&self) -> bool {
        self.saved.tasks.iter().any(Task::is_waiting)
    }

    pub fn add(
        &mut self,
        title: &str,
        text: &str,
        folder: PathBuf,
        agent: Option<AgentKind>,
        now: At,
    ) -> Result<u64, String> {
        let text = text.trim();
        if text.is_empty() {
            return Err("The task says nothing".into());
        }
        if text.len() > MAX_TEXT {
            return Err("The task is too long".into());
        }
        if self.saved.tasks.len() >= MAX_TASKS {
            return Err("There are too many tasks. Remove some first".into());
        }
        let title = if title.trim().is_empty() { text } else { title };
        let line = title.lines().find(|l| !l.trim().is_empty());
        let line = line.unwrap_or_default().trim();
        let mut title: String = line.chars().take(MAX_TITLE).collect();
        if line.chars().count() > MAX_TITLE {
            title.push('…');
        }
        let id = self.saved.next;
        self.change(|saved| {
            saved.next += 1;
            saved.tasks.push(Task {
                id,
                title,
                text: text.to_owned(),
                folder,
                agent,
                model: None,
                priority: Priority::Normal,
                after: Vec::new(),
                held: false,
                stage: Stage::Waiting,
                taken_by: None,
                changed: now,
            });
            Ok(id)
        })
    }

    pub fn edit(&mut self, id: u64, change: Change, now: At) -> Result<(), String> {
        let task = self.get(id).ok_or("This task is gone")?;
        let running = task.pane().is_some();
        if running && !matches!(change, Change::Remove | Change::Done { done: true }) {
            return Err("It is running already".into());
        }
        if let Change::After { id: other, wait } = change
            && wait
            && (other == id || self.waits_for(other, id))
        {
            return Err("They would wait for each other".into());
        }
        self.change(|saved| {
            if change == Change::Remove {
                saved.tasks.retain(|t| t.id != id);
                for task in &mut saved.tasks {
                    task.after.retain(|a| *a != id);
                }
                return Ok(());
            }
            let known: Vec<u64> = saved.tasks.iter().map(|t| t.id).collect();
            let task = saved.tasks.iter_mut().find(|t| t.id == id);
            let task = task.ok_or("This task is gone")?;
            match change {
                Change::Agent { agent } => {
                    if task.agent != agent {
                        task.model = None;
                    }
                    task.agent = agent.filter(|a| a.is_ai_agent());
                }
                Change::Model { model } => {
                    if model.as_deref().is_some_and(|m| !is_model(m)) {
                        return Err("That is not the name of a model".into());
                    }
                    task.model = model;
                }
                Change::Priority { priority } => task.priority = priority,
                Change::After { id: other, wait } => {
                    task.after.retain(|a| *a != other);
                    if wait && known.contains(&other) {
                        task.after.push(other);
                    }
                }
                Change::Held { held } => task.held = held,
                Change::Done { done } => {
                    task.changed = now;
                    task.stage = if done {
                        Stage::Done {
                            checks_failed: false,
                        }
                    } else {
                        Stage::Waiting
                    };
                }
                Change::Remove | Change::Unknown => {}
            }
            Ok(())
        })
    }

    /// Whether `id` comes after `other`, also through others.
    fn waits_for(&self, id: u64, other: u64) -> bool {
        let (mut open, mut seen) = (vec![id], Vec::new());
        while let Some(at) = open.pop() {
            if at == other {
                return true;
            }
            if !seen.contains(&at) {
                seen.push(at);
                open.extend(self.get(at).map(|t| t.after.clone()).unwrap_or_default());
            }
        }
        false
    }

    /// The agent that would take a task, or why none does.
    pub fn agent_for(&self, task: &Task, world: &World) -> Result<AgentKind, String> {
        let left = |agent| world.quota.get(&agent).map(|(left, _)| *left);
        let limited = |agent| left(agent).is_some_and(|l| l < ENOUGH_QUOTA);
        if let Some(agent) = task.agent {
            let name = agent.display_name();
            if world.missing.contains(&agent) {
                return Err(format!("{name} is not installed"));
            }
            if !limited(agent) {
                return Ok(agent);
            }
            let resets = world.quota.get(&agent).and_then(|(_, at)| at.as_ref());
            let resets = resets.map_or(String::new(), |at| format!(", resets in {at}"));
            return Err(format!("Waiting for quota of {name}{resets}"));
        }
        let there = crate::compat::AGENTS
            .into_iter()
            .filter(|a| !world.missing.contains(a) && !limited(*a));
        // One whose quota is known goes before one that may have none.
        there
            .max_by(|a, b| {
                let known = |a| left(a).unwrap_or(0.0);
                // The first of those that are the same.
                known(*a).total_cmp(&known(*b)).then(b.id().cmp(a.id()))
            })
            .ok_or_else(|| "Waiting for quota of any agent".into())
    }

    /// Why a task does not start by itself, for the user.
    pub fn hold(&self, task: &Task, world: &World) -> Option<String> {
        if !task.is_waiting() {
            return None;
        }
        for before in task.after.iter().filter_map(|id| self.get(*id)) {
            let title = &before.title;
            match &before.stage {
                Stage::Done {
                    checks_failed: false,
                } => {}
                Stage::Done { .. } => {
                    return Some(format!("The checks failed after “{title}”"));
                }
                Stage::Stopped { .. } => return Some(format!("“{title}” did not finish")),
                _ => return Some(format!("Waiting for “{title}”")),
            }
        }
        if !task.folder.is_dir() {
            return Some("Its folder is gone".into());
        }
        if let Err(why) = self.agent_for(task, world) {
            return Some(why);
        }
        let here = root_of(&task.folder);
        if let Some((_, who)) = world.busy.iter().find(|(root, _)| *root == here) {
            return Some(format!("{who} is working in the same folder"));
        }
        let running = |t: &&Task| root_of(&t.folder) == here;
        if let Some(other) = self.running().find(running) {
            return Some(format!("“{}” runs in the same folder", other.title));
        }
        if world.pressure != Pressure::Normal {
            return Some("Waiting for free memory".into());
        }
        if self.running().count() >= world.at_once {
            return Some("Waiting for another task to finish".into());
        }
        None
    }

    /// The task that starts next by itself.
    pub fn next(&self, world: &World) -> Option<u64> {
        let waiting = self.saved.tasks.iter().filter(|t| t.is_waiting());
        let mut waiting: Vec<_> = waiting.filter(|t| !t.held).collect();
        waiting.sort_by_key(|t| (t.priority, t.id));
        let next = waiting
            .into_iter()
            .find(|t| self.hold(t, world).is_none())?;
        Some(next.id)
    }

    pub fn views(&self, world: &World) -> Vec<TaskView> {
        let place = |t: &Task| match t.stage {
            Stage::Running { .. } => 0,
            Stage::Waiting | Stage::Unknown => 1,
            Stage::Stopped { .. } => 2,
            Stage::Done { .. } => 3,
        };
        let mut all: Vec<_> = self.saved.tasks.iter().collect();
        all.sort_by_key(|t| (place(t), t.priority, t.id));
        all.into_iter()
            .map(|task| TaskView {
                hold: self.hold(task, world),
                task: task.clone(),
            })
            .collect()
    }

    /// Notes that `agent` takes a task before it is opened, so that it never starts twice.
    pub fn begin(&mut self, id: u64, agent: AgentKind, now: At) -> Result<(), String> {
        self.change(|saved| {
            let task = saved.tasks.iter_mut().find(|t| t.id == id);
            let task = task.ok_or("This task is gone")?;
            if matches!(task.stage, Stage::Running { .. }) {
                return Err("It is running already".into());
            }
            task.stage = Stage::Running {
                pane_id: String::new(),
                told: None,
                worked: false,
                quiet: None,
            };
            task.taken_by = Some(agent);
            task.changed = now;
            Ok(())
        })
    }

    pub fn opened(&mut self, id: u64, pane: Result<String, String>) {
        self.update(|task| {
            if task.id != id {
                return false;
            }
            match (&pane, &mut task.stage) {
                (Ok(pane), Stage::Running { pane_id, .. }) => *pane_id = pane.clone(),
                (Err(why), stage) => *stage = Stage::Stopped { why: why.clone() },
                _ => {}
            }
            true
        });
    }

    /// Follows the running tasks by what their panes show.
    pub fn follow(&mut self, panes: &HashMap<String, PaneNow>, now: At) {
        self.update(|task| {
            let agent = task.taken_by;
            let Stage::Running {
                pane_id,
                told,
                worked,
                quiet,
            } = &mut task.stage
            else {
                return false;
            };
            let stop = |why: &str| Stage::Stopped { why: why.into() };
            let end = match panes.get(pane_id) {
                None => Some(stop("Its session was closed")),
                Some(pane) if pane.untold => return false,
                // Until it draws its screen it is a shell.
                Some(pane) if told.is_some() && pane.agent != agent => {
                    Some(stop("Its agent was closed"))
                }
                Some(pane) => {
                    let since = *told.get_or_insert(now);
                    match pane.status {
                        Some(AgentStatus::Working) => {
                            let changed = !*worked || quiet.is_some();
                            (*worked, *quiet) = (true, None);
                            return changed;
                        }
                        // It waits for the user or for its quota, and goes on after that.
                        Some(AgentStatus::Blocked | AgentStatus::RateLimited) => {
                            *quiet = None;
                            None
                        }
                        status => {
                            let quiet_since = *quiet.get_or_insert(now);
                            let enough = now.saturating_sub(quiet_since) >= QUIET_FOR
                                && (*worked || now.saturating_sub(since) >= QUIET_WITHOUT_WORK);
                            enough.then(|| match status {
                                _ if pane.interrupted => stop("It was interrupted"),
                                Some(AgentStatus::Failed) => stop("It ended with an error"),
                                _ => Stage::Done {
                                    checks_failed: pane.level == Some(Level::Failed),
                                },
                            })
                        }
                    }
                }
            };
            let Some(end) = end else {
                return false;
            };
            task.stage = end;
            task.changed = now;
            true
        });
    }

    /// The text of a task could not reach its agent.
    pub fn unheard(&mut self, pane: &str, now: At) {
        self.update(|task| {
            let its = task.pane() == Some(pane);
            if its {
                let why = "Its agent was not ready to begin".into();
                (task.stage, task.changed) = (Stage::Stopped { why }, now);
            }
            its
        });
    }

    fn update(&mut self, mut change: impl FnMut(&mut Task) -> bool) {
        let mut changed = false;
        for task in &mut self.saved.tasks {
            changed |= change(task);
        }
        if changed && let Err(err) = self.save() {
            tracing::warn!("{err}");
        }
    }

    /// Changes the tasks and keeps that, or leaves them as they were.
    fn change<T>(
        &mut self,
        change: impl FnOnce(&mut Saved) -> Result<T, String>,
    ) -> Result<T, String> {
        let before = Saved {
            next: self.saved.next,
            tasks: self.saved.tasks.clone(),
        };
        let result = change(&mut self.saved).and_then(|done| self.save().map(|()| done));
        if result.is_err() {
            self.saved = before;
        }
        result
    }

    fn save(&mut self) -> Result<(), String> {
        let mut done: Vec<_> = self
            .saved
            .tasks
            .iter()
            .filter(|t| matches!(t.stage, Stage::Done { .. }))
            .map(|t| (t.changed, t.id))
            .collect();
        done.sort_unstable();
        done.truncate(done.len().saturating_sub(KEPT_DONE));
        // One that others wait for stays.
        let needed: Vec<u64> = self
            .saved
            .tasks
            .iter()
            .flat_map(|t| t.after.clone())
            .collect();
        self.saved
            .tasks
            .retain(|t| needed.contains(&t.id) || !done.iter().any(|(_, id)| *id == t.id));
        serde_json::to_vec(&self.saved)
            .map_err(std::io::Error::other)
            .and_then(|text| write_private(&self.file, &text))
            .map_err(|err| format!("The tasks cannot be saved: {err}"))
    }
}

/// What is left of a quota in percent, and when it comes back. A window whose time came is whole
/// again even if nobody told so yet.
pub fn quota_left(quota: &AgentQuota, now: At) -> Option<(f32, Option<String>)> {
    let windows = [&quota.five_hour, &quota.weekly].into_iter().flatten();
    let left: Vec<_> = windows
        .map(|w| match w.resets_at {
            Some(at) if at <= now => (100.0, None, true),
            Some(at) => {
                let (hours, minutes) = ((at - now) / 3600, (at - now) % 3600 / 60);
                let text = match hours {
                    0 => format!("{}m", minutes.max(1)),
                    1..48 => format!("{hours}h {minutes}m"),
                    _ => format!("{}d {}h", hours / 24, hours % 24),
                };
                (100.0 - w.used_percent, Some(text), false)
            }
            None => (100.0 - w.used_percent, w.resets_in.clone(), false),
        })
        .collect();
    let over = !left.is_empty() && left.iter().any(|(_, _, over)| *over);
    let least = left.into_iter().min_by(|a, b| a.0.total_cmp(&b.0));
    if quota.rate_limited && !over {
        let resets = least.and_then(|(_, at, _)| at);
        return Some((0.0, resets.or_else(|| quota.resets_in.clone())));
    }
    least.map(|(left, at, _)| (left.max(0.0), at))
}

/// The working copy a folder is in, or the folder.
pub fn root_of(folder: &Path) -> PathBuf {
    crate::git::resolve_git_repo_root(folder).map_or_else(|| folder.to_owned(), |(root, _)| root)
}

/// It ends up in a command, so nothing but the shape of a name is accepted.
fn is_model(name: &str) -> bool {
    let first = name
        .bytes()
        .next()
        .is_some_and(|b| b.is_ascii_alphanumeric());
    first
        && name.len() <= 80
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-._:/".contains(&b))
}

/// Whether the model of an agent can be chosen when it starts.
pub fn takes_model(agent: AgentKind) -> bool {
    use AgentKind::{Agy, Claude, Codex, Gemini};
    matches!(agent, Claude | Codex | Gemini | Agy)
}

/// The command that opens an agent, with the model it may use.
pub fn command(agent: AgentKind, model: Option<&str>) -> Option<String> {
    let open = agent.launch_command()?;
    let model = model.filter(|m| takes_model(agent) && is_model(m));
    Some(match model {
        Some(model) => format!("{open} --model {model}"),
        None => open.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Dir(PathBuf);

    impl Dir {
        fn new(name: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("rulo-tasks-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn folder(&self, name: &str) -> PathBuf {
            let folder = self.0.join(name);
            std::fs::create_dir_all(&folder).unwrap();
            folder
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn world() -> World {
        World {
            at_once: 2,
            ..World::default()
        }
    }

    fn add(all: &mut Tasks, text: &str, folder: PathBuf) -> u64 {
        all.add("", text, folder, Some(AgentKind::Claude), 100)
            .unwrap()
    }

    fn run(all: &mut Tasks, id: u64, pane: &str) {
        all.begin(id, AgentKind::Claude, 100).unwrap();
        all.opened(id, Ok(pane.into()));
    }

    fn shows(status: AgentStatus) -> PaneNow {
        PaneNow {
            agent: Some(AgentKind::Claude),
            status: Some(status),
            ..PaneNow::default()
        }
    }

    fn see(all: &mut Tasks, pane: &str, now: PaneNow, at: At) {
        all.follow(&HashMap::from([(pane.to_owned(), now)]), at);
    }

    #[test]
    fn a_task_waits_for_quota_and_any_agent_takes_the_one_with_more() {
        let dir = Dir::new("quota");
        let mut all = Tasks::open(&dir.0);
        let id = add(&mut all, "Faster renderer\nwith details", dir.folder("a"));
        assert_eq!(all.get(id).unwrap().title, "Faster renderer");
        let mut world = world();
        assert_eq!(
            all.next(&world),
            Some(id),
            "a quota that is not known is no reason"
        );
        let some = |left, resets: &str| (left, Some(resets.to_owned()));
        world.quota.insert(AgentKind::Claude, some(3.0, "2h 5m"));
        world.quota.insert(AgentKind::Codex, some(40.0, "1h"));
        world.quota.insert(AgentKind::Agy, some(70.0, "1h"));
        assert_eq!(all.next(&world), None);
        assert_eq!(
            all.views(&world)[0].hold.as_deref(),
            Some("Waiting for quota of Claude Code, resets in 2h 5m")
        );
        all.edit(id, Change::Agent { agent: None }, 100).unwrap();
        let task = all.get(id).unwrap().clone();
        assert_eq!(all.agent_for(&task, &world), Ok(AgentKind::Agy));
        world.missing = vec![AgentKind::Agy];
        assert_eq!(all.agent_for(&task, &world), Ok(AgentKind::Codex));
        world.missing = crate::compat::AGENTS.to_vec();
        assert!(all.agent_for(&task, &world).is_err());
    }

    #[test]
    fn a_task_waits_for_the_ones_before_it_and_for_its_folder() {
        let dir = Dir::new("order");
        let mut all = Tasks::open(&dir.0);
        let world = world();
        let first = add(&mut all, "First", dir.folder("a"));
        let second = add(&mut all, "Second", dir.folder("b"));
        let after = |id, wait| Change::After { id, wait };
        all.edit(second, after(first, true), 100).unwrap();
        assert!(
            all.edit(first, after(second, true), 100).is_err(),
            "a circle"
        );
        assert!(all.edit(first, after(first, true), 100).is_err());
        let hold = |all: &Tasks, id| all.hold(all.get(id).unwrap(), &world);
        assert_eq!(hold(&all, second).as_deref(), Some("Waiting for “First”"));

        run(&mut all, first, "p1");
        assert_eq!(all.next(&world), None);
        let same = add(&mut all, "Third", dir.folder("a"));
        assert_eq!(
            hold(&all, same).as_deref(),
            Some("“First” runs in the same folder")
        );
        see(&mut all, "p1", shows(AgentStatus::Working), 110);
        see(&mut all, "p1", shows(AgentStatus::Idle), 120);
        assert_eq!(all.next(&world), None, "it may only be between two steps");
        let mut ended = shows(AgentStatus::Idle);
        ended.level = Some(Level::Failed);
        see(&mut all, "p1", ended, 130);
        assert_eq!(
            hold(&all, second).as_deref(),
            Some("The checks failed after “First”")
        );
        all.edit(first, Change::Done { done: true }, 140).unwrap();
        assert_eq!(all.next(&world), Some(second));
        all.edit(first, Change::Remove, 150).unwrap();
        assert!(all.get(second).unwrap().after.is_empty());
    }

    #[test]
    fn what_is_urgent_goes_first_and_what_is_held_never_starts_alone() {
        let dir = Dir::new("priority");
        let mut all = Tasks::open(&dir.0);
        let mut world = world();
        let one = add(&mut all, "One", dir.folder("a"));
        let two = add(&mut all, "Two", dir.folder("b"));
        let three = add(&mut all, "Three", dir.folder("c"));
        let high = Change::Priority {
            priority: Priority::High,
        };
        all.edit(three, high, 100).unwrap();
        assert_eq!(all.next(&world), Some(three));
        all.edit(three, Change::Held { held: true }, 100).unwrap();
        assert_eq!(all.next(&world), Some(one));
        world.busy = vec![(root_of(&dir.0.join("a")), "Codex".into())];
        assert_eq!(all.next(&world), Some(two), "somebody else works there");
        world.pressure = Pressure::High;
        assert_eq!(all.next(&world), None);
        world.pressure = Pressure::Normal;
        world.at_once = 1;
        run(&mut all, two, "p1");
        world.busy.clear();
        assert_eq!(all.next(&world), None, "one at a time");
    }

    #[test]
    fn a_task_ends_when_its_agent_does_and_not_while_it_asks() {
        let dir = Dir::new("end");
        let mut all = Tasks::open(&dir.0);
        let mut try_it = |seen: Vec<(AgentStatus, At)>, change: fn(&mut PaneNow)| {
            let id = add(&mut all, "Task", dir.folder("a"));
            run(&mut all, id, "p1");
            for (status, at) in seen {
                let mut now = shows(status);
                change(&mut now);
                see(&mut all, "p1", now, at);
            }
            let stage = all.get(id).unwrap().stage.clone();
            all.edit(id, Change::Remove, 0).unwrap();
            stage
        };
        use AgentStatus::{Blocked, Done, Failed, Idle, RateLimited, Working};
        let done = Stage::Done {
            checks_failed: false,
        };
        let stopped = |stage: &Stage| matches!(stage, Stage::Stopped { .. });
        let running = |stage: &Stage| matches!(stage, Stage::Running { .. });
        let worked = vec![(Working, 10), (Done, 20), (Done, 30)];
        assert_eq!(try_it(worked.clone(), |_| ()), done);
        assert!(stopped(&try_it(worked.clone(), |p| p.interrupted = true)));
        assert!(stopped(&try_it(
            vec![(Working, 10), (Failed, 20), (Failed, 30)],
            |_| ()
        )));
        for waits in [Blocked, RateLimited] {
            let seen = vec![(Working, 10), (waits, 20), (waits, 9000)];
            assert!(running(&try_it(seen, |_| ())), "{waits:?}");
        }
        assert!(running(&try_it(
            vec![(Working, 10), (Idle, 20), (Working, 24), (Idle, 29)],
            |_| ()
        )));
        // One that answers at once is never seen at work.
        assert!(running(&try_it(vec![(Idle, 10), (Idle, 40)], |_| ())));
        assert_eq!(try_it(vec![(Idle, 10), (Idle, 80)], |_| ()), done);
        assert!(running(&try_it(vec![(Idle, 10), (Idle, 900)], |p| p
            .untold =
            true)));
        assert!(stopped(&try_it(vec![(Working, 10), (Idle, 11)], |p| p
            .agent =
            p.agent.filter(|_| p.status != Some(Idle)))));
    }

    #[test]
    fn tasks_are_kept_and_one_that_ran_does_not_start_twice() {
        let dir = Dir::new("kept");
        let mut all = Tasks::open(&dir.0);
        let one = add(&mut all, "One", dir.folder("a"));
        let two = add(&mut all, "Two", dir.folder("b"));
        run(&mut all, one, "p1");
        assert!(all.begin(one, AgentKind::Claude, 100).is_err());
        assert!(all.edit(one, Change::Held { held: true }, 100).is_err());

        let mut all = Tasks::open(&dir.0);
        assert!(matches!(all.get(one).unwrap().stage, Stage::Stopped { .. }));
        assert_eq!(all.next(&world()), Some(two));
        let new = add(&mut all, "New", dir.folder("a"));
        assert!(new > two, "an id is never used again");
        all.edit(one, Change::Done { done: false }, 100).unwrap();
        assert_eq!(all.next(&world()), Some(one));

        std::fs::write(dir.0.join("tasks.json"), "not json").unwrap();
        assert!(Tasks::open(&dir.0).is_empty());
        assert!(dir.0.join("tasks.unreadable").exists());
    }

    #[test]
    fn a_window_whose_time_came_is_whole_again() {
        use rulo_agents::quota::QuotaWindow;
        let window = |used_percent, resets_at| {
            Some(QuotaWindow {
                used_percent,
                resets_at: Some(resets_at),
                resets_in: None,
            })
        };
        let mut quota = AgentQuota {
            five_hour: window(100.0, 10_000),
            weekly: window(40.0, 500_000),
            ..AgentQuota::default()
        };
        assert_eq!(quota_left(&quota, 2_500), Some((0.0, Some("2h 5m".into()))));
        quota.rate_limited = true;
        assert_eq!(quota_left(&quota, 2_500), Some((0.0, Some("2h 5m".into()))));
        assert_eq!(quota_left(&quota, 10_000).map(|q| q.0), Some(60.0));
        assert_eq!(quota_left(&AgentQuota::default(), 0), None);
    }

    #[test]
    fn a_model_is_a_name_and_never_a_command() {
        let dir = Dir::new("model");
        let mut all = Tasks::open(&dir.0);
        let id = add(&mut all, "One", dir.folder("a"));
        let mut set = |name: &str| {
            let model = Some(name.to_owned());
            all.edit(id, Change::Model { model }, 100)
        };
        for bad in ["opus; rm -rf ~", "$(id)", "--help", "", "a b", "`id`"] {
            assert!(set(bad).is_err(), "{bad}");
            assert!(!command(AgentKind::Claude, Some(bad)).unwrap().contains(' '));
        }
        set("claude-opus-5-6").unwrap();
        assert_eq!(
            command(AgentKind::Claude, Some("claude-opus-5-6")).as_deref(),
            Some("claude --model claude-opus-5-6")
        );
        all.edit(id, Change::Agent { agent: None }, 100).unwrap();
        assert_eq!(all.get(id).unwrap().model, None, "it belongs to an agent");
    }
}
