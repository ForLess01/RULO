//! Daemon-managed Claude Code Remote Control services: one hidden PTY per project running
//! `claude remote-control`, parsed for state, restarted when it dies, and remembered across
//! daemon restarts.

use crate::ipc::{RemoteControlState, RemoteControlView};
use crate::terminal::TerminalPane;
use crate::workspace::resolve_project_name;
use serde::{Deserialize, Serialize};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Lines of the CLI screen kept for "Show console".
const CONSOLE_TAIL_LINES: usize = 12;
/// Longest console line sent to clients, in characters.
const CONSOLE_LINE_MAX_CHARS: usize = 200;
/// How long a disabled service gets to exit after SIGHUP before it is killed.
const KILL_GRACE: Duration = Duration::from_secs(2);
const SERVICE_COLS: usize = 120;
const SERVICE_ROWS: usize = 30;

/// What could be read from one Remote Control CLI screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteControlScreen {
    pub state: RemoteControlState,
    pub capacity: Option<(u32, u32)>,
    pub url: Option<String>,
}

pub fn parse_screen(text: &str) -> RemoteControlScreen {
    let lower = text.to_lowercase();
    let lines: Vec<&str> = text.lines().map(str::trim).collect();
    let state = latest_status(&lines).unwrap_or_else(|| {
        if ["unable to", "not logged in"]
            .iter()
            .any(|w| lower.contains(w))
        {
            RemoteControlState::Error(first_line_with(&lines, &["unable to", "not logged in"]))
        } else {
            RemoteControlState::Running
        }
    });
    RemoteControlScreen {
        state,
        capacity: parse_capacity(text),
        url: parse_url(text),
    }
}

/// The state announced by the bottom-most status line. A status line starts with its
/// status word after any marker glyphs (`·✔︎· Connected · <project>`), so words inside a
/// project name or older lines that scrolled up never decide the state.
fn latest_status(lines: &[&str]) -> Option<RemoteControlState> {
    lines.iter().rev().find_map(|line| {
        let lead = line
            .trim_start_matches(|c: char| !c.is_alphanumeric())
            .to_lowercase();
        let starts = |words: &[&str]| words.iter().any(|w| lead.starts_with(w));
        if starts(&["disconnected", "not connected", "error", "failed"]) {
            Some(RemoteControlState::Error(
                line.chars().take(CONSOLE_LINE_MAX_CHARS).collect(),
            ))
        } else if lead.split(|c: char| !c.is_alphanumeric()).next() == Some("connected") {
            Some(RemoteControlState::Connected)
        } else if starts(&[
            "connecting",
            "reconnecting",
            "starting",
            "registering",
            "initializing",
        ]) {
            Some(RemoteControlState::Connecting)
        } else {
            None
        }
    })
}

fn first_line_with(lines: &[&str], needles: &[&str]) -> String {
    lines
        .iter()
        .find(|l| {
            let l = l.to_lowercase();
            needles.iter().any(|n| l.contains(n))
        })
        .map(|l| l.chars().take(CONSOLE_LINE_MAX_CHARS).collect())
        .unwrap_or_default()
}

fn parse_capacity(text: &str) -> Option<(u32, u32)> {
    let rest = &text[text.find("Capacity:")? + "Capacity:".len()..];
    let token = rest.split_whitespace().next()?;
    let (used, total) = token.split_once('/')?;
    Some((used.parse().ok()?, total.parse().ok()?))
}

fn parse_url(text: &str) -> Option<String> {
    let start = text.find("https://claude.ai/code")?;
    let url: String = text[start..]
        .chars()
        .take_while(|c| !c.is_whitespace())
        .collect();
    Some(url.trim_end_matches(['.', ',', ')', ';']).to_string())
}

/// Quotes `value` as one POSIX shell word. Project names and paths come from directory
/// names, so they can hold quotes, spaces and `$(...)`.
pub fn sh_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

/// `name` reduced to characters that neither `cmd.exe` nor PowerShell interprets inside
/// double quotes; every other character becomes `_`.
pub fn windows_safe_name(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, ' ' | '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// `name` as one shell word for the platform's service shell.
fn quote_name(name: &str) -> String {
    if cfg!(windows) {
        format!("\"{}\"", windows_safe_name(name))
    } else {
        sh_quote(name)
    }
}

/// The shell command that starts Remote Control for the project called `name`. `resume`
/// reattaches to the session the CLI recorded for the directory (`--continue`).
pub fn default_command(name: &str, resume: bool) -> String {
    let mut cmd = format!("claude remote-control --name {}", quote_name(name));
    if resume {
        cmd.push_str(" --continue");
    }
    cmd
}

/// Builds the shell command to run for `(project name, resume)`. Injectable so tests never
/// launch the real CLI.
pub type Launcher = Arc<dyn Fn(&str, bool) -> String + Send + Sync>;

/// How the manager restarts a service that exits on its own.
#[derive(Debug, Clone, Copy)]
pub struct RestartPolicy {
    /// Consecutive failed runs tolerated before the service is left in `Error`.
    pub max_retries: u32,
    /// Delay before the first restart; doubles for each further consecutive failure.
    pub base_backoff: Duration,
    pub max_backoff: Duration,
    /// A run at least this long counts as healthy and resets the failure count.
    pub stable_after: Duration,
}

impl Default for RestartPolicy {
    fn default() -> Self {
        Self {
            max_retries: 5,
            base_backoff: Duration::from_secs(2),
            max_backoff: Duration::from_secs(60),
            stable_after: Duration::from_secs(60),
        }
    }
}

impl RestartPolicy {
    fn backoff(&self, failures: u32) -> Duration {
        let shift = failures.saturating_sub(1).min(16);
        self.base_backoff
            .saturating_mul(1u32 << shift)
            .min(self.max_backoff)
    }
}

#[derive(Serialize, Deserialize, Default)]
struct PersistedRoots {
    #[serde(default)]
    roots: Vec<PathBuf>,
}

/// Roots stored at `path`. A missing or corrupt file means nothing is enabled.
pub fn load_enabled_roots(path: &Path) -> Vec<PathBuf> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<PersistedRoots>(&text).ok())
        .map(|p| p.roots)
        .unwrap_or_default()
}

fn save_enabled_roots(path: &Path, roots: &[PathBuf]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let body = serde_json::to_string_pretty(&PersistedRoots {
        roots: roots.to_vec(),
    })
    .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, body)?;
    std::fs::rename(&tmp, path)
}

/// The persisted enabled roots live next to the daemon socket, in the state directory
/// (`default_state_dir()` for the real daemon), so a daemon on a scratch socket never
/// touches the user's real services.
pub fn store_path_beside(state_dir: &Path) -> PathBuf {
    state_dir.join("remote_control.json")
}

struct Service {
    root: PathBuf,
    name: String,
    /// `None` while waiting to restart, or after the service gave up.
    pane: Option<TerminalPane>,
    state: RemoteControlState,
    capacity: Option<(u32, u32)>,
    url: Option<String>,
    console_tail: Vec<String>,
    seen_gen: u64,
    started_at: Instant,
    failures: u32,
    restart_at: Option<Instant>,
}

/// Owns every Remote Control service of the daemon, keyed by canonical project root.
pub struct RemoteControlManager {
    services: Vec<Service>,
    store_path: Option<PathBuf>,
    launcher: Launcher,
    policy: RestartPolicy,
}

impl RemoteControlManager {
    pub fn new(store_path: Option<PathBuf>) -> Self {
        Self::with_launcher(
            store_path,
            Arc::new(default_command),
            RestartPolicy::default(),
        )
    }

    pub fn with_launcher(
        store_path: Option<PathBuf>,
        launcher: Launcher,
        policy: RestartPolicy,
    ) -> Self {
        Self {
            services: Vec::new(),
            store_path,
            launcher,
            policy,
        }
    }

    pub fn is_enabled(&self, root: &Path) -> bool {
        self.services.iter().any(|s| s.root == root)
    }

    /// Turns the service of `root` on (fresh session) or off.
    pub fn toggle(&mut self, root: &Path, now: Instant) {
        if self.is_enabled(root) {
            self.disable(root);
        } else {
            self.enable(root, false, now);
        }
    }

    /// Starts the service of `root`; `resume` adds `--continue`. No-op when already enabled.
    pub fn enable(&mut self, root: &Path, resume: bool, now: Instant) {
        if self.enable_inner(root, resume, now) {
            self.persist();
        }
    }

    /// Stops the service of `root`, ending its process.
    pub fn disable(&mut self, root: &Path) {
        let Some(at) = self.services.iter().position(|s| s.root == root) else {
            return;
        };
        let service = self.services.remove(at);
        // Drop hangs up the PTY (SIGHUP); make sure a stubborn process does not outlive it.
        #[cfg(unix)]
        if let Some(pane) = &service.pane {
            pane.kill_if_alive_after(KILL_GRACE);
        }
        drop(service);
        self.persist();
    }

    /// Re-enables the persisted roots with `--continue`. Roots that no longer exist are skipped.
    pub fn restore(&mut self, now: Instant) {
        let Some(path) = self.store_path.clone() else {
            return;
        };
        let mut dropped_any = false;
        for root in load_enabled_roots(&path) {
            if root.is_dir() {
                self.enable_inner(&root, true, now);
            } else {
                dropped_any = true;
            }
        }
        if dropped_any {
            self.persist();
        }
    }

    fn enable_inner(&mut self, root: &Path, resume: bool, now: Instant) -> bool {
        if self.is_enabled(root) {
            return false;
        }
        let mut service = Service {
            root: root.to_path_buf(),
            name: resolve_project_name(root),
            pane: None,
            state: RemoteControlState::Connecting,
            capacity: None,
            url: None,
            console_tail: Vec::new(),
            seen_gen: 0,
            started_at: now,
            failures: 0,
            restart_at: None,
        };
        launch(&mut service, &self.launcher, &self.policy, resume, now);
        self.services.push(service);
        true
    }

    fn persist(&self) {
        let Some(path) = &self.store_path else {
            return;
        };
        let roots: Vec<PathBuf> = self.services.iter().map(|s| s.root.clone()).collect();
        if let Err(err) = save_enabled_roots(path, &roots) {
            tracing::warn!("could not save remote control state to {path:?}: {err}");
        }
    }

    /// Polls every service: refreshes state from the screen, and restarts (with `--continue`,
    /// bounded retries and backoff) the ones whose process exited.
    pub fn tick(&mut self, now: Instant) {
        let launcher = Arc::clone(&self.launcher);
        let policy = self.policy;
        for svc in &mut self.services {
            if let Some(pane) = &svc.pane {
                if pane.is_alive() {
                    if now.saturating_duration_since(svc.started_at) >= policy.stable_after {
                        svc.failures = 0;
                    }
                    let generation = pane.dirty_gen();
                    if generation != svc.seen_gen {
                        svc.seen_gen = generation;
                        apply_screen(svc, &pane.extract_screen_text());
                    }
                    continue;
                }
                // Exited on its own: keep its last words for "Show console".
                let text = pane.extract_screen_text();
                svc.console_tail = console_tail(&text);
                svc.pane = None;
                if now.saturating_duration_since(svc.started_at) >= policy.stable_after {
                    svc.failures = 0;
                }
                svc.failures += 1;
                schedule_restart_or_give_up(svc, &policy, now);
            }
            if svc.pane.is_none() && svc.restart_at.is_some_and(|at| now >= at) {
                svc.restart_at = None;
                launch(svc, &launcher, &policy, true, now);
            }
        }
    }

    /// True while a service is starting or waiting to restart, so the daemon polls faster.
    pub fn is_transitioning(&self) -> bool {
        self.services.iter().any(|s| {
            s.restart_at.is_some()
                || (s.pane.is_some() && s.state == RemoteControlState::Connecting)
        })
    }

    pub fn views(&self) -> Vec<RemoteControlView> {
        self.services
            .iter()
            .map(|s| RemoteControlView {
                root: s.root.clone(),
                name: s.name.clone(),
                state: s.state.clone(),
                capacity: s.capacity,
                url: s.url.clone(),
                console_tail: s.console_tail.clone(),
            })
            .collect()
    }

    /// Feeds everything a client can see into `hasher`, so state changes broadcast.
    pub fn hash_visible_state<H: Hasher>(&self, hasher: &mut H) {
        self.services.len().hash(hasher);
        for s in &self.services {
            s.root.hash(hasher);
            s.name.hash(hasher);
            s.state.hash(hasher);
            s.capacity.hash(hasher);
            s.url.hash(hasher);
            s.console_tail.hash(hasher);
        }
    }
}

fn launch(
    svc: &mut Service,
    launcher: &Launcher,
    policy: &RestartPolicy,
    resume: bool,
    now: Instant,
) {
    let command = launcher(&svc.name, resume);
    svc.started_at = now;
    svc.seen_gen = 0;
    match TerminalPane::spawn_service(
        svc.root.clone(),
        &command,
        SERVICE_COLS,
        SERVICE_ROWS,
        Arc::new(|| {}),
    ) {
        Ok(pane) => {
            svc.pane = Some(pane);
            svc.state = RemoteControlState::Connecting;
            svc.restart_at = None;
        }
        Err(err) => {
            tracing::warn!("remote control for {:?} failed to start: {err}", svc.root);
            svc.pane = None;
            svc.failures += 1;
            schedule_restart_or_give_up(svc, policy, now);
            if svc.restart_at.is_none() {
                svc.state = RemoteControlState::Error(err);
            }
        }
    }
}

fn schedule_restart_or_give_up(svc: &mut Service, policy: &RestartPolicy, now: Instant) {
    if svc.failures > policy.max_retries {
        svc.restart_at = None;
        svc.state = RemoteControlState::Error(format!(
            "Stopped after {} failed restarts",
            policy.max_retries
        ));
    } else {
        svc.restart_at = Some(now + policy.backoff(svc.failures));
        svc.state = RemoteControlState::Connecting;
    }
}

fn apply_screen(svc: &mut Service, text: &str) {
    let screen = parse_screen(text);
    svc.state = screen.state;
    svc.capacity = screen.capacity;
    svc.url = screen.url;
    svc.console_tail = console_tail(text);
}

fn console_tail(text: &str) -> Vec<String> {
    let lines: Vec<String> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(|l| l.chars().take(CONSOLE_LINE_MAX_CHARS).collect())
        .collect();
    let skip = lines.len().saturating_sub(CONSOLE_TAIL_LINES);
    lines.into_iter().skip(skip).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONNECTED: &str = "·✔︎· Connected · Project\n    Capacity: 1/32 · New sessions will be created in the current directory\n    rendos-macbook-pro-local-hashed-be…\n\nContinue coding in the Claude mobile app or https://claude.ai/code?environment=env_01Ddma1n99wKzb5qMD6EhP6H\nOr ask Claude to work in this folder from your projects on claude.ai\nspace to show QR code";

    #[test]
    fn connected_screen_is_recognized() {
        assert_eq!(parse_screen(CONNECTED).state, RemoteControlState::Connected);
    }

    #[test]
    fn capacity_is_read_from_the_capacity_line() {
        assert_eq!(parse_screen(CONNECTED).capacity, Some((1, 32)));
        assert_eq!(parse_screen("Capacity: 12/32 ·").capacity, Some((12, 32)));
        assert_eq!(parse_screen("Capacity: lots").capacity, None);
    }

    #[test]
    fn url_is_extracted_without_trailing_punctuation() {
        assert_eq!(
            parse_screen(CONNECTED).url.as_deref(),
            Some("https://claude.ai/code?environment=env_01Ddma1n99wKzb5qMD6EhP6H")
        );
        let with_dot = "Open https://claude.ai/code/session_1.\nnext";
        assert_eq!(
            parse_screen(with_dot).url.as_deref(),
            Some("https://claude.ai/code/session_1")
        );
        assert_eq!(parse_screen("no link here").url, None);
    }

    #[test]
    fn connecting_screen_is_recognized() {
        let screen = parse_screen("Connecting to claude.ai…\n");
        assert_eq!(screen.state, RemoteControlState::Connecting);
    }

    #[test]
    fn disconnected_and_failed_screens_are_errors() {
        let disconnected = parse_screen("·✘· Disconnected · Project\n");
        assert!(matches!(disconnected.state, RemoteControlState::Error(_)));
        let failed = parse_screen("\nError: not logged in. Run /login first\n");
        assert_eq!(
            failed.state,
            RemoteControlState::Error("Error: not logged in. Run /login first".to_string())
        );
    }

    #[test]
    fn a_project_named_like_an_error_is_still_connected() {
        let screen = parse_screen("·✔︎· Connected · error-handler\n    Capacity: 0/32\n");
        assert_eq!(screen.state, RemoteControlState::Connected);
    }

    #[test]
    fn a_project_named_like_a_disconnect_is_still_connected() {
        let screen = parse_screen("·✔︎· Connected · disconnected-app\n    Capacity: 1/32\n");
        assert_eq!(screen.state, RemoteControlState::Connected);
    }

    #[test]
    fn the_latest_status_line_wins_over_an_older_one() {
        let recovered = parse_screen("·✘· Disconnected · P\nReconnecting…\n·✔︎· Connected · P\n");
        assert_eq!(recovered.state, RemoteControlState::Connected);
        let dropped = parse_screen("·✔︎· Connected · P\n·✘· Disconnected · P\n");
        assert_eq!(
            dropped.state,
            RemoteControlState::Error("·✘· Disconnected · P".to_string())
        );
    }

    #[test]
    fn windows_names_keep_only_characters_no_windows_shell_interprets() {
        assert_eq!(windows_safe_name("my app_v1.2-x"), "my app_v1.2-x");
        assert_eq!(windows_safe_name("a&b|c\"d'e$(f)`g%h"), "a_b_c_d_e__f__g_h");
    }

    #[cfg(windows)]
    #[test]
    fn windows_commands_quote_the_sanitized_name() {
        assert_eq!(
            default_command("a&b", true),
            "claude remote-control --name \"a_b\" --continue"
        );
    }

    #[test]
    fn unknown_text_is_running_never_a_guess() {
        let screen = parse_screen("welcome\nsomething new the CLI prints\n");
        assert_eq!(screen.state, RemoteControlState::Running);
        assert_eq!(parse_screen("").state, RemoteControlState::Running);
    }

    #[cfg(unix)]
    #[test]
    fn default_command_quotes_every_interpolated_value() {
        assert_eq!(
            default_command("RULO", false),
            "claude remote-control --name 'RULO'"
        );
        assert_eq!(
            default_command("RULO", true),
            "claude remote-control --name 'RULO' --continue"
        );
    }

    #[cfg(unix)]
    #[test]
    fn hostile_project_names_stay_one_literal_shell_word() {
        let name = "it's a $(touch pwned) `id` \"x\"; echo hi";
        let out = std::process::Command::new("sh")
            .arg("-c")
            .arg(format!("printf %s {}", sh_quote(name)))
            .current_dir(std::env::temp_dir())
            .output()
            .expect("run sh");
        assert_eq!(String::from_utf8_lossy(&out.stdout), name);
        assert!(!std::env::temp_dir().join("pwned").exists());
    }

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            use std::sync::atomic::{AtomicU32, Ordering};
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let dir = std::env::temp_dir().join(format!(
                "rulo-rc-{tag}-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn fast_policy(max_retries: u32) -> RestartPolicy {
        RestartPolicy {
            max_retries,
            base_backoff: Duration::from_secs(1),
            max_backoff: Duration::from_secs(4),
            stable_after: Duration::from_secs(3600),
        }
    }

    /// A manager whose service runs `script` instead of the real CLI, recording each
    /// launch's `resume` flag.
    fn manager_running(
        script: &str,
        store: Option<PathBuf>,
        policy: RestartPolicy,
    ) -> (RemoteControlManager, Arc<parking_lot::Mutex<Vec<bool>>>) {
        let launches = Arc::new(parking_lot::Mutex::new(Vec::new()));
        let log = Arc::clone(&launches);
        let script = script.to_string();
        let manager = RemoteControlManager::with_launcher(
            store,
            Arc::new(move |_, resume| {
                log.lock().push(resume);
                script.clone()
            }),
            policy,
        );
        (manager, launches)
    }

    fn wait_until(mut cond: impl FnMut() -> bool) -> bool {
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if cond() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        cond()
    }

    fn exited(manager: &RemoteControlManager) -> bool {
        manager.services[0]
            .pane
            .as_ref()
            .is_none_or(|p| !p.is_alive())
    }

    #[test]
    fn roots_roundtrip_and_bad_files_mean_nothing_enabled() {
        let dir = TempDir::new("store");
        let path = dir.0.join("remote_control.json");
        assert!(load_enabled_roots(&path).is_empty());
        std::fs::write(&path, "{ not json").unwrap();
        assert!(load_enabled_roots(&path).is_empty());
        save_enabled_roots(&path, &[PathBuf::from("/a"), PathBuf::from("/b c")]).unwrap();
        assert_eq!(
            load_enabled_roots(&path),
            vec![PathBuf::from("/a"), PathBuf::from("/b c")]
        );
        // An unwritable location is reported, never a panic.
        assert!(save_enabled_roots(&dir.0.join("remote_control.json/x/y"), &[]).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn toggle_enables_persists_and_disables() {
        let dir = TempDir::new("toggle");
        let store = dir.0.join("state").join("remote_control.json");
        let (mut m, launches) = manager_running("sleep 30", Some(store.clone()), fast_policy(1));
        let now = Instant::now();

        m.toggle(&dir.0, now);
        assert!(m.is_enabled(&dir.0));
        assert_eq!(
            *launches.lock(),
            vec![false],
            "a manual toggle starts fresh"
        );
        assert_eq!(load_enabled_roots(&store), vec![dir.0.clone()]);
        assert_eq!(m.views()[0].state, RemoteControlState::Connecting);

        m.toggle(&dir.0, now);
        assert!(!m.is_enabled(&dir.0));
        assert!(load_enabled_roots(&store).is_empty());
        assert!(m.views().is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn tick_reads_state_capacity_url_and_console_from_the_screen() {
        let dir = TempDir::new("screen");
        let script = "printf 'Connected · P\\nCapacity: 2/32 · x\\nhttps://claude.ai/code?environment=e1\\n'; sleep 30";
        let (mut m, _) = manager_running(script, None, fast_policy(1));
        m.enable(&dir.0, false, Instant::now());

        assert!(wait_until(|| {
            m.tick(Instant::now());
            m.views()[0].state == RemoteControlState::Connected
        }));
        let view = &m.views()[0];
        assert_eq!(view.capacity, Some((2, 32)));
        assert_eq!(
            view.url.as_deref(),
            Some("https://claude.ai/code?environment=e1")
        );
        assert!(view.console_tail.iter().any(|l| l.starts_with("Capacity:")));
        assert!(view.console_tail.len() <= CONSOLE_TAIL_LINES);
        assert_eq!(view.name, resolve_project_name(&dir.0));
    }

    #[cfg(unix)]
    #[test]
    fn disable_terminates_the_child_process() {
        let dir = TempDir::new("kill");
        let pid_file = dir.0.join("pid");
        let script = format!("echo $$ > '{}'; exec sleep 30", pid_file.display());
        let (mut m, _) = manager_running(&script, None, fast_policy(1));
        m.enable(&dir.0, false, Instant::now());

        assert!(wait_until(
            || std::fs::read_to_string(&pid_file).is_ok_and(|t| t.trim().parse::<i32>().is_ok())
        ));
        let pid: libc::pid_t = std::fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert_eq!(
            unsafe { libc::kill(pid, 0) },
            0,
            "service should be running"
        );

        m.disable(&dir.0);

        assert!(
            wait_until(|| unsafe { libc::kill(pid, 0) } != 0),
            "service process {pid} survived disable"
        );
    }

    #[cfg(unix)]
    #[test]
    fn unexpected_exit_restarts_with_continue_after_the_backoff() {
        let dir = TempDir::new("restart");
        let (mut m, launches) = manager_running("printf boom", None, fast_policy(3));
        let t0 = Instant::now();
        m.enable(&dir.0, false, t0);
        assert!(wait_until(|| exited(&m)));

        m.tick(t0);
        assert_eq!(launches.lock().len(), 1, "restart waits for the backoff");
        assert_eq!(m.views()[0].state, RemoteControlState::Connecting);
        assert!(m.is_transitioning());
        assert!(m.views()[0].console_tail.iter().any(|l| l == "boom"));

        m.tick(t0 + Duration::from_secs(1));
        assert_eq!(
            *launches.lock(),
            vec![false, true],
            "restart resumes the session"
        );
    }

    #[cfg(unix)]
    #[test]
    fn restarts_are_bounded_and_end_in_error() {
        let dir = TempDir::new("giveup");
        let (mut m, launches) = manager_running("printf boom", None, fast_policy(2));
        let mut now = Instant::now();
        m.enable(&dir.0, false, now);

        assert!(wait_until(|| {
            now += Duration::from_secs(10);
            m.tick(now);
            matches!(m.views()[0].state, RemoteControlState::Error(_))
        }));
        assert_eq!(*launches.lock(), vec![false, true, true]);
        assert_eq!(
            m.views()[0].state,
            RemoteControlState::Error("Stopped after 2 failed restarts".to_string())
        );
        assert!(!m.is_transitioning());
        // Giving up is final until the user toggles it again.
        m.tick(now + Duration::from_secs(3600));
        assert_eq!(launches.lock().len(), 3);
    }

    #[cfg(unix)]
    #[test]
    fn a_stable_run_resets_the_failure_count() {
        let dir = TempDir::new("stable");
        let policy = RestartPolicy {
            stable_after: Duration::ZERO,
            ..fast_policy(1)
        };
        let (mut m, launches) = manager_running("printf boom", None, policy);
        let mut now = Instant::now();
        m.enable(&dir.0, false, now);

        assert!(wait_until(|| {
            now += Duration::from_secs(10);
            m.tick(now);
            launches.lock().len() >= 4
        }));
        assert!(!matches!(m.views()[0].state, RemoteControlState::Error(_)));
    }

    #[cfg(unix)]
    #[test]
    fn restore_reenables_persisted_roots_with_continue() {
        let dir = TempDir::new("restore");
        let store = dir.0.join("remote_control.json");
        let project = dir.0.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let gone = dir.0.join("deleted-project");
        save_enabled_roots(&store, &[project.clone(), gone]).unwrap();
        let (mut m, launches) = manager_running("sleep 30", Some(store.clone()), fast_policy(1));

        m.restore(Instant::now());

        assert_eq!(*launches.lock(), vec![true]);
        assert!(m.is_enabled(&project));
        assert_eq!(m.views().len(), 1);
        assert_eq!(load_enabled_roots(&store), vec![project]);
    }
}
