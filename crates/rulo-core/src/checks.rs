//! Whether finished work was verified, and by what exactly.
//!
//! An agent that says it is done is not evidence. A command that ended well is, for what that
//! command looks at and until a file changes. Commands come from the agent's transcript or are
//! run by RULO, and RULO only runs them when the user asks.

use crate::git::{git_cmd, resolve_git_repo_root};
use crate::journal::{At, CommandRun, Journal, Outcome, proven_parts};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Writing a file and noting it down do not happen in the same second.
const SLACK: u64 = 2;
/// Work older than this is not waiting for anybody.
const STALE: u64 = 24 * 3600;
const RUN_LIMIT: Duration = Duration::from_secs(30 * 60);
const KEPT_OUTPUT: usize = 64 * 1024;
const MAX_CHECKS: usize = 12;
const MAX_COMMAND: usize = 500;

/// What a command looks at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Proves {
    Tests,
    Types,
    Lint,
    Format,
    Build,
    #[serde(other)]
    Other,
}

impl Proves {
    pub fn label(self) -> &'static str {
        match self {
            Self::Tests => "Tests",
            Self::Types => "Types",
            Self::Lint => "Lint",
            Self::Format => "Format",
            Self::Build => "Build",
            Self::Other => "Check",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Check {
    pub proves: Proves,
    pub command: String,
}

impl Check {
    pub fn new(command: &str) -> Self {
        let command = command.trim();
        Self {
            proves: classify(command).map_or(Proves::Other, |(proves, _)| proves),
            command: command.to_owned(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    /// Something that has to be checked was not.
    Unverified,
    /// Every check of the project passed over the files as they are.
    Verified,
    Failed,
    /// It passed, and then the files changed.
    Outdated,
    /// No command can tell, or the agent changed the commands that would.
    ReviewNeeded,
    #[serde(other)]
    Unknown,
}

impl Level {
    pub fn label(self) -> &'static str {
        match self {
            Self::Unverified => "Unverified",
            Self::Verified => "Verified",
            Self::Failed => "Checks failed",
            Self::Outdated => "Outdated checks",
            Self::ReviewNeeded => "Review needed",
            Self::Unknown => "",
        }
    }
}

/// The last thing known about a check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Proof {
    /// The command as it was run.
    pub command: String,
    pub by_agent: bool,
    pub at: At,
    pub passed: bool,
    /// It looked at a part of the project only.
    pub partial: bool,
    /// The files changed after it.
    pub outdated: bool,
    #[serde(default)]
    pub output: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Checked {
    pub check: Check,
    pub proof: Option<Proof>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Verification {
    /// `None` when there is no work to verify.
    pub level: Option<Level>,
    /// Files the agent edited.
    pub files: u32,
    pub checks: Vec<Checked>,
    /// The check that runs right now.
    pub running: Option<String>,
    /// The checks are the user's own, not the ones RULO found.
    pub chosen: bool,
    /// A file that decides what the checks do, and that the agent edited.
    pub rewrote: Option<PathBuf>,
}

/// A check that RULO ran.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    pub command: String,
    pub started: At,
    pub ended: At,
    pub passed: bool,
    pub output: String,
}

/// What a command proves, and whether it does so for the whole project.
fn classify(command: &str) -> Option<(Proves, bool)> {
    let words: Vec<&str> = command.split_whitespace().collect();
    let mut words = &words[..];
    // What only starts another command.
    loop {
        let skip = match words {
            [first, ..] if first.contains('=') && !first.starts_with('-') => 1,
            ["env" | "time" | "npx" | "pnpx" | "bunx" | "command", ..] => 1,
            ["uv" | "poetry" | "pipenv" | "rye", "run", ..] => 2,
            ["bundle" | "pnpm" | "yarn", "exec", ..] => 2,
            ["python" | "python3", "-m", ..] => 2,
            _ => break,
        };
        words = &words[skip..];
    }
    let (first, rest) = words.split_first()?;
    let name = first.rsplit('/').next().unwrap_or(first);
    let second = rest.first().copied().unwrap_or("");
    let has = |flag: &str| rest.contains(&flag);
    use Proves::{Build, Format, Lint, Tests, Types};
    let (proves, args) = match (name, second) {
        ("cargo", "test" | "nextest") => (Tests, &rest[1..]),
        ("cargo", "check") => (Types, &rest[1..]),
        ("cargo", "clippy") => (Lint, &rest[1..]),
        ("cargo", "build") => (Build, &rest[1..]),
        ("cargo", "fmt") if has("--check") => (Format, &rest[1..]),
        ("go", "test") => (Tests, &rest[1..]),
        ("go", "vet") => (Lint, &rest[1..]),
        ("go", "build") => (Build, &rest[1..]),
        ("flutter" | "dart", "test") => (Tests, &rest[1..]),
        ("flutter" | "dart", "analyze") => (Lint, &rest[1..]),
        ("swift", "test") => (Tests, &rest[1..]),
        ("swift", "build") => (Build, &rest[1..]),
        ("make" | "just", target) => (script(target)?, &rest[1..]),
        ("npm" | "pnpm" | "yarn" | "bun", "run" | "run-script") => {
            (script(rest.get(1).copied()?)?, &rest[2..])
        }
        ("npm" | "pnpm" | "yarn" | "bun", target) => (script(target)?, &rest[1..]),
        ("pytest" | "vitest" | "jest" | "rspec" | "phpunit", _) => (Tests, rest),
        ("tsc" | "mypy" | "pyright", _) => (Types, rest),
        ("eslint", _) => (Lint, rest),
        ("ruff" | "biome", "check") => (Lint, &rest[1..]),
        ("ruff", "format") if has("--check") => (Format, &rest[1..]),
        ("black" | "prettier", _) if has("--check") => (Format, rest),
        ("mvn" | "gradle" | "gradlew" | "mvnw", "test") => (Tests, &rest[1..]),
        ("mvn" | "gradle" | "gradlew" | "mvnw", "build" | "verify") => (Build, &rest[1..]),
        _ => return None,
    };
    // Any argument that is not known to keep the whole project in sight narrows it.
    let everything = [
        "--workspace",
        "--all",
        "--all-targets",
        "--all-features",
        "--release",
        "--no-fail-fast",
        "--locked",
        "--offline",
        "--quiet",
        "--verbose",
        "--check",
        "--noEmit",
        "--run",
        "--coverage",
        "--ci",
        "-q",
        "-v",
        "-vv",
        "-race",
        "-count=1",
        "-D",
        "warnings",
        "run",
        "--",
        ".",
        "./...",
        "2>&1",
    ];
    Some((proves, args.iter().all(|a| everything.contains(a))))
}

/// What a script is for, by its name.
fn script(name: &str) -> Option<Proves> {
    Some(match name {
        "test" | "tests" | "t" | "test:unit" | "test:ci" | "check:test" => Proves::Tests,
        "typecheck" | "type-check" | "types" | "tsc" | "check:types" => Proves::Types,
        "lint" | "clippy" | "vet" | "analyze" => Proves::Lint,
        "format:check" | "fmt-check" | "check:format" | "check-format" => Proves::Format,
        "build" => Proves::Build,
        "check" | "verify" => Proves::Other,
        _ => return None,
    })
}

/// The folder of the project `cwd` belongs to, no further up than its repository.
pub fn project_folder(cwd: &Path) -> PathBuf {
    let root = resolve_git_repo_root(cwd).map(|(root, _)| root);
    let manifests = [
        "Cargo.toml",
        "package.json",
        "pyproject.toml",
        "go.mod",
        "pubspec.yaml",
        "Package.swift",
    ];
    let cwd = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_owned());
    if let Some(root) = root {
        // The outermost one speaks for the whole repository.
        let folders = cwd.ancestors().take_while(|f| f.starts_with(&root));
        let with = folders.filter(|f| manifests.iter().any(|m| f.join(m).is_file()));
        return with.last().map_or(root, Path::to_owned);
    }
    cwd
}

/// The checks that a project comes with, from its own files, and the files that say so.
pub fn detect(folder: &Path) -> Vec<Check> {
    let read = |name: &str| std::fs::read_to_string(folder.join(name)).ok();
    let there = |name: &str| folder.join(name).exists();
    let mut found: Vec<String> = Vec::new();
    if let Some(manifest) = read("Cargo.toml") {
        let all = if manifest.contains("[workspace") {
            " --workspace"
        } else {
            ""
        };
        found.push(format!("cargo test{all}"));
        found.push(format!("cargo clippy{all}"));
        found.push("cargo fmt --all --check".into());
    }
    if let Some(manifest) = read("package.json")
        && let Ok(json) = serde_json::from_str::<serde_json::Value>(&manifest)
    {
        let manager = match () {
            () if there("pnpm-lock.yaml") => "pnpm",
            () if there("yarn.lock") => "yarn",
            () if there("bun.lockb") || there("bun.lock") => "bun",
            () => "npm",
        };
        for name in ["test", "typecheck", "type-check", "lint", "build"] {
            let line = json["scripts"][name].as_str().unwrap_or("");
            // What npm puts in every new project.
            if !line.is_empty() && !line.contains("no test specified") {
                found.push(format!("{manager} run {name}"));
            }
        }
    }
    let python = read("pyproject.toml").unwrap_or_default();
    if !python.is_empty() || there("pytest.ini") || there("setup.py") {
        let run = match () {
            () if there("uv.lock") => "uv run ",
            () if there("poetry.lock") => "poetry run ",
            () => "",
        };
        if python.contains("pytest") || there("pytest.ini") || there("conftest.py") {
            found.push(format!("{run}pytest"));
        }
        if python.contains("[tool.ruff") || there("ruff.toml") {
            found.push(format!("{run}ruff check"));
        }
        if python.contains("[tool.mypy") || there("mypy.ini") {
            found.push(format!("{run}mypy ."));
        }
    }
    if there("go.mod") {
        found.extend(["go test ./...".into(), "go vet ./...".into()]);
    }
    if let Some(manifest) = read("pubspec.yaml") {
        let tool = if manifest.contains("flutter:") {
            "flutter"
        } else {
            "dart"
        };
        found.extend([format!("{tool} analyze"), format!("{tool} test")]);
    }
    if there("Package.swift") {
        found.push("swift test".into());
    }
    found.iter().map(|c| Check::new(c)).collect()
}

/// Files that decide what the checks do. An agent that edits them may have made them pass.
fn decides(path: &Path) -> bool {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let known = [
        "package.json",
        "Makefile",
        "justfile",
        "pytest.ini",
        "conftest.py",
        "clippy.toml",
        "ruff.toml",
        "mypy.ini",
        "tsconfig.json",
    ];
    known.contains(&&*name)
        || ["eslint", "jest.config", "vitest.config", ".eslintrc"]
            .iter()
            .any(|p| name.starts_with(p))
}

/// When a file of the working copy last changed: `strict` for the ones git follows, and `loose`
/// for the ones it does not, which the checks themselves may leave behind.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Newest {
    pub strict: At,
    pub loose: At,
}

impl Newest {
    pub fn of(folder: &Path) -> Self {
        let newest = |args: &[&str]| {
            let mut cmd = git_cmd();
            cmd.arg("--no-optional-locks")
                .args(["-c", "core.fsmonitor=false", "-C"])
                .arg(folder)
                .args(args);
            let Ok(output) = cmd.stdin(Stdio::null()).stderr(Stdio::null()).output() else {
                return 0;
            };
            let names = String::from_utf8_lossy(&output.stdout).into_owned();
            let times = names.split('\0').filter(|n| !n.is_empty()).filter_map(|n| {
                let meta = std::fs::symlink_metadata(folder.join(n)).ok()?;
                let at = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
                Some(at.as_secs())
            });
            times.max().unwrap_or(0)
        };
        // Against the last commit, so that staging a file does not hide its changes.
        Self {
            strict: newest(&[
                "diff",
                "--name-only",
                "-z",
                "--relative",
                "--no-ext-diff",
                "HEAD",
            ]),
            loose: newest(&["ls-files", "-z", "--others", "--exclude-standard"]),
        }
    }
}

/// One result, from the agent or from RULO.
struct Evidence {
    command: String,
    by_agent: bool,
    started: At,
    ended: At,
    passed: bool,
    proves: Option<(Proves, bool)>,
    output: String,
}

fn evidence(journal: &Journal, runs: &[Run]) -> Vec<Evidence> {
    let mut all: Vec<Evidence> = Vec::new();
    for run in &journal.commands {
        all.extend(from_agent(run));
    }
    all.extend(runs.iter().map(|run| Evidence {
        proves: classify(&run.command),
        command: run.command.clone(),
        by_agent: false,
        started: run.started,
        ended: run.ended,
        passed: run.passed,
        output: run.output.clone(),
    }));
    all.sort_by_key(|e| e.ended);
    all
}

fn from_agent(run: &CommandRun) -> Vec<Evidence> {
    let made = |command: String, passed| Evidence {
        proves: classify(&command),
        command,
        by_agent: true,
        started: run.at,
        ended: run.ended.max(run.at),
        passed,
        output: run.error.clone(),
    };
    match run.outcome {
        Outcome::Passed => {
            let parts = proven_parts(&run.command).into_iter();
            parts.map(|part| made(part, true)).collect()
        }
        // One of its parts failed, and only a command alone tells which.
        Outcome::Failed => {
            let parts: Vec<&str> = run.command.split("&&").map(str::trim).collect();
            let known = parts.iter().filter(|p| classify(p).is_some());
            match known.collect::<Vec<_>>()[..] {
                [only] => vec![made((*only).to_owned(), false)],
                _ => Vec::new(),
            }
        }
        Outcome::Running | Outcome::Unclear => Vec::new(),
    }
}

/// The last proof of a check. A failure stays until the same command, or the whole, passes.
fn proof_of(check: &Check, all: &[Evidence], newest: Newest) -> Option<Proof> {
    let mut failed: Vec<&Evidence> = Vec::new();
    let mut passed: Option<&Evidence> = None;
    for e in all {
        let same = e.command == check.command;
        let kind =
            check.proves != Proves::Other && e.proves.is_some_and(|(p, _)| p == check.proves);
        if !same && !kind {
            continue;
        }
        let whole = same || e.proves.is_some_and(|(_, whole)| whole);
        match e.passed {
            false => {
                failed.retain(|f| f.command != e.command);
                failed.push(e);
            }
            true if whole => {
                failed.clear();
                passed = Some(e);
            }
            true => {
                failed.retain(|f| f.command != e.command);
                // Part of it does not take the place of all of it.
                let whole_before = passed.is_some_and(|p| {
                    p.command == check.command || p.proves.is_some_and(|(_, whole)| whole)
                });
                if !whole_before {
                    passed = Some(e);
                }
            }
        }
    }
    let shown = failed.last().copied().or(passed)?;
    let whole = shown.command == check.command || shown.proves.is_some_and(|(_, whole)| whole);
    Some(Proof {
        command: shown.command.clone(),
        by_agent: shown.by_agent,
        at: shown.ended,
        passed: shown.passed,
        partial: !whole,
        outdated: newest.strict > shown.started + SLACK || newest.loose > shown.ended + SLACK,
        output: if shown.passed {
            String::new()
        } else {
            shown.output.clone()
        },
    })
}

/// Tells how far the work of an agent was verified.
pub fn verify(
    journal: &Journal,
    folder: &Path,
    checks: Vec<Check>,
    chosen: bool,
    runs: &[Run],
    newest: Newest,
    now: At,
) -> Verification {
    let edited: Vec<_> = journal
        .files
        .iter()
        .filter(|(p, _)| p.starts_with(folder))
        .collect();
    let last = edited.iter().map(|(_, f)| f.last).max().unwrap_or(0);
    let newest = Newest {
        strict: newest.strict.max(last),
        ..newest
    };
    let all = evidence(journal, runs);
    let checks: Vec<Checked> = checks
        .into_iter()
        .map(|check| Checked {
            proof: proof_of(&check, &all, newest),
            check,
        })
        .collect();
    let rewrote = edited.iter().find(|(path, _)| decides(path));
    let rewrote = rewrote.map(|(path, _)| (*path).clone());
    let proofs = || checks.iter().map(|c| c.proof.as_ref());
    let whole = |p: Option<&Proof>| p.is_some_and(|p| p.passed && !p.partial);
    let level = if proofs().flatten().any(|p| !p.passed) {
        Level::Failed
    } else if checks.is_empty() {
        Level::ReviewNeeded
    } else if !proofs().all(whole) {
        Level::Unverified
    } else if proofs().flatten().any(|p| p.outdated) {
        Level::Outdated
    } else if rewrote.is_some() {
        Level::ReviewNeeded
    } else {
        Level::Verified
    };
    Verification {
        level: (last + STALE >= now).then_some(level),
        files: edited.len() as u32,
        checks,
        running: None,
        chosen,
        rewrote,
    }
}

/// The checks that run and ran, and the ones the user chose. By the folder of the project.
pub struct Checks {
    file: PathBuf,
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    chosen: BTreeMap<PathBuf, Vec<String>>,
    runs: HashMap<PathBuf, Vec<Run>>,
    running: HashMap<PathBuf, Running>,
    /// Goes up with every change, so that who follows it knows.
    version: u64,
}

struct Running {
    command: String,
    child: Option<Arc<Mutex<Child>>>,
    stop: bool,
}

impl Checks {
    pub fn new(state_dir: &Path) -> Self {
        let file = state_dir.join("checks.json");
        let chosen = std::fs::read(&file).ok();
        let chosen = chosen.and_then(|bytes| serde_json::from_slice(&bytes).ok());
        let inner = Inner {
            chosen: chosen.unwrap_or_default(),
            ..Inner::default()
        };
        Self {
            file,
            inner: Mutex::new(inner),
        }
    }

    pub fn version(&self) -> u64 {
        self.inner.lock().version
    }

    /// The checks of a project, and whether the user chose them.
    pub fn of(&self, folder: &Path) -> (Vec<Check>, bool) {
        let chosen = self.inner.lock().chosen.get(folder).cloned();
        match chosen {
            Some(chosen) => (chosen.iter().map(|c| Check::new(c)).collect(), true),
            None => (detect(folder), false),
        }
    }

    pub fn runs(&self, folder: &Path) -> (Vec<Run>, Option<String>) {
        let inner = self.inner.lock();
        let runs = inner.runs.get(folder).cloned().unwrap_or_default();
        (runs, inner.running.get(folder).map(|r| r.command.clone()))
    }

    /// Takes these checks instead of the detected ones, or goes back to those.
    pub fn choose(&self, folder: &Path, commands: Option<Vec<String>>) -> Result<(), String> {
        let mut inner = self.inner.lock();
        let mut chosen = inner.chosen.clone();
        match commands {
            None => {
                chosen.remove(folder);
            }
            Some(commands) => {
                let mut clean: Vec<String> = Vec::new();
                for command in commands {
                    let command = command.trim();
                    if command.contains(['\n', '\r', '\0']) || command.len() > MAX_COMMAND {
                        return Err("A check is one line".into());
                    }
                    if !command.is_empty() && !clean.iter().any(|c| c == command) {
                        clean.push(command.to_owned());
                    }
                }
                if clean.len() > MAX_CHECKS {
                    return Err(format!("There can be {MAX_CHECKS} checks at most"));
                }
                chosen.insert(folder.to_owned(), clean);
            }
        }
        let bytes = serde_json::to_vec_pretty(&chosen).map_err(|e| e.to_string())?;
        let draft = self.file.with_extension("json.new");
        std::fs::write(&draft, bytes)
            .and_then(|()| std::fs::rename(&draft, &self.file))
            .map_err(|err| format!("Could not save the checks: {err}"))?;
        inner.chosen = chosen;
        inner.version += 1;
        Ok(())
    }

    /// Runs these commands one after the other and tells how it ended.
    pub fn run(&self, folder: &Path, commands: &[String]) -> Result<String, String> {
        if commands.is_empty() {
            return Err("There is nothing to run".into());
        }
        {
            let mut inner = self.inner.lock();
            if inner.running.contains_key(folder) {
                return Err("The checks of this project are running already".into());
            }
            let running = Running {
                command: commands[0].clone(),
                child: None,
                stop: false,
            };
            inner.running.insert(folder.to_owned(), running);
            inner.version += 1;
        }
        let mut failed = Vec::new();
        let mut stopped = false;
        for command in commands {
            let run = self.run_one(folder, command);
            let mut inner = self.inner.lock();
            stopped = inner.running.get(folder).is_some_and(|r| r.stop);
            if !stopped {
                if !run.passed {
                    failed.push(command.as_str());
                }
                let runs = inner.runs.entry(folder.to_owned()).or_default();
                runs.retain(|r| r.command != run.command);
                runs.push(run);
            }
            inner.version += 1;
            if stopped {
                break;
            }
        }
        let mut inner = self.inner.lock();
        inner.running.remove(folder);
        inner.version += 1;
        match (stopped, &failed[..]) {
            (true, _) => Err("The checks were stopped".into()),
            (_, []) if commands.len() == 1 => Ok(format!("{} passed", commands[0])),
            (_, []) => Ok(format!("{} checks passed", commands.len())),
            (_, failed) => Err(format!("Failed: {}", failed.join(", "))),
        }
    }

    pub fn stop(&self, folder: &Path) {
        let child = {
            let mut inner = self.inner.lock();
            let Some(running) = inner.running.get_mut(folder) else {
                return;
            };
            running.stop = true;
            running.child.clone()
        };
        if let Some(child) = child {
            end(&mut child.lock());
        }
    }

    fn run_one(&self, folder: &Path, command: &str) -> Run {
        let started = now();
        let done = |passed, output| Run {
            command: command.to_owned(),
            started,
            ended: now(),
            passed,
            output,
        };
        let spawned = std::io::pipe().and_then(|(reader, writer)| {
            // Both kinds of output in one, in the order they were written.
            let mut cmd = shell(command);
            cmd.current_dir(folder)
                .stderr(writer.try_clone()?)
                .stdout(writer);
            Ok((cmd.spawn()?, reader))
        });
        let (child, reader) = match spawned {
            Ok(spawned) => spawned,
            Err(err) => return done(false, format!("It could not be started: {err}")),
        };
        let (sender, output) = std::sync::mpsc::channel();
        std::thread::spawn(move || sender.send(last_of(reader)));
        let child = Arc::new(Mutex::new(child));
        {
            let mut inner = self.inner.lock();
            inner.version += 1;
            if let Some(running) = inner.running.get_mut(folder) {
                running.command = command.to_owned();
                running.child = Some(Arc::clone(&child));
                if running.stop {
                    end(&mut child.lock());
                }
            }
        }
        let since = Instant::now();
        let mut late = false;
        let passed = loop {
            match child.lock().try_wait() {
                Ok(Some(status)) => break status.success(),
                Ok(None) => {}
                Err(_) => break false,
            }
            if since.elapsed() > RUN_LIMIT && !late {
                late = true;
                end(&mut child.lock());
            }
            std::thread::sleep(Duration::from_millis(100));
        };
        // Whatever it left running goes with it, and nobody can stop it any more.
        end(&mut child.lock());
        if let Some(running) = self.inner.lock().running.get_mut(folder) {
            running.child = None;
        }
        // Something that left the group may hold the output open for as long as it likes.
        let mut output = output
            .recv_timeout(Duration::from_secs(3))
            .unwrap_or_default();
        if late {
            output.push_str("\nStopped after 30 minutes");
        }
        done(passed && !late, output)
    }
}

/// The user's own shell with their settings, so that it finds what a terminal would find.
pub(crate) fn shell(command: &str) -> Command {
    let mut cmd;
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let (shell, name) = crate::terminal::resolve_default_shell();
        cmd = Command::new(shell);
        // Interactive too, because that is where version managers set themselves up.
        // What it says while it starts is told apart by the mark.
        // Interactive bash otherwise moves background jobs out of the group
        // that Stop owns. A subshell also keeps `exit` from printing `logout`.
        let command = if name == "bash" {
            format!("set +m; printf '\\036'; (\n{command}\n)")
        } else {
            format!("printf '\\036'; {command}")
        };
        cmd.args(["-i", "-l", "-c", &command]);
        cmd.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd = Command::new("cmd");
        cmd.args(["/C", command]).creation_flags(0x0800_0000);
    }
    cmd.stdin(Stdio::null());
    // Without colours, and without waiting for somebody to answer.
    cmd.env("CI", "1").env("NO_COLOR", "1").env("TERM", "dumb");
    cmd
}

/// What a command writes, when it ends in time. It must lead a group of its own.
pub(crate) fn output_of(mut cmd: Command, within: Duration) -> Option<String> {
    let mut child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let output = child.stdout.take()?;
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut text = Vec::new();
        let _ = output.take(KEPT_OUTPUT as u64).read_to_end(&mut text);
        let _ = sender.send(text);
    });
    let text = receiver.recv_timeout(within);
    end(&mut child);
    let _ = child.wait();
    Some(String::from_utf8_lossy(&text.ok()?).into_owned())
}

/// Ends a command and everything it started.
fn end(child: &mut Child) {
    #[cfg(unix)]
    {
        // It leads a group of its own. Without it there is nobody to signal.
        unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL) };
    }
    #[cfg(not(unix))]
    {
        let _ = child.kill();
    }
}

/// Text without the sequences that colour it.
fn without_escapes(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' && chars.next_if_eq(&'[').is_some() {
            chars.by_ref().find(|c| ('@'..='~').contains(c));
        } else {
            out.push(c);
        }
    }
    out
}

/// The end of what a command writes.
fn last_of(mut output: impl Read) -> String {
    let (mut kept, mut part) = (Vec::new(), [0u8; 8192]);
    while let Ok(n @ 1..) = output.read(&mut part) {
        kept.extend_from_slice(&part[..n]);
        if kept.len() > KEPT_OUTPUT * 2 {
            kept.drain(..kept.len() - KEPT_OUTPUT);
        }
    }
    let text = String::from_utf8_lossy(&kept);
    let text = text.split_once('\u{1e}').map_or(&*text, |(_, own)| own);
    let text: String = without_escapes(text)
        .chars()
        .filter(|c| !c.is_control() || *c == '\n')
        .collect();
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(40)..].join("\n")
}

fn now() -> At {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |d| d.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::journal::FileTouch;

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rulo-checks-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::canonicalize(dir).unwrap()
    }

    #[test]
    fn a_command_proves_what_it_looks_at_and_no_more() {
        use Proves::*;
        for (command, expected) in [
            ("cargo test", Some((Tests, true))),
            ("cargo test --workspace -q", Some((Tests, true))),
            ("cargo test -p auth", Some((Tests, false))),
            ("cargo test refresh", Some((Tests, false))),
            ("RUST_LOG=debug cargo test", Some((Tests, true))),
            (
                "cargo clippy --all-targets -- -D warnings",
                Some((Lint, true)),
            ),
            ("cargo fmt", None),
            ("cargo fmt --all --check", Some((Format, true))),
            ("npm test", Some((Tests, true))),
            ("pnpm run typecheck", Some((Types, true))),
            ("npx tsc --noEmit", Some((Types, true))),
            ("npx vitest run src/a.test.ts", Some((Tests, false))),
            ("uv run pytest tests/test_a.py", Some((Tests, false))),
            ("python -m pytest", Some((Tests, true))),
            ("go test ./...", Some((Tests, true))),
            ("go test ./auth", Some((Tests, false))),
            ("npm install", None),
            ("ls", None),
            ("", None),
        ] {
            assert_eq!(classify(command), expected, "{command}");
        }
    }

    #[test]
    fn a_project_says_how_it_is_checked() {
        let dir = folder("detect");
        let write = |name: &str, text: &str| std::fs::write(dir.join(name), text).unwrap();
        let commands = || {
            detect(&dir)
                .into_iter()
                .map(|c| c.command)
                .collect::<Vec<_>>()
        };
        assert!(commands().is_empty());
        write("Cargo.toml", "[workspace]\nmembers = []");
        assert_eq!(commands()[0], "cargo test --workspace");
        std::fs::remove_file(dir.join("Cargo.toml")).unwrap();
        let none = r#"echo \"Error: no test specified\" && exit 1"#;
        let scripts =
            format!(r#"{{"scripts":{{"test":"{none}","lint":"eslint .","dev":"vite"}}}}"#);
        write("package.json", &scripts);
        write("pnpm-lock.yaml", "");
        assert_eq!(commands(), ["pnpm run lint"]);
        std::fs::remove_file(dir.join("package.json")).unwrap();
        write("pyproject.toml", "[tool.pytest.ini_options]\n[tool.ruff]\n");
        write("uv.lock", "");
        assert_eq!(commands(), ["uv run pytest", "uv run ruff check"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    const NOW: At = 1_800_000_000;

    struct Work(Journal);

    impl Work {
        fn edited(path: &str, at: At) -> Self {
            let mut journal = Journal::default();
            let touch = FileTouch {
                first: at,
                last: at,
                edits: 1,
                created: false,
            };
            journal.files.insert(path.into(), touch);
            Self(journal)
        }

        fn ran(mut self, command: &str, at: At, passed: bool) -> Self {
            self.0.commands.push(CommandRun {
                command: command.into(),
                cwd: "/w".into(),
                at,
                ended: at + 1,
                outcome: if passed {
                    Outcome::Passed
                } else {
                    Outcome::Failed
                },
                error: if passed { "" } else { "boom" }.into(),
            });
            self
        }

        fn level(&self, runs: &[Run], newest: Newest) -> Option<Level> {
            let checks = ["cargo test", "cargo clippy"].map(Check::new).to_vec();
            let found = verify(&self.0, Path::new("/w"), checks, false, runs, newest, NOW);
            found.level
        }
    }

    #[test]
    fn done_is_verified_only_by_what_passed_over_the_files_as_they_are() {
        let still = Newest::default();
        let edit = || Work::edited("/w/a.rs", NOW - 600);
        let level = |work: Work| work.level(&[], still).unwrap();
        assert_eq!(level(edit()), Level::Unverified);
        let tested = || edit().ran("cargo test", NOW - 500, true);
        assert_eq!(level(tested()), Level::Unverified, "one of two");
        let both = || tested().ran("cargo clippy", NOW - 400, true);
        assert_eq!(level(both()), Level::Verified);
        assert_eq!(
            level(edit().ran("cargo test && cargo clippy", NOW - 500, true)),
            Level::Verified
        );

        // What an agent may take for a proof.
        let piped = edit().ran("cargo test 2>&1 | tail -5; cargo clippy", NOW - 500, true);
        assert_eq!(level(piped), Level::Unverified);
        let part = edit().ran("cargo test -p a", NOW - 500, true);
        assert_eq!(
            level(part.ran("cargo clippy", NOW - 400, true)),
            Level::Unverified
        );
        let before = Work::edited("/w/a.rs", NOW - 100).ran("cargo test", NOW - 500, true);
        assert_eq!(
            level(before.ran("cargo clippy", NOW - 400, true)),
            Level::Outdated
        );

        // A failure stays until it is gone.
        let broken = || both().ran("cargo test -p a", NOW - 300, false);
        assert_eq!(level(broken()), Level::Failed);
        assert_eq!(
            level(broken().ran("cargo test -p b", NOW - 200, true)),
            Level::Failed
        );
        assert_eq!(
            level(broken().ran("cargo test -p a", NOW - 200, true)),
            Level::Verified
        );
        assert_eq!(
            level(broken().ran("cargo test", NOW - 200, true)),
            Level::Verified
        );

        // Somebody changed a file afterwards; the checks' own leftovers do not count.
        let newest = |strict, loose| Newest { strict, loose };
        let at = |n| both().level(&[], n).unwrap();
        assert_eq!(at(newest(NOW - 300, 0)), Level::Outdated);
        assert_eq!(at(newest(0, NOW - 399)), Level::Outdated);
        let alone = edit().ran("cargo test && cargo clippy", NOW - 400, true);
        assert_eq!(
            alone.level(&[], newest(0, NOW - 399)),
            Some(Level::Verified)
        );
    }

    #[test]
    fn what_no_command_can_tell_is_for_the_user() {
        let work = Work::edited("/w/a.rs", NOW - 600);
        let none = verify(
            &work.0,
            Path::new("/w"),
            Vec::new(),
            false,
            &[],
            Newest::default(),
            NOW,
        );
        assert_eq!(none.level, Some(Level::ReviewNeeded));
        let both = "cargo test && cargo clippy";
        let rules = Work::edited("/w/clippy.toml", NOW - 600).ran(both, NOW - 500, true);
        assert_eq!(
            rules.level(&[], Newest::default()),
            Some(Level::ReviewNeeded)
        );
        // Nothing was changed, or not lately, or somewhere else.
        assert_eq!(Work(Journal::default()).level(&[], Newest::default()), None);
        let old = Work::edited("/w/a.rs", NOW - STALE - 1);
        assert_eq!(old.level(&[], Newest::default()), None);
        let elsewhere = Work::edited("/other/a.rs", NOW - 600);
        assert_eq!(elsewhere.level(&[], Newest::default()), None);
    }

    #[cfg(unix)]
    #[test]
    fn the_users_checks_run_when_asked_and_say_how_they_ended() {
        let dir = folder("run");
        let checks = Checks::new(&dir);
        let commands = [
            "echo fine; true",
            "printf '\\033[31mbroken\\033[0m\\n' >&2; exit 3",
        ]
        .map(str::to_owned);
        checks.choose(&dir, Some(commands.to_vec())).unwrap();
        assert!(checks.choose(&dir, Some(vec!["a\nrm b".into()])).is_err());
        let (known, chosen) = Checks::new(&dir).of(&dir);
        assert!(chosen && known.len() == 2, "they are remembered");

        let told = checks.run(&dir, &commands).unwrap_err();
        assert_eq!(told, format!("Failed: {}", commands[1]));
        let (runs, running) = checks.runs(&dir);
        assert!(running.is_none());
        assert_eq!((runs[0].passed, &*runs[0].output), (true, "fine"));
        assert_eq!((runs[1].passed, &*runs[1].output), (false, "broken"));
        let ended = runs[0].ended;
        let work = Work::edited(dir.join("a").to_str().unwrap(), ended - 60);
        let still = Newest::default();
        let found = verify(&work.0, &dir, known, true, &runs, still, ended);
        assert_eq!(found.level, Some(Level::Failed));
        assert_eq!(found.checks[1].proof.as_ref().unwrap().output, "broken");

        checks.choose(&dir, None).unwrap();
        assert!(!checks.of(&dir).1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn stopping_ends_everything_a_check_started() {
        let dir = folder("stop");
        let checks = Arc::new(Checks::new(&dir));
        let (runner, place) = (Arc::clone(&checks), dir.clone());
        let command = "sleep 60 & echo $! > pid; wait".to_owned();
        let run = std::thread::spawn(move || runner.run(&place, &[command]));
        let since = Instant::now();
        let pid = loop {
            let text = std::fs::read_to_string(dir.join("pid")).unwrap_or_default();
            if let Ok(pid) = text.trim().parse::<i32>() {
                break pid;
            }
            assert!(
                since.elapsed() < Duration::from_secs(20),
                "it never started"
            );
            std::thread::sleep(Duration::from_millis(20));
        };
        assert!(checks.run(&dir, &["true".into()]).is_err(), "one at a time");
        checks.stop(&dir);
        assert!(run.join().unwrap().unwrap_err().contains("stopped"));
        let gone = || unsafe { libc::kill(pid, 0) } != 0;
        let since = Instant::now();
        while !gone() && since.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(gone());
        assert!(checks.runs(&dir).0.is_empty(), "it proves nothing");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
