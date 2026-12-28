//! Copies of a working folder from before and after each turn of an agent, to go back to.
//!
//! They live in a repository of RULO's own, under its state folder. The user's repository only
//! lends the objects it already has: its index, branches, stashes and settings are not touched,
//! and nothing that it configures runs. Files with secrets and heavy ones are left out.

use crate::git::{git_cmd, resolve_git_repo_root};
use crate::journal::At;
use crate::secrets::is_secret_file;
use parking_lot::Mutex;
use rulo_agents::AgentKind;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_FILE: u64 = 5 * 1024 * 1024;
/// More than this that git does not know about is a folder somebody forgot to ignore.
const MAX_NEW_FILES: usize = 20_000;
const MAX_NEW_BYTES: u64 = 300 * 1024 * 1024;
const MOST: usize = 200;
const MAX_DIFF: usize = 4 * 1024 * 1024;
const DAY: u64 = 86_400;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Limits {
    pub days: u32,
    /// For each repository.
    pub megabytes: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// The moment an agent started to work.
    Before,
    /// The moment it finished.
    After,
    /// The user asked for it.
    Manual,
    /// RULO was about to restore another one.
    Safety,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Checkpoint {
    pub id: u64,
    pub at: At,
    pub kind: Kind,
    /// Who worked, and on what.
    pub agent: String,
    pub label: String,
    pub branch: Option<String>,
    /// What changed since the checkpoint before it.
    pub files: u32,
    pub added: u32,
    pub removed: u32,
    /// Files left out: heavy, or with secrets.
    pub left_out: u32,
    pub tree: String,
    pub commit: String,
}

/// A file that is not as it was in a checkpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Changed {
    pub path: String,
    pub added: u32,
    pub removed: u32,
    /// It did not exist then.
    pub new: bool,
    pub deleted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Restored {
    pub files: usize,
    /// Files that were left as they are, because going back would lose something.
    pub skipped: Vec<String>,
}

/// A moment worth keeping, found by watching the agents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Moment {
    pub cwd: PathBuf,
    pub kind: Kind,
    pub agent: AgentKind,
    pub label: String,
}

/// Tells when the turns of the agents start and end.
#[derive(Default)]
pub struct Turns {
    /// The panes at work, and where.
    working: HashMap<String, (PathBuf, AgentKind)>,
}

impl Turns {
    /// `panes` are all the agents there are: where each one is, whether it is in the middle of
    /// its work, and what it was asked last.
    pub fn moments<'a>(
        &mut self,
        panes: impl Iterator<Item = (&'a str, &'a Path, AgentKind, bool, String)>,
    ) -> Vec<Moment> {
        let mut found = Vec::new();
        let mut before = std::mem::take(&mut self.working);
        for (pane, cwd, agent, works, label) in panes {
            let started = before.remove(pane);
            let (kind, label) = match (&started, works) {
                // What it was asked just now may not be written down yet.
                (None, true) => (Kind::Before, String::new()),
                (Some(_), false) => (Kind::After, label),
                _ => {
                    if let Some(started) = started {
                        self.working.insert(pane.to_owned(), started);
                    }
                    continue;
                }
            };
            if works {
                self.working
                    .insert(pane.to_owned(), (cwd.to_owned(), agent));
            }
            found.push(Moment {
                cwd: started.map_or_else(|| cwd.to_owned(), |(cwd, _)| cwd),
                kind,
                agent,
                label,
            });
        }
        // Sessions that were closed in the middle of their work.
        found.extend(before.into_values().map(|(cwd, agent)| Moment {
            cwd,
            kind: Kind::After,
            agent,
            label: String::new(),
        }));
        found
    }
}

pub struct Checkpoints {
    base: PathBuf,
    /// One at a time: they share an index.
    busy: Mutex<()>,
}

struct Store {
    root: PathBuf,
    dir: PathBuf,
}

/// The working folder as it is now.
struct Shot {
    tree: String,
    left_out: u32,
}

impl Checkpoints {
    pub fn new(state_dir: &Path) -> Self {
        Self {
            base: state_dir.join("checkpoints"),
            busy: Mutex::new(()),
        }
    }

    /// Keeps the folder as it is now. `None` when nothing changed since the last checkpoint.
    pub fn take(
        &self,
        cwd: &Path,
        kind: Kind,
        (agent, label): (&str, &str),
        limits: Limits,
    ) -> Result<Option<Checkpoint>, String> {
        let _one = self.busy.lock();
        self.open(cwd)?.take(kind, (agent, label), limits, None)
    }

    /// The checkpoints of the repository `cwd` is in, the latest first.
    pub fn list(&self, cwd: &Path) -> Result<Vec<Checkpoint>, String> {
        let _one = self.busy.lock();
        let store = self.store(cwd)?;
        let mut list = store.list();
        list.reverse();
        Ok(list)
    }

    /// The files that are not as they were in a checkpoint.
    pub fn changes(&self, cwd: &Path, id: u64) -> Result<Vec<Changed>, String> {
        let _one = self.busy.lock();
        let store = self.open(cwd)?;
        let then = store.find(id)?;
        let now = store.shoot()?;
        let args = [
            "diff-tree",
            "-r",
            "-z",
            "--no-renames",
            "--numstat",
            &then.tree,
            &now.tree,
        ];
        let numbers = text(store.git(&args, None)?);
        let entries = store.compare(&now.tree, &then.tree)?;
        let status: HashMap<&str, char> = entries.iter().map(|e| (&*e.path, e.status)).collect();
        let changed = numbers.split('\0').filter_map(|line| {
            let mut fields = line.splitn(3, '\t');
            let mut count = || fields.next().map(|n| n.parse().unwrap_or(0));
            let (added, removed) = (count()?, count()?);
            let path = fields.next()?.to_owned();
            // The entries tell how to go back, so what they add is what is gone now.
            let status = status.get(&*path);
            Some(Changed {
                new: status == Some(&'D'),
                deleted: status == Some(&'A'),
                path,
                added,
                removed,
            })
        });
        Ok(changed.collect())
    }

    /// What was done since a checkpoint, as git writes it.
    pub fn diff(&self, cwd: &Path, id: u64) -> Result<String, String> {
        let _one = self.busy.lock();
        let store = self.open(cwd)?;
        let then = store.find(id)?;
        let now = store.shoot()?;
        let args = [
            "-c",
            "core.quotepath=off",
            "diff-tree",
            "-r",
            "-p",
            "--no-ext-diff",
            "--no-textconv",
            "--find-renames",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            &then.tree,
            &now.tree,
        ];
        let mut diff = store.git(&args, None)?;
        diff.truncate(MAX_DIFF);
        Ok(String::from_utf8_lossy(&diff).into_owned())
    }

    /// Brings back `paths`, or everything when there are none, after keeping what there is now.
    pub fn restore(
        &self,
        cwd: &Path,
        id: u64,
        paths: &[String],
        limits: Limits,
    ) -> Result<Restored, String> {
        let _one = self.busy.lock();
        let store = self.open(cwd)?;
        let then = store.find(id)?;
        let label = format!("Before going back to \u{201c}{}\u{201d}", then.label);
        store.take(Kind::Safety, ("", &label), limits, Some(id))?;
        let now = store.shoot()?;
        store.go_back(&now.tree, &then.tree, paths)
    }

    /// Creates a branch in the user's repository with the files of a checkpoint. The working
    /// folder and the branch it is on stay as they are.
    pub fn branch(&self, cwd: &Path, id: u64) -> Result<String, String> {
        let _one = self.busy.lock();
        let store = self.open(cwd)?;
        let then = store.find(id)?;
        let name = format!("checkpoint-{id}");
        let exists = [
            "show-ref",
            "--verify",
            "--quiet",
            &format!("refs/heads/{name}"),
        ];
        if user_git(&store.root, &exists).is_ok() {
            return Err(format!("There is a branch named {name} already"));
        }
        let from = store.dir.join("git");
        let from = from.to_str().ok_or("The folder name is not valid text")?;
        let spec = format!("refs/checkpoints/{id}:refs/heads/{name}");
        let args = [
            "-c",
            "gc.auto=0",
            "-c",
            "maintenance.auto=false",
            "-c",
            "fetch.prune=false",
            "fetch",
            "--quiet",
            "--no-tags",
            "--no-recurse-submodules",
            "--no-write-fetch-head",
            from,
            &spec,
        ];
        store.has_objects(&[&then.commit])?;
        user_git(&store.root, &args)?;
        Ok(name)
    }

    /// Forgets the repositories whose checkpoints are all too old.
    pub fn sweep(&self, limits: Limits) {
        let _one = self.busy.lock();
        let Ok(stores) = std::fs::read_dir(&self.base) else {
            return;
        };
        for dir in stores.flatten().map(|e| e.path()) {
            let store = Store {
                root: PathBuf::new(),
                dir,
            };
            // Only what looks like a store of ours is removed. When its list cannot be read, the
            // file still tells when it was written.
            let written = std::fs::metadata(store.dir.join("list.json")).and_then(|m| m.modified());
            let Ok(written) = written else { continue };
            let written = written.duration_since(std::time::UNIX_EPOCH);
            let written = written.map_or(0, |d| d.as_secs());
            let last = store.list().last().map_or(written, |c| c.at);
            if last + days(limits) < now() {
                let _ = std::fs::remove_dir_all(&store.dir);
            }
        }
    }

    fn store(&self, cwd: &Path) -> Result<Store, String> {
        let (root, _) = resolve_git_repo_root(cwd).ok_or("This folder is not a Git repository")?;
        let name = root.file_name().unwrap_or_default().to_string_lossy();
        let name: String = name
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || "-_".contains(*c))
            .take(40)
            .collect();
        let dir = self.base.join(format!(
            "{name}-{:016x}",
            fnv(root.as_os_str().as_encoded_bytes())
        ));
        Ok(Store { root, dir })
    }

    fn open(&self, cwd: &Path) -> Result<Store, String> {
        let store = self.store(cwd)?;
        store.prepare().map(|()| store)
    }
}

/// One step on the way back to a checkpoint.
struct Step {
    /// `A` to bring a file back, `D` to remove one, anything else to change it.
    status: char,
    mode_before: String,
    mode: String,
    object: String,
    path: String,
}

impl Store {
    fn list(&self) -> Vec<Checkpoint> {
        let read = std::fs::read(self.dir.join("list.json"));
        read.ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    fn save(&self, list: &[Checkpoint]) -> Result<(), String> {
        let bytes = serde_json::to_vec(list).map_err(|e| e.to_string())?;
        let (path, draft) = (self.dir.join("list.json"), self.dir.join("list.json.new"));
        std::fs::write(&draft, bytes)
            .and_then(|()| std::fs::rename(&draft, &path))
            .map_err(|err| format!("Could not write {}: {err}", path.display()))
    }

    fn find(&self, id: u64) -> Result<Checkpoint, String> {
        let found = self.list().into_iter().find(|c| c.id == id);
        found.ok_or_else(|| "That checkpoint does not exist any more".into())
    }

    fn prepare(&self) -> Result<(), String> {
        let git = self.dir.join("git");
        // Whoever left a lock is gone: only this process writes here, one at a time.
        let _ = std::fs::remove_file(self.dir.join("index.lock"));
        if !git.join("HEAD").is_file() {
            create_private(&self.dir)
                .map_err(|err| format!("Could not create {}: {err}", self.dir.display()))?;
            let format = user_git(&self.root, &["rev-parse", "--show-object-format"])?;
            let format = format!("--object-format={}", text(format).trim());
            self.git(&["init", "--quiet", "--bare", "--template=", &format], None)?;
            // The bytes are kept as they are, whatever the repository says about its files.
            let write = |name: &str, content: &str| {
                let path = git.join("info").join(name);
                std::fs::create_dir_all(git.join("info"))
                    .and_then(|()| std::fs::write(path, content))
                    .map_err(|err| err.to_string())
            };
            write(
                "attributes",
                "* -text -eol -ident -filter -working-tree-encoding\n",
            )?;
        }
        // The repository may have been cloned again in the same place.
        let objects = user_git(&self.root, &["rev-parse", "--git-path", "objects"])?;
        let objects = self.root.join(text(objects).trim_end_matches('\n'));
        let alternates = format!("{}\n", objects.display());
        let path = git.join("objects/info/alternates");
        if std::fs::read_to_string(&path).ok().as_deref() != Some(&alternates) {
            std::fs::create_dir_all(git.join("objects/info"))
                .and_then(|()| std::fs::write(&path, alternates))
                .map_err(|err| err.to_string())?;
        }
        Ok(())
    }

    /// Runs git in RULO's repository, over the user's folder, with nobody's settings.
    fn git(&self, args: &[&str], input: Option<&[u8]>) -> Result<Vec<u8>, String> {
        self.git_with("index", args, input)
    }

    fn git_with(
        &self,
        index: &str,
        args: &[&str],
        input: Option<&[u8]>,
    ) -> Result<Vec<u8>, String> {
        let mut cmd = git_cmd();
        clean(&mut cmd);
        cmd.env("GIT_CONFIG_GLOBAL", null())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_DIR", self.dir.join("git"))
            .env("GIT_INDEX_FILE", self.dir.join(index))
            .env("GIT_AUTHOR_NAME", "RULO")
            .env("GIT_AUTHOR_EMAIL", "checkpoint@rulo.invalid")
            .env("GIT_COMMITTER_NAME", "RULO")
            .env("GIT_COMMITTER_EMAIL", "checkpoint@rulo.invalid")
            .args([
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "core.fsmonitor=false",
            ])
            .args(["-c", "core.autocrlf=false", "-c", "gc.auto=0"])
            .current_dir(&self.root);
        if args.first() != Some(&"init") {
            cmd.env("GIT_WORK_TREE", &self.root);
        }
        run(cmd.args(args), input)
    }

    /// Writes down the working folder as it is.
    fn shoot(&self) -> Result<Shot, String> {
        let staged = text(user_git(&self.root, &["ls-files", "-z", "--stage"])?);
        let new = ["ls-files", "-z", "--others", "--exclude-standard"];
        let new = text(user_git(&self.root, &new)?);

        let (mut keep, mut as_staged, mut left_out) = (Vec::new(), Vec::new(), 0u32);
        let mut wanted: HashSet<&str> = HashSet::new();
        let mut place = Place::new(&self.root);
        for entry in staged.split('\0') {
            let Some((facts, path)) = entry.split_once('\t') else {
                continue;
            };
            if path.contains('\u{fffd}') || !wanted.insert(path) {
                continue;
            }
            match place.look(path) {
                Look::Keep(_) => keep.push(path),
                Look::Gone => {
                    wanted.remove(path);
                }
                Look::LeaveOut => {
                    // The version that git already has stands for it.
                    let facts: Vec<&str> = facts.split(' ').collect();
                    if let [mode, object, "0"] = facts[..] {
                        as_staged.push(format!("{mode} {object} 0\t{path}\0"));
                    } else {
                        wanted.remove(path);
                    }
                    left_out += 1;
                }
            }
        }
        let (mut new_files, mut new_bytes) = (0, 0);
        for path in new.split('\0').filter(|p| !p.is_empty()) {
            if path.contains('\u{fffd}') || path.ends_with('/') {
                continue;
            }
            match place.look(path) {
                Look::Keep(size) => {
                    new_files += 1;
                    new_bytes += size;
                    keep.push(path);
                    wanted.insert(path);
                }
                Look::LeaveOut => left_out += 1,
                Look::Gone => {}
            }
        }
        if new_files > MAX_NEW_FILES || new_bytes > MAX_NEW_BYTES {
            return Err(format!(
                "{new_files} new files are too many to keep. Is a folder missing in .gitignore?"
            ));
        }

        let known = text(self.git(&["ls-files", "-z"], None)?);
        let gone: Vec<&str> = known
            .split('\0')
            .filter(|p| !p.is_empty() && !wanted.contains(p))
            .collect();
        if !gone.is_empty() {
            let args = ["update-index", "-z", "--force-remove", "--stdin"];
            self.git(&args, Some(gone.join("\0").as_bytes()))?;
        }
        if !as_staged.is_empty() {
            let args = ["update-index", "-z", "--index-info"];
            self.git(&args, Some(as_staged.concat().as_bytes()))?;
        }
        let args = [
            "update-index",
            "-z",
            "--add",
            "--remove",
            "--replace",
            "--stdin",
        ];
        self.git(&args, Some(keep.join("\0").as_bytes()))?;
        let tree = text(self.git(&["write-tree", "--missing-ok"], None)?);
        Ok(Shot {
            tree: tree.trim().to_owned(),
            left_out,
        })
    }

    fn take(
        &self,
        kind: Kind,
        (agent, label): (&str, &str),
        limits: Limits,
        needed: Option<u64>,
    ) -> Result<Option<Checkpoint>, String> {
        let mut list = self.list();
        let shot = self.shoot()?;
        let last = list.last();
        if last.is_some_and(|c| c.tree == shot.tree) {
            return Ok(None);
        }
        let (files, added, removed) = match last {
            Some(last) => {
                let args = ["diff-tree", "-r", "-z", "--numstat", &last.tree, &shot.tree];
                // Only to be shown: without a part of the last one, this one is still worth keeping.
                sum(&text(self.git(&args, None).unwrap_or_default()))
            }
            None => (0, 0, 0),
        };
        let id = last.map_or(1, |c| c.id + 1);
        let label: String = label
            .lines()
            .next()
            .unwrap_or("")
            .chars()
            .take(160)
            .collect();
        let mut args = vec!["commit-tree", &*shot.tree, "-m", "Checkpoint of RULO"];
        let head = user_git(&self.root, &["rev-parse", "--verify", "--quiet", "HEAD"]);
        let head = head.map(text).unwrap_or_default();
        if !head.trim().is_empty() {
            args.extend(["-p", head.trim()]);
        }
        let commit = text(self.git(&args, None)?).trim().to_owned();
        self.git(
            &["update-ref", &format!("refs/checkpoints/{id}"), &commit],
            None,
        )?;
        let checkpoint = Checkpoint {
            id,
            at: now(),
            kind,
            agent: agent.to_owned(),
            label,
            branch: crate::git::read_git_branch_fast(&self.root),
            files,
            added,
            removed,
            left_out: shot.left_out,
            tree: shot.tree,
            commit,
        };
        list.push(checkpoint.clone());
        self.tidy(&mut list, limits, needed);
        self.save(&list)?;
        Ok(Some(checkpoint))
    }

    /// Drops what is over the limits. The last checkpoint always stays, and so does the one that
    /// is `needed` right now.
    fn tidy(&self, list: &mut Vec<Checkpoint>, limits: Limits, needed: Option<u64>) {
        let last = list.last().map(|c| c.id);
        let stays = |c: &Checkpoint| Some(c.id) == last || Some(c.id) == needed;
        let too_old = |c: &&Checkpoint| c.at + days(limits) < now();
        let old = list.iter().take_while(too_old).filter(|c| !stays(c));
        let mut drop = old.count().max(list.len().saturating_sub(MOST));
        let max = u64::from(limits.megabytes) * 1024 * 1024;
        // Git packs what it has only when there is a reason to.
        let mut full = size_of(&self.dir) > max;
        while drop > 0 || full {
            let mut left = drop;
            let mut gone = Vec::new();
            list.retain(|c| {
                let goes = left > 0 && !stays(c);
                if goes {
                    left -= 1;
                    gone.push(c.id);
                }
                !goes
            });
            for id in gone {
                let name = format!("refs/checkpoints/{id}");
                let _ = self.git(&["update-ref", "-d", &name], None);
            }
            let _ = self.git(&["gc", "--quiet", "--prune=now"], None);
            full = size_of(&self.dir) > max;
            drop = if full && !list.iter().all(stays) {
                list.len().div_ceil(4)
            } else {
                0
            };
            if drop == 0 {
                break;
            }
        }
    }

    /// What it takes to go from one tree to another.
    fn compare(&self, from: &str, to: &str) -> Result<Vec<Step>, String> {
        let args = [
            "diff-tree",
            "-r",
            "-z",
            "--no-renames",
            "--raw",
            "--no-abbrev",
            from,
            to,
        ];
        let raw = text(self.git(&args, None)?);
        let mut fields = raw.split('\0');
        let mut steps = Vec::new();
        while let (Some(facts), Some(path)) = (fields.next(), fields.next()) {
            let facts: Vec<&str> = facts.split(' ').collect();
            if let [before, mode, _, object, status] = facts[..] {
                steps.push(Step {
                    status: status.chars().next().unwrap_or('M'),
                    mode_before: before.trim_start_matches(':').to_owned(),
                    mode: mode.to_owned(),
                    object: object.to_owned(),
                    path: path.to_owned(),
                });
            }
        }
        Ok(steps)
    }

    fn has_objects(&self, objects: &[&str]) -> Result<(), String> {
        let input = objects.join("\n") + "\n";
        let found = self.git(&["cat-file", "--batch-check"], Some(input.as_bytes()))?;
        if text(found).lines().any(|l| l.ends_with(" missing")) {
            return Err(
                "Git has discarded a part of this checkpoint, so nothing was changed".into(),
            );
        }
        Ok(())
    }

    fn go_back(&self, from: &str, to: &str, paths: &[String]) -> Result<Restored, String> {
        let only: HashSet<&str> = paths.iter().map(String::as_str).collect();
        let mut steps = self.compare(from, to)?;
        steps.retain(|s| only.is_empty() || only.contains(&*s.path));
        let mut skipped = Vec::new();
        let mut place = Place::new(&self.root);
        // What goes away first, all of it in the safety checkpoint.
        let mut leaves = Leaves::default();
        for step in steps.iter().filter(|s| s.status == 'D') {
            if step.mode_before != "160000" && matches!(place.look(&step.path), Look::Keep(_)) {
                leaves.add(&self.root, &step.path);
            }
        }
        steps.retain(|step| {
            let safe = match step.status {
                'D' => leaves.paths.contains(&step.path),
                _ if step.mode == "160000" => false,
                // Something may be there that the safety checkpoint does not have.
                'A' => !is_secret_file(&step.path) && leaves.make_room(&self.root, &step.path),
                _ => matches!(place.look(&step.path), Look::Keep(_)),
            };
            if !safe {
                skipped.push(step.path.clone());
            }
            safe
        });
        let (remove, write): (Vec<Step>, Vec<Step>) =
            steps.into_iter().partition(|s| s.status == 'D');
        let objects: Vec<&str> = write.iter().map(|s| &*s.object).collect();
        if !objects.is_empty() {
            self.has_objects(&objects)?;
        }
        // A file may stand where a folder has to be, so the removals go first.
        for step in &remove {
            let path = self.root.join(&step.path);
            std::fs::remove_file(&path)
                .map_err(|err| format!("Could not remove {}: {err}", path.display()))?;
            let folders = path.ancestors().skip(1);
            for folder in folders.take_while(|f| f.starts_with(&self.root) && *f != self.root) {
                // It only goes away while it is empty.
                if std::fs::remove_dir(folder).is_err() {
                    break;
                }
            }
        }
        if !write.is_empty() {
            let index = "restore-index";
            let _ = std::fs::remove_file(self.dir.join(index));
            self.git_with(index, &["read-tree", to], None)?;
            let names: Vec<&str> = write.iter().map(|s| &*s.path).collect();
            let args = ["checkout-index", "--force", "-z", "--stdin"];
            let written = self.git_with(index, &args, Some(names.join("\0").as_bytes()));
            let _ = std::fs::remove_file(self.dir.join(index));
            written?;
        }
        Ok(Restored {
            files: remove.len() + write.len(),
            skipped,
        })
    }
}

enum Look {
    /// A file to keep, and its size.
    Keep(u64),
    LeaveOut,
    Gone,
}

/// The folder of the user, seen file by file.
struct Place<'a> {
    root: &'a Path,
    /// Folders inside it, and whether they are folders all the way down and not links to others.
    folders: HashMap<PathBuf, bool>,
}

impl<'a> Place<'a> {
    fn new(root: &'a Path) -> Self {
        Self {
            root,
            folders: HashMap::new(),
        }
    }

    fn look(&mut self, path: &str) -> Look {
        if !self.is_inside(Path::new(path).parent()) {
            return Look::Gone;
        }
        match std::fs::symlink_metadata(self.root.join(path)) {
            Err(_) => Look::Gone,
            Ok(_) if is_secret_file(path) => Look::LeaveOut,
            Ok(meta) if meta.is_symlink() => Look::Keep(0),
            Ok(meta) if meta.is_file() && meta.len() <= MAX_FILE => Look::Keep(meta.len()),
            Ok(_) => Look::LeaveOut,
        }
    }

    fn is_inside(&mut self, folder: Option<&Path>) -> bool {
        let Some(folder) = folder.filter(|f| !f.as_os_str().is_empty()) else {
            return true;
        };
        if let Some(known) = self.folders.get(folder) {
            return *known;
        }
        let here = std::fs::symlink_metadata(self.root.join(folder)).is_ok_and(|m| m.is_dir());
        let inside = here && self.is_inside(folder.parent());
        self.folders.insert(folder.to_owned(), inside);
        inside
    }
}

/// The files that a restore removes before it writes any.
#[derive(Default)]
struct Leaves {
    paths: HashSet<String>,
    /// The same files whatever their names: on most disks of a Mac, `a.txt` is `A.txt`.
    files: HashSet<(u64, u64)>,
}

impl Leaves {
    fn add(&mut self, root: &Path, path: &str) {
        self.files.extend(file_id(&root.join(path)));
        self.paths.insert(path.to_owned());
    }

    /// Whether nothing else is lost when `path` is written.
    fn make_room(&self, root: &Path, path: &str) -> bool {
        let mut here = root.to_owned();
        for part in Path::new(path) {
            here.push(part);
            match std::fs::symlink_metadata(&here) {
                Err(_) => return true,
                Ok(meta) if meta.is_dir() => {}
                Ok(_) => return file_id(&here).is_some_and(|id| self.files.contains(&id)),
            }
        }
        self.empty(root, &here)
    }

    /// Whether a folder goes away with the files that do.
    fn empty(&self, root: &Path, folder: &Path) -> bool {
        let Ok(entries) = std::fs::read_dir(folder) else {
            return false;
        };
        let mut any = false;
        let all = entries.into_iter().all(|entry| {
            any = true;
            entry.is_ok_and(|entry| {
                let path = entry.path();
                if entry.file_type().is_ok_and(|t| t.is_dir()) {
                    return self.empty(root, &path);
                }
                let name = path.strip_prefix(root).ok().and_then(Path::to_str);
                name.is_some_and(|name| {
                    let normalized = name.replace('\\', "/");
                    self.paths.contains(&normalized)
                })
            })
        });
        all && any
    }
}

#[cfg(unix)]
fn file_id(path: &Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let meta = std::fs::symlink_metadata(path).ok()?;
    Some((meta.dev(), meta.ino()))
}

/// Without a number for each file, the name in lower case stands for it: there the disk does not
/// tell them apart either.
#[cfg(not(unix))]
fn file_id(path: &Path) -> Option<(u64, u64)> {
    let name = path.to_str()?.to_lowercase().replace('\\', "/");
    Some((0, fnv(name.as_bytes())))
}

/// Files, added and removed lines of a `--numstat -z`.
fn sum(numbers: &str) -> (u32, u32, u32) {
    let lines = numbers.split('\0').filter(|l| l.contains('\t'));
    lines.fold((0, 0, 0), |(files, added, removed), line| {
        let mut counts = line.split('\t').map(|n| n.parse().unwrap_or(0));
        let mut next = || counts.next().unwrap_or(0);
        (files + 1, added + next(), removed + next())
    })
}

/// Only reads, except to create a branch the user asked for.
fn user_git(root: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let mut cmd = git_cmd();
    clean(&mut cmd);
    cmd.args(["--no-optional-locks", "-c", "core.fsmonitor=false", "-C"]);
    run(cmd.arg(root).args(args), None)
}

/// A daemon started from a hook of git would inherit the repository of that hook.
fn clean(cmd: &mut std::process::Command) {
    for name in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
    ] {
        cmd.env_remove(name);
    }
    cmd.env_remove("GIT_ALTERNATE_OBJECT_DIRECTORIES");
    cmd.env_remove("GIT_COMMON_DIR").env_remove("GIT_PREFIX");
}

fn run(cmd: &mut std::process::Command, input: Option<&[u8]>) -> Result<Vec<u8>, String> {
    let stdin = if input.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    };
    let mut child = cmd
        .stdin(stdin)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| format!("Git could not be started: {err}"))?;
    let pipe = child.stdin.take();
    let output = std::thread::scope(|scope| {
        if let (Some(mut pipe), Some(input)) = (pipe, input) {
            // It may answer before it has read everything.
            scope.spawn(move || {
                let _ = pipe.write_all(input);
            });
        }
        child.wait_with_output()
    });
    let output = output.map_err(|err| err.to_string())?;
    if output.status.success() {
        return Ok(output.stdout);
    }
    let error = String::from_utf8_lossy(&output.stderr);
    let error = error.lines().find(|l| !l.trim().is_empty());
    Err(format!(
        "Git failed: {}",
        error.unwrap_or("no reason given")
    ))
}

fn text(bytes: Vec<u8>) -> String {
    String::from_utf8_lossy(&bytes).into_owned()
}

fn null() -> &'static str {
    if cfg!(windows) { "NUL" } else { "/dev/null" }
}

fn create_private(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

fn size_of(dir: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    let sizes = entries.flatten().map(|e| match e.metadata() {
        Ok(meta) if meta.is_dir() => size_of(&e.path()),
        Ok(meta) => meta.len(),
        Err(_) => 0,
    });
    sizes.sum()
}

/// The same in every build, unlike the hashes of the standard library.
fn fnv(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

fn days(limits: Limits) -> u64 {
    u64::from(limits.days) * DAY
}

fn now() -> At {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |d| d.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMITS: Limits = Limits {
        days: 7,
        megabytes: 100,
    };

    struct Repo {
        dir: PathBuf,
        checkpoints: Checkpoints,
    }

    impl Repo {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("rulo-cp-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("work")).unwrap();
            let repo = Self {
                checkpoints: Checkpoints::new(&dir.join("state")),
                dir,
            };
            repo.git(&["init", "-q", "-b", "main"]);
            repo.git(&["config", "user.name", "T"]);
            repo.git(&["config", "user.email", "t@example.com"]);
            repo.write("a.txt", "one\n");
            repo.write("sub/b.txt", "b\n");
            repo.write(".gitignore", "ignored/\n");
            repo.git(&["add", "-A"]);
            repo.git(&["commit", "-qm", "first"]);
            repo
        }

        fn root(&self) -> PathBuf {
            self.dir.join("work")
        }

        fn git(&self, args: &[&str]) -> String {
            text(user_git(&self.root(), args).unwrap())
        }

        fn write(&self, path: &str, content: &str) {
            let path = self.root().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, content).unwrap();
        }

        fn read(&self, path: &str) -> Option<String> {
            std::fs::read_to_string(self.root().join(path)).ok()
        }

        fn take(&self, label: &str) -> Option<Checkpoint> {
            let who = ("Claude Code", label);
            let taken = self
                .checkpoints
                .take(&self.root(), Kind::Before, who, LIMITS);
            taken.unwrap()
        }

        fn restore(&self, id: u64, paths: &[&str]) -> Restored {
            let paths: Vec<String> = paths.iter().map(|p| p.to_string()).collect();
            let restored = self.checkpoints.restore(&self.root(), id, &paths, LIMITS);
            restored.unwrap()
        }
    }

    impl Drop for Repo {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn a_name_that_only_changed_its_case_comes_back() {
        let repo = Repo::new("case");
        repo.write("src/button.tsx", "button\n");
        repo.git(&["add", "-A"]);
        repo.git(&["commit", "-qm", "b"]);
        let id = repo.take("x").unwrap().id;
        repo.git(&["mv", "src/button.tsx", "src/Button.tsx"]);
        let restored = repo.restore(id, &[]);
        assert!(restored.skipped.is_empty(), "{restored:?}");
        assert_eq!(repo.read("src/button.tsx").as_deref(), Some("button\n"));
        let names = std::fs::read_dir(repo.root().join("src")).unwrap();
        let names: Vec<_> = names.flatten().map(|e| e.file_name()).collect();
        assert_eq!(names, ["button.tsx"]);
    }

    #[test]
    fn what_has_no_copy_is_not_replaced_by_a_folder() {
        let repo = Repo::new("stands");
        for folder in ["heavy", "ignored-now", "plain"] {
            repo.write(&format!("{folder}/a.txt"), "a\n");
        }
        repo.git(&["add", "-A"]);
        repo.git(&["commit", "-qm", "b"]);
        let id = repo.take("x").unwrap().id;
        repo.git(&["rm", "-rq", "--cached", "ignored-now"]);
        for folder in ["heavy", "ignored-now", "plain"] {
            std::fs::remove_dir_all(repo.root().join(folder)).unwrap();
        }
        repo.write("heavy", &"9".repeat(MAX_FILE as usize + 1));
        repo.write(".gitignore", "ignored/\nignored-now\n");
        repo.write("ignored-now", "precious");
        repo.write("plain", "it is in the safety checkpoint");
        let mut restored = repo.restore(id, &[]);
        restored.skipped.sort();
        assert_eq!(restored.skipped, ["heavy/a.txt", "ignored-now/a.txt"]);
        assert!(repo.root().join("heavy").is_file());
        assert_eq!(repo.read("ignored-now").as_deref(), Some("precious"));
        assert_eq!(repo.read("plain/a.txt").as_deref(), Some("a\n"));
    }

    #[test]
    fn a_file_comes_back_where_a_new_folder_is() {
        let repo = Repo::new("folder");
        repo.write("a.txt", "two\n");
        let id = repo.take("x").unwrap().id;
        std::fs::remove_file(repo.root().join("a.txt")).unwrap();
        repo.write("a.txt/new.txt", "new\n");
        let restored = repo.restore(id, &[]);
        assert!(restored.skipped.is_empty(), "{restored:?}");
        assert_eq!(repo.read("a.txt").as_deref(), Some("two\n"));

        std::fs::remove_file(repo.root().join("a.txt")).unwrap();
        repo.write("a.txt/new.txt", "new\n");
        repo.write("a.txt/notes.env", "KEY=1");
        assert_eq!(repo.restore(id, &[]).skipped, ["a.txt"]);
        assert_eq!(repo.read("a.txt/notes.env").as_deref(), Some("KEY=1"));
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_that_became_a_link_is_kept_and_comes_back() {
        let repo = Repo::new("link");
        let outside = repo.dir.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("b.txt"), "outside\n").unwrap();
        let id = repo.take("x").unwrap().id;
        std::fs::remove_dir_all(repo.root().join("sub")).unwrap();
        std::os::unix::fs::symlink(&outside, repo.root().join("sub")).unwrap();
        assert!(repo.take("linked").is_some());
        assert!(repo.restore(id, &[]).skipped.is_empty());
        assert!(!repo.root().join("sub").is_symlink());
        assert_eq!(repo.read("sub/b.txt").as_deref(), Some("b\n"));
        let there = std::fs::read_to_string(outside.join("b.txt"));
        assert_eq!(there.unwrap(), "outside\n");
    }

    #[test]
    fn going_back_never_drops_the_checkpoint_it_goes_to() {
        let repo = Repo::new("target");
        for n in 0..3 {
            repo.write("a.txt", &format!("{n}\n"));
            repo.take("x").unwrap();
        }
        let store = repo.checkpoints.store(&repo.root()).unwrap();
        let mut list = store.list();
        list[0].at -= 8 * DAY;
        store.save(&list).unwrap();
        repo.write("a.txt", "now\n");
        repo.restore(1, &[]);
        assert_eq!(repo.read("a.txt").as_deref(), Some("0\n"));

        // Nothing fits, so everything goes but the one it goes to and the one just made.
        let full = Limits {
            days: 30,
            megabytes: 0,
        };
        repo.write("a.txt", "later\n");
        let restored = repo.checkpoints.restore(&repo.root(), 2, &[], full);
        assert_eq!(restored.unwrap().files, 1);
        assert_eq!(repo.read("a.txt").as_deref(), Some("1\n"));
        let ids: Vec<u64> = store.list().iter().map(|c| c.id).collect();
        assert_eq!(ids, [2, 5]);
    }

    #[test]
    fn a_list_that_cannot_be_read_does_not_make_the_store_old() {
        let repo = Repo::new("damaged");
        repo.write("a.txt", "two\n");
        repo.take("x").unwrap();
        let store = repo.checkpoints.store(&repo.root()).unwrap();
        std::fs::write(store.dir.join("list.json"), "{\"version\":2}").unwrap();
        repo.checkpoints.sweep(LIMITS);
        assert!(store.dir.exists());
    }

    #[test]
    fn a_turn_has_a_start_and_an_end() {
        let mut turns = Turns::default();
        let mut see = |works: Option<bool>| {
            let pane = works.map(|works| {
                let ask = "Fix it".to_owned();
                ("p1", Path::new("/w"), AgentKind::Claude, works, ask)
            });
            let moments = turns.moments(pane.into_iter());
            moments
                .into_iter()
                .map(|m| (m.kind, m.label))
                .collect::<Vec<_>>()
        };
        assert!(see(Some(false)).is_empty());
        assert_eq!(see(Some(true)), [(Kind::Before, String::new())]);
        assert!(see(Some(true)).is_empty());
        assert_eq!(see(Some(false)), [(Kind::After, "Fix it".to_owned())]);
        assert!(see(Some(false)).is_empty());
        see(Some(true));
        assert_eq!(
            see(None),
            [(Kind::After, String::new())],
            "closed meanwhile"
        );
        assert!(see(None).is_empty());
    }

    #[test]
    fn going_back_brings_every_file_and_leaves_the_repository_alone() {
        let repo = Repo::new("back");
        // Not committed, half of it staged: work that git alone would not bring back.
        repo.write("a.txt", "two\r\n");
        repo.git(&["add", "a.txt"]);
        repo.write("new.txt", "new\n");
        let first = repo.take("Fix the login\nmore").unwrap();
        assert_eq!((first.id, &*first.label), (1, "Fix the login"));
        assert!(repo.take("again").is_none(), "nothing changed");

        repo.write("a.txt", "broken\n");
        repo.write("deep/er/c.txt", "c\n");
        std::fs::remove_file(repo.root().join("sub/b.txt")).unwrap();
        std::fs::remove_file(repo.root().join("new.txt")).unwrap();
        let state = || {
            let refs = repo.git(&["for-each-ref"]);
            (
                refs,
                repo.git(&["ls-files", "--stage"]),
                repo.git(&["count-objects"]),
            )
        };
        let before = state();
        let mut changes = repo.checkpoints.changes(&repo.root(), 1).unwrap();
        changes.sort_by(|a, b| a.path.cmp(&b.path));
        let told: Vec<_> = changes
            .iter()
            .map(|c| (&*c.path, c.new, c.deleted))
            .collect();
        let expected = [
            ("a.txt", false, false),
            ("deep/er/c.txt", true, false),
            ("new.txt", false, true),
            ("sub/b.txt", false, true),
        ];
        assert_eq!(told, expected);
        let diff = repo.checkpoints.diff(&repo.root(), 1).unwrap();
        assert!(
            diff.contains("+broken") && diff.contains("deleted file"),
            "{diff}"
        );

        let restored = repo.restore(1, &[]);
        assert_eq!((restored.files, restored.skipped.len()), (4, 0));
        assert_eq!(
            repo.read("a.txt").as_deref(),
            Some("two\r\n"),
            "byte by byte"
        );
        assert_eq!(repo.read("new.txt").as_deref(), Some("new\n"));
        assert_eq!(repo.read("sub/b.txt").as_deref(), Some("b\n"));
        assert!(!repo.root().join("deep").exists());
        assert_eq!(state(), before, "neither its index, refs nor objects");

        // Changing one's mind: what there was before going back is kept too.
        let list = repo.checkpoints.list(&repo.root()).unwrap();
        assert_eq!((list[0].kind, list[0].files), (Kind::Safety, 4));
        repo.restore(list[0].id, &["a.txt"]);
        assert_eq!(repo.read("a.txt").as_deref(), Some("broken\n"));
        assert_eq!(
            repo.read("sub/b.txt").as_deref(),
            Some("b\n"),
            "only one file"
        );
    }

    #[test]
    fn secrets_and_heavy_files_are_neither_kept_nor_touched() {
        let repo = Repo::new("secret");
        repo.write(".env", "TOKEN=hunter2-first");
        repo.write("ignored/x", "x");
        repo.write("big.bin", &"0".repeat(MAX_FILE as usize + 1));
        repo.write("grows.txt", "small");
        // One that the user did commit.
        repo.write("deploy.pem", "KEY-one");
        repo.git(&["add", "-f", "deploy.pem"]);
        repo.git(&["commit", "-qm", "key"]);
        repo.write("deploy.pem", "KEY-two");
        let taken = repo.take("x").unwrap();
        assert_eq!(taken.left_out, 3);

        repo.write(".env", "TOKEN=hunter2-second");
        repo.write("deploy.pem", "KEY-three");
        repo.write("grows.txt", &"1".repeat(MAX_FILE as usize + 1));
        repo.write("a.txt", "changed\n");
        let restored = repo.restore(taken.id, &[]);
        assert_eq!(repo.read("a.txt").as_deref(), Some("one\n"));
        assert_eq!(restored.skipped, ["grows.txt"], "it has no other copy");
        assert_eq!(repo.read(".env").as_deref(), Some("TOKEN=hunter2-second"));
        assert_eq!(repo.read("deploy.pem").as_deref(), Some("KEY-three"));

        // Nothing of them is anywhere in the store.
        let store = repo.checkpoints.store(&repo.root()).unwrap();
        let args = ["cat-file", "--batch-all-objects", "--batch"];
        let everything = text(store.git(&args, None).unwrap());
        assert!(everything.contains("one"));
        for secret in ["hunter2", "KEY-two", "KEY-three"] {
            assert!(!everything.contains(secret), "{secret}");
        }
    }

    #[test]
    fn nothing_that_the_repository_configures_runs() {
        let repo = Repo::new("filter");
        let mark = repo.dir.join("ran");
        let run = format!("sh -c 'touch {}; cat'", mark.display());
        repo.git(&["config", "filter.evil.clean", &run]);
        repo.git(&["config", "filter.evil.smudge", &run]);
        repo.git(&["config", "core.fsmonitor", &run]);
        repo.write(".gitattributes", "* filter=evil text eol=crlf\n");
        repo.write("a.txt", "mine\n");
        let id = repo.take("x").unwrap().id;
        repo.write("a.txt", "theirs\n");
        repo.restore(id, &[]);
        assert_eq!(repo.read("a.txt").as_deref(), Some("mine\n"));
        assert!(!mark.exists());
    }

    #[test]
    fn a_branch_from_a_checkpoint_has_its_files_and_moves_nothing() {
        let repo = Repo::new("branch");
        repo.write("a.txt", "kept\n");
        let id = repo.take("x").unwrap().id;
        repo.write("a.txt", "later\n");
        let name = repo.checkpoints.branch(&repo.root(), id).unwrap();
        assert_eq!(repo.git(&["show", &format!("{name}:a.txt")]), "kept\n");
        let since = format!("main..{name}");
        assert_eq!(repo.git(&["rev-list", "--count", &since]).trim(), "1");
        assert_eq!(repo.git(&["branch", "--show-current"]).trim(), "main");
        assert_eq!(repo.read("a.txt").as_deref(), Some("later\n"));
        assert!(
            repo.checkpoints.branch(&repo.root(), id).is_err(),
            "it exists"
        );
    }

    #[test]
    fn old_checkpoints_go_away_and_the_last_one_stays() {
        let repo = Repo::new("limits");
        for n in 0..4 {
            repo.write("a.txt", &format!("{n}\n"));
            repo.take("x").unwrap();
        }
        let store = repo.checkpoints.store(&repo.root()).unwrap();
        let mut list = store.list();
        list[0].at -= 8 * DAY;
        list[1].at -= 8 * DAY;
        store.save(&list).unwrap();
        repo.write("a.txt", "last\n");
        repo.take("x").unwrap();
        let ids = |repo: &Repo| -> Vec<u64> {
            let list = repo.checkpoints.list(&repo.root()).unwrap();
            list.iter().map(|c| c.id).collect()
        };
        assert_eq!(ids(&repo), [5, 4, 3]);
        assert!(
            repo.checkpoints
                .restore(&repo.root(), 1, &[], LIMITS)
                .is_err()
        );
        assert_eq!(repo.restore(3, &[]).files, 1, "the others still work");

        let none = Limits {
            days: 7,
            megabytes: 0,
        };
        repo.write("a.txt", "tight\n");
        let who = ("", "x");
        let taken = repo.checkpoints.take(&repo.root(), Kind::Manual, who, none);
        assert_eq!(ids(&repo), [taken.unwrap().unwrap().id]);

        repo.checkpoints.sweep(LIMITS);
        assert_eq!(ids(&repo).len(), 1);
        let mut list = store.list();
        list[0].at -= 8 * DAY;
        store.save(&list).unwrap();
        repo.checkpoints.sweep(LIMITS);
        assert!(!store.dir.exists());
    }

    #[test]
    fn a_checkpoint_with_a_missing_part_changes_nothing() {
        let repo = Repo::new("missing");
        repo.write("a.txt", "kept\n");
        let id = repo.take("x").unwrap().id;
        repo.write("a.txt", "now\n");
        repo.write("b.txt", "now\n");
        let store = repo.checkpoints.store(&repo.root()).unwrap();
        let object = text(
            store
                .git(&["rev-parse", "refs/checkpoints/1:a.txt"], None)
                .unwrap(),
        );
        let (folder, name) = object.trim().split_at(2);
        std::fs::remove_file(store.dir.join("git/objects").join(folder).join(name)).unwrap();
        let failed = repo.checkpoints.restore(&repo.root(), id, &[], LIMITS);
        assert!(failed.unwrap_err().contains("nothing was changed"));
        assert_eq!(repo.read("a.txt").as_deref(), Some("now\n"));
        assert_eq!(repo.read("b.txt").as_deref(), Some("now\n"));
    }
}
