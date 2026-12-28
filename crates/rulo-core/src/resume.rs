//! Which chat an agent has open, and the command that opens it again.
//!
//! No agent reports a resume command yet, so each one is asked in the way it allows without
//! touching its settings: Claude Code and Codex by the files they keep about themselves,
//! Antigravity by the conversation it holds open, OpenCode by the id it reports over OSC 7501.

use rulo_agents::AgentKind;
use serde::Deserialize;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Longest first line read from a Codex rollout; it carries the agent's instructions.
const MAX_ROLLOUT_HEAD: u64 = 512 * 1024;
/// Day folders of Codex rollouts searched, newest first.
const ROLLOUT_DAYS: usize = 3;

/// Where the agents keep their own state.
#[derive(Debug, Clone)]
pub struct AgentHomes {
    pub claude: PathBuf,
    pub codex: PathBuf,
}

impl AgentHomes {
    pub fn current() -> Self {
        let dir = |var: &str, name: &str| {
            std::env::var_os(var)
                .filter(|v| !v.is_empty())
                .map_or_else(|| crate::home_dir().join(name), PathBuf::from)
        };
        Self {
            claude: dir("CLAUDE_CONFIG_DIR", ".claude"),
            codex: dir("CODEX_HOME", ".codex"),
        }
    }
}

/// What is known about a running agent.
pub struct AgentProcess<'a> {
    pub agent: AgentKind,
    /// The pane's processes, children first.
    pub pids: &'a [i32],
    pub command_line: &'a str,
    pub cwd: &'a Path,
    pub since: SystemTime,
    /// The chat the agent named over OSC 7501.
    pub reported: Option<&'a str>,
    /// The chat found the last time.
    pub known: Option<&'a str>,
}

/// The id of the chat `process` has open.
pub fn find_chat(homes: &AgentHomes, process: &AgentProcess) -> Option<String> {
    let agent = process.agent;
    let found = match agent {
        AgentKind::Claude => process
            .pids
            .iter()
            .find_map(|pid| claude_chat(&homes.claude, *pid)),
        AgentKind::Codex => codex_chat(&homes.codex, process),
        AgentKind::Agy => agy_chat(process),
        AgentKind::OpenCode => process.reported.map(str::to_owned),
        AgentKind::Gemini | AgentKind::Shell => None,
    };
    found
        .filter(|id| is_chat_id(agent, id))
        .or_else(|| process.known.map(str::to_owned))
        .or_else(|| chat_in_command(agent, process.command_line))
}

/// Ids end up in a shell command, so nothing but the exact shape of one is accepted.
pub fn is_chat_id(agent: AgentKind, id: &str) -> bool {
    match agent {
        AgentKind::Shell => false,
        AgentKind::OpenCode => id.strip_prefix("ses_").is_some_and(|rest| {
            (1..=64).contains(&rest.len()) && rest.bytes().all(|b| b.is_ascii_alphanumeric())
        }),
        _ => {
            id.len() == 36
                && id.bytes().enumerate().all(|(i, b)| match i {
                    8 | 13 | 18 | 23 => b == b'-',
                    _ => b.is_ascii_hexdigit(),
                })
        }
    }
}

/// Opens `chat` again. The flags the agent was started with do not come back, so one that
/// skipped permission checks asks again.
pub fn resume_command(agent: AgentKind, chat: &str) -> Option<String> {
    if !is_chat_id(agent, chat) {
        return None;
    }
    let open = match agent {
        AgentKind::Claude => "claude --resume",
        AgentKind::Codex => "codex resume",
        AgentKind::Agy => "agy --conversation",
        AgentKind::Gemini => "gemini --resume",
        AgentKind::OpenCode => "opencode --session",
        AgentKind::Shell => return None,
    };
    Some(format!("{open} {chat}"))
}

/// The chat named when the agent was started, as in `claude --resume <id>`.
fn chat_in_command(agent: AgentKind, command_line: &str) -> Option<String> {
    let flags: &[&str] = match agent {
        AgentKind::Claude => &["--resume", "-r", "--session-id"],
        AgentKind::Codex => &["resume"],
        AgentKind::Agy => &["--conversation", "--resume", "-r"],
        AgentKind::Gemini => &["--resume", "-r", "--session-id"],
        AgentKind::OpenCode => &["--session", "-s"],
        AgentKind::Shell => return None,
    };
    let mut words = command_line.split_whitespace().peekable();
    while let Some(word) = words.next() {
        let value = match word.split_once('=') {
            Some((flag, value)) if flags.contains(&flag) => Some(value),
            None if flags.contains(&word) => words.peek().copied(),
            _ => None,
        };
        if let Some(id) = value.filter(|id| is_chat_id(agent, id)) {
            return Some(id.to_owned());
        }
    }
    None
}

/// Claude Code keeps `sessions/<pid>.json` up to date, also after `/clear` and `/resume`.
fn claude_chat(home: &Path, pid: i32) -> Option<String> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Running {
        session_id: String,
        kind: Option<String>,
    }
    let file = std::fs::File::open(home.join(format!("sessions/{pid}.json"))).ok()?;
    let running: Running = serde_json::from_reader(file.take(64 * 1024)).ok()?;
    running
        .kind
        .is_none_or(|kind| kind == "interactive")
        .then_some(running.session_id)
}

/// Whether Claude Code has something to resume: a chat without messages has no transcript.
pub fn claude_has_transcript(homes: &AgentHomes, cwd: &Path, chat: &str) -> bool {
    claude_transcript(homes, cwd, chat).is_some()
}

/// Where Claude Code writes `chat`.
pub fn claude_transcript(homes: &AgentHomes, cwd: &Path, chat: &str) -> Option<PathBuf> {
    let folder: String = cwd
        .to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let projects = homes.claude.join("projects");
    let name = format!("{chat}.jsonl");
    Some(projects.join(folder).join(&name))
        .filter(|path| path.is_file())
        .or_else(|| {
            let dirs = std::fs::read_dir(projects).ok()?;
            let mut paths = dirs.flatten().map(|dir| dir.path().join(&name));
            paths.find(|path| path.is_file())
        })
}

/// Where Codex writes `chat`: its file name ends in the id, in the folder of the day it began.
pub fn codex_rollout(homes: &AgentHomes, chat: &str) -> Option<PathBuf> {
    let end = format!("-{chat}.jsonl");
    newest_days(&homes.codex.join("sessions"), usize::MAX)
        .iter()
        .filter_map(|day| std::fs::read_dir(day).ok())
        .flat_map(|files| files.flatten())
        .find(|file| file.file_name().to_string_lossy().ends_with(&end))
        .map(|file| file.path())
}

/// The newest rollout written in this folder since the agent started.
fn codex_chat(home: &Path, process: &AgentProcess) -> Option<String> {
    let mut rollouts: Vec<(SystemTime, PathBuf)> =
        newest_days(&home.join("sessions"), ROLLOUT_DAYS)
            .iter()
            .filter_map(|day| std::fs::read_dir(day).ok())
            .flat_map(|files| files.flatten())
            .filter(|file| file.file_name().to_string_lossy().starts_with("rollout-"))
            .filter_map(|file| Some((file.metadata().ok()?.modified().ok()?, file.path())))
            .filter(|(written, _)| *written >= process.since)
            .collect();
    rollouts.sort_by(|a, b| b.0.cmp(&a.0));
    rollouts
        .iter()
        .find_map(|(_, path)| rollout_chat(path, process.cwd))
}

fn newest_days(sessions: &Path, days: usize) -> Vec<PathBuf> {
    let newest_first = |dir: &Path| {
        let mut dirs: Vec<PathBuf> = std::fs::read_dir(dir)
            .map(|entries| entries.flatten().map(|e| e.path()).collect())
            .unwrap_or_default();
        dirs.retain(|d| d.is_dir());
        dirs.sort();
        dirs.reverse();
        dirs
    };
    newest_first(sessions)
        .iter()
        .flat_map(|year| newest_first(year))
        .flat_map(|month| newest_first(&month))
        .take(days)
        .collect()
}

/// The chat of a rollout started by the user in `cwd`. Subagents have rollouts too, with an
/// object as their source. The terminal is told by its originator: since 0.178 it may give
/// `vscode` as its source, like the editor's extension does.
fn rollout_chat(path: &Path, cwd: &Path) -> Option<String> {
    #[derive(Deserialize)]
    struct Head {
        payload: Meta,
    }
    #[derive(Deserialize)]
    struct Meta {
        id: String,
        cwd: PathBuf,
        source: serde_json::Value,
        originator: Option<String>,
    }
    let file = std::fs::File::open(path).ok()?;
    let mut line = String::new();
    BufReader::new(file.take(MAX_ROLLOUT_HEAD))
        .read_line(&mut line)
        .ok()?;
    let meta = serde_json::from_str::<Head>(&line).ok()?.payload;
    let in_terminal = meta.source == "cli"
        || (meta.source.is_string() && meta.originator.as_deref() == Some("codex-tui"));
    (in_terminal && meta.cwd == cwd).then_some(meta.id)
}

/// Antigravity holds `conversations/<id>.db` open for as long as the chat is.
fn agy_chat(process: &AgentProcess) -> Option<String> {
    let open: Vec<String> = process
        .pids
        .iter()
        .flat_map(|pid| crate::process::open_files(*pid))
        .filter_map(|path| conversation_id(&path))
        .collect();
    // A subagent may hold one of its own: stay with the chat already known.
    process
        .known
        .filter(|known| open.iter().any(|id| id == known))
        .map(str::to_owned)
        .or_else(|| open.into_iter().next())
}

fn conversation_id(path: &Path) -> Option<String> {
    (path.parent()?.file_name()? == "conversations").then_some(())?;
    let name = path.file_name()?.to_str()?;
    let (id, _) = name.split_once(".db")?;
    Some(id.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    const CHAT: &str = "01a2a2dd-b837-7502-804e-a70fe8d536d5";
    const OTHER: &str = "20d77fb2-1f45-4ee4-81ea-8dee20e2b461";

    struct TempHome(PathBuf);
    impl TempHome {
        fn new(name: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("rulo-resume-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
        fn homes(&self) -> AgentHomes {
            AgentHomes {
                claude: self.0.join("claude"),
                codex: self.0.join("codex"),
            }
        }
        fn write(&self, path: &str, body: &str) {
            let path = self.0.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, body).unwrap();
        }
    }
    impl Drop for TempHome {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn process(agent: AgentKind) -> AgentProcess<'static> {
        AgentProcess {
            agent,
            pids: &[41, 42],
            command_line: "",
            cwd: Path::new("/work/app"),
            since: SystemTime::now() - Duration::from_secs(60),
            reported: None,
            known: None,
        }
    }

    #[test]
    fn only_a_well_formed_id_becomes_a_command() {
        assert_eq!(
            resume_command(AgentKind::Claude, CHAT).unwrap(),
            format!("claude --resume {CHAT}")
        );
        assert_eq!(
            resume_command(AgentKind::OpenCode, "ses_d5d2ffe8nn").unwrap(),
            "opencode --session ses_d5d2ffe8nn"
        );
        for bad in ["", "$(reboot)", "ses_a;b", "ses_", "latest", &CHAT[1..]] {
            for agent in [AgentKind::Claude, AgentKind::OpenCode, AgentKind::Codex] {
                assert_eq!(resume_command(agent, bad), None, "{bad}");
            }
        }
        assert_eq!(resume_command(AgentKind::Shell, CHAT), None);
    }

    #[test]
    fn claude_names_its_chat_by_process() {
        let home = TempHome::new("claude");
        home.write(
            "claude/sessions/42.json",
            &format!(r#"{{"pid":42,"sessionId":"{CHAT}","kind":"interactive"}}"#),
        );
        let found = |p: &AgentProcess| find_chat(&home.homes(), p);
        assert_eq!(found(&process(AgentKind::Claude)).as_deref(), Some(CHAT));

        let mut elsewhere = process(AgentKind::Claude);
        elsewhere.pids = &[43];
        assert_eq!(found(&elsewhere), None);
        elsewhere.known = Some(OTHER);
        assert_eq!(found(&elsewhere).as_deref(), Some(OTHER));

        home.write(
            "claude/sessions/42.json",
            r#"{"sessionId":"x; rm -rf y","kind":"interactive"}"#,
        );
        assert_eq!(found(&process(AgentKind::Claude)), None);
    }

    #[test]
    fn a_claude_chat_without_messages_has_nothing_to_resume() {
        let home = TempHome::new("transcript");
        let cwd = Path::new("/work/my.app");
        assert!(!claude_has_transcript(&home.homes(), cwd, CHAT));
        home.write(&format!("claude/projects/-work-my-app/{CHAT}.jsonl"), "{}");
        assert!(claude_has_transcript(&home.homes(), cwd, CHAT));
        // Moved to another folder during the chat.
        assert!(claude_has_transcript(&home.homes(), Path::new("/x"), CHAT));
    }

    #[test]
    fn codex_is_matched_by_folder_start_time_and_origin() {
        let home = TempHome::new("codex");
        let rollout = |name: &str, id: &str, cwd: &str, source: &str| {
            home.write(
                &format!("codex/sessions/2026/12/23/rollout-{name}.jsonl"),
                &format!(
                    "{{\"payload\":{{\"id\":\"{id}\",\"cwd\":\"{cwd}\",\"source\":{source}}}}}\n{{}}\n"
                ),
            );
        };
        rollout("a", CHAT, "/work/app", "\"cli\"");
        rollout("b", OTHER, "/work/other", "\"cli\"");
        rollout("c", OTHER, "/work/app", "{\"subagent\":\"review\"}");
        let mut codex = process(AgentKind::Codex);
        assert_eq!(find_chat(&home.homes(), &codex).as_deref(), Some(CHAT));
        codex.since = SystemTime::now() + Duration::from_secs(60);
        assert_eq!(find_chat(&home.homes(), &codex), None);
    }

    #[test]
    fn codex_in_a_terminal_is_known_by_its_originator_too() {
        let found = |originator: &str, source: &str| {
            let home = TempHome::new("codex-originator");
            home.write(
                "codex/sessions/2026/12/25/rollout-a.jsonl",
                &format!(
                    "{{\"payload\":{{\"id\":\"{CHAT}\",\"cwd\":\"/work/app\",\"originator\":\"{originator}\",\"source\":{source}}}}}\n"
                ),
            );
            find_chat(&home.homes(), &process(AgentKind::Codex))
        };
        // What Codex 0.178 and 0.180 write for a chat of the terminal.
        assert_eq!(found("codex-tui", "\"vscode\"").as_deref(), Some(CHAT));
        assert_eq!(found("codex-tui", "\"cli\"").as_deref(), Some(CHAT));
        // The editor's extension, and a subagent of a chat of the terminal.
        assert_eq!(found("codex_vscode", "\"vscode\""), None);
        assert_eq!(found("codex-tui", "{\"subagent\":\"review\"}"), None);
    }

    #[test]
    fn the_id_an_agent_was_started_with_is_the_last_resort() {
        let line = |agent, text: &str| chat_in_command(agent, text);
        let resumed = format!("node /opt/bin/codex resume {CHAT}");
        assert_eq!(line(AgentKind::Codex, &resumed).as_deref(), Some(CHAT));
        let equals = format!("agy --conversation={CHAT}");
        assert_eq!(line(AgentKind::Agy, &equals).as_deref(), Some(CHAT));
        assert_eq!(line(AgentKind::Claude, "claude --resume"), None);
        assert_eq!(line(AgentKind::Gemini, "gemini --resume latest"), None);
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn antigravity_is_known_by_the_conversation_it_holds_open() {
        let home = TempHome::new("agy");
        home.write(&format!("conversations/{CHAT}.db"), "");
        let _held = std::fs::File::open(home.0.join(format!("conversations/{CHAT}.db"))).unwrap();
        let own = [std::process::id() as i32];
        let mut agy = process(AgentKind::Agy);
        agy.pids = &own;
        assert_eq!(find_chat(&home.homes(), &agy).as_deref(), Some(CHAT));
    }
}
