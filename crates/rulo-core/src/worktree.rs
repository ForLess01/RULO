//! Worktrees that the user asks RULO for: a second folder of the same repository, on a branch of
//! its own, so that two agents do not write over each other.
//!
//! They live beside the repository, in `<repository>.worktrees`. Only those that RULO created are
//! ever removed, and never with changes that are not committed.

use crate::git::{git_cmd, resolve_git_repo_root};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Stdio;

const MOST_WORKTREES: u32 = 999;
/// File in the private Git folder of a worktree that says RULO created it.
const MARK: &str = "created-by-rulo";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Worktree {
    pub path: PathBuf,
    pub branch: String,
    /// The repository it belongs to, where files that git ignores can be copied from.
    pub source: PathBuf,
    pub number: u32,
}

/// What a new tab runs before its prompt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TabSetup {
    pub command: String,
    pub env: Vec<(String, String)>,
}

impl Worktree {
    pub fn name(&self) -> String {
        file_name(&self.path)
    }

    /// Creates the next free worktree of the repository `cwd` is in, from the commit it is at.
    pub fn create(cwd: &Path) -> Result<Self, String> {
        let (root, _) = resolve_git_repo_root(cwd).ok_or("This folder is not a Git repository")?;
        let parent = git(&root, &["rev-parse", "--show-superproject-working-tree"])?;
        if !parent.trim().is_empty() {
            return Err("This is a submodule. Create the worktree from its main repository".into());
        }
        let source = main_folder(&root).unwrap_or_else(|| root.clone());
        let folder = container(&source).ok_or("This repository has no folder beside it")?;
        let name = file_name(&source);
        for number in 1..=MOST_WORKTREES {
            let path = folder.join(format!("{name}-{number}"));
            let branch = format!("worktree-{number}");
            let reference = format!("refs/heads/{branch}");
            let taken = path.symlink_metadata().is_ok()
                || git(&root, &["show-ref", "--verify", "--quiet", &reference]).is_ok();
            if taken {
                continue;
            }
            std::fs::create_dir_all(&folder)
                .map_err(|err| format!("Could not create {}: {err}", folder.display()))?;
            let target = path.to_str().ok_or("The folder name is not valid text")?;
            let added = git(&root, &["worktree", "add", "-b", &branch, target, "HEAD"]);
            if let Err(err) = added {
                // Only goes away while it is empty.
                let _ = std::fs::remove_dir(&folder);
                return Err(err);
            }
            // Without the mark RULO only gives up removing it later.
            if let Some((_, git_dir)) = resolve_git_repo_root(&path) {
                let _ = std::fs::write(git_dir.join(MARK), "");
            }
            return Ok(Self {
                path,
                branch,
                source,
                number,
            });
        }
        Err("There are too many worktrees already".into())
    }

    /// The user's own command for new worktrees, with what it needs to know about this one.
    pub fn setup(&self, command: &str) -> Option<TabSetup> {
        let command = command.trim();
        let env = [
            ("RULO_WORKTREE_SOURCE", self.source.display().to_string()),
            ("RULO_WORKTREE_PATH", self.path.display().to_string()),
            ("RULO_WORKTREE_BRANCH", self.branch.clone()),
            ("RULO_WORKTREE_NUMBER", self.number.to_string()),
        ];
        (!command.is_empty()).then(|| TabSetup {
            command: command.to_owned(),
            env: env.map(|(name, value)| (name.to_owned(), value)).into(),
        })
    }
}

/// The folder of the worktree `cwd` is in, when RULO created it.
pub fn managed_root(cwd: &Path) -> Option<PathBuf> {
    let (root, git_dir) = resolve_git_repo_root(cwd)?;
    managed_root_from(&root, &git_dir)
}

/// Same as `managed_root`, reusing an already-resolved `(root, git_dir)` pair without walking
/// the filesystem again.
pub fn managed_root_from(root: &Path, git_dir: &Path) -> Option<PathBuf> {
    let source = main_folder_from_git_dir(git_dir)?;
    (root != source && git_dir.join(MARK).is_file()).then(|| root.to_path_buf())
}

/// Whether the worktree can be removed without losing work, and git will agree to do it.
pub fn check_removable(root: &Path) -> Result<(), String> {
    if managed_root(root).as_deref() != Some(root) {
        return Err("RULO did not create this folder".into());
    }
    let (_, git_dir) = resolve_git_repo_root(root).ok_or("Its repository was not found")?;
    if git_dir.join("locked").exists() {
        return Err("It is locked. Run `git worktree unlock` first".into());
    }
    let modules = std::fs::read_dir(git_dir.join("modules"));
    let mut has_modules = modules.is_ok_and(|mut entries| entries.next().is_some());
    let mut hidden_change = false;
    // `<tag> <mode> <hash> <stage>\t<path>`
    for entry in git(root, &["ls-files", "-v", "-s", "-z"])?.split('\0') {
        let Some((about, path)) = entry.split_once('\t') else {
            continue;
        };
        let mut about = about.split(' ');
        let (tag, mode, hash) = (about.next(), about.next(), about.next());
        let file = root.join(path);
        if mode == Some("160000") {
            has_modules |= file.join(".git").exists();
            continue;
        }
        // Git was told not to look at these files, so it does not report their changes.
        let unwatched = tag.is_some_and(|t| t == "S" || t.starts_with(char::is_lowercase));
        if unwatched && file.symlink_metadata().is_ok() {
            let now = git(root, &["hash-object", "--", path]).unwrap_or_default();
            hidden_change |= Some(now.trim()) != hash;
        }
    }
    if has_modules {
        return Err("Git does not remove worktrees with submodules in use".into());
    }
    if hidden_change {
        return Err("It has changes in files that Git was told not to check".into());
    }
    let others = git(root, &["worktree", "list", "--porcelain"])?;
    let inside = |line: &str| {
        let other = line.strip_prefix("worktree ").map(Path::new);
        other.is_some_and(|other| other != root && other.starts_with(root) && other.exists())
    };
    if others.lines().any(inside) {
        return Err("Another worktree is inside it".into());
    }
    let every_change = [
        "status",
        "--porcelain",
        "--untracked-files=normal",
        "--ignore-submodules=none",
    ];
    if !git(root, &every_change)?.is_empty() {
        return Err("It has changes that are not committed".into());
    }
    let on_a_branch = [
        "for-each-ref",
        "--count=1",
        "--contains=HEAD",
        "refs/heads",
        "refs/remotes",
        "refs/tags",
    ];
    if git(root, &on_a_branch)?.is_empty() {
        return Err("It has commits that are not on any branch".into());
    }
    Ok(())
}

/// Removes the folder, with the files that git ignores in it. The branch and its commits stay.
pub fn remove(root: &Path) -> Result<(), String> {
    check_removable(root)?;
    let source = main_folder(root).ok_or("Its repository was not found")?;
    let target = root.to_str().ok_or("The folder name is not valid text")?;
    // Without --force, git checks again and refuses if something changed meanwhile.
    git(&source, &["worktree", "remove", target])?;
    if let Some(folder) = root.parent() {
        // Only goes away with the last worktree.
        let _ = std::fs::remove_dir(folder);
    }
    Ok(())
}

/// The folder a linked worktree was made from; `None` when `root` is not a linked worktree.
pub fn main_folder(root: &Path) -> Option<PathBuf> {
    // `<main>/.git/worktrees/<name>`
    let (_, git_dir) = resolve_git_repo_root(root)?;
    main_folder_from_git_dir(&git_dir)
}

fn main_folder_from_git_dir(git_dir: &Path) -> Option<PathBuf> {
    let worktrees = git_dir.parent()?;
    let dot_git = worktrees.parent()?;
    let linked = worktrees.file_name()? == "worktrees" && dot_git.file_name()? == ".git";
    linked.then(|| dot_git.parent().map(Path::to_owned))?
}

fn container(source: &Path) -> Option<PathBuf> {
    let name = source.file_name()?.to_str()?;
    Some(source.parent()?.join(format!("{name}.worktrees")))
}

fn file_name(path: &Path) -> String {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
    name.unwrap_or_default()
}

fn git(folder: &Path, args: &[&str]) -> Result<String, String> {
    let mut command = git_cmd();
    // Set when RULO was started from a Git hook, they would point at another repository.
    for name in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
        "GIT_INDEX_FILE",
        "GIT_PREFIX",
    ] {
        command.env_remove(name);
    }
    let out = command
        .arg("-C")
        .arg(folder)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .output()
        .map_err(|err| format!("Git did not start: {err}"))?;
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
    }
    let text = String::from_utf8_lossy(&out.stderr);
    let reason = text
        .lines()
        .find_map(|l| l.strip_prefix("fatal: ").or(l.strip_prefix("error: ")))
        .or(text.lines().last())
        .unwrap_or("Git failed");
    Err(reason.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Repo(PathBuf);
    impl Repo {
        fn new(name: &str) -> Self {
            let base = std::env::temp_dir().join(format!("rulo-wt-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&base);
            let app = base.join("my app");
            std::fs::create_dir_all(&app).unwrap();
            let repo = Self(crate::git::strip_windows_verbatim(
                std::fs::canonicalize(&base).unwrap(),
            ));
            for args in [
                &["init", "-q", "-b", "main"][..],
                &["config", "user.name", "t"],
                &["config", "user.email", "t@t"],
                &["config", "commit.gpgsign", "false"],
                &["config", "core.autocrlf", "false"],
                &["config", "core.hooksPath", "/dev/null"],
            ] {
                git(&app, args).unwrap();
            }
            repo.write(&repo.app(), "a.txt", "one\n");
            repo.write(&repo.app(), ".gitignore", "secret\n");
            git(&app, &["add", "."]).unwrap();
            git(&app, &["commit", "-qm", "start"]).unwrap();
            repo
        }
        fn app(&self) -> PathBuf {
            self.0.join("my app")
        }
        fn write(&self, folder: &Path, name: &str, body: &str) {
            std::fs::write(folder.join(name), body).unwrap();
        }
    }
    impl Drop for Repo {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn each_worktree_gets_its_own_folder_and_branch() {
        let repo = Repo::new("create");
        let first = Worktree::create(&repo.app()).unwrap();
        assert_eq!(first.path, repo.0.join("my app.worktrees/my app-1"));
        assert_eq!((&*first.branch, first.number), ("worktree-1", 1));
        assert!(first.path.join("a.txt").is_file());
        // From inside a worktree, the next one still goes beside the repository.
        let second = Worktree::create(&first.path).unwrap();
        assert_eq!(second.path, repo.0.join("my app.worktrees/my app-2"));
        assert_eq!(second.source, repo.app());
        // A branch left by a worktree that is gone is not taken over.
        remove(&first.path).unwrap();
        assert_eq!(Worktree::create(&repo.app()).unwrap().number, 3);
    }

    #[test]
    fn nothing_uncommitted_is_ever_removed() {
        let repo = Repo::new("remove");
        let tree = Worktree::create(&repo.app()).unwrap();
        let nested = tree.path.join("deep");
        std::fs::create_dir(&nested).unwrap();
        assert_eq!(managed_root(&nested), Some(tree.path.clone()));

        repo.write(&tree.path, "new.txt", "work");
        assert!(remove(&tree.path).is_err(), "a new file");
        std::fs::remove_file(tree.path.join("new.txt")).unwrap();
        repo.write(&tree.path, "a.txt", "two\n");
        assert!(remove(&tree.path).is_err(), "a changed file");
        git(&tree.path, &["commit", "-qam", "work"]).unwrap();
        repo.write(&tree.path, "secret", "copied by the setup");
        git(&tree.path, &["checkout", "-q", "--detach"]).unwrap();
        git(
            &tree.path,
            &["commit", "-q", "--allow-empty", "-m", "loose"],
        )
        .unwrap();
        assert!(remove(&tree.path).is_err(), "a commit on no branch");
        git(&tree.path, &["checkout", "-q", "worktree-1"]).unwrap();

        remove(&tree.path).unwrap();
        assert!(!tree.path.exists());
        assert!(!repo.0.join("my app.worktrees").exists());
        // The commit is still on its branch.
        let log = git(&repo.app(), &["log", "-1", "--format=%s", "worktree-1"]).unwrap();
        assert_eq!(log.trim(), "work");
    }

    #[test]
    fn folders_that_rulo_did_not_create_are_left_alone() {
        let repo = Repo::new("others");
        let own = repo.0.join("mine");
        let beside = repo.0.join("my app.worktrees/by-hand");
        for folder in [&own, &beside] {
            let folder = folder.to_str().unwrap();
            git(&repo.app(), &["worktree", "add", "-q", folder]).unwrap();
        }
        // A repository of its own that happens to be in the right place.
        let inside = repo.0.join("my app.worktrees/other");
        std::fs::create_dir_all(&inside).unwrap();
        git(&inside, &["init", "-q"]).unwrap();
        for folder in [&repo.app(), &own, &beside, &inside, &repo.0] {
            assert_eq!(managed_root(folder), None, "{}", folder.display());
            assert!(remove(folder).is_err());
            assert!(folder.exists());
        }
    }

    /// Everything is checked before the tabs are closed, so git must not find anything else.
    #[test]
    fn what_git_would_refuse_or_not_mention_is_found_first() {
        let repo = Repo::new("refuse");
        let tree = Worktree::create(&repo.app()).unwrap().path;
        let refuses = |why: &str| {
            let err = check_removable(&tree).unwrap_err();
            assert!(err.contains(why), "{err}");
        };
        let name = tree.to_str().unwrap();
        git(&repo.app(), &["worktree", "lock", name]).unwrap();
        refuses("locked");
        git(&repo.app(), &["worktree", "unlock", name]).unwrap();

        for flag in ["skip-worktree", "assume-unchanged"] {
            git(&tree, &["update-index", &format!("--{flag}"), "a.txt"]).unwrap();
            check_removable(&tree).unwrap();
            repo.write(&tree, "a.txt", "hidden\n");
            refuses("not to check");
            repo.write(&tree, "a.txt", "one\n");
            git(&tree, &["update-index", &format!("--no-{flag}"), "a.txt"]).unwrap();
        }

        let nested = tree.join("secret");
        git(&tree, &["worktree", "add", "-q", nested.to_str().unwrap()]).unwrap();
        refuses("Another worktree");
        git(&tree, &["worktree", "remove", nested.to_str().unwrap()]).unwrap();
        check_removable(&tree).unwrap();

        let library = Repo::new("library");
        let from = library.app();
        let add = ["-c", "protocol.file.allow=always", "submodule", "add", "-q"];
        let add = [&add[..], &[from.to_str().unwrap(), "lib"]].concat();
        git(&tree, &add).unwrap();
        git(&tree, &["commit", "-qm", "library"]).unwrap();
        refuses("submodules");
        let err = Worktree::create(&tree.join("lib")).unwrap_err();
        assert!(err.contains("submodule"), "{err}");
    }

    #[test]
    fn a_failed_creation_says_why_and_leaves_nothing() {
        let base = std::env::temp_dir().join(format!("rulo-wt-empty-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("app")).unwrap();
        assert!(Worktree::create(&base.join("app")).is_err());
        git(&base.join("app"), &["init", "-q"]).unwrap();
        let err = Worktree::create(&base.join("app")).unwrap_err();
        assert!(!err.is_empty() && !err.starts_with("fatal"), "{err}");
        assert!(!base.join("app.worktrees").exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn the_setup_gets_the_folders_as_variables() {
        let tree = Worktree {
            path: "/w/it's-2".into(),
            branch: "worktree-2".into(),
            source: "/w/app".into(),
            number: 2,
        };
        assert_eq!(tree.setup("  "), None);
        let setup = tree.setup("~/setup.sh ").unwrap();
        assert_eq!(setup.command, "~/setup.sh");
        let has = |name: &str, value: &str| setup.env.contains(&(name.into(), value.into()));
        assert!(has("RULO_WORKTREE_PATH", "/w/it's-2"));
        assert!(has("RULO_WORKTREE_SOURCE", "/w/app"));
        assert!(has("RULO_WORKTREE_NUMBER", "2"));
    }
}
