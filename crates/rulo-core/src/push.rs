//! Optional pushes to the user's phone through Moshi's webhook.
//!
//! They leave the machine and pass through Moshi's servers, so they are off until the user
//! stores a token, and they carry the least that is useful: the agent, what happened and the
//! project's name. Never the question, the command or anything else from a screen.

use rulo_agents::{AgentKind, NotificationTransition};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub const MOSHI_WEBHOOK: &str = "https://api.getmoshi.app/api/webhook";
const MAX_TOKEN_BYTES: usize = 1024;
const TIMEOUT_SECS: &str = "10";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PushNote {
    pub agent: AgentKind,
    pub transition: NotificationTransition,
    pub project: String,
}

impl PushNote {
    fn title(&self) -> String {
        let agent = self.agent.display_name();
        match self.transition {
            NotificationTransition::Blocked => format!("{agent} is waiting for you"),
            NotificationTransition::Complete => format!("{agent} finished"),
            NotificationTransition::Failed => format!("{agent} failed"),
            NotificationTransition::RateLimited => format!("{agent} reached its usage limit"),
            NotificationTransition::Stalled => format!("{agent} shows no progress"),
            NotificationTransition::Test => "RULO can reach this phone".into(),
        }
    }

    fn body(&self, token: &str) -> String {
        serde_json::json!({ "token": token, "title": self.title(), "message": self.project })
            .to_string()
    }
}

/// Where the token lives: its own file, so the shared config can be shown or synced safely.
pub fn token_path() -> Option<PathBuf> {
    Some(crate::AppConfig::config_path()?.with_file_name("moshi-token"))
}

/// The stored token, or `None` while pushes are off.
pub fn load_token(path: &Path) -> Option<String> {
    clean_token(&fs::read_to_string(path).ok()?).ok()
}

/// Stores `token` readable only by the user.
pub fn save_token(path: &Path, token: &str) -> Result<(), String> {
    let token = clean_token(token)?;
    let write = || -> io::Result<()> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("new");
        let _ = fs::remove_file(&tmp);
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        writeln!(options.open(&tmp)?, "{token}")?;
        fs::rename(&tmp, path)
    };
    write().map_err(|e| format!("cannot save the token: {e}"))
}

fn clean_token(raw: &str) -> Result<String, String> {
    let token = raw.trim();
    if token.is_empty() {
        return Err("the token is empty".into());
    }
    if token.len() > MAX_TOKEN_BYTES || !token.bytes().all(|b| b.is_ascii_graphic()) {
        return Err("that does not look like a token".into());
    }
    Ok(token.into())
}

/// Sends `note` and waits for the answer. The token travels in curl's standard input: the
/// arguments of a process can be read by every program of the machine.
pub fn send(url: &str, token: &str, note: &PushNote) -> Result<(), String> {
    let mut curl = Command::new(if cfg!(target_os = "macos") {
        "/usr/bin/curl"
    } else {
        "curl"
    });
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut curl, 0x0800_0000);
    let mut child = curl
        // `-q` comes first: it keeps the user's curlrc out of this request.
        .args(["-q", "--silent", "--max-time", TIMEOUT_SECS])
        .args(["--header", "Content-Type: application/json"])
        .args(["--data-binary", "@-", "--write-out", "\n%{http_code}", url])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("could not run curl: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        // A curl that ended early says why in its exit status.
        let _ = stdin.write_all(note.body(token).as_bytes());
    }
    let out = child
        .wait_with_output()
        .map_err(|e| format!("could not run curl: {e}"))?;
    if !out.status.success() {
        return Err("could not reach Moshi".into());
    }
    let answer = String::from_utf8_lossy(&out.stdout);
    match answer.lines().last().unwrap_or_default() {
        code if code.starts_with('2') => Ok(()),
        code => Err(format!("Moshi answered with HTTP {code}")),
    }
}

/// Sends the notes the user wants, if pushes are on. Blocks: call it on its own thread.
pub fn deliver(notes: &[PushNote]) {
    let Some(token) = token_path().and_then(|path| load_token(&path)) else {
        return;
    };
    let config = crate::AppConfig::load();
    for note in notes.iter().filter(|n| config.should_notify(n.transition)) {
        if let Err(err) = send(MOSHI_WEBHOOK, &token, note) {
            tracing::warn!("push not sent: {err}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use std::net::TcpListener;
    use std::thread;

    fn note() -> PushNote {
        PushNote {
            agent: AgentKind::Claude,
            transition: NotificationTransition::Blocked,
            project: "api \"gateway\"".into(),
        }
    }

    /// Answers one request with `status` and returns what it received.
    fn server(status: &'static str) -> (String, thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/hook", listener.local_addr().unwrap());
        let got = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut got = Vec::new();
            let mut buf = [0u8; 4096];
            while !got.ends_with(b"}") {
                let n = stream.read(&mut buf).unwrap();
                assert!(n > 0, "the request ended early");
                got.extend_from_slice(&buf[..n]);
            }
            let answer = format!("HTTP/1.1 {status}\r\nContent-Length: 2\r\n\r\n{{}}");
            stream.write_all(answer.as_bytes()).unwrap();
            String::from_utf8(got).unwrap()
        });
        (url, got)
    }

    #[test]
    fn sends_the_agent_what_happened_and_the_project() {
        let (url, got) = server("200 OK");
        send(&url, "tok-1", &note()).unwrap();
        let got = got.join().unwrap();
        assert!(got.starts_with("POST /hook "), "{got}");
        let body: serde_json::Value =
            serde_json::from_str(got.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(
            body,
            serde_json::json!({
                "token": "tok-1",
                "title": "Claude Code is waiting for you",
                "message": "api \"gateway\"",
            })
        );
    }

    #[test]
    fn a_refusal_is_an_error_without_the_token() {
        let (url, got) = server("401 Unauthorized");
        let err = send(&url, "tok-1", &note()).unwrap_err();
        got.join().unwrap();
        assert_eq!(err, "Moshi answered with HTTP 401");
    }

    #[test]
    fn the_token_is_kept_in_a_file_only_the_user_reads() {
        let dir = std::env::temp_dir().join(format!("rulo-push-test-{}", std::process::id()));
        let path = dir.join("moshi-token");
        assert_eq!(load_token(&path), None);
        save_token(&path, "  first\n").unwrap();
        save_token(&path, "tok-2").unwrap();
        assert_eq!(load_token(&path).as_deref(), Some("tok-2"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        assert!(save_token(&path, " \n").is_err());
        assert!(save_token(&path, "two words").is_err());
        assert_eq!(load_token(&path).as_deref(), Some("tok-2"));
        let _ = fs::remove_dir_all(&dir);
    }
}
