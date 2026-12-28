//! The processes that the sessions of RULO started, what each one is, and the ones that stayed
//! behind when their session closed.
//!
//! `ps` gives the whole table in one call on every Unix. A process is known by its pid and the
//! moment it started, because the system uses pids again.

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Growth is judged against the smallest size seen in this time.
const GROWTH_WINDOW: Duration = Duration::from_secs(30 * 60);
const GROWTH_FACTOR: u64 = 3;
const GROWTH_FLOOR: u64 = 1024 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub pid: i32,
    pub parent: i32,
    pub rss_bytes: u64,
    /// Lately, as `ps` averages it.
    pub cpu_percent: u32,
    pub started: String,
    pub command: String,
}

/// Every process of the computer; empty where `ps` is missing.
pub fn read_table() -> Vec<Row> {
    let output = Command::new("ps")
        .args(["-axww", "-o", "pid=,ppid=,rss=,pcpu=,lstart=,command="])
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    output.map_or_else(
        |_| Vec::new(),
        |o| parse_table(&String::from_utf8_lossy(&o.stdout)),
    )
}

fn parse_table(text: &str) -> Vec<Row> {
    text.lines().filter_map(parse_row).collect()
}

/// `77567 98725 267312 3.5 Thu Dec 25 10:00:00 2026 claude --resume x`
fn parse_row(line: &str) -> Option<Row> {
    let mut rest = line;
    let mut word = || {
        rest = rest.trim_start();
        let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        let (word, after) = rest.split_at(end);
        rest = after;
        (!word.is_empty()).then_some(word)
    };
    let pid = word()?.parse().ok()?;
    let parent = word()?.parse().ok()?;
    let rss_kib: u64 = word()?.parse().ok()?;
    let cpu_percent = word()?.parse::<f32>().ok()?.round() as u32;
    let started = (0..5)
        .map(|_| word())
        .collect::<Option<Vec<_>>>()?
        .join(" ");
    Some(Row {
        pid,
        parent,
        rss_bytes: rss_kib * 1024,
        cpu_percent,
        started,
        command: rest.trim().to_owned(),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProcessKind {
    Shell,
    Agent,
    Mcp,
    Server,
    Build,
    Helper,
    Other,
}

impl ProcessKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Shell => "Shell",
            Self::Agent => "Agent",
            Self::Mcp => "MCP server",
            Self::Server => "Development server",
            Self::Build => "Build or tests",
            Self::Helper => "Helper",
            Self::Other => "Process",
        }
    }
}

/// The program of a command line, past the interpreter that runs it: `vite` for
/// `node /app/node_modules/.bin/vite --port 3000`.
pub fn program_name(command: &str) -> String {
    let mut words = command.split_whitespace();
    let base = |w: &str| {
        w.trim_start_matches('-')
            .rsplit('/')
            .next()
            .unwrap_or(w)
            .to_owned()
    };
    let first = base(words.next().unwrap_or_default());
    let runs_scripts = [
        "node", "bun", "deno", "python", "python3", "ruby", "uv", "uvx", "npx",
    ];
    let interpreter = runs_scripts.contains(&first.to_ascii_lowercase().as_str())
        || first.starts_with("Python")
        || first.starts_with("python3.");
    if interpreter
        && let Some(script) =
            words.find(|w| !w.starts_with('-') && !matches!(*w, "run" | "tool" | "exec"))
    {
        let name = base(script);
        // `dist/index.js` says nothing; its package does.
        let folder = script.rsplit('/').find(|p| {
            !matches!(
                *p,
                "dist" | "src" | "bin" | ".bin" | "build" | "lib" | "out"
            ) && !p.starts_with("index.")
                && !p.starts_with("main.")
                && !p.starts_with("server.")
                && !p.starts_with("cli.")
        });
        return folder.map_or(name, str::to_owned);
    }
    first
}

pub fn classify(command: &str) -> ProcessKind {
    let lower = command.to_ascii_lowercase();
    let name = program_name(command).to_ascii_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| lower.contains(w));
    let is = |names: &[&str]| names.contains(&name.as_str());
    if is(&["zsh", "bash", "sh", "fish", "nu", "login"]) {
        return ProcessKind::Shell;
    }
    // `codex mcp-server` is a server; `claude fix the mcp page` is an agent with a task.
    let serves = lower
        .split_whitespace()
        .skip_while(|w| !w.ends_with(&name))
        .nth(1)
        .is_some_and(|w| w.starts_with("mcp"));
    if is(&["claude", "codex", "opencode", "gemini", "agy"]) && !serves {
        return ProcessKind::Agent;
    }
    if name.contains("mcp")
        || has(&[
            " mcp ",
            " mcp-",
            "-mcp",
            "_mcp",
            "/mcp",
            "modelcontextprotocol",
        ])
        || lower.ends_with(" mcp")
    {
        return ProcessKind::Mcp;
    }
    if crate::process::is_background_infra_process(command) || is(&["direnv", "less", "git"]) {
        return ProcessKind::Helper;
    }
    if is(&[
        "vite",
        "next",
        "next-server",
        "nodemon",
        "webpack-dev-server",
        "uvicorn",
        "gunicorn",
        "flask",
        "rails",
        "puma",
        "hugo",
        "jekyll",
        "caddy",
        "http-server",
        "serve",
        "live-server",
    ]) || has(&[
        "run dev",
        "npm start",
        " runserver",
        "http.server",
        "next dev",
        "astro dev",
        "webpack serve",
        "ng serve",
        " --watch",
        "cargo watch",
        "air ",
        "wrangler dev",
    ]) {
        return ProcessKind::Server;
    }
    if is(&[
        "cargo",
        "rustc",
        "cc",
        "clang",
        "clang++",
        "gcc",
        "ld",
        "make",
        "ninja",
        "cmake",
        "go",
        "gradle",
        "mvn",
        "javac",
        "xcodebuild",
        "swift",
        "swiftc",
        "tsc",
        "jest",
        "vitest",
        "pytest",
        "playwright",
        "esbuild",
        "docker-compose",
    ]) || has(&[" test", " build"])
    {
        return ProcessKind::Build;
    }
    ProcessKind::Other
}

/// Services that other programs or sessions use too, or that are meant to outlive a session.
pub fn is_shared_service(command: &str) -> bool {
    let name = program_name(command).to_ascii_lowercase();
    // Some name themselves for `ps`, such as `postgres: checkpointer`.
    let name = name.trim_end_matches(':');
    let lower = command.to_ascii_lowercase();
    let words = || lower.split_whitespace();
    // A program, and not the folder of a project called like one.
    let runs =
        |name: &str| words().any(|w| w.trim_end_matches(':').rsplit('/').next() == Some(name));
    // Nor do the paths among its arguments say what it is.
    let said: Vec<&str> = words().filter(|w| !w.contains('/')).collect();
    let said = said.join(" ");
    [
        "tmux",
        "screen",
        "zellij",
        "ssh-agent",
        "gpg-agent",
        "scdaemon",
        "keyboxd",
        "dirmngr",
        "watchman",
        "gitstatusd",
        "postgres",
        "mysqld",
        "redis-server",
        "mongod",
        "ollama",
        "dockerd",
        "docker",
        "colima",
        "limactl",
        "containerd",
        "bazel",
        "rulo",
        "buildkitd",
        "sccache",
        "nix-daemon",
        "supervisord",
        "pm2",
        "caffeinate",
    ]
    .contains(&name)
        && runs(name)
        || [
            "fsmonitor--daemon",
            "app-server",
            "remote-control",
            "gradledaemon",
            "--daemon",
            "god daemon",
        ]
        .iter()
        .any(|word| said.contains(word))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessInfo {
    pub pid: i32,
    pub started: String,
    pub kind: ProcessKind,
    pub name: String,
    pub command: String,
    pub rss_bytes: u64,
    pub cpu_percent: u32,
    /// How deep it is under the shell of the session.
    pub depth: u16,
    /// Ports it listens on, when they were asked for.
    #[serde(default)]
    pub ports: Vec<u16>,
    /// It takes several times the memory it had, and a lot of it.
    #[serde(default)]
    pub growing: bool,
    /// Used by more than this session, so RULO does not offer to close it.
    #[serde(default)]
    pub shared: bool,
}

impl ProcessInfo {
    pub fn may_close(&self) -> bool {
        !self.shared && !matches!(self.kind, ProcessKind::Shell | ProcessKind::Agent)
    }
}

/// A process that runs on without the session that started it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeftBehind {
    pub process: ProcessInfo,
    pub project: String,
    /// The session is still open, but the process no longer belongs to it.
    pub session_open: bool,
}

/// One MCP server that runs more than once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Repeated {
    pub name: String,
    pub copies: u32,
    pub rss_bytes: u64,
    /// Some session runs more than one copy.
    pub same_session: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Pressure {
    #[default]
    Normal,
    High,
    Critical,
}

/// The shell of a pane and the project it belongs to.
#[derive(Debug, Clone)]
pub struct Root {
    pub pane_id: String,
    pub project: String,
    pub pid: i32,
}

type Identity = (i32, String);

struct Origin {
    pane_id: String,
    project: String,
}

/// Remembers which session started each process.
#[derive(Default)]
pub struct Ledger {
    known: HashMap<Identity, Origin>,
    sizes: HashMap<Identity, VecDeque<(Instant, u64)>>,
    /// Processes of each pane, parents first.
    pub panes: HashMap<String, Vec<ProcessInfo>>,
    pub left_behind: Vec<LeftBehind>,
}

impl Ledger {
    pub fn observe(&mut self, table: &[Row], roots: &[Root], now: Instant) {
        let by_pid: HashMap<i32, &Row> = table.iter().map(|r| (r.pid, r)).collect();
        let mut children: HashMap<i32, Vec<&Row>> = HashMap::new();
        for row in table {
            children.entry(row.parent).or_default().push(row);
        }
        self.sizes
            .retain(|(pid, started), _| by_pid.get(pid).is_some_and(|r| r.started == *started));
        self.known
            .retain(|(pid, started), _| by_pid.get(pid).is_some_and(|r| r.started == *started));

        let mut attached = HashSet::new();
        self.panes.clear();
        for root in roots {
            let (mut found, mut queue) = (Vec::new(), vec![(root.pid, 0)]);
            while let Some((pid, depth)) = queue.pop() {
                let Some(row) = by_pid.get(&pid).filter(|_| attached.insert(pid)) else {
                    continue;
                };
                let id = (row.pid, row.started.clone());
                self.known.entry(id).or_insert_with(|| Origin {
                    pane_id: root.pane_id.clone(),
                    project: root.project.clone(),
                });
                found.push(self.describe(row, depth, now));
                let below = children.get(&pid).into_iter().flatten();
                queue.extend(below.map(|c| (c.pid, depth + 1)));
            }
            self.panes.insert(root.pane_id.clone(), found);
        }

        let gone: Vec<&Row> = table
            .iter()
            .filter(|r| !attached.contains(&r.pid))
            .filter(|r| self.known.contains_key(&(r.pid, r.started.clone())))
            .filter(|r| !is_shared_service(&r.command) && !r.command.ends_with("<defunct>"))
            .collect();
        self.left_behind = gone
            .into_iter()
            .map(|row| {
                let process = self.describe(row, 0, now);
                let origin = &self.known[&(row.pid, row.started.clone())];
                LeftBehind {
                    process,
                    project: origin.project.clone(),
                    session_open: roots.iter().any(|r| r.pane_id == origin.pane_id),
                }
            })
            .collect();
    }

    fn describe(&mut self, row: &Row, depth: u16, now: Instant) -> ProcessInfo {
        let sizes = self
            .sizes
            .entry((row.pid, row.started.clone()))
            .or_default();
        while sizes
            .front()
            .is_some_and(|(at, _)| now.duration_since(*at) > GROWTH_WINDOW)
        {
            sizes.pop_front();
        }
        let smallest = sizes.iter().map(|(_, size)| *size).min();
        // One sample per minute is enough.
        if sizes
            .back()
            .is_none_or(|(at, _)| now.duration_since(*at) >= Duration::from_secs(60))
        {
            sizes.push_back((now, row.rss_bytes));
        }
        ProcessInfo {
            pid: row.pid,
            started: row.started.clone(),
            kind: classify(&row.command),
            name: program_name(&row.command),
            command: row.command.chars().take(600).collect(),
            rss_bytes: row.rss_bytes,
            cpu_percent: row.cpu_percent,
            depth,
            ports: Vec::new(),
            growing: row.rss_bytes >= GROWTH_FLOOR
                && smallest.is_some_and(|s| row.rss_bytes >= s.saturating_mul(GROWTH_FACTOR)),
            shared: is_shared_service(&row.command),
        }
    }

    pub fn repeated_servers(&self) -> Vec<Repeated> {
        let mut found: HashMap<&str, (Repeated, HashSet<&str>)> = HashMap::new();
        for (pane, processes) in &self.panes {
            for (at, p) in processes.iter().enumerate() {
                // `npm exec x` starts the server `x`: one copy, not two.
                let starts_another = processes
                    .get(at + 1)
                    .is_some_and(|next| next.depth == p.depth + 1 && next.kind == ProcessKind::Mcp);
                if p.kind != ProcessKind::Mcp || starts_another {
                    continue;
                }
                let (repeated, panes) = found.entry(&p.name).or_insert_with(|| {
                    let none = Repeated {
                        name: p.name.clone(),
                        copies: 0,
                        rss_bytes: 0,
                        same_session: false,
                    };
                    (none, HashSet::new())
                });
                repeated.copies += 1;
                repeated.rss_bytes += p.rss_bytes;
                repeated.same_session |= !panes.insert(pane);
            }
        }
        let mut repeated: Vec<_> = found
            .into_values()
            .map(|(r, _)| r)
            .filter(|r| r.copies > 1)
            .collect();
        repeated.sort_by(|a, b| b.rss_bytes.cmp(&a.rss_bytes).then(a.name.cmp(&b.name)));
        repeated
    }

    /// The process `pid` if RULO may close it: it came from one of its sessions, it is still the
    /// same one, and nothing else uses it.
    pub fn closable(&self, pid: i32, started: &str) -> Result<&ProcessInfo, &'static str> {
        let above_an_agent = self.panes.values().any(|all| {
            let at = all.iter().position(|p| p.pid == pid);
            at.is_some_and(|at| {
                let below = all[at + 1..].iter();
                { below }
                    .take_while(|p| p.depth > all[at].depth)
                    .any(|p| p.kind == ProcessKind::Agent)
            })
        });
        let all = self.panes.values().flatten();
        let all = all.chain(self.left_behind.iter().map(|l| &l.process));
        let found = { all }.find(|p| p.pid == pid && p.started == started);
        match found {
            None => Err("It already ended"),
            Some(p) if p.may_close() && above_an_agent => Err("An agent runs inside it"),
            Some(p) if p.may_close() => Ok(p),
            Some(p) if p.shared => Err("Other programs may be using it"),
            Some(_) => Err("Close its session instead"),
        }
    }
}

/// Ends a process and what it started, politely first, except for agents and services that others
/// may use, and what those started. Every signal goes only to a process that is still the one it was. Blocks for up to three seconds.
#[cfg(unix)]
pub fn close(pid: i32, started: &str) -> Result<usize, String> {
    let family = |table: &[Row]| -> Vec<Identity> {
        let mut found: Vec<Identity> = Vec::new();
        let same = table.iter().find(|r| r.pid == pid && r.started == started);
        let mut queue: Vec<&Row> = same.into_iter().collect();
        while let Some(row) = queue.pop() {
            if found.iter().any(|(known, _)| *known == row.pid) {
                continue;
            }
            found.push((row.pid, row.started.clone()));
            queue.extend(table.iter().filter(|r| {
                r.parent == row.pid
                    && !is_shared_service(&r.command)
                    && classify(&r.command) != ProcessKind::Agent
            }));
        }
        found
    };
    let targets = family(&read_table());
    if targets.is_empty() {
        return Err("It already ended".into());
    }
    let signal = |alive: &[Identity], signal: libc::c_int| {
        for (pid, _) in alive.iter().filter(|(pid, _)| *pid > 1) {
            // SAFETY: plain signal delivery to a process that was just identified.
            unsafe { libc::kill(*pid, signal) };
        }
    };
    signal(&targets, libc::SIGTERM);
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        std::thread::sleep(Duration::from_millis(150));
        let table = read_table();
        let alive: Vec<Identity> = targets
            .iter()
            .filter(|(pid, started)| {
                let same = |r: &&Row| r.pid == *pid && r.started == *started;
                table
                    .iter()
                    .find(same)
                    .is_some_and(|r| !r.command.ends_with("<defunct>"))
            })
            .cloned()
            .collect();
        if alive.is_empty() {
            return Ok(targets.len());
        }
        if Instant::now() >= deadline {
            signal(&alive, libc::SIGKILL);
            return Ok(targets.len());
        }
    }
}

#[cfg(not(unix))]
pub fn close(_pid: i32, _started: &str) -> Result<usize, String> {
    Err("Not available on this system".into())
}

/// Ports each of `pids` listens on.
pub fn listening_ports(pids: &[i32]) -> HashMap<i32, Vec<u16>> {
    if pids.is_empty() {
        return HashMap::new();
    }
    let list: Vec<String> = pids.iter().map(i32::to_string).collect();
    let output = Command::new("lsof")
        .args([
            "-nP",
            "-a",
            "-iTCP",
            "-sTCP:LISTEN",
            "-Fpn",
            "-p",
            &list.join(","),
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    output.map_or_else(
        |_| HashMap::new(),
        |o| parse_ports(&String::from_utf8_lossy(&o.stdout)),
    )
}

/// `p123`, then one `n127.0.0.1:3000` for each socket.
fn parse_ports(text: &str) -> HashMap<i32, Vec<u16>> {
    let (mut ports, mut pid): (HashMap<i32, Vec<u16>>, i32) = (HashMap::new(), 0);
    for line in text.lines() {
        if let Some(found) = line.strip_prefix('p') {
            pid = found.parse().unwrap_or(0);
        } else if let Some(port) = line
            .strip_prefix('n')
            .and_then(|n| n.rsplit(':').next()?.parse().ok())
        {
            let known = ports.entry(pid).or_default();
            if !known.contains(&port) {
                known.push(port);
            }
        }
    }
    ports
}

pub fn memory_pressure() -> Pressure {
    #[cfg(target_os = "macos")]
    {
        let (mut level, mut size) = (0i32, std::mem::size_of::<i32>());
        // SAFETY: `level` is as large as `size` says.
        let failed = unsafe {
            libc::sysctlbyname(
                c"kern.memorystatus_vm_pressure_level".as_ptr(),
                (&raw mut level).cast(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        return match (failed, level) {
            (0, 2) => Pressure::High,
            (0, 4) => Pressure::Critical,
            _ => Pressure::Normal,
        };
    }
    #[cfg(not(target_os = "macos"))]
    {
        let info = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
        let kib = |key: &str| {
            let line = info.lines().find(|l| l.starts_with(key))?;
            line.split_whitespace().nth(1)?.parse::<u64>().ok()
        };
        match (kib("MemAvailable:"), kib("MemTotal:")) {
            (Some(free), Some(all)) if free * 100 < all * 4 => Pressure::Critical,
            (Some(free), Some(all)) if free * 100 < all * 10 => Pressure::High,
            _ => Pressure::Normal,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: &str = "Thu Dec 25 10:00:00 2026";

    fn row(pid: i32, parent: i32, mib: u64, command: &str) -> Row {
        Row {
            pid,
            parent,
            rss_bytes: mib * 1024 * 1024,
            cpu_percent: 1,
            started: DAY.into(),
            command: command.into(),
        }
    }

    fn root(pane: &str, pid: i32) -> Root {
        Root {
            pane_id: pane.into(),
            project: "api".into(),
            pid,
        }
    }

    #[test]
    fn a_line_of_ps_is_read_with_its_whole_command() {
        let line = "  501     1   2048  12.6 Thu Dec 25 10:00:00 2026 node  server.js --port 3000";
        let found = parse_row(line).unwrap();
        assert_eq!(
            (found.pid, found.parent, found.rss_bytes),
            (501, 1, 2048 * 1024)
        );
        assert_eq!(found.cpu_percent, 13);
        assert_eq!(
            (&*found.started, &*found.command),
            (DAY, "node  server.js --port 3000")
        );
        assert!(parse_row("garbage").is_none());
        #[cfg(unix)]
        {
            let me = std::process::id() as i32;
            assert!(read_table().iter().any(|r| r.pid == me), "ps works here");
        }
    }

    #[test]
    fn every_process_is_named_for_what_it_does() {
        use ProcessKind::*;
        for (command, kind, name) in [
            ("-zsh", Shell, "zsh"),
            ("claude --resume x", Agent, "claude"),
            ("/opt/homebrew/bin/engram mcp --tools=agent", Mcp, "engram"),
            (
                "node /u/.npm/_npx/d6/node_modules/.bin/context7-mcp",
                Mcp,
                "context7-mcp",
            ),
            ("node /w/node_modules/.bin/vite --port 3000", Server, "vite"),
            ("npm run dev", Server, "npm"),
            ("cargo test -p api", Build, "cargo"),
            ("node /w/viewer/dist/index.js", Other, "viewer"),
            ("gitstatusd -s", Helper, "gitstatusd"),
        ] {
            assert_eq!(
                (classify(command), &*program_name(command)),
                (kind, name),
                "{command}"
            );
        }
        for shared in [
            "tmux: server",
            "ssh-agent -l",
            "redis-server *:6379",
            "postgres: checkpointer ",
            "codex app-server daemon",
        ] {
            assert!(is_shared_service(shared), "{shared}");
        }
        // The folder of a project says nothing about what runs in it.
        for own in [
            "node /w/node_modules/.bin/vite",
            "/w/app-server/node_modules/.bin/vite --root /w/app-server",
            "node /w/docker/dist/index.js",
            "node /w/redis-server/server.js",
            "python3 /w/remote-control/main.py",
        ] {
            assert!(!is_shared_service(own), "{own}");
        }
        for shared in [
            "node /opt/homebrew/bin/codex app-server",
            "git fsmonitor--daemon run --detach",
            "PM2 v5.3.0: God Daemon (/Users/x/.pm2)",
            "/usr/bin/java -cp /g/lib/gradle.jar org.gradle.launcher.daemon.bootstrap.GradleDaemon 8.5",
            "/Applications/RULO.app/Contents/MacOS/rulo --daemon",
            "node /opt/homebrew/bin/pm2 logs",
        ] {
            assert!(is_shared_service(shared), "{shared}");
        }
    }

    #[test]
    fn a_process_that_outlives_its_session_is_left_behind() {
        let (mut ledger, now) = (Ledger::default(), Instant::now());
        let open = [
            row(10, 1, 5, "-zsh"),
            row(11, 10, 200, "claude"),
            row(12, 11, 80, "node /w/node_modules/.bin/vite"),
            row(13, 11, 5, "tmux: server"),
            row(14, 11, 9, "npm run watch"),
            row(99, 1, 9, "somebody else's vite"),
        ];
        ledger.observe(&open, &[root("p", 10)], now);
        let kinds: Vec<_> = ledger.panes["p"].iter().map(|p| (p.pid, p.depth)).collect();
        assert_eq!(kinds, [(10, 0), (11, 1), (14, 2), (13, 2), (12, 2)]);
        assert!(ledger.left_behind.is_empty());
        assert!(ledger.closable(12, DAY).is_ok());
        assert_eq!(ledger.closable(11, DAY), Err("Close its session instead"));
        assert_eq!(
            ledger.closable(99, DAY),
            Err("It already ended"),
            "not from RULO"
        );

        // The agent ends; the session stays open.
        let mut after = vec![
            open[0].clone(),
            row(12, 1, 80, "node /w/node_modules/.bin/vite"),
        ];
        after.push(row(13, 1, 5, "tmux: server"));
        // Its pid was given to something else.
        after.push(Row {
            started: "Thu Dec 25 11:00:00 2026".into(),
            ..row(14, 1, 9, "vim")
        });
        ledger.observe(&after, &[root("p", 10)], now);
        let left: Vec<_> = ledger
            .left_behind
            .iter()
            .map(|l| (l.process.pid, l.session_open))
            .collect();
        assert_eq!(left, [(12, true)]);
        ledger.observe(&after[1..], &[], now);
        assert!(!ledger.left_behind[0].session_open);
        assert_eq!(ledger.left_behind[0].project, "api");
        assert!(ledger.closable(12, DAY).is_ok());
        assert_eq!(ledger.closable(12, "another day"), Err("It already ended"));
        ledger.observe(&[], &[], now);
        assert!(
            ledger.left_behind.is_empty() && ledger.known.is_empty() && ledger.sizes.is_empty()
        );
    }

    #[test]
    fn repeated_servers_and_growth_are_noticed() {
        let (mut ledger, now) = (Ledger::default(), Instant::now());
        let table = |server: u64| {
            [
                row(10, 1, 5, "-zsh"),
                row(11, 10, 200, "claude"),
                row(12, 11, 7, "npm exec context7-mcp"),
                row(13, 12, 40, "node /x/.bin/context7-mcp"),
                row(14, 11, server, "node /w/node_modules/.bin/vite"),
                row(20, 1, 5, "-zsh"),
                row(21, 20, 200, "claude"),
                row(23, 21, 40, "node /x/.bin/context7-mcp"),
                row(24, 21, 9, "engram mcp"),
            ]
        };
        let roots = [root("a", 10), root("b", 20)];
        ledger.observe(&table(300), &roots, now);
        let repeated = ledger.repeated_servers();
        assert_eq!(repeated.len(), 1, "{repeated:?}");
        assert_eq!(
            (&*repeated[0].name, repeated[0].copies),
            ("context7-mcp", 2)
        );
        assert!(!repeated[0].same_session);
        let growing = |ledger: &Ledger| ledger.panes["a"].iter().any(|p| p.growing);
        assert!(!growing(&ledger));
        ledger.observe(&table(1500), &roots, now + Duration::from_secs(600));
        assert!(growing(&ledger));
        // It stayed at that size: that is what it needs.
        ledger.observe(&table(1500), &roots, now + GROWTH_WINDOW * 2);
        ledger.observe(
            &table(1500),
            &roots,
            now + GROWTH_WINDOW * 2 + Duration::from_secs(90),
        );
        assert!(!growing(&ledger));
    }

    #[test]
    fn ports_are_read_by_process() {
        let ports = parse_ports("p12\nf3\nn127.0.0.1:3000\nn[::1]:3000\nn*:8080\np13\nn*:5173\n");
        assert_eq!(ports[&12], [3000, 8080]);
        assert_eq!(ports[&13], [5173]);
    }

    #[test]
    fn an_agent_is_told_from_a_server_with_its_name() {
        for agent in [
            "claude fix the mcp server",
            "claude --mcp-config x.json",
            "node /opt/homebrew/bin/codex",
        ] {
            assert_eq!(classify(agent), ProcessKind::Agent, "{agent}");
        }
        for server in [
            "claude mcp serve",
            "node /opt/homebrew/bin/codex mcp-server",
        ] {
            assert_eq!(classify(server), ProcessKind::Mcp, "{server}");
        }
        let mut ledger = Ledger::default();
        let table = [
            row(10, 1, 5, "-zsh"),
            row(11, 10, 9, "npm exec @anthropic-ai/claude-code"),
            row(12, 11, 200, "claude"),
            row(13, 12, 80, "node /w/node_modules/.bin/vite"),
        ];
        ledger.observe(&table, &[root("p", 10)], Instant::now());
        assert_eq!(ledger.closable(11, DAY), Err("An agent runs inside it"));
        assert!(ledger.closable(13, DAY).is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn closing_spares_the_services_that_others_may_use() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("rulo-spare-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // Use a script interpreter recognized by `program_name` instead of symlinking `/bin/sleep`,
        // because multicall coreutils (e.g. uutils on Ubuntu) reject unknown `argv[0]` names.
        let body = "#!/usr/bin/env python3\nimport sys, time\ntime.sleep(float(sys.argv[1]))\n";
        for name in ["redis-server", "vite"] {
            let path = dir.join(name);
            std::fs::write(&path, body).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let script = "./redis-server 61 & ./vite 61 & wait";
        let mut parent = Command::new("sh")
            .args(["-c", script])
            .current_dir(&dir)
            .spawn()
            .unwrap();
        let find = |name: &str| {
            let table = read_table().into_iter();
            let mut ours = table.filter(|r| r.parent == parent.id() as i32);
            ours.find(|r| r.command.contains(name))
        };
        let begun = Instant::now();
        while find("redis-server").is_none() || find("vite").is_none() {
            assert!(begun.elapsed() < Duration::from_secs(10));
            std::thread::sleep(Duration::from_millis(50));
        }
        let (redis, vite) = (find("redis-server").unwrap(), find("vite").unwrap());
        let table = read_table();
        let own = table.iter().find(|r| r.pid == parent.id() as i32).unwrap();
        assert_eq!(close(own.pid, &own.started), Ok(2));
        parent.wait().unwrap();
        let alive = |row: &Row| {
            let table = read_table();
            table
                .iter()
                .any(|r| r.pid == row.pid && r.started == row.started)
        };
        assert!(!alive(&vite));
        assert!(alive(&redis), "a shared service was ended");
        close(redis.pid, &redis.started).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn closing_ends_the_whole_family_and_nothing_else() {
        use std::os::unix::process::CommandExt;
        let spawn = |script: &str| {
            let mut command = Command::new("sh");
            command
                .args(["-c", script])
                .process_group(0)
                .spawn()
                .unwrap()
        };
        // It ignores the polite request.
        let mut family = spawn("trap '' TERM; sleep 61 & while :; do sleep 0.2; done");
        let mut other = spawn("sleep 62 & wait");
        std::thread::sleep(Duration::from_millis(300));
        let started = |pid: u32| {
            let table = read_table();
            table
                .into_iter()
                .find(|r| r.pid == pid as i32)
                .unwrap()
                .started
        };
        let when = started(family.id());
        assert!(close(family.id() as i32, "another day").is_err());
        assert!(family.try_wait().unwrap().is_none());
        assert!(close(family.id() as i32, &when).unwrap() >= 2);
        family.wait().unwrap();
        assert!(other.try_wait().unwrap().is_none());
        close(other.id() as i32, &started(other.id())).unwrap();
        other.wait().unwrap();
    }
}
