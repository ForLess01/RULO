use crate::ipc::{
    ClientRequest, DaemonMessage, IPC_PROTOCOL_VERSION, default_socket_path, default_state_dir,
    read_frame, write_frame,
};
use crate::transport::IpcStream;
use parking_lot::Mutex;
use std::ffi::OsString;
use std::fs::{self, OpenOptions};
#[cfg(unix)]
use std::os::unix::process::CommandExt;
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

pub struct DaemonClient {
    writer: Arc<Mutex<IpcStream>>,
    /// Set when the connection is ended on purpose (client dropped, daemon announced
    /// `ShutdownEmpty`), so the rx thread stops instead of reconnecting.
    closed: Arc<AtomicBool>,
    /// Daemon protocol version seen in a state frame when it differs from ours (0 = none).
    mismatched_daemon_protocol: Arc<AtomicU32>,
    /// Incremented each time the rx thread re-attaches on a fresh connection.
    generation: Arc<AtomicU64>,
}

/// Protocol version 0 means "unknown" and is accepted; anything else must match exactly.
pub fn check_protocol_version(daemon_version: u32) -> Result<(), String> {
    if daemon_version != 0 && daemon_version != IPC_PROTOCOL_VERSION {
        return Err(format!(
            "RULO daemon speaks IPC protocol v{daemon_version} but this client speaks v{IPC_PROTOCOL_VERSION}; \
             restart the daemon (quit RULO and run `pkill -f 'rulo --daemon'`) so both sides run the same version"
        ));
    }
    Ok(())
}

/// How long the rx thread keeps retrying to re-attach to a running daemon after the
/// connection drops (the daemon disconnects clients whose socket writes time out).
const REATTACH_WINDOW: Duration = Duration::from_secs(10);

/// Who attaches: the desktop window, or a terminal that may name the device it runs for.
#[derive(Debug, Clone, Default)]
struct Identity {
    remote: bool,
    device: Option<String>,
}

fn attach(
    stream: &mut IpcStream,
    initial_cwd: &Path,
    identity: &Identity,
    resume: bool,
) -> std::io::Result<()> {
    write_frame(
        stream,
        &ClientRequest::Attach {
            initial_cwd: initial_cwd.to_path_buf(),
            protocol_version: IPC_PROTOCOL_VERSION,
            remote: identity.remote,
            resume,
            semantic_colors: true,
            knows_stalled: true,
            device: identity.device.clone(),
        },
    )
}

/// Re-attaches to an already running daemon. Never spawns one: if the daemon is gone
/// on purpose, reviving an empty daemon from a background thread would be wrong.
fn reattach(
    socket_path: &Path,
    initial_cwd: &Path,
    identity: &Identity,
    closed: &AtomicBool,
) -> Option<IpcStream> {
    let deadline = Instant::now() + REATTACH_WINDOW;
    let mut backoff = Duration::from_millis(50);
    while !closed.load(Ordering::Acquire) && Instant::now() < deadline {
        if let Ok(mut stream) = IpcStream::connect(socket_path)
            && {
                let _ = stream.set_write_timeout(Some(Duration::from_millis(250)));
                attach(&mut stream, initial_cwd, identity, true).is_ok()
            }
        {
            return Some(stream);
        }
        thread::sleep(backoff);
        backoff = (backoff * 2).min(Duration::from_secs(1));
    }
    None
}

impl DaemonClient {
    pub fn connect_or_spawn(
        initial_cwd: PathBuf,
        on_message: Arc<dyn Fn(DaemonMessage) + Send + Sync>,
    ) -> Result<Self, String> {
        let sock = default_socket_path();
        Self::connect_or_spawn_at(&sock, initial_cwd, true, Identity::default(), on_message)
    }

    /// Connects as a terminal client (`rulo mirror`), spawning the daemon if none runs.
    pub fn connect_or_spawn_remote(
        initial_cwd: PathBuf,
        device: String,
        on_message: Arc<dyn Fn(DaemonMessage) + Send + Sync>,
    ) -> Result<Self, String> {
        let sock = default_socket_path();
        let identity = Identity {
            remote: true,
            device: Some(device),
        };
        Self::connect_or_spawn_at(&sock, initial_cwd, true, identity, on_message)
    }

    pub fn connect_at(
        socket_path: &Path,
        initial_cwd: PathBuf,
        on_message: Arc<dyn Fn(DaemonMessage) + Send + Sync>,
    ) -> Result<Self, String> {
        Self::connect_or_spawn_at(
            socket_path,
            initial_cwd,
            false,
            Identity::default(),
            on_message,
        )
    }

    /// Connects as a terminal client to the daemon at `socket_path` without spawning one.
    pub fn connect_remote_at(
        socket_path: &Path,
        initial_cwd: PathBuf,
        device: Option<String>,
        on_message: Arc<dyn Fn(DaemonMessage) + Send + Sync>,
    ) -> Result<Self, String> {
        let identity = Identity {
            remote: true,
            device,
        };
        Self::connect_or_spawn_at(socket_path, initial_cwd, false, identity, on_message)
    }

    fn connect_or_spawn_at(
        socket_path: &Path,
        initial_cwd: PathBuf,
        allow_spawn: bool,
        identity: Identity,
        on_message: Arc<dyn Fn(DaemonMessage) + Send + Sync>,
    ) -> Result<Self, String> {
        let stream = match IpcStream::connect(socket_path) {
            Ok(s) => s,
            Err(_) if allow_spawn => {
                spawn_detached_daemon()?;
                let deadline = Instant::now() + Duration::from_secs(4);
                loop {
                    match IpcStream::connect(socket_path) {
                        Ok(s) => break s,
                        Err(_) if Instant::now() < deadline => {
                            thread::sleep(Duration::from_millis(35));
                        }
                        Err(e) => {
                            return Err(format!(
                                "timed out connecting to RULO daemon at {:?}: {e}",
                                socket_path
                            ));
                        }
                    }
                }
            }
            Err(e) => {
                return Err(format!(
                    "failed to connect to RULO daemon at {:?}: {e}",
                    socket_path
                ));
            }
        };

        let _ = stream.set_write_timeout(Some(Duration::from_millis(250)));
        let mut reader = stream
            .try_clone()
            .map_err(|e| format!("failed to clone daemon stream: {e}"))?;
        let writer = Arc::new(Mutex::new(stream));

        attach(&mut writer.lock(), &initial_cwd, &identity, false)
            .map_err(|e| format!("failed to attach to daemon: {e}"))?;

        let closed = Arc::new(AtomicBool::new(false));
        let generation = Arc::new(AtomicU64::new(0));
        let mismatched_daemon_protocol = Arc::new(AtomicU32::new(0));
        {
            let generation = Arc::clone(&generation);
            let mismatched = Arc::clone(&mismatched_daemon_protocol);
            let writer = Arc::clone(&writer);
            let closed = Arc::clone(&closed);
            let socket_path = socket_path.to_path_buf();
            thread::Builder::new()
                .name("rulo-daemon-client-rx".to_string())
                .spawn(move || {
                    let mut last_reattach: Option<Instant> = None;
                    loop {
                        match read_frame::<_, DaemonMessage>(&mut reader) {
                            Ok(mut msg) => {
                                if matches!(
                                    msg,
                                    DaemonMessage::ShutdownEmpty | DaemonMessage::Disconnected
                                ) {
                                    closed.store(true, Ordering::Release);
                                }
                                if let DaemonMessage::State(view) = &mut msg {
                                    let dropped = view.drop_inconsistent_panes();
                                    if dropped > 0 {
                                        tracing::warn!(
                                            "dropped {dropped} inconsistent pane snapshot(s) from daemon"
                                        );
                                    }
                                    if let Err(err) = check_protocol_version(view.protocol_version)
                                    {
                                        tracing::error!("{err}");
                                        mismatched.store(view.protocol_version, Ordering::Release);
                                        // Reconnecting would only hit the same mismatch.
                                        closed.store(true, Ordering::Release);
                                    }
                                }
                                (on_message)(msg)
                            }
                            Err(_) => {
                                if closed.load(Ordering::Acquire) {
                                    break;
                                }
                                // A daemon that accepts and immediately drops us must not
                                // turn this into a busy reconnect loop.
                                if let Some(prev) = last_reattach {
                                    let min_gap = Duration::from_secs(1);
                                    if let Some(rest) = min_gap.checked_sub(prev.elapsed()) {
                                        thread::sleep(rest);
                                    }
                                }
                                tracing::warn!("lost connection to RULO daemon; re-attaching");
                                let Some(stream) = reattach(&socket_path, &initial_cwd, &identity, &closed)
                                else {
                                    tracing::error!("could not re-attach to RULO daemon");
                                    break;
                                };
                                last_reattach = Some(Instant::now());
                                let Ok(new_reader) = stream.try_clone() else {
                                    break;
                                };
                                reader = new_reader;
                                *writer.lock() = stream;
                                generation.fetch_add(1, Ordering::AcqRel);
                                // The client may have been dropped while we were re-attaching.
                                if closed.load(Ordering::Acquire) {
                                    let _ = writer.lock().shutdown();
                                    break;
                                }
                            }
                        }
                    }
                })
                .map_err(|e| format!("failed to spawn client rx thread: {e}"))?;
        }

        Ok(Self {
            writer,
            closed,
            mismatched_daemon_protocol,
            generation,
        })
    }

    /// `Some(error)` once the daemon has reported an IPC protocol version this client cannot
    /// speak (stale daemon after an upgrade, or a refused attach). The UI should show it
    /// instead of an empty window.
    pub fn protocol_error(&self) -> Option<String> {
        match self.mismatched_daemon_protocol.load(Ordering::Acquire) {
            0 => None,
            v => check_protocol_version(v).err(),
        }
    }

    /// How many times the connection was transparently re-established. Anything the
    /// daemon keeps per connection (such as requested pane sizes) must be sent again
    /// when this changes.
    pub fn connection_generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    pub fn send(&self, req: ClientRequest) {
        let mut w = self.writer.lock();
        if let Err(err) = write_frame(&mut *w, &req) {
            tracing::warn!("failed to send request to daemon: {}", err);
        }
    }
}

impl Drop for DaemonClient {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::Release);
        let _ = self.writer.lock().shutdown();
    }
}

fn spawn_detached_daemon() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| format!("failed to resolve exe: {e}"))?;
    let state_dir = default_state_dir();
    let _ = fs::create_dir_all(&state_dir);
    let log_path = state_dir.join("daemon.log");

    let stdout_file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
        .ok();
    let stderr_file = stdout_file.as_ref().and_then(|f| f.try_clone().ok());

    let mut cmd = Command::new(exe);
    for (var, value) in ssh_session_env(|var| std::env::var_os(var), launchd_ssh_auth_sock) {
        match value {
            Some(value) => cmd.env(var, value),
            None => cmd.env_remove(var),
        };
    }
    let stripped_vars = crate::env_sanitize::inherited_env_removals_current();
    if !stripped_vars.is_empty() {
        tracing::info!(
            vars = ?stripped_vars,
            "stripping env vars of the launching process from detached RULO daemon"
        );
        for var in stripped_vars {
            cmd.env_remove(var);
        }
    }
    cmd.arg("--daemon")
        .stdin(Stdio::null())
        .stdout(stdout_file.map(Stdio::from).unwrap_or_else(Stdio::null))
        .stderr(stderr_file.map(Stdio::from).unwrap_or_else(Stdio::null));

    // Detach daemon from GUI process group so closing or quitting the GUI NEVER kills live PTYs.
    #[cfg(unix)]
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    #[cfg(windows)]
    {
        // DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW
        const DETACH_FLAGS: u32 = 0x0000_0008 | 0x0000_0200 | 0x0800_0000;
        cmd.creation_flags(DETACH_FLAGS);
    }

    cmd.spawn()
        .map_err(|e| format!("failed to spawn detached RULO daemon: {e}"))?;
    Ok(())
}

/// Environment changes for a daemon spawned from inside an SSH session (`rulo mirror` from a
/// phone). The daemon outlives that session and every shell it spawns later, including tabs
/// opened from the Mac, inherits its environment: drop the session's variables and point
/// `SSH_AUTH_SOCK` at the local agent instead of a forwarded socket that dies with SSH.
/// `None` removes the variable. Outside SSH nothing changes.
fn ssh_session_env(
    get: impl Fn(&str) -> Option<OsString>,
    local_agent: impl FnOnce() -> Option<OsString>,
) -> Vec<(&'static str, Option<OsString>)> {
    const SESSION_VARS: [&str; 3] = ["SSH_CONNECTION", "SSH_CLIENT", "SSH_TTY"];
    if !SESSION_VARS.iter().any(|var| get(var).is_some()) {
        return Vec::new();
    }
    let mut changes: Vec<_> = SESSION_VARS.iter().map(|&var| (var, None)).collect();
    changes.push(("SSH_AUTH_SOCK", local_agent()));
    changes
}

/// The SSH agent socket launchd gives GUI apps on macOS.
fn launchd_ssh_auth_sock() -> Option<OsString> {
    #[cfg(target_os = "macos")]
    {
        let out = Command::new("launchctl")
            .args(["getenv", "SSH_AUTH_SOCK"])
            .stderr(Stdio::null())
            .output()
            .ok()?;
        let path = String::from_utf8(out.stdout).ok()?;
        let path = path.trim();
        (!path.is_empty()).then(|| OsString::from(path))
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::daemon::run_daemon_at;
    use std::ffi::OsString;
    use std::sync::mpsc;

    fn env_of(vars: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> {
        let vars: Vec<(String, String)> = vars
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        move |key| {
            vars.iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| OsString::from(v))
        }
    }

    #[test]
    fn daemon_spawned_outside_ssh_keeps_its_environment() {
        let env = env_of(&[(
            "SSH_AUTH_SOCK",
            "/private/tmp/com.apple.launchd.x/Listeners",
        )]);
        let changes = ssh_session_env(env, || panic!("no lookup outside SSH"));
        assert!(changes.is_empty());
    }

    #[test]
    fn daemon_spawned_from_ssh_drops_the_session_and_uses_the_local_agent() {
        let env = env_of(&[
            ("SSH_CONNECTION", "100.64.0.2 51000 100.64.0.1 22"),
            ("SSH_CLIENT", "100.64.0.2 51000 22"),
            ("SSH_TTY", "/dev/ttys004"),
            ("SSH_AUTH_SOCK", "/tmp/ssh-abc/agent.123"),
        ]);
        let changes = ssh_session_env(env, || {
            Some(OsString::from("/private/tmp/com.apple.launchd.x/Listeners"))
        });
        assert_eq!(
            changes,
            vec![
                ("SSH_CONNECTION", None),
                ("SSH_CLIENT", None),
                ("SSH_TTY", None),
                (
                    "SSH_AUTH_SOCK",
                    Some(OsString::from("/private/tmp/com.apple.launchd.x/Listeners"))
                ),
            ]
        );
    }

    #[test]
    fn daemon_spawned_from_ssh_without_a_local_agent_drops_the_forwarded_one() {
        let env = env_of(&[
            ("SSH_TTY", "/dev/ttys004"),
            ("SSH_AUTH_SOCK", "/tmp/ssh-abc/agent.123"),
        ]);
        let changes = ssh_session_env(env, || None);
        assert_eq!(changes.last(), Some(&("SSH_AUTH_SOCK", None)));
    }

    #[test]
    fn protocol_check_accepts_zero_and_exact_and_rejects_others() {
        assert!(check_protocol_version(0).is_ok());
        assert!(check_protocol_version(IPC_PROTOCOL_VERSION).is_ok());
        let err = check_protocol_version(IPC_PROTOCOL_VERSION + 1).unwrap_err();
        assert!(err.contains("protocol"), "{err}");
    }

    #[cfg(unix)]
    #[test]
    fn client_reports_protocol_error_and_stops_reconnecting_on_mismatched_daemon() {
        use std::os::unix::net::UnixListener;

        let sock =
            std::env::temp_dir().join(format!("rulo-proto-client-{}.sock", std::process::id()));
        let _ = fs::remove_file(&sock);
        let listener = UnixListener::bind(&sock).unwrap();
        let (tx, rx) = mpsc::channel();
        let client = DaemonClient::connect_at(
            &sock,
            std::env::temp_dir(),
            Arc::new(move |msg| {
                let _ = tx.send(msg);
            }),
        )
        .expect("connects");
        assert!(client.protocol_error().is_none());

        let (mut conn, _) = listener.accept().unwrap();
        let _: ClientRequest = read_frame(&mut conn).unwrap();
        let view = crate::ipc::WorkspaceView {
            protocol_version: IPC_PROTOCOL_VERSION + 1,
            ..Default::default()
        };
        write_frame(&mut conn, &DaemonMessage::State(view)).unwrap();
        rx.recv_timeout(Duration::from_secs(3))
            .expect("state delivered");
        assert!(client.protocol_error().is_some());

        // The client must not try to re-attach after the connection ends.
        conn.shutdown(std::net::Shutdown::Both).unwrap();
        listener.set_nonblocking(true).unwrap();
        thread::sleep(Duration::from_millis(1500));
        assert!(
            listener.accept().is_err(),
            "client reconnected despite mismatch"
        );

        drop(client);
        let _ = fs::remove_file(&sock);
    }

    #[cfg(unix)]
    #[test]
    fn client_reattaches_after_daemon_drops_the_connection() {
        use std::os::unix::net::UnixListener;

        let sock =
            std::env::temp_dir().join(format!("rulo-reconnect-test-{}.sock", std::process::id()));
        let _ = fs::remove_file(&sock);
        let listener = UnixListener::bind(&sock).unwrap();

        let (tx, rx) = mpsc::channel();
        let client = DaemonClient::connect_at(
            &sock,
            std::env::temp_dir(),
            Arc::new(move |msg| {
                let _ = tx.send(msg);
            }),
        )
        .expect("connects");

        let (mut first, _) = listener.accept().unwrap();
        let attach: ClientRequest = read_frame(&mut first).unwrap();
        assert!(matches!(
            attach,
            ClientRequest::Attach { resume: false, .. }
        ));
        assert_eq!(client.connection_generation(), 0);
        // Daemon gives up on this client (e.g. write timeout) and closes the socket.
        first.shutdown(std::net::Shutdown::Both).unwrap();

        let (accepted_tx, accepted_rx) = mpsc::channel();
        thread::spawn(move || {
            let _ = accepted_tx.send(listener.accept().map(|(s, _)| s));
        });
        let mut second = accepted_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("client should reconnect")
            .unwrap();
        let attach: ClientRequest = read_frame(&mut second).unwrap();
        // A transparent re-attach must not take the pane sizes from whoever is typing.
        assert!(matches!(attach, ClientRequest::Attach { resume: true, .. }));

        write_frame(&mut second, &DaemonMessage::Dismiss("pane-1".to_string())).unwrap();
        match rx
            .recv_timeout(Duration::from_secs(3))
            .expect("message after reconnect")
        {
            DaemonMessage::Dismiss(id) => assert_eq!(id, "pane-1"),
            _ => panic!("unexpected message"),
        }
        // Callers that keep per-connection state (sent pane sizes) can see the re-attach.
        assert_eq!(client.connection_generation(), 1);

        drop(client);
        let _ = fs::remove_file(&sock);
    }

    /// Discards frames already queued, so the next wait only sees frames sent afterwards.
    fn drain(rx: &mpsc::Receiver<DaemonMessage>) {
        while rx.try_recv().is_ok() {}
    }

    /// The next state frame that carries a snapshot of `pane_id`.
    fn next_pane_cols(rx: &mpsc::Receiver<DaemonMessage>, pane_id: &str) -> usize {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match rx.recv_timeout(left) {
                Ok(DaemonMessage::State(v)) => {
                    if let Some(s) = v.visible_panes.get(pane_id) {
                        return s.cols;
                    }
                }
                Ok(_) => continue,
                Err(_) => panic!("no state frame for pane {pane_id}"),
            }
        }
    }

    /// Waits until a state frame shows `pane_id` at `cols` columns.
    fn wait_for_pane_cols(rx: &mpsc::Receiver<DaemonMessage>, pane_id: &str, cols: usize) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match rx.recv_timeout(left) {
                Ok(DaemonMessage::State(v))
                    if v.visible_panes.get(pane_id).map(|s| s.cols) == Some(cols) =>
                {
                    return;
                }
                Ok(_) => continue,
                Err(_) => panic!("pane {pane_id} never reached {cols} columns"),
            }
        }
    }

    fn connect_with_channel(
        sock: &Path,
        remote: bool,
    ) -> (DaemonClient, mpsc::Receiver<DaemonMessage>) {
        let (tx, rx) = mpsc::channel();
        let on_msg: Arc<dyn Fn(DaemonMessage) + Send + Sync> = Arc::new(move |msg| {
            let _ = tx.send(msg);
        });
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let res = if remote {
                DaemonClient::connect_remote_at(
                    sock,
                    std::env::temp_dir(),
                    Some("Moshi · 100.64.0.3".into()),
                    Arc::clone(&on_msg),
                )
            } else {
                DaemonClient::connect_at(sock, std::env::temp_dir(), Arc::clone(&on_msg))
            };
            match res {
                Ok(c) => return (c, rx),
                Err(e) if Instant::now() >= deadline => panic!("client connects: {e}"),
                Err(_) => thread::sleep(Duration::from_millis(20)),
            }
        }
    }

    #[test]
    fn what_a_program_copies_reaches_only_the_mirror_in_use() {
        let sock = std::env::temp_dir().join(format!("rulo-copy-test-{}.sock", std::process::id()));
        let _ = fs::remove_file(&sock);
        let sock_srv = sock.clone();
        thread::spawn(move || {
            let _ = run_daemon_at(&sock_srv, None, false);
        });
        let (gui, gui_rx) = connect_with_channel(&sock, false);
        let (phone, phone_rx) = connect_with_channel(&sock, true);
        let pane_id = loop {
            if let DaemonMessage::State(v) = phone_rx.recv_timeout(Duration::from_secs(3)).unwrap()
            {
                break v.tabs[0].focused_pane.clone();
            }
        };
        let copy = |client: &DaemonClient, encoded: &str| {
            client.send(ClientRequest::SubmitText {
                pane_id: pane_id.clone(),
                text: format!("printf '\\033]52;c;{encoded}\\a'"),
            });
        };
        let copied = |rx: &mpsc::Receiver<DaemonMessage>, wait: Duration| {
            let deadline = Instant::now() + wait;
            loop {
                match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                    Ok(DaemonMessage::Selection { text }) => return Some(text),
                    Ok(_) => continue,
                    Err(_) => return None,
                }
            }
        };
        copy(&phone, "aG9sYQ==");
        assert_eq!(
            copied(&phone_rx, Duration::from_secs(8)).as_deref(),
            Some("hola")
        );
        assert_eq!(copied(&gui_rx, Duration::from_millis(200)), None);

        // The user went back to the desktop: the phone's clipboard stays as it is.
        copy(&gui, "Y2hhdQ==");
        assert_eq!(copied(&phone_rx, Duration::from_millis(1500)), None);

        gui.send(ClientRequest::ClosePane { pane_id });
        thread::sleep(Duration::from_millis(120));
        let _ = fs::remove_file(&sock);
    }

    #[test]
    fn the_desktop_sees_each_mirror_and_can_disconnect_it() {
        let sock = std::env::temp_dir().join(format!("rulo-cut-test-{}.sock", std::process::id()));
        let _ = fs::remove_file(&sock);
        let sock_srv = sock.clone();
        thread::spawn(move || {
            let _ = run_daemon_at(&sock_srv, None, false);
        });
        let (gui, gui_rx) = connect_with_channel(&sock, false);
        let state = |rx: &mpsc::Receiver<DaemonMessage>, mirrors: usize| loop {
            if let DaemonMessage::State(v) = rx.recv_timeout(Duration::from_secs(5)).unwrap()
                && v.mirrors.len() == mirrors
            {
                break v;
            }
        };
        state(&gui_rx, 0);
        let (phone, phone_rx) = connect_with_channel(&sock, true);
        let view = state(&gui_rx, 1);
        let mirror = &view.mirrors[0];
        assert_eq!(mirror.name, "Moshi · 100.64.0.3");
        assert!(mirror.sizes_panes, "it arrived last");
        assert!(mirror.since > 1_700_000_000);

        gui.send(ClientRequest::DisconnectMirror { id: mirror.id });
        assert_eq!(state(&gui_rx, 0).mirror_clients, 0);
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if matches!(
                phone_rx.recv_timeout(left).unwrap(),
                DaemonMessage::Disconnected
            ) {
                break;
            }
        }
        // It stays out instead of coming back by itself.
        thread::sleep(Duration::from_millis(1300));
        assert_eq!(phone.connection_generation(), 0);

        let pane_id = view.tabs[0].focused_pane.clone();
        gui.send(ClientRequest::ClosePane { pane_id });
        thread::sleep(Duration::from_millis(120));
        let _ = fs::remove_file(&sock);
    }

    #[test]
    fn latest_active_client_imposes_its_pane_size() {
        let tmp = std::env::temp_dir();
        let sock = tmp.join(format!("rulo-size-test-{}.sock", std::process::id()));
        let _ = fs::remove_file(&sock);
        let sock_srv = sock.clone();
        thread::spawn(move || {
            let _ = run_daemon_at(&sock_srv, None, false);
        });

        // Pick a size different from the initial 120 columns, so the first frame
        // cannot satisfy the wait before the daemon processes the resize.
        let (gui, gui_rx) = connect_with_channel(&sock, false);
        let pane = loop {
            match gui_rx
                .recv_timeout(Duration::from_secs(3))
                .expect("gui state")
            {
                DaemonMessage::State(v) => break v.tabs[0].focused_pane.clone(),
                _ => continue,
            }
        };
        gui.send(ClientRequest::ResizePane {
            pane_id: pane.clone(),
            cols: 118,
            rows: 40,
        });
        wait_for_pane_cols(&gui_rx, &pane, 118);

        // The phone attaches last: its size wins.
        let (phone, phone_rx) = connect_with_channel(&sock, true);
        phone.send(ClientRequest::ResizePane {
            pane_id: pane.clone(),
            cols: 50,
            rows: 20,
        });
        wait_for_pane_cols(&phone_rx, &pane, 50);

        // A GUI layout change while the phone owns the sizes is remembered, not applied.
        // The Selection reply proves the daemon handled the resize (same connection, in
        // order); a fresh client's full first frame then shows the size actually in force.
        gui.send(ClientRequest::ResizePane {
            pane_id: pane.clone(),
            cols: 130,
            rows: 40,
        });
        gui.send(ClientRequest::ExtractSelection {
            pane_id: pane.clone(),
            start: (0, 0),
            end: (0, 0),
        });
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match gui_rx.recv_timeout(left).expect("selection reply") {
                DaemonMessage::Selection { .. } => break,
                _ => continue,
            }
        }
        let (probe, probe_rx) = connect_with_channel(&sock, true);
        assert_eq!(next_pane_cols(&probe_rx, &pane), 50);
        drop(probe);

        // ...until the user types on the Mac: the GUI's latest size comes back.
        drain(&phone_rx);
        gui.send(ClientRequest::SendText {
            pane_id: pane.clone(),
            text: String::new(),
        });
        wait_for_pane_cols(&phone_rx, &pane, 130);

        // Taking the size without typing: what "Use this size" does.
        phone.send(ClientRequest::UseMySize);
        wait_for_pane_cols(&gui_rx, &pane, 50);
        gui.send(ClientRequest::UseMySize);
        wait_for_pane_cols(&phone_rx, &pane, 130);

        // Typing on the phone again flips it back to the phone's size.
        drain(&gui_rx);
        phone.send(ClientRequest::SendText {
            pane_id: pane.clone(),
            text: String::new(),
        });
        wait_for_pane_cols(&gui_rx, &pane, 50);

        // The phone disconnects: the GUI gets its size back without doing anything.
        drain(&gui_rx);
        drop(phone);
        wait_for_pane_cols(&gui_rx, &pane, 130);

        gui.send(ClientRequest::ClosePane { pane_id: pane });
        thread::sleep(Duration::from_millis(120));
        let _ = fs::remove_file(&sock);
    }

    #[test]
    fn daemon_persists_live_sessions_across_client_disconnect_and_reconnect() {
        let tmp = std::env::temp_dir();
        let sock = tmp.join(format!("rulo-daemon-test-{}.sock", std::process::id()));
        let _ = fs::remove_file(&sock);

        let sock_srv = sock.clone();
        thread::spawn(move || {
            let _ = run_daemon_at(&sock_srv, None, false);
        });

        // Wait for listener
        let deadline = Instant::now() + Duration::from_secs(3);
        while !sock.exists() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
        }

        // 1. First client attaches and spawns a second tab. The socket file appears at
        // bind(), slightly before listen(), so retry until the daemon accepts.
        let (tx1, rx1) = mpsc::channel();
        let on_msg1: Arc<dyn Fn(DaemonMessage) + Send + Sync> = Arc::new(move |msg| {
            let _ = tx1.send(msg);
        });
        let connect_deadline = Instant::now() + Duration::from_secs(3);
        let client1 = loop {
            match DaemonClient::connect_at(&sock, tmp.clone(), Arc::clone(&on_msg1)) {
                Ok(c) => break c,
                Err(e) if Instant::now() >= connect_deadline => panic!("client1 connects: {e}"),
                Err(_) => thread::sleep(Duration::from_millis(20)),
            }
        };

        // Receive initial state (1 tab)
        let first_state = loop {
            match rx1.recv_timeout(Duration::from_secs(3)).expect("state1") {
                DaemonMessage::State(v) => break v,
                _ => continue,
            }
        };
        assert_eq!(first_state.tabs.len(), 1);
        let original_pane_id = first_state.tabs[0].focused_pane.clone();

        client1.send(ClientRequest::SpawnTab {
            cwd: Some(tmp.clone()),
            agent: None,
            cols: 80,
            rows: 24,
            setup: None,
        });

        // Wait until 2 tabs are live
        loop {
            match rx1.recv_timeout(Duration::from_secs(3)).expect("state2") {
                DaemonMessage::State(v) if v.tabs.len() == 2 => break,
                _ => continue,
            }
        }

        // 2. Simulate closing/quitting RULO GUI (drop client1!)
        drop(client1);
        thread::sleep(Duration::from_millis(100));

        // 3. Reopen RULO GUI (connect client2) — BOTH tabs & original pane MUST still be alive!
        let (tx2, rx2) = mpsc::channel();
        let client2 = DaemonClient::connect_at(
            &sock,
            tmp.clone(),
            Arc::new(move |msg| {
                let _ = tx2.send(msg);
            }),
        )
        .expect("client2 reconnects");

        let restored = loop {
            match rx2.recv_timeout(Duration::from_secs(3)).expect("restored") {
                DaemonMessage::State(v) => break v,
                _ => continue,
            }
        };
        assert_eq!(restored.tabs.len(), 2);
        assert!(restored.session(&original_pane_id).is_some());

        // Clean up daemon by closing both panes
        for s in &restored.sessions {
            client2.send(ClientRequest::ClosePane {
                pane_id: s.pane_id.clone(),
            });
        }
        thread::sleep(Duration::from_millis(120));
        let _ = fs::remove_file(&sock);
    }
}
