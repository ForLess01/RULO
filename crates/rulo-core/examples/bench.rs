//! Measures the daemon under the loads that agents make. No real agent runs and no quota is spent:
//! a stand-in called `claude` draws what one draws while it works.
//!
//! ```sh
//! cargo run --release -p rulo-core --example bench
//! cargo run --release -p rulo-core --example bench -- idle keys      # only these
//! cargo run --release -p rulo-core --example bench -- soak 60        # an hour, for leaks
//! ```
//!
//! The daemon runs in a process of its own, with a home folder of its own, so that what is measured
//! is RULO and neither the agents nor the settings of whoever runs this.

#[cfg(not(unix))]
fn main() {
    eprintln!("this benchmark needs a Unix system");
}

#[cfg(unix)]
fn main() {
    let mut args = std::env::args();
    let name = args.next().unwrap_or_default();
    let args: Vec<String> = args.collect();
    if name.ends_with("/claude") {
        return bench::stand_in();
    }
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["--daemon", socket] => {
            let run = rulo_core::daemon::run_daemon_at(socket.as_ref(), None, false);
            if let Err(err) = run {
                eprintln!("{err}");
            }
        }
        ["soak", minutes] => bench::soak(minutes.parse().expect("minutes")),
        ref only => bench::all(only),
    }
}

#[cfg(unix)]
mod bench {
    use rulo_core::ipc::{
        ClientRequest, DaemonMessage, IPC_PROTOCOL_VERSION, WorkspaceView, write_frame,
    };
    use rulo_core::process::sample_pid_usage;
    use rulo_core::supervise::Supervise;
    use rulo_core::transport::IpcStream;
    use std::io::{Read, Write};
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Stdio};
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    use std::sync::{Arc, mpsc};
    use std::time::{Duration, Instant};

    const SIZE: (usize, usize) = (120, 36);

    /// Draws like an agent at work: a spinner ten times a second and a line of output now and then.
    pub fn stand_in() {
        let mut out = std::io::stdout();
        let _ = write!(out, "\x1b]7501;state=working:app=claude-code\x07");
        for tick in 0u64.. {
            if tick % 5 == 0 {
                let _ = write!(
                    out,
                    "\r\x1b[K⏺ Read(src/file_{tick}.rs) and changed 12 lines\r\n"
                );
            }
            let spinner = ['✻', '✶', '✽', '✢'][tick as usize % 4];
            let (secs, tokens) = (tick / 10, tick * 7);
            let line =
                format!("{spinner} Churning… ({secs}s · ↓ {tokens} tokens · esc to interrupt)");
            if write!(out, "\r\x1b[K{line}")
                .and_then(|()| out.flush())
                .is_err()
            {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// Everything a run needs, gone when it ends.
    struct Lab {
        dir: PathBuf,
        socket: PathBuf,
        daemon: Child,
    }

    impl Lab {
        fn new(name: &str) -> Self {
            // Short, because the path of a socket has a limit.
            let dir = PathBuf::from(format!("/tmp/rulo-bench-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("home")).expect("a folder");
            let own = std::env::current_exe().expect("this program");
            std::os::unix::fs::symlink(own, dir.join("claude")).expect("a stand-in");
            let socket = dir.join("s");
            let daemon = Self::start(&dir, &socket);
            Self {
                dir,
                socket,
                daemon,
            }
        }

        fn start(dir: &Path, socket: &Path) -> Child {
            let daemon = Command::new(std::env::current_exe().expect("this program"))
                .arg("--daemon")
                .arg(socket)
                .env("HOME", dir.join("home"))
                .env("XDG_CONFIG_HOME", dir.join("home/.config"))
                .env("SHELL", "/bin/sh")
                .current_dir(dir)
                .stdout(Stdio::null())
                .spawn()
                .expect("a daemon");
            let begun = Instant::now();
            while IpcStream::connect(socket).is_err() {
                assert!(begun.elapsed() < Duration::from_secs(10), "no daemon");
                std::thread::sleep(Duration::from_millis(5));
            }
            daemon
        }

        fn again(&mut self) {
            let _ = self.daemon.kill();
            let _ = self.daemon.wait();
            self.daemon = Self::start(&self.dir, &self.socket);
        }

        fn client(&self, remote: bool) -> Client {
            Client::new(&self.socket, &self.dir, remote)
        }

        fn cpu(&self) -> u64 {
            sample_pid_usage(self.daemon.id() as i32).cpu_time_ns
        }

        fn megabytes(&self) -> f64 {
            sample_pid_usage(self.daemon.id() as i32).rss_bytes as f64 / 1048576.0
        }

        /// What the daemon spends and sends in a while.
        fn watch(&self, clients: &[&Client], time: Duration) -> Load {
            let count = |c: &Client| (c.bytes.load(Relaxed), c.frames.load(Relaxed));
            let before: Vec<_> = clients.iter().map(|c| count(c)).collect();
            let (cpu, begun) = (self.cpu(), Instant::now());
            std::thread::sleep(time);
            let secs = begun.elapsed().as_secs_f64();
            let sent = clients.iter().zip(before).map(|(c, (bytes, frames))| {
                let now = count(c);
                let kb = (now.0 - bytes) as f64 / 1024.0 / secs;
                (kb, (now.1 - frames) as f64 / secs)
            });
            Load {
                cpu: (self.cpu() - cpu) as f64 / 1e7 / secs,
                megabytes: self.megabytes(),
                sent: sent.collect(),
            }
        }
    }

    impl Drop for Lab {
        fn drop(&mut self) {
            let _ = self.daemon.kill();
            let _ = self.daemon.wait();
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    struct Load {
        cpu: f64,
        megabytes: f64,
        /// Kilobytes and messages a second, for each client.
        sent: Vec<(f64, f64)>,
    }

    impl Load {
        fn print(&self, name: &str) {
            let sent: Vec<_> = self
                .sent
                .iter()
                .map(|(kb, n)| format!("{kb:.0} KB/s in {n:.1} msg/s"))
                .collect();
            println!(
                "| {name} | {:.2} % | {:.0} MB | {} |",
                self.cpu,
                self.megabytes,
                sent.join(", ")
            );
        }
    }

    struct Client {
        writer: IpcStream,
        bytes: Arc<AtomicU64>,
        frames: Arc<AtomicU64>,
        states: mpsc::Receiver<(Instant, WorkspaceView)>,
        /// Whether states are read at all; what nobody needs only costs time.
        wanted: Arc<AtomicU64>,
    }

    impl Client {
        fn new(socket: &Path, cwd: &Path, remote: bool) -> Self {
            let mut reader = IpcStream::connect(socket).expect("a connection");
            let mut writer = reader.try_clone().expect("a connection");
            let attach = ClientRequest::Attach {
                initial_cwd: cwd.to_owned(),
                protocol_version: IPC_PROTOCOL_VERSION,
                remote,
                resume: false,
                semantic_colors: true,
                knows_stalled: true,
                device: None,
            };
            write_frame(&mut writer, &attach).expect("an answer");
            let (sender, states) = mpsc::channel();
            let counters: [Arc<AtomicU64>; 3] = Default::default();
            let [bytes, frames, wanted] = counters.clone();
            wanted.store(1, Relaxed);
            std::thread::spawn(move || {
                let [bytes, frames, wanted] = counters;
                let mut length = [0u8; 4];
                while reader.read_exact(&mut length).is_ok() {
                    let mut payload = vec![0; u32::from_le_bytes(length) as usize];
                    if reader.read_exact(&mut payload).is_err() {
                        return;
                    }
                    let at = Instant::now();
                    bytes.fetch_add(payload.len() as u64 + 4, Relaxed);
                    frames.fetch_add(1, Relaxed);
                    if wanted.load(Relaxed) == 0 {
                        continue;
                    }
                    if let Ok(DaemonMessage::State(view)) = serde_json::from_slice(&payload)
                        && sender.send((at, view)).is_err()
                    {
                        return;
                    }
                }
            });
            Self {
                writer,
                bytes,
                frames,
                states,
                wanted,
            }
        }

        fn ask(&mut self, request: ClientRequest) {
            write_frame(&mut self.writer, &request).expect("a daemon that listens");
        }

        fn read_states(&self, on: bool) {
            self.wanted.store(u64::from(on), Relaxed);
            while self.states.try_recv().is_ok() {}
        }

        /// The first state that is as wanted, and when it came.
        fn until(&self, what: &str, wanted: impl Fn(&WorkspaceView) -> bool) -> Seen {
            let end = Instant::now() + Duration::from_secs(20);
            while let Some(left) = end.checked_duration_since(Instant::now()) {
                match self.states.recv_timeout(left) {
                    Ok((at, view)) if wanted(&view) => return Seen { at, view },
                    Ok(_) => {}
                    Err(_) => break,
                }
            }
            panic!("never saw {what}");
        }

        /// Opens a tab that runs `command`. Returns its pane.
        fn open(&mut self, dir: &Path, command: &str) -> String {
            let count = self.sessions();
            self.ask(ClientRequest::SpawnTab {
                cwd: Some(dir.to_owned()),
                agent: None,
                cols: SIZE.0,
                rows: SIZE.1,
                setup: None,
            });
            let seen = self.until("a new tab", |v| v.sessions.len() > count);
            let pane = seen
                .view
                .sessions
                .last()
                .expect("a session")
                .pane_id
                .clone();
            self.ask(ClientRequest::SendText {
                pane_id: pane.clone(),
                text: format!("{command}\r"),
            });
            pane
        }

        fn sessions(&mut self) -> usize {
            // Any answer of the daemon tells it.
            self.ask(ClientRequest::UseMySize);
            self.until("a state", |_| true).view.sessions.len()
        }
    }

    struct Seen {
        at: Instant,
        view: WorkspaceView,
    }

    fn agents(lab: &Lab, client: &mut Client, count: usize) {
        for _ in 0..count {
            client.open(&lab.dir, "./claude --work");
        }
        client.until("agents at work", |v| {
            let works = |s: &&rulo_core::SessionView| {
                s.agent == rulo_agents::AgentKind::Claude
                    && s.status == rulo_agents::AgentStatus::Working
            };
            v.sessions.iter().filter(works).count() == count
        });
    }

    fn percentile(times: &mut [f64], part: f64) -> f64 {
        times.sort_by(f64::total_cmp);
        times[((times.len() - 1) as f64 * part).round() as usize]
    }

    fn settle() {
        std::thread::sleep(Duration::from_secs(3));
    }

    pub fn all(only: &[&str]) {
        let wanted = |name: &str| only.is_empty() || only.contains(&name);
        if cfg!(debug_assertions) {
            println!("Not optimized: run it with --release for numbers that mean something.\n");
        }
        println!("| Load | CPU of one core | Memory | Sent to each client |");
        println!("| --- | ---: | ---: | --- |");
        if wanted("idle") {
            let lab = Lab::new("idle");
            let client = lab.client(false);
            settle();
            client.read_states(false);
            lab.watch(&[&client], Duration::from_secs(8))
                .print("One idle shell");
        }
        for count in [5, 10] {
            if wanted("agents") {
                let lab = Lab::new("agents");
                let mut client = lab.client(false);
                agents(&lab, &mut client, count);
                settle();
                client.read_states(false);
                let load = lab.watch(&[&client], Duration::from_secs(6));
                load.print(&format!("{count} agents at work"));
            }
        }
        if wanted("mirror") {
            let lab = Lab::new("mirror");
            let mut client = lab.client(false);
            agents(&lab, &mut client, 5);
            let phone = lab.client(true);
            settle();
            client.read_states(false);
            phone.read_states(false);
            let load = lab.watch(&[&client, &phone], Duration::from_secs(6));
            load.print("5 agents, window and phone");
        }
        if wanted("hidden") {
            let lab = Lab::new("hidden");
            let mut client = lab.client(false);
            client.open(&lab.dir, "yes 'warning: unused variable'");
            settle();
            client.read_states(false);
            let time = Duration::from_secs(5);
            lab.watch(&[&client], time)
                .print("A build floods the screen");
            client.ask(ClientRequest::Supervise(Supervise::Hidden { hidden: true }));
            std::thread::sleep(Duration::from_secs(1));
            lab.watch(&[&client], time)
                .print("The same, in a window nobody sees");
        }
        if wanted("restore") {
            restore();
        }
        if wanted("history") {
            history();
        }
        if wanted("keys") {
            keys("A key, nothing else going on", None);
            keys(
                "A key, while a build floods another pane",
                Some("yes 'warning: unused variable'"),
            );
        }
    }

    fn restore() {
        let mut lab = Lab::new("restore");
        let mut client = lab.client(false);
        for _ in client.sessions()..20 {
            client.open(&lab.dir, "true");
        }
        // It writes them once they stop changing.
        let saved = lab.socket.with_extension("sessions.json");
        let end = Instant::now() + Duration::from_secs(20);
        let count = || {
            let text = std::fs::read(&saved).unwrap_or_default();
            let saved: serde_json::Value = serde_json::from_slice(&text).unwrap_or_default();
            saved["sessions"].as_array().map_or(0, Vec::len)
        };
        while count() < 20 {
            assert!(Instant::now() < end, "only {} sessions were saved", count());
            std::thread::sleep(Duration::from_millis(200));
        }
        drop(client);
        let begun = Instant::now();
        lab.again();
        let client = lab.client(false);
        let seen = client.until("20 sessions", |v| v.sessions.len() == 20);
        let ready = (seen.at - begun).as_secs_f64() * 1000.0;
        settle();
        client.read_states(false);
        let load = lab.watch(&[&client], Duration::from_secs(6));
        load.print(&format!("20 idle sessions, back after {ready:.0} ms"));
    }

    fn history() {
        let lab = Lab::new("history");
        let mut client = lab.client(false);
        let before = lab.megabytes();
        let begun = Instant::now();
        let long = "error[E0308]: mismatched types in a line as long as the ones of a build";
        let pane = client.open(
            &lab.dir,
            &format!("awk 'BEGIN {{ for (i = 1; i <= 100000; i++) print i, \"{long}\"; print \"all-\" \"done\" }}'"),
        );
        let text = |v: &WorkspaceView, pane: &str| -> String {
            let cells = v
                .visible_panes
                .get(pane)
                .map(|p| p.cells.iter().map(|c| c.0));
            cells.map(Iterator::collect).unwrap_or_default()
        };
        let seen = client.until("the end", |v| text(v, &pane).contains("all-done"));
        let took = (seen.at - begun).as_secs_f64() * 1000.0;
        let grown = lab.megabytes() - before;
        let mut times = Vec::new();
        for step in 1..=60 {
            let sent = Instant::now();
            client.ask(ClientRequest::ScrollLines {
                pane_id: pane.clone(),
                delta: 40,
                col: 0,
                row: 0,
                mods: Default::default(),
            });
            let seen = client.until("a scroll", |v| {
                let shown = v.visible_panes.get(&pane);
                shown.is_some_and(|p| p.display_offset == step * 40)
            });
            times.push((seen.at - sent).as_secs_f64() * 1000.0);
        }
        println!(
            "\n100 000 lines read in {took:.0} ms, {grown:.0} MB more. A page of scroll: median {:.1} ms, p95 {:.1} ms",
            percentile(&mut times, 0.5),
            percentile(&mut times, 0.95)
        );
    }

    /// From a key until its letter is in a state that a client got.
    fn keys(name: &str, beside: Option<&str>) {
        let lab = Lab::new("keys");
        let mut client = lab.client(false);
        let pane = client.open(
            &lab.dir,
            "stty -icanon echo; printf 'ready\\n'; cat > /dev/null",
        );
        if let Some(command) = beside {
            client.ask(ClientRequest::SplitFocused {
                direction: rulo_core::SplitDirection::Horizontal,
                agent: None,
                cols: SIZE.0 / 2,
                rows: SIZE.1,
            });
            let split = client.until("a split", |v| v.sessions.len() == 3);
            let other = split
                .view
                .sessions
                .last()
                .expect("a session")
                .pane_id
                .clone();
            client.ask(ClientRequest::SendText {
                pane_id: other,
                text: format!("{command}\r"),
            });
        }
        std::thread::sleep(Duration::from_millis(1500));
        client.read_states(true);
        let mut times = Vec::new();
        for at in 0..120 {
            let letter = char::from(b'a' + (at % 26) as u8);
            let key = |client: &mut Client, bytes: Vec<u8>| {
                client.ask(ClientRequest::WriteBytes {
                    pane_id: pane.clone(),
                    bytes,
                });
            };
            if at % 40 == 0 {
                key(&mut client, b"\n".to_vec());
                std::thread::sleep(Duration::from_millis(50));
                client.read_states(true);
            }
            let sent = Instant::now();
            key(&mut client, vec![letter as u8]);
            let seen = client.until("the key", |v| {
                v.visible_panes.get(&pane).is_some_and(|p| {
                    let cursor = p.cursor_row * p.cols + p.cursor_col;
                    p.cursor_col == at % 40 + 1 && p.cells[cursor - 1].0 == letter
                })
            });
            times.push((seen.at - sent).as_secs_f64() * 1000.0);
            std::thread::sleep(Duration::from_millis(23));
        }
        println!(
            "\n{name}: median {:.1} ms, p95 {:.1} ms, worst {:.1} ms",
            percentile(&mut times, 0.5),
            percentile(&mut times, 0.95),
            percentile(&mut times, 1.0)
        );
    }

    /// Five agents for a long time: memory that keeps growing is a leak.
    pub fn soak(minutes: u64) {
        let lab = Lab::new("soak");
        let mut client = lab.client(false);
        agents(&lab, &mut client, 5);
        client.read_states(false);
        settle();
        println!("| Minute | CPU of one core | Memory | Sent to each client |");
        println!("| --- | ---: | ---: | --- |");
        for minute in 1..=minutes {
            let load = lab.watch(&[&client], Duration::from_secs(60));
            load.print(&minute.to_string());
        }
    }
}
