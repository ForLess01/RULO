//! Agents that get in each other's way in a repository.
//!
//! An edit belongs to an agent only when its transcript says so. Anything else that changed a
//! file is reported as somebody else, never blamed on a session.

use crate::journal::{At, Journal, Outcome};
use rulo_agents::{AgentKind, AgentStatus};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet, hash_map::DefaultHasher};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::UNIX_EPOCH;

/// Two edits of a file further apart than this are not the same work.
const TOGETHER: u64 = 2 * 3600;
/// An agent notes an edit down a moment after it was written.
const SLACK: u64 = 5;
/// Most files of one agent whose time is looked at.
const FILES_LOOKED_AT: usize = 60;
const PORT_ERROR_LASTS: u64 = 30 * 60;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum What {
    /// More than one agent edited this file.
    SameFile { path: PathBuf },
    /// Somebody else changed a file that the agent is working on.
    EditedOutside { path: PathBuf },
    /// The branch changed in the middle of the agent's work, and it was not the agent.
    BranchChanged { from: String, to: String },
    /// A port the agent wanted belongs to another session.
    SamePort { port: u16 },
    /// Agents at work in the same folder.
    SameFolder { root: PathBuf },
    /// The agent began over changes of another one that are not committed.
    PendingChanges { root: PathBuf, files: u32 },
    /// Worktrees of one repository edit the same files, which meet when they are merged.
    WorktreesOverlap { path: PathBuf, files: u32 },
    #[serde(other)]
    Unknown,
}

impl What {
    /// Without what may vary while it stays the same conflict.
    fn key(&self) -> Self {
        match self.clone() {
            Self::PendingChanges { root, .. } => Self::PendingChanges { root, files: 0 },
            Self::WorktreesOverlap { .. } => Self::WorktreesOverlap {
                path: PathBuf::new(),
                files: 0,
            },
            what => what,
        }
    }

    /// Worth interrupting the user for; the others wait until they look.
    pub fn is_urgent(&self) -> bool {
        matches!(
            self,
            Self::SameFile { .. } | Self::EditedOutside { .. } | Self::BranchChanged { .. }
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Conflict {
    /// The same for as long as it is the same conflict.
    pub id: u64,
    #[serde(flatten)]
    pub what: What,
    /// The sessions in it. The first one is the one that would be surprised.
    pub panes: Vec<String>,
    pub at: At,
}

impl Conflict {
    fn new(what: What, panes: Vec<String>, at: At) -> Self {
        let mut h = DefaultHasher::new();
        let mut sorted = panes.clone();
        sorted.sort();
        (what.key(), sorted).hash(&mut h);
        // It travels as JSON, where larger numbers may lose digits.
        let id = h.finish() >> 11;
        Self {
            id,
            what,
            panes,
            at,
        }
    }
}

/// An agent and what is known about it at this moment.
pub struct Party {
    pub pane_id: String,
    pub agent: AgentKind,
    pub status: AgentStatus,
    /// The working copy it is in.
    pub root: Option<PathBuf>,
    /// What all the worktrees of a repository share.
    pub repo: Option<PathBuf>,
    pub branch: Option<String>,
    /// The repository has uncommitted changes.
    pub dirty: bool,
    pub journal: Option<Arc<Journal>>,
}

impl Party {
    fn works(&self) -> bool {
        matches!(self.status, AgentStatus::Working | AgentStatus::Blocked)
    }

    fn journal(&self) -> Option<&Journal> {
        self.journal.as_deref()
    }

    /// Whether one of its own commands was running at `at`.
    fn ran_something(&self, at: At) -> bool {
        self.journal().is_some_and(|j| {
            j.commands.iter().any(|c| {
                let open = c.outcome == Outcome::Running || c.ended == 0;
                c.at <= at + SLACK && (open || at <= c.ended + SLACK)
            })
        })
    }
}

#[derive(Default)]
pub struct Detector {
    /// The branch each agent began its work on.
    branches: HashMap<String, (PathBuf, String)>,
    changed: HashMap<String, Conflict>,
    dismissed: HashSet<u64>,
}

impl Detector {
    /// The user knows and wants to go on.
    pub fn dismiss(&mut self, id: u64) {
        self.dismissed.insert(id);
    }

    /// `listens` tells which session has a port open.
    pub fn detect(
        &mut self,
        parties: &[Party],
        now: At,
        listens: impl Fn(u16) -> Option<String>,
    ) -> Vec<Conflict> {
        let mut found = same_files(parties, now);
        let shared: HashSet<PathBuf> = found
            .iter()
            .filter_map(|c| match &c.what {
                What::SameFile { path } => Some(path.clone()),
                _ => None,
            })
            .collect();
        self.branch_changes(parties, now);
        found.extend(self.changed.values().cloned());
        for party in parties.iter().filter(|p| p.works()) {
            // Changing the branch touches files too, and that is told already.
            if !self.changed.contains_key(&party.pane_id) {
                found.extend(edited_outside(party, parties, &shared));
            }
            found.extend(same_port(party, now, &listens));
        }
        found.extend(same_folders(parties, now));
        found.extend(overlapping_worktrees(parties, now));
        let ids: HashSet<u64> = found.iter().map(|c| c.id).collect();
        self.dismissed.retain(|id| ids.contains(id));
        found.retain(|c| !self.dismissed.contains(&c.id));
        found.sort_by_key(|c| (!c.what.is_urgent(), std::cmp::Reverse(c.at), c.id));
        found
    }

    fn branch_changes(&mut self, parties: &[Party], now: At) {
        let works = |pane: &String| parties.iter().any(|p| p.pane_id == *pane && p.works());
        self.branches.retain(|pane, _| works(pane));
        self.changed.retain(|pane, _| works(pane));
        for party in parties.iter().filter(|p| p.works()) {
            let (Some(root), Some(branch)) = (&party.root, &party.branch) else {
                continue;
            };
            let before = self
                .branches
                .insert(party.pane_id.clone(), (root.clone(), branch.clone()));
            let Some((old_root, from)) = before else {
                continue;
            };
            if old_root != *root || from == *branch || changes_branch(party) {
                continue;
            }
            let culprit = parties
                .iter()
                .find(|p| p.pane_id != party.pane_id && p.root == party.root && changes_branch(p));
            let mut panes = vec![party.pane_id.clone()];
            panes.extend(culprit.map(|p| p.pane_id.clone()));
            let what = What::BranchChanged {
                from,
                to: branch.clone(),
            };
            let conflict = Conflict::new(what, panes, now);
            self.changed.insert(party.pane_id.clone(), conflict);
        }
    }
}

/// It moved to another branch itself in this turn.
fn changes_branch(party: &Party) -> bool {
    let moves = [
        "git checkout",
        "git switch",
        "git rebase",
        "git bisect",
        "gh pr checkout",
    ];
    party.journal().is_some_and(|j| {
        let recent = j.commands.iter().rev().take(12);
        recent
            .filter(|c| c.at + SLACK >= j.turn_started)
            .any(|c| moves.iter().any(|m| c.command.contains(m)))
    })
}

fn same_files(parties: &[Party], now: At) -> Vec<Conflict> {
    let mut editors: BTreeMap<&Path, Vec<(At, &Party)>> = BTreeMap::new();
    for party in parties {
        for (path, touch) in party.journal().into_iter().flat_map(|j| &j.files) {
            if touch.last + TOGETHER >= now {
                editors.entry(path).or_default().push((touch.last, party));
            }
        }
    }
    editors
        .into_iter()
        .filter(|(_, by)| by.len() > 1 && by.iter().any(|(_, p)| p.works()))
        .map(|(path, mut by)| {
            // The one that edited first does not know about the other.
            by.sort_by_key(|(at, _)| *at);
            let at = by.last().map_or(now, |(at, _)| *at);
            let panes = by.iter().map(|(_, p)| p.pane_id.clone()).collect();
            Conflict::new(What::SameFile { path: path.into() }, panes, at)
        })
        .collect()
}

fn edited_outside(party: &Party, all: &[Party], shared: &HashSet<PathBuf>) -> Vec<Conflict> {
    let Some(journal) = party.journal() else {
        return Vec::new();
    };
    let mut files: Vec<_> = journal
        .files
        .iter()
        .filter(|(path, touch)| touch.last >= journal.turn_started && !shared.contains(*path))
        .collect();
    files.sort_by_key(|(_, touch)| std::cmp::Reverse(touch.last));
    files
        .into_iter()
        .take(FILES_LOOKED_AT)
        .filter_map(|(path, touch)| {
            let modified = std::fs::metadata(path).ok()?.modified().ok()?;
            let at = modified.duration_since(UNIX_EPOCH).ok()?.as_secs();
            // Its commands and those of the others write files that no transcript names.
            let explained = at <= touch.last + SLACK || all.iter().any(|p| p.ran_something(at));
            (!explained).then(|| {
                let what = What::EditedOutside { path: path.clone() };
                Conflict::new(what, vec![party.pane_id.clone()], at)
            })
        })
        .collect()
}

fn same_port(party: &Party, now: At, listens: &impl Fn(u16) -> Option<String>) -> Option<Conflict> {
    let journal = party.journal()?;
    let failed = journal.failing();
    let (port, at) = failed.iter().rev().find_map(|run| {
        let recent = run.at + PORT_ERROR_LASTS >= now;
        Some((port_in_use(&run.error).filter(|_| recent)?, run.at))
    })?;
    let owner = listens(port).filter(|pane| *pane != party.pane_id)?;
    let panes = vec![party.pane_id.clone(), owner];
    Some(Conflict::new(What::SamePort { port }, panes, at))
}

/// `Error: listen EADDRINUSE: address already in use :::3000`, `Port 5173 is in use`.
fn port_in_use(error: &str) -> Option<u16> {
    let line = error.lines().find(|l| {
        let l = l.to_ascii_lowercase();
        l.contains("eaddrinuse") || l.contains("address already in use") || {
            l.contains("port") && (l.contains("is in use") || l.contains("already in use"))
        }
    })?;
    let numbers = line.split(|c: char| !c.is_ascii_digit());
    numbers
        .filter_map(|n| n.parse().ok())
        // Addresses and error codes come with smaller numbers than the ports of development.
        .find(|n: &u16| *n >= 1024)
}

fn same_folders(parties: &[Party], now: At) -> Vec<Conflict> {
    let mut by_root: BTreeMap<&Path, Vec<&Party>> = BTreeMap::new();
    for party in parties {
        if let Some(root) = &party.root {
            by_root.entry(root).or_default().push(party);
        }
    }
    let mut found = Vec::new();
    for (root, here) in by_root {
        let working: Vec<&&Party> = here.iter().filter(|p| p.works()).collect();
        if working.len() > 1 {
            let panes = working.iter().map(|p| p.pane_id.clone()).collect();
            found.push(Conflict::new(
                What::SameFolder { root: root.into() },
                panes,
                now,
            ));
            continue;
        }
        let Some(one) = working.first().filter(|p| p.dirty) else {
            continue;
        };
        // Work that another agent finished before this one began.
        let began = one.journal().and_then(|j| j.asks.first()).map(|a| a.at);
        for other in here.iter().filter(|p| !p.works()) {
            let (Some(began), Some(journal)) = (began, other.journal()) else {
                continue;
            };
            let left = journal.files.iter().filter(|(path, touch)| {
                path.starts_with(root) && touch.last < began && touch.last + TOGETHER >= began
            });
            let files = left.count() as u32;
            if files > 0 {
                let root = root.to_path_buf();
                let panes = vec![one.pane_id.clone(), other.pane_id.clone()];
                found.push(Conflict::new(
                    What::PendingChanges { root, files },
                    panes,
                    now,
                ));
            }
        }
    }
    found
}

fn overlapping_worktrees(parties: &[Party], now: At) -> Vec<Conflict> {
    // Files of the latest work of each one, by their place in the repository.
    let edited = |p: &Party| -> BTreeMap<PathBuf, At> {
        let (Some(root), Some(journal)) = (&p.root, p.journal()) else {
            return BTreeMap::new();
        };
        let recent = journal
            .files
            .iter()
            .filter(|(_, t)| t.last + TOGETHER >= now);
        recent
            .filter_map(|(path, t)| Some((path.strip_prefix(root).ok()?.to_path_buf(), t.last)))
            .collect()
    };
    let mut found = Vec::new();
    for (at, one) in parties.iter().enumerate() {
        for other in &parties[at + 1..] {
            let related = one.repo.is_some() && one.repo == other.repo && one.root != other.root;
            if !related || !(one.works() || other.works()) {
                continue;
            }
            let theirs = edited(other);
            let both: Vec<_> = edited(one)
                .into_iter()
                .filter_map(|(path, at)| Some((at.max(*theirs.get(&path)?), path)))
                .collect();
            let files = both.len() as u32;
            if let Some((last, path)) = both.into_iter().max() {
                let panes = vec![one.pane_id.clone(), other.pane_id.clone()];
                found.push(Conflict::new(
                    What::WorktreesOverlap { path, files },
                    panes,
                    last,
                ));
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::journal::{Ask, CommandRun, FileTouch};

    const NOW: At = 1_800_000_000;

    struct Work(Journal);

    impl Work {
        fn new(began: At) -> Self {
            let ask = Ask {
                text: "Do it".into(),
                at: began,
            };
            Self(Journal {
                asks: vec![ask],
                turn_started: began,
                ..Journal::default()
            })
        }

        fn edited(mut self, path: &str, at: At) -> Self {
            let touch = FileTouch {
                first: at,
                last: at,
                edits: 1,
                created: false,
            };
            self.0.files.insert(path.into(), touch);
            self
        }

        fn ran(mut self, command: &str, at: At, error: &str) -> Self {
            let failed = !error.is_empty();
            self.0.commands.push(CommandRun {
                command: command.into(),
                cwd: "/w".into(),
                at,
                ended: at + 1,
                outcome: if failed {
                    Outcome::Failed
                } else {
                    Outcome::Passed
                },
                error: error.into(),
            });
            self
        }

        fn by(self, pane: &str, status: AgentStatus) -> Party {
            Party {
                pane_id: pane.into(),
                agent: AgentKind::Claude,
                status,
                root: Some("/w".into()),
                repo: Some("/w/.git".into()),
                branch: Some("main".into()),
                dirty: true,
                journal: Some(Arc::new(self.0)),
            }
        }
    }

    use AgentStatus::{Done, Working};

    fn found(parties: &[Party]) -> Vec<What> {
        let conflicts = Detector::default().detect(parties, NOW, |_| None);
        conflicts.into_iter().map(|c| c.what).collect()
    }

    fn on(what: &str) -> What {
        What::SameFile { path: what.into() }
    }

    #[test]
    fn two_agents_on_one_file_is_a_conflict_until_the_user_says_go_on() {
        let one = || Work::new(NOW - 900).edited("/w/a.rs", NOW - 600);
        let two = || {
            let work = Work::new(NOW - 800).edited("/w/a.rs", NOW - 60);
            work.edited("/w/b.rs", NOW - 50)
        };
        let parties = [one().by("p1", Done), two().by("p2", Working)];
        let mut detector = Detector::default();
        let conflicts = detector.detect(&parties, NOW, |_| None);
        assert_eq!(conflicts.len(), 1, "{conflicts:?}");
        assert_eq!(
            (&conflicts[0].what, conflicts[0].at),
            (&on("/w/a.rs"), NOW - 60)
        );
        assert_eq!(
            conflicts[0].panes,
            ["p1", "p2"],
            "the first one would be surprised"
        );
        detector.dismiss(conflicts[0].id);
        assert!(detector.detect(&parties, NOW + 1, |_| None).is_empty());
        // It went away and came back: that is news again.
        detector.detect(&[], NOW, |_| None);
        assert_eq!(detector.detect(&parties, NOW, |_| None).len(), 1);

        assert!(
            found(&[one().by("p1", Done), two().by("p2", Done)]).is_empty(),
            "nobody works"
        );
        let old = Work::new(NOW - 90_000).edited("/w/a.rs", NOW - 80_000);
        assert!(!found(&[old.by("p1", Done), two().by("p2", Working)]).contains(&on("/w/a.rs")));
    }

    #[test]
    fn a_change_that_nobody_wrote_down_came_from_outside() {
        let dir = std::env::temp_dir().join(format!("rulo-outside-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.rs");
        std::fs::write(&file, "x").unwrap();
        let modified = std::fs::metadata(&file).unwrap().modified().unwrap();
        let now = modified.duration_since(UNIX_EPOCH).unwrap().as_secs();
        let path = file.to_str().unwrap();
        let work = |edited| Work::new(now - 900).edited(path, edited);
        let outside = |parties: &[Party]| {
            let conflicts = Detector::default().detect(parties, now, |_| None);
            conflicts
                .iter()
                .any(|c| matches!(c.what, What::EditedOutside { .. }))
        };
        assert!(outside(&[work(now - 60).by("p1", Working)]));
        assert!(!outside(&[work(now - 1).by("p1", Working)]), "its own edit");
        let formatted = work(now - 60).ran("cargo fmt", now - 1, "");
        assert!(!outside(&[formatted.by("p1", Working)]), "its own command");
        let other = Work::new(now - 900).ran("cargo fmt", now - 1, "");
        assert!(!outside(&[
            work(now - 60).by("p1", Working),
            other.by("p2", Working)
        ]));
        assert!(
            !outside(&[work(now - 60).by("p1", Done)]),
            "nothing left to disturb"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_branch_that_moves_under_an_agent_is_told_until_its_turn_ends() {
        let mut detector = Detector::default();
        let mut see = |branch: &str, status, command: &str| {
            let mut one = Work::new(NOW - 90).by("p1", status);
            one.branch = Some(branch.into());
            let mut two = Work::new(NOW - 90).ran(command, NOW - 5, "").by("p2", Done);
            two.branch = Some(branch.into());
            let found = detector.detect(&[one, two], NOW, |_| None);
            found
                .into_iter()
                .find(|c| matches!(c.what, What::BranchChanged { .. }))
        };
        assert!(see("main", Working, "ls").is_none());
        let told = see("feat/x", Working, "git switch feat/x").expect("a conflict");
        assert_eq!(told.panes, ["p1", "p2"]);
        let (from, to) = ("main".to_owned(), "feat/x".to_owned());
        assert_eq!(told.what, What::BranchChanged { from, to });
        assert!(see("feat/x", Working, "ls").is_some(), "still true");
        assert!(see("feat/x", Done, "ls").is_none());

        // Its own switch surprises nobody.
        let mut detector = Detector::default();
        for branch in ["main", "feat/y"] {
            let work = Work::new(NOW - 90).ran("git switch -c feat/y", NOW - 5, "");
            let mut one = work.by("p1", Working);
            one.branch = Some(branch.into());
            assert!(detector.detect(&[one], NOW, |_| None).is_empty());
        }
    }

    #[test]
    fn a_taken_port_names_the_session_that_has_it() {
        for (error, port) in [
            (
                "Error: listen EADDRINUSE: address already in use :::3000",
                Some(3000),
            ),
            ("Port 5173 is in use, trying another one...", Some(5173)),
            (
                "OSError: [Errno 48] Address already in use: ('127.0.0.1', 8000)",
                Some(8000),
            ),
            ("3 tests failed", None),
        ] {
            assert_eq!(port_in_use(error), port, "{error}");
        }
        let error = "Error: listen EADDRINUSE: address already in use :::3000";
        let party = || {
            [Work::new(NOW - 90)
                .ran("npm start", NOW - 9, error)
                .by("p1", Working)]
        };
        let detect = |owner: Option<&str>| {
            let owner = owner.map(str::to_owned);
            Detector::default().detect(&party(), NOW, |p| owner.clone().filter(|_| p == 3000))
        };
        let conflicts = detect(Some("p2"));
        assert_eq!(conflicts[0].what, What::SamePort { port: 3000 });
        assert_eq!(conflicts[0].panes, ["p1", "p2"]);
        assert!(detect(Some("p1")).is_empty() && detect(None).is_empty());
    }

    #[test]
    fn worktrees_that_edit_the_same_file_are_told_once() {
        let here = || Work::new(NOW - 900).edited("/w/src/a.rs", NOW - 60);
        let there = |extra: &str| {
            let work = Work::new(NOW - 900).edited("/t/src/a.rs", NOW - 30);
            let mut party = work.edited(extra, NOW - 20).by("p2", Working);
            party.root = Some("/t".into());
            party
        };
        let mut detector = Detector::default();
        let one = detector.detect(&[here().by("p1", Done), there("/t/b.rs")], NOW, |_| None);
        let overlap = |files| What::WorktreesOverlap {
            path: "src/a.rs".into(),
            files,
        };
        assert_eq!(one[0].what, overlap(1));
        assert!(!one[0].what.is_urgent());
        detector.dismiss(one[0].id);
        // One more file in common does not bring back what the user already knows.
        let more = here().edited("/w/b.rs", NOW - 90).by("p1", Done);
        assert!(
            detector
                .detect(&[more, there("/t/b.rs")], NOW, |_| None)
                .is_empty()
        );
        let mut stranger = there("/t/b.rs");
        stranger.repo = Some("/t/.git".into());
        assert!(
            found(&[here().by("p1", Done), stranger]).is_empty(),
            "another repository"
        );
    }

    #[test]
    fn sharing_a_folder_is_told_quietly() {
        let one = || Work::new(NOW - 90).by("p1", Working);
        let folder = What::SameFolder { root: "/w".into() };
        assert_eq!(
            found(&[one(), Work::new(NOW).by("p2", Working)]),
            [folder.clone()]
        );
        assert!(!folder.is_urgent());
        let left = || Work::new(NOW - 900).edited("/w/a.rs", NOW - 600);
        let pending = What::PendingChanges {
            root: "/w".into(),
            files: 1,
        };
        assert_eq!(found(&[one(), left().by("p2", Done)]), [pending]);
        let mut clean = one();
        clean.dirty = false;
        assert!(found(&[clean, left().by("p2", Done)]).is_empty());
        let mut elsewhere = Work::new(NOW).by("p2", Working);
        elsewhere.root = Some("/w.worktrees/w-1".into());
        assert!(
            found(&[one(), elsewhere]).is_empty(),
            "a worktree is the way out"
        );
    }
}
