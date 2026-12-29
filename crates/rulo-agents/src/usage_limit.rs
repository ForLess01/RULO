//! What an agent says when the user's plan runs out, and when it says the plan comes back.

use crate::detector::{is_working_hint, strip_prompt_footer_chrome};
use regex::Regex;
use std::sync::OnceLock;

/// Lines at the end of the screen where the notice counts as current.
const RECENT_LINES: usize = 10;
/// Rows a notice takes in a narrow pane.
const NOTICE_LINES: usize = 5;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageLimit {
    pub notice: String,
    pub resets: Option<WallTime>,
    /// The agent talks about continuing by itself, so nobody else should do it.
    pub handled_by_agent: bool,
}

/// A time as a clock on the wall shows it, in the time zone of the computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WallTime {
    /// Year if known, month and day.
    pub date: Option<(Option<i32>, u32, u32)>,
    pub hour: u32,
    pub minute: u32,
}

macro_rules! pattern {
    ($name:ident, $re:expr) => {
        fn $name() -> &'static Regex {
            static RE: OnceLock<Regex> = OnceLock::new();
            RE.get_or_init(|| Regex::new($re).expect("valid regex"))
        }
    };
}

// Claude Code: `You've hit your 5-hour limit · resets 3:30pm (America/Lima)`.
// Codex: `■ You’ve hit your usage limit. … or try again at 3:45 PM.`
// Only at the start of a line: inside one it is somebody talking about it.
pattern!(
    notice_re,
    r"(?i)^[^\p{L}\p{N}]*you['’]ve hit your (?:[\p{L}\p{N}'’\-]+ ){0,4}limit\b"
);
pattern!(
    reset_re,
    r"(?ix)\b(?:resets?|try\s+again)\s+(?:at\s+)?
      (?:(jan|feb|mar|apr|may|jun|jul|aug|sep|oct|nov|dec)[a-z]*\.?\s+(\d{1,2})(?:st|nd|rd|th)?
         (?:,?\s+(\d{4}))?,?\s+(?:at\s+)?)?
      (\d{1,2})(?::(\d{2}))?\s*(am|pm)?\b"
);
pattern!(
    agent_continues_re,
    r"(?i)\b(?:automatic(?:ally)?\s+continu|continu\w+\s+automatically)"
);

// How Claude Code and Codex start what the agent says or does.
pattern!(agent_line_re, r"^\s*[⏺●•]\s+\S");

pub(crate) fn is_limit_notice(line: &str) -> bool {
    notice_re().is_match(line)
}

/// Where the notice is that stops the agent now. One followed by more work belongs to a turn that
/// is over: the user changed the model, or the limit has reset.
pub(crate) fn current_notice(lines: &[String]) -> Option<usize> {
    let at = lines.iter().rposition(|line| is_limit_notice(line))?;
    let went_on = |line: &String| agent_line_re().is_match(line) || is_working_hint(line);
    (!lines[at + 1..].iter().any(went_on)).then_some(at)
}

/// Finds the notice at the end of the screen.
pub fn usage_limit(screen: &str) -> Option<UsageLimit> {
    let lines = strip_prompt_footer_chrome(screen);
    let recent = &lines[lines.len().saturating_sub(RECENT_LINES)..];
    let at = current_notice(recent)?;
    let rows = recent[at..].iter().take(NOTICE_LINES);
    let text = rows
        .flat_map(|line| line.split_whitespace())
        .collect::<Vec<_>>()
        .join(" ");
    let (resets, end) = match reset_re().captures(&text) {
        Some(found) => (wall_time(&found), found.get(0).map(|m| m.end())),
        None => (None, None),
    };
    // What follows is the prompt, which changes while the notice stays the same.
    let notice = match end {
        Some(end) => text[..end].to_owned(),
        None => recent[at].trim().to_owned(),
    };
    let raw_recent = crate::detector::last_n_lines(screen, RECENT_LINES);
    Some(UsageLimit {
        notice,
        resets,
        handled_by_agent: raw_recent.iter().any(|l| agent_continues_re().is_match(l)),
    })
}

fn wall_time(found: &regex::Captures<'_>) -> Option<WallTime> {
    let number = |i: usize| found.get(i).and_then(|m| m.as_str().parse::<u32>().ok());
    let mut hour = number(4)?;
    let minute = number(5);
    match found.get(6).map(|m| m.as_str().to_ascii_lowercase()) {
        Some(half) => {
            if !(1..=12).contains(&hour) {
                return None;
            }
            hour = hour % 12 + if half == "pm" { 12 } else { 0 };
        }
        // A number on its own is not a time.
        None => _ = minute?,
    }
    let minute = minute.unwrap_or(0);
    let date = match found.get(1) {
        Some(name) => {
            const MONTHS: &str = "janfebmaraprmayjunjulaugsepoctnovdec";
            let month = MONTHS.find(&name.as_str().to_ascii_lowercase())? as u32 / 3 + 1;
            let day = number(2).filter(|d| (1..=31).contains(d))?;
            Some((number(3).map(|y| y as i32), month, day))
        }
        None => None,
    };
    (hour < 24 && minute < 60).then_some(WallTime { date, hour, minute })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AgentKind, AgentStatus, infer_agent_status};

    fn at(hour: u32, minute: u32) -> WallTime {
        WallTime {
            date: None,
            hour,
            minute,
        }
    }

    fn resets(screen: &str) -> Option<WallTime> {
        usage_limit(screen).expect("a notice").resets
    }

    #[test]
    fn reads_the_notices_of_claude_code() {
        let line = "  ⎿  You've hit your 5-hour limit · resets 3:30pm (America/Lima)";
        assert_eq!(resets(line), Some(at(15, 30)));
        assert_eq!(
            resets(
                "You've hit your session limit · resets 12am (America/Lima) · out of usage credits"
            ),
            Some(at(0, 0))
        );
        assert_eq!(
            resets("You've hit your weekly limit · resets Dec 20 at 10pm (America/Lima)"),
            Some(WallTime {
                date: Some((None, 12, 20)),
                ..at(22, 0)
            })
        );
        assert_eq!(resets("You've hit your monthly spend limit"), None);
    }

    #[test]
    fn reads_the_notices_of_codex_even_when_they_wrap() {
        assert_eq!(
            resets(
                "■ You’ve hit your usage limit. Visit\nhttps://chatgpt.com/settings/usage to purchase\nmore credits or try again\nat 3:45 PM."
            ),
            Some(at(15, 45))
        );
        assert_eq!(
            resets("■ You’ve hit your usage limit. Try again at Jan 2nd, 2027 9:05 AM."),
            Some(WallTime {
                date: Some((Some(2027), 1, 2)),
                ..at(9, 5)
            })
        );
        assert_eq!(
            resets("■ You’ve hit your usage limit. Try again later."),
            None
        );
    }

    #[test]
    fn what_is_under_the_notice_is_not_part_of_it() {
        let notice = |below: &str| {
            let screen = format!("■ You’ve hit your usage limit. Try again at 3:45 PM.\n{below}");
            usage_limit(&screen).unwrap().notice
        };
        assert_eq!(notice(""), notice("› continue\n12% left"));
    }

    #[test]
    fn a_notice_with_more_work_under_it_is_over() {
        let claude = "  ⎿  You've hit your Opus limit · resets 3pm\n❯ /model sonnet\n  ⎿  Set model to Sonnet\n";
        assert!(usage_limit(claude).is_some());
        let codex = "■ You’ve hit your usage limit. Try again at 3:45 PM.\n› hi\n";
        for (agent, stopped, more) in [
            (AgentKind::Claude, claude, "❯ hi\n✻ Thinking…"),
            (AgentKind::Claude, claude, "❯ hi\n⏺ Hello\n❯ "),
            (AgentKind::Codex, codex, "• Working (3s • esc to interrupt)"),
            (AgentKind::Codex, codex, "• Hello\n› "),
        ] {
            let screen = format!("{stopped}{more}");
            assert_eq!(usage_limit(&screen), None, "{screen}");
            let status = infer_agent_status(agent, &screen, false, AgentStatus::Working);
            assert_ne!(status, AgentStatus::RateLimited, "{screen}");
            // Reaching it again is a new notice.
            assert!(usage_limit(&format!("{screen}\n{stopped}")).is_some());
        }
    }

    #[test]
    fn talking_about_a_limit_is_not_reaching_it() {
        for text in [
            "The banner says \"You've hit your usage limit\" when it fails.",
            "assert(\"You've hit your 5-hour limit\")",
            "You've hit your target, the limit is next",
        ] {
            assert_eq!(usage_limit(text), None, "{text}");
        }
        let old = format!(
            "You've hit your 5-hour limit · resets 3pm\n{}",
            "work\n".repeat(12)
        );
        assert_eq!(usage_limit(&old), None);
    }

    #[test]
    fn an_agent_that_continues_by_itself_says_so() {
        let screen = |more: &str| format!("You've hit your 5-hour limit · resets 3pm\n{more}");
        let handled = |more| usage_limit(&screen(more)).unwrap().handled_by_agent;
        assert!(!handled(""));
        assert!(handled("Claude Code will continue automatically at 3pm"));
        assert!(handled(
            "Automatic continue cancelled · /rate-limit-options"
        ));
    }

    #[test]
    fn a_notice_means_the_agent_is_limited() {
        for (agent, text) in [
            (
                AgentKind::Claude,
                "⎿  You've hit your 5-hour limit · resets 3:30pm",
            ),
            (
                AgentKind::Codex,
                "■ You’ve hit your usage limit. Try again at 3:45 PM.",
            ),
        ] {
            let status = infer_agent_status(agent, text, false, AgentStatus::Working);
            assert_eq!(status, AgentStatus::RateLimited, "{text}");
        }
    }
}
