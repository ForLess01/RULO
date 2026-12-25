//! Program Status Protocol (OSC 7501, revision 0.4): programs tell the terminal whether they are
//! working, blocked on the user or finished, instead of the terminal guessing from the screen.
//! <https://www.superlogical.com/rex/docs/build/program-status>

use crate::types::AgentStatus;

/// Answer to the probe `OSC 7501 ; ?`. Claude Code reports nothing until it gets one.
pub const PROBE_REPLY: &[u8] =
    b"\x1b]7501;?:states=idle,working,done,blocked,error:kinds=permission,question,auth\x1b\\";

const MAX_KEY: usize = 16;
const MAX_MSG: (usize, usize) = (2732, 2048);
const MAX_TITLE: (usize, usize) = (256, 192);
const MAX_ID: usize = 128;
const MAX_ID_LEVELS: usize = 8;
const MAX_SEGMENT: usize = 32;
const MAX_RECORDS: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProgramState {
    Idle,
    Working,
    Done,
    Blocked,
    Error,
}

/// What a blocked program needs from the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockKind {
    Permission,
    Question,
    Auth,
}

/// What a program last said about itself, or about one of its workers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProgramStatus {
    pub state: ProgramState,
    pub kind: Option<BlockKind>,
    pub msg: Option<String>,
    pub title: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StatusReport {
    /// The program asks whether the terminal supports the protocol.
    Probe,
    Set {
        id: String,
        status: ProgramStatus,
    },
    /// Removes a record and those beneath it; the empty id removes all of them.
    Clear {
        id: String,
    },
}

impl StatusReport {
    /// Parses what follows `OSC 7501 ;`. `None` means the whole report is ignored.
    pub fn parse(body: &str) -> Option<Self> {
        if body.trim() == "?" {
            return Some(Self::Probe);
        }
        let (mut state, mut id, mut kind) = (None, "", None);
        let (mut msg, mut title) = (None, None);
        for pair in body.split(':') {
            let Some((key, value)) = pair.split_once('=') else {
                continue;
            };
            let (key, value) = (key.trim(), value.trim());
            if key.is_empty()
                || !key.bytes().all(|b| b.is_ascii_lowercase())
                || !value
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_.,+/=-".contains(&b))
            {
                continue;
            }
            if key.len() > MAX_KEY {
                return None;
            }
            match key {
                "state" => state = Some(value),
                "id" => id = value,
                "kind" => {
                    kind = match value {
                        "permission" => Some(BlockKind::Permission),
                        "question" => Some(BlockKind::Question),
                        "auth" => Some(BlockKind::Auth),
                        _ => None,
                    }
                }
                "msg" => msg = Some(decode_text(value, MAX_MSG)?),
                "title" => title = Some(decode_text(value, MAX_TITLE)?),
                _ => {}
            }
        }
        // A bad id must not fall back to the root record and overwrite it.
        if !id.is_empty() && !valid_id(id) {
            return None;
        }
        let id = id.to_owned();
        let state = match state? {
            "idle" => ProgramState::Idle,
            "working" => ProgramState::Working,
            "done" => ProgramState::Done,
            "blocked" => ProgramState::Blocked,
            "error" => ProgramState::Error,
            "clear" => return Some(Self::Clear { id }),
            _ => return None,
        };
        Some(Self::Set {
            id,
            status: ProgramStatus {
                state,
                kind: kind.filter(|_| state == ProgramState::Blocked),
                msg: msg.filter(|m| !m.is_empty()),
                title: title.filter(|t| !t.is_empty()),
            },
        })
    }
}

fn valid_id(id: &str) -> bool {
    id.len() <= MAX_ID
        && id.split('/').count() <= MAX_ID_LEVELS
        && id.split('/').all(|segment| {
            (1..=MAX_SEGMENT).contains(&segment.len())
                && segment
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_.+-".contains(&b))
        })
}

/// Base64 text of one line. Direction marks and other invisible formatting are dropped, so a
/// report cannot make RULO's own labels read as something else.
fn decode_text(value: &str, (max_encoded, max_decoded): (usize, usize)) -> Option<String> {
    if value.len() > max_encoded {
        return None;
    }
    let bytes = decode_base64(value)?;
    let text = String::from_utf8(bytes).ok()?;
    if text.len() > max_decoded || text.chars().any(char::is_control) {
        return None;
    }
    let invisible = |c: char| {
        matches!(c, '\u{ad}' | '\u{61c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}' | '\u{feff}')
    };
    Some(text.chars().filter(|c| !invisible(*c)).collect())
}

/// Standard base64, with or without its padding.
pub(crate) fn decode_base64(value: &str) -> Option<Vec<u8>> {
    let body = value.trim_end_matches('=');
    let padding = value.len() - body.len();
    if padding > 2 || (padding > 0 && !value.len().is_multiple_of(4)) || body.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity(body.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0u32);
    for b in body.bytes() {
        let six = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        acc = (acc << 6) | u32::from(six);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// The records of one terminal, least recently updated first.
#[derive(Debug, Clone, Default)]
pub struct StatusRecords {
    records: Vec<(String, ProgramStatus)>,
    /// See [`Self::chat`].
    chat: Option<String>,
}

impl StatusRecords {
    pub fn apply(&mut self, report: StatusReport) {
        match report {
            StatusReport::Probe => {}
            StatusReport::Set { id, status } => {
                if self.names_the_chat(&id, &status) {
                    self.chat = Some(id.clone());
                }
                self.records.retain(|(other, _)| *other != id);
                if self.records.len() >= MAX_RECORDS {
                    self.records.remove(0);
                }
                self.records.push((id, status));
            }
            StatusReport::Clear { id } if id.is_empty() => self.clear(),
            StatusReport::Clear { id } => self.records.retain(|(other, _)| {
                other
                    .strip_prefix(id.as_str())
                    .is_none_or(|rest| !rest.is_empty() && !rest.starts_with('/'))
            }),
        }
    }

    /// The program is gone: the shell shows a prompt again. Results stay for the user to see.
    pub fn program_ended(&mut self) {
        self.records
            .retain(|(_, s)| matches!(s.state, ProgramState::Done | ProgramState::Error));
    }

    pub fn clear(&mut self) {
        self.records.clear();
    }

    /// The agent left: nothing it said is of use any more.
    pub fn forget(&mut self) {
        *self = Self::default();
    }

    /// The chat the agent has open, which OpenCode uses as the id of a record. It outlives the
    /// record, which is gone as soon as the turn ends.
    pub fn chat(&self) -> Option<&str> {
        self.chat.as_deref()
    }

    /// Subagents have ids as well; the open chat is the one titled like the program itself.
    fn names_the_chat(&self, id: &str, status: &ProgramStatus) -> bool {
        let mut own = self.records.iter().filter(|(id, _)| id.is_empty());
        id.starts_with("ses_")
            && status.title.is_some()
            && own.any(|(_, program)| program.title == status.title)
    }

    /// What the terminal as a whole is doing. Anything blocked comes first, because only the user
    /// can move it; then what the program says about itself, then its workers.
    pub fn summary(&self) -> Option<&ProgramStatus> {
        let latest = |wanted: &dyn Fn(&str, &ProgramStatus) -> bool| {
            let mut newest_first = self.records.iter().rev();
            newest_first.find(|(id, s)| wanted(id, s)).map(|(_, s)| s)
        };
        latest(&|_, s| s.state == ProgramState::Blocked)
            .or_else(|| latest(&|id, _| id.is_empty()))
            .or_else(|| latest(&|_, s| s.state == ProgramState::Working))
            .or_else(|| latest(&|_, _| true))
    }
}

/// The status to show: what the agent reports, or else what its screen suggests. The protocol has
/// no word for a usage limit, so that one still comes from the screen. So does a menu that is open
/// while the agent calls itself idle or working: missing a question costs more than a needless one.
/// While it works only a dialog counts (`shows_dialog`), as its output may quote anything.
pub fn resolve_agent_status(
    reported: Option<&ProgramStatus>,
    from_screen: AgentStatus,
    dialog: bool,
) -> AgentStatus {
    let Some(reported) = reported else {
        return from_screen;
    };
    match reported.state {
        ProgramState::Blocked => AgentStatus::Blocked,
        ProgramState::Working if dialog => AgentStatus::Blocked,
        ProgramState::Working => AgentStatus::Working,
        _ if from_screen == AgentStatus::RateLimited => AgentStatus::RateLimited,
        ProgramState::Idle if from_screen == AgentStatus::Blocked => AgentStatus::Blocked,
        ProgramState::Idle => AgentStatus::Idle,
        ProgramState::Done => AgentStatus::Done,
        ProgramState::Error => AgentStatus::Failed,
    }
}

impl ProgramStatus {
    /// What a blocked program waits for, when it is something other than an approval.
    pub fn waiting_for(&self) -> Option<String> {
        let wants = match self.kind.filter(|_| self.state == ProgramState::Blocked)? {
            BlockKind::Permission => return None,
            BlockKind::Question => "Waiting for a reply",
            BlockKind::Auth => "Waiting for sign-in",
        };
        Some(match &self.msg {
            Some(msg) => format!("{wants}: {msg}"),
            None => wants.to_owned(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn records(bodies: &[&str]) -> StatusRecords {
        let mut records = StatusRecords::default();
        for body in bodies {
            if let Some(report) = StatusReport::parse(body) {
                records.apply(report);
            }
        }
        records
    }

    fn state(bodies: &[&str]) -> Option<ProgramState> {
        records(bodies).summary().map(|s| s.state)
    }

    #[test]
    fn reads_what_claude_code_and_codex_send() {
        let Some(StatusReport::Set { id, status }) = StatusReport::parse(
            "state=blocked:app=claude-code:kind=permission:msg=YXBwcm92ZSBCYXNoOiB0b3VjaCAvdG1wL2E=",
        ) else {
            panic!("a valid report");
        };
        assert_eq!(id, "");
        assert_eq!(status.state, ProgramState::Blocked);
        assert_eq!(status.kind, Some(BlockKind::Permission));
        assert_eq!(status.msg.as_deref(), Some("approve Bash: touch /tmp/a"));
        assert_eq!(
            state(&["state=blocked:app=codex:kind=question:id=startup/update"]),
            Some(ProgramState::Blocked)
        );
        assert_eq!(StatusReport::parse("?"), Some(StatusReport::Probe));
    }

    #[test]
    fn bad_pairs_are_skipped_and_bad_reports_are_ignored() {
        for kept in [
            "state=working:new=key",
            "state=idle:state=working",
            " state = working ",
            "junk:=x:BAD=1:state=working",
            "state=working:progress=900",
        ] {
            assert_eq!(state(&[kept]), Some(ProgramState::Working), "{kept}");
        }
        let long = format!("state=working:msg={}", "A".repeat(2736));
        for ignored in [
            "",
            "app=codex",
            "state=paused",
            "state=working:id=a//b",
            "state=working:id=a/b/c/d/e/f/g/h/i",
            "state=working:msg=A",
            "state=working:msg=YQpi",
            "state=working:title=/w==",
            long.as_str(),
        ] {
            assert_eq!(state(&[ignored]), None, "{ignored}");
        }
        // `kind` only means something while blocked.
        let done = records(&["state=done:kind=auth"]);
        assert_eq!(done.summary().unwrap().kind, None);
    }

    #[test]
    fn a_report_cannot_reorder_or_hide_the_text_around_it() {
        // "a", right-to-left override, "b".
        let shown = records(&["state=blocked:kind=question:msg=YeKArmI="]);
        assert_eq!(shown.summary().unwrap().msg.as_deref(), Some("ab"));
    }

    #[test]
    fn blocked_workers_come_first_and_then_the_program_itself() {
        let own = "state=idle:app=claude-code";
        assert_eq!(
            state(&[own, "state=working:id=w1"]),
            Some(ProgramState::Idle)
        );
        assert_eq!(
            state(&[own, "state=blocked:id=w1", "state=working:id=w2"]),
            Some(ProgramState::Blocked)
        );
        assert_eq!(state(&["state=working:id=w1", "state=done:id=w2"]), {
            Some(ProgramState::Working)
        });
    }

    #[test]
    fn clearing_takes_the_record_and_what_is_beneath_it() {
        let all = [
            "state=done",
            "state=blocked:id=build",
            "state=blocked:id=build/test",
        ];
        let mut some = records(&all);
        some.apply(StatusReport::parse("state=clear:id=build").unwrap());
        assert_eq!(some.summary().unwrap().state, ProgramState::Done);

        let mut sibling = records(&["state=blocked:id=builder"]);
        sibling.apply(StatusReport::parse("state=clear:id=build").unwrap());
        assert!(sibling.summary().is_some());

        assert_eq!(state(&[&all[..], &["state=clear"]].concat()), None);
    }

    #[test]
    fn only_results_outlive_the_program() {
        for (body, stays) in [
            ("state=working", false),
            ("state=blocked", false),
            ("state=idle", false),
            ("state=done", true),
            ("state=error", true),
        ] {
            let mut records = records(&[body]);
            records.program_ended();
            assert_eq!(records.summary().is_some(), stays, "{body}");
        }
    }

    #[test]
    fn records_are_bounded() {
        let mut records = StatusRecords::default();
        for n in 0..MAX_RECORDS + 10 {
            records.apply(StatusReport::parse(&format!("state=working:id=w{n}")).unwrap());
        }
        assert_eq!(records.records.len(), MAX_RECORDS);
        assert_eq!(records.records[0].0, "w10");
    }

    #[test]
    fn the_agents_word_beats_the_screen_except_for_a_usage_limit() {
        use AgentStatus::*;
        let resolve = |body: &str, screen| {
            let records = records(&[body]);
            resolve_agent_status(records.summary(), screen, false)
        };
        assert_eq!(resolve("state=working", Idle), Working);
        assert_eq!(resolve("state=blocked", Working), Blocked);
        assert_eq!(resolve("state=done", Blocked), Done);
        assert_eq!(resolve("state=idle", Working), Idle);
        assert_eq!(resolve("state=idle", Blocked), Blocked);
        assert_eq!(resolve("state=error", Done), Failed);
        assert_eq!(resolve("state=done", RateLimited), RateLimited);
        assert_eq!(resolve("state=working", RateLimited), Working);
        assert_eq!(resolve_agent_status(None, Blocked, false), Blocked);
    }

    /// Codex keeps reporting `working` while `request_user_input` is on screen (openai/codex#70197).
    /// Its footer also says "esc to interrupt", so the screen has to be read past that hint.
    #[test]
    fn a_question_on_screen_beats_an_agent_that_says_it_works() {
        let asking = "• I need one decision before going on.\n\n\
                      \x20 Question 1/2 (2 unanswered)\n\
                      \x20 Which database should the service use?\n\n\
                      \x20 › 1. Postgres  Same as production.\n\
                      \x20   2. SQLite    No server to run.\n\n\
                      \x20 tab to add notes | enter to submit answer | esc to interrupt\n";
        let working = "• Working (12s • esc to interrupt)\n› ";
        let status = |screen: &str| {
            let reported = records(&["state=working:app=codex"]);
            let agent = crate::AgentKind::Codex;
            let seen = crate::infer_agent_status(agent, screen, true, AgentStatus::Working);
            resolve_agent_status(reported.summary(), seen, crate::shows_dialog(agent, screen))
        };
        assert_eq!(status(asking), AgentStatus::Blocked);
        assert_eq!(status(working), AgentStatus::Working);
        // The user already answered, and the question is only part of the conversation.
        assert_eq!(
            status(&format!("{asking}\n{working}")),
            AgentStatus::Working
        );
        let prompt = crate::pending_prompt(asking).expect("it can be answered from the balloon");
        assert_eq!(prompt.options[1].label, "SQLite    No server to run.");
        // Without options it is answered in the chat, but it is still a question.
        let open = "  Question 1/1 (1 unanswered)\n  What is the port?\n\n  › \n\n\
                    \x20 enter to submit answer | esc to interrupt\n";
        assert_eq!(status(open), AgentStatus::Blocked);
    }

    #[test]
    fn a_question_and_a_sign_in_are_not_called_approvals() {
        let wants = |body: &str| records(&[body]).summary().unwrap().waiting_for();
        assert_eq!(
            wants("state=blocked:kind=question").as_deref(),
            Some("Waiting for a reply")
        );
        assert_eq!(
            wants("state=blocked:kind=auth:msg=T3BlbiB0aGUgbGluaw").as_deref(),
            Some("Waiting for sign-in: Open the link")
        );
        assert_eq!(wants("state=blocked:kind=permission"), None);
        assert_eq!(wants("state=done"), None);
    }

    #[test]
    fn opencode_names_its_open_chat_and_not_its_subagents() {
        let mut records = records(&[
            "state=working:app=opencode:title=R3JlZXRpbmc=",
            "state=working:id=ses_main1:app=opencode:title=R3JlZXRpbmc=",
            "state=working:id=ses_sub2:app=opencode:title=U3ViYWdlbnQ=",
            "state=clear:id=ses_main1",
        ]);
        assert_eq!(records.chat(), Some("ses_main1"));
        records.clear();
        assert_eq!(records.chat(), Some("ses_main1"));
        records.forget();
        assert_eq!(records.chat(), None);
    }
}
