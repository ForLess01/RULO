//! Whether an agent that says it works shows any sign of it. No single signal is trusted: a
//! spinner turns while nothing happens, and a long build prints nothing while it runs.

use crate::detector::{is_status_line, last_n_lines};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime};

/// Silence after which an agent counts as thinking rather than active.
const THINKING_AFTER: Duration = Duration::from_secs(45);
/// CPU of the whole process tree that means something is being computed. An idle terminal
/// interface stays well under it even while its spinner turns.
const BUSY_CPU: f32 = 25.0;
/// How much longer a command may be silent than an agent on its own.
const COMMAND_PATIENCE: u32 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HealthState {
    /// Something observable happened a moment ago.
    Active,
    /// Quiet, as a model that reasons or a long command is.
    Thinking,
    /// Quiet for longer than the user accepts. It may still be working.
    Quiet,
    /// Its connection failed and it is trying again.
    Retrying,
}

/// Health of an agent at work.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Health {
    pub state: HealthState,
    /// Whole minutes since the last progress anyone could see.
    pub quiet_mins: u32,
    /// Connection attempts seen in this turn.
    #[serde(default)]
    pub retries: u32,
    /// A command of the agent is still running.
    #[serde(default)]
    pub command: bool,
}

impl Health {
    /// What to say instead of the agent's own status line, when that would mislead.
    pub fn notice(&self) -> Option<String> {
        match self.state {
            HealthState::Active | HealthState::Thinking => None,
            HealthState::Quiet => Some(format!("No visible progress for {}m", self.quiet_mins)),
            HealthState::Retrying if self.retries > 1 => {
                Some(format!("Reconnecting, attempt {}", self.retries))
            }
            HealthState::Retrying => Some("Reconnecting".into()),
        }
    }
}

/// What could be observed about an agent at one moment.
#[derive(Debug, Clone, Copy)]
pub struct Signs<'a> {
    pub screen: &'a str,
    pub tokens: Option<&'a str>,
    pub cpu_percent: f32,
    /// A process that is neither the agent nor one of its helpers is running under it.
    pub command: bool,
    /// Lines added and removed in the repository.
    pub changes: (u32, u32),
    /// When the agent last wrote to its own record of the conversation.
    pub recorded: Option<SystemTime>,
}

impl Signs<'_> {
    fn fingerprint(&self) -> u64 {
        let mut h = DefaultHasher::new();
        for line in self.screen.lines() {
            // Spinners, clocks and retry counters move while nothing else does.
            if line.trim().is_empty() || is_status_line(line) || is_retry(line) {
                continue;
            }
            for c in line.trim_end().chars().filter(|c| !c.is_ascii_digit()) {
                c.hash(&mut h);
            }
            '\n'.hash(&mut h);
        }
        self.tokens.hash(&mut h);
        self.changes.hash(&mut h);
        self.recorded.hash(&mut h);
        h.finish()
    }
}

/// Follows one agent through a turn.
#[derive(Debug, Clone, Default)]
pub struct Progress {
    last: Option<(u64, Instant)>,
    retries: u32,
    attempt: Option<u32>,
}

impl Progress {
    /// Assesses an agent that works. `patience` is the silence the user accepts; `None` never
    /// calls an agent quiet.
    pub fn assess(&mut self, signs: &Signs, patience: Option<Duration>, now: Instant) -> Health {
        let print = signs.fingerprint();
        let since = match self.last {
            Some((seen, at)) if seen == print && signs.cpu_percent < BUSY_CPU => at,
            _ => now,
        };
        self.last = Some((print, since));
        let quiet = now.saturating_duration_since(since);

        let attempt = retry_on_screen(signs.screen);
        if let Some(n) = attempt
            && self.attempt != attempt
        {
            self.retries = (self.retries + 1).max(n);
        }
        self.attempt = attempt;

        let patience = patience.map(|p| {
            if signs.command {
                p * COMMAND_PATIENCE
            } else {
                p
            }
        });
        let state = if patience.is_some_and(|p| quiet >= p) {
            HealthState::Quiet
        } else if attempt.is_some() {
            HealthState::Retrying
        } else if quiet >= THINKING_AFTER {
            HealthState::Thinking
        } else {
            HealthState::Active
        };
        Health {
            state,
            quiet_mins: (quiet.as_secs() / 60) as u32,
            retries: self.retries,
            command: signs.command,
        }
    }

    /// The turn ended.
    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

/// `Reconnecting... 2/5` in Codex, `Retrying in 8 seconds… (attempt 4/10)` in Claude Code,
/// `[retrying in 5s attempt #2]` in OpenCode.
fn retry_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)(?:^\W*reconnecting\s*(?:\.\.\.|…)|\bretrying in \d+\s*(?:s\b|ms\b|sec|min))(?:\D*(\d+))?",
        )
        .expect("valid regex")
    })
}

fn is_retry(line: &str) -> bool {
    line.len() < 240 && retry_re().is_match(line)
}

/// The attempt an agent is at, read from its last lines. Zero when it does not say.
fn retry_on_screen(screen: &str) -> Option<u32> {
    let lines = last_n_lines(screen, 12);
    let line = lines.iter().rev().find(|l| is_retry(l))?;
    let found = retry_re().captures(line)?;
    Some(found.get(1).map_or(0, |n| n.as_str().parse().unwrap_or(0)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const EIGHT: Option<Duration> = Some(Duration::from_secs(8 * 60));

    fn signs(screen: &str) -> Signs<'_> {
        Signs {
            screen,
            tokens: None,
            cpu_percent: 3.0,
            command: false,
            changes: (0, 0),
            recorded: None,
        }
    }

    /// Runs `at(minute)` once per minute and returns the last assessment.
    fn after<'a>(minutes: u64, at: impl Fn(u64) -> Signs<'a>) -> Health {
        let (mut progress, start) = (Progress::default(), Instant::now());
        let mut health = None;
        for m in 0..=minutes {
            health = Some(progress.assess(&at(m), EIGHT, start + Duration::from_secs(m * 60)));
        }
        health.unwrap()
    }

    #[test]
    fn a_turning_spinner_is_not_progress() {
        let frames: Vec<String> = (0..10)
            .map(|n| {
                let glyph = ["✻", "✶", "✽"][n % 3];
                let verb = ["Churning", "Brewing"][n % 2];
                format!(
                    "⏺ Reading the code\n\n{glyph} {verb}… (esc to interrupt · {n}m 4s)\n\n❯ \n"
                )
            })
            .collect();
        let health = after(9, |m| signs(&frames[m as usize]));
        assert_eq!((health.state, health.quiet_mins), (HealthState::Quiet, 9));
        assert_eq!(
            health.notice().as_deref(),
            Some("No visible progress for 9m")
        );
        assert_eq!(
            after(3, |m| signs(&frames[m as usize])).state,
            HealthState::Thinking
        );
    }

    #[test]
    fn any_other_sign_of_work_is_progress() {
        let screen = "⏺ Working on it\n✻ Churning… (esc to interrupt)\n";
        let tokens = ["↓ 1.2k", "↓ 1.4k"];
        let moment = |m| SystemTime::UNIX_EPOCH + Duration::from_secs(m * 60);
        let cases: [&dyn Fn(u64) -> Signs<'static>; 4] = [
            &|m| Signs {
                tokens: Some(tokens[(m % 2) as usize]),
                ..signs(screen)
            },
            &|_| Signs {
                cpu_percent: 180.0,
                ..signs(screen)
            },
            &|m| Signs {
                changes: (m as u32, 0),
                ..signs(screen)
            },
            &|m| Signs {
                recorded: Some(moment(m)),
                ..signs(screen)
            },
        ];
        for (n, case) in cases.into_iter().enumerate() {
            assert_eq!(after(20, case).state, HealthState::Active, "case {n}");
        }
        assert_eq!(after(20, |_| signs(screen)).state, HealthState::Quiet);
    }

    #[test]
    fn a_silent_command_gets_more_time() {
        let running = |_| Signs {
            command: true,
            ..signs("⏺ Bash(cargo build)\n")
        };
        assert_eq!(after(20, running).state, HealthState::Thinking);
        assert_eq!(after(24, running).state, HealthState::Quiet);
    }

    #[test]
    fn nothing_is_quiet_when_the_user_turned_it_off() {
        let (mut progress, start) = (Progress::default(), Instant::now());
        for m in 0..600 {
            let now = start + Duration::from_secs(m * 60);
            let health = progress.assess(&signs("⏺ Hello\n"), None, now);
            assert_ne!(health.state, HealthState::Quiet);
        }
    }

    #[test]
    fn retries_are_counted_and_do_not_pass_for_progress() {
        let codex: Vec<String> = (0..12)
            .map(|n| {
                format!(
                    "• Ran cargo test\n\n• Reconnecting... {}/5 (3s • esc to interrupt)\n› ",
                    n % 5 + 1
                )
            })
            .collect();
        let health = after(4, |m| signs(&codex[m as usize]));
        assert_eq!((health.state, health.retries), (HealthState::Retrying, 5));
        assert_eq!(health.notice().as_deref(), Some("Reconnecting, attempt 5"));
        let health = after(11, |m| signs(&codex[m as usize]));
        assert_eq!((health.state, health.retries), (HealthState::Quiet, 12));

        for (line, attempt) in [
            (
                "  ⎿  API Error (Connection error.) · Retrying in 8 seconds… (attempt 4/10)",
                Some(4),
            ),
            ("  Overloaded [retrying in 5s attempt #2]", Some(2)),
            ("• Reconnecting... waiting for network", Some(0)),
            (
                "⏺ The client is reconnecting to the server after a failure",
                None,
            ),
            (
                "⏺ I added code that logs \"Retrying\" when the call fails",
                None,
            ),
        ] {
            assert_eq!(retry_on_screen(line), attempt, "{line}");
        }
    }
}
