use crate::ipc::{
    default_socket_path, default_state_dir, read_frame, write_frame, ClientRequest, DaemonMessage,
    IPC_PROTOCOL_VERSION,
};
use crate::transport::IpcStream;
use parking_lot::Mutex;
use std::fs::{self, OpenOptions};
#[cfg(unix)]
use std::os::unix::process::CommandExt;
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

pub struct DaemonClient {
    writer: Arc<Mutex<IpcStream>>,
}

impl DaemonClient {
    pub fn connect_or_spawn(
        initial_cwd: PathBuf,
        on_message: Arc<dyn Fn(DaemonMessage) + Send + Sync>,
    ) -> Result<Self, String> {
        let sock = default_socket_path();
        Self::connect_or_spawn_at(&sock, initial_cwd, true, on_message)
    }

    pub fn connect_at(
        socket_path: &Path,
        initial_cwd: PathBuf,
        on_message: Arc<dyn Fn(DaemonMessage) + Send + Sync>,
    ) -> Result<Self, String> {
        Self::connect_or_spawn_at(socket_path, initial_cwd, false, on_message)
    }

    fn connect_or_spawn_at(
        socket_path: &Path,
        initial_cwd: PathBuf,
        allow_spawn: bool,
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

        let mut reader = stream
            .try_clone()
            .map_err(|e| format!("failed to clone daemon stream: {e}"))?;
        let writer = Arc::new(Mutex::new(stream));

        {
            let mut w = writer.lock();
            write_frame(
                &mut *w,
                &ClientRequest::Attach {
                    initial_cwd,
                    protocol_version: IPC_PROTOCOL_VERSION,
                },
            )
                .map_err(|e| format!("failed to attach to daemon: {e}"))?;
        }

        thread::Builder::new()
            .name("rulo-daemon-client-rx".to_string())
            .spawn(move || loop {
                match read_frame::<_, DaemonMessage>(&mut reader) {
                    Ok(msg) => (on_message)(msg),
                    Err(_) => break,
                }
            })
            .map_err(|e| format!("failed to spawn client rx thread: {e}"))?;

        Ok(Self { writer })
    }

    pub fn send(&self, req: ClientRequest) {
        let mut w = self.writer.lock();
        if let Err(err) = write_frame(&mut *w, &req) {
            tracing::warn!("failed to send request to daemon: {}", err);
        }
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
    cmd.arg("--daemon")
        .stdin(Stdio::null())
        .stdout(
            stdout_file
                .map(Stdio::from)
                .unwrap_or_else(Stdio::null),
        )
        .stderr(
            stderr_file
                .map(Stdio::from)
                .unwrap_or_else(Stdio::null),
        );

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::daemon::run_daemon_at;
    use std::sync::mpsc;

    #[test]
    fn daemon_persists_live_sessions_across_client_disconnect_and_reconnect() {
        let tmp = std::env::temp_dir();
        let sock = tmp.join(format!("rulo-daemon-test-{}.sock", std::process::id()));
        let _ = fs::remove_file(&sock);

        let sock_srv = sock.clone();
        thread::spawn(move || {
            let _ = run_daemon_at(&sock_srv, None);
        });

        // Wait for listener
        let deadline = Instant::now() + Duration::from_secs(3);
        while !sock.exists() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
        }

        // 1. First client attaches and spawns a second tab
        let (tx1, rx1) = mpsc::channel();
        let client1 = DaemonClient::connect_at(
            &sock,
            tmp.clone(),
            Arc::new(move |msg| {
                let _ = tx1.send(msg);
            }),
        )
        .expect("client1 connects");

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
