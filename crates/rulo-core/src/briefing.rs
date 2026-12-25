//! "While you were away": what an agent did in a session since the user last looked at it.
//! It is put together from the journal, without asking any model.

use crate::journal::{At, Journal, Outcome, Progress, proven_parts};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// A shorter absence needs no summary.
pub const LONG_ENOUGH: u64 = 15 * 60;
const SHOWN: usize = 5;
const LINE: usize = 90;

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Briefing {
    pub away_secs: u64,
    pub objective: String,
    pub done: Vec<String>,
    pub pending: Vec<String>,
    /// What the session waits for.
    pub attention: Option<String>,
}

/// `None` when nothing happened that is worth telling.
pub fn since(
    journal: &Journal,
    cwd: &Path,
    from: At,
    now: At,
    attention: Option<String>,
) -> Option<Briefing> {
    let mut done = Vec::new();
    let steps = journal.plan.iter();
    let finished = steps.filter(|s| s.progress == Progress::Done && s.at >= from);
    done.extend(finished.map(|s| line(&s.text)));

    let mut edited: Vec<_> = journal
        .files
        .iter()
        .filter(|(_, f)| f.last >= from)
        .collect();
    edited.sort_by_key(|(_, f)| std::cmp::Reverse(f.last));
    if let Some((first, _)) = edited.first() {
        let name = first.strip_prefix(cwd).unwrap_or(first).display();
        done.push(match edited.len() {
            1 => line(&format!("Edited {name}")),
            n => line(&format!("Edited {n} files, the last one {name}")),
        });
    }
    let ran = journal.commands.iter().filter(|c| c.ended >= from);
    let (mut commits, mut passed) = (0, Vec::new());
    for part in ran
        .filter(|c| c.outcome == Outcome::Passed)
        .flat_map(|c| proven_parts(&c.command))
    {
        if part.starts_with("git commit") {
            commits += 1;
        } else if crate::context::is_check(&part) && !passed.contains(&part) {
            passed.push(part);
        }
    }
    if commits > 0 {
        done.push(format!(
            "{commits} commit{}",
            if commits == 1 { "" } else { "s" }
        ));
    }
    let failing = journal.failing();
    passed.retain(|p| !failing.iter().any(|f| f.command == *p));
    if !passed.is_empty() {
        done.push(line(&format!("Passed: {}", passed.join(", "))));
    }
    if done.is_empty() && attention.is_none() {
        return None;
    }
    let mut pending: Vec<String> = failing
        .iter()
        .rev()
        .map(|run| line(&format!("Fails: {}", run.command)))
        .collect();
    let left = journal.plan.iter().filter(|s| s.progress != Progress::Done);
    pending.extend(left.map(|s| line(&s.text)));
    Some(Briefing {
        away_secs: now.saturating_sub(from),
        objective: line(journal.objective().unwrap_or_default()),
        done: shorten(done),
        pending: shorten(pending),
        attention: attention.map(|a| line(&a)),
    })
}

fn shorten(mut lines: Vec<String>) -> Vec<String> {
    if lines.len() > SHOWN {
        let more = lines.len() - (SHOWN - 1);
        lines.truncate(SHOWN - 1);
        lines.push(format!("and {more} more"));
    }
    lines
}

fn line(text: &str) -> String {
    let first = text.lines().find(|l| !l.trim().is_empty());
    let (text, _) = crate::secrets::redact(first.unwrap_or_default().trim());
    match text.char_indices().nth(LINE) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::journal::{Ask, CommandRun, FileTouch, Step};

    #[test]
    fn it_tells_only_what_happened_meanwhile() {
        let step = |text: &str, progress, at| Step {
            text: text.into(),
            progress,
            at,
        };
        let run = |command: &str, at, outcome| CommandRun {
            command: command.into(),
            cwd: "/w".into(),
            at,
            ended: at + 1,
            outcome,
            error: String::new(),
        };
        let touch = |last| FileTouch {
            last,
            ..FileTouch::default()
        };
        let journal = Journal {
            asks: vec![Ask {
                text: "\nMake the renderer faster\nwith care".into(),
                at: 1,
            }],
            plan: vec![
                step("Old step", Progress::Done, 50),
                step("Fewer allocations", Progress::Done, 200),
                step("Try two displays", Progress::Todo, 50),
            ],
            files: [
                ("/w/a.rs".into(), touch(50)),
                ("/w/src/b.rs".into(), touch(210)),
            ]
            .into(),
            commands: vec![
                run("cargo clippy", 60, Outcome::Passed),
                run("cargo test && git commit -m x", 220, Outcome::Passed),
                run("cargo bench", 230, Outcome::Failed),
            ],
            ..Journal::default()
        };
        let ask = Some("Allow the benchmark?".to_owned());
        let told = since(&journal, Path::new("/w"), 100, 2620, ask).unwrap();
        assert_eq!(told.away_secs, 2520);
        assert_eq!(told.objective, "Make the renderer faster");
        assert_eq!(
            told.done,
            [
                "Fewer allocations",
                "Edited src/b.rs",
                "1 commit",
                "Passed: cargo test"
            ]
        );
        assert_eq!(told.pending, ["Fails: cargo bench", "Try two displays"]);
        assert_eq!(told.attention.as_deref(), Some("Allow the benchmark?"));
        assert!(since(&journal, Path::new("/w"), 300, 2620, None).is_none());
    }
}
