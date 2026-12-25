//! What an agent must not lose: the objective, the rules the user set, what was decided and how
//! far the work got. It serves to remind an agent whose conversation was compacted and to hand
//! the task to another one.
//!
//! It comes from the transcript and Git, without asking any model. The user sees every point,
//! leaves out what should not travel and adds what is missing; that is kept by chat, private to
//! the user, until they change it.

use crate::journal::{Ask, At, Journal, Outcome, Progress, proven_parts};
use crate::secrets::{is_secret_file, redact};
use rulo_agents::AgentKind;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

const MAX_RULES: usize = 40;
const MAX_FILES: usize = 40;
const MAX_TEXT: usize = 2000;
const MAX_CHATS: usize = 200;
const LATEST_ASKS: usize = 4;
const MAX_RUNS: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Section {
    Objective,
    /// Limits the user set in so many words.
    Rules,
    Decisions,
    /// The last things the user asked.
    Requests,
    Done,
    Next,
    Files,
    Checks,
    /// Commands that still fail.
    Failing,
    /// The last thing the agent said.
    Status,
    Screen,
    #[serde(other)]
    Unknown,
}

impl Section {
    pub fn label(self) -> &'static str {
        match self {
            Self::Objective => "Objective",
            Self::Rules => "Instructions and limits",
            Self::Decisions => "Decisions",
            Self::Requests => "Latest requests",
            Self::Done => "Done",
            Self::Next => "Next steps",
            Self::Files => "Changed files",
            Self::Checks => "Checks that were run",
            Self::Failing => "Commands that still fail",
            Self::Status => "Where the agent left it",
            Self::Screen => "Last lines of its screen",
            Self::Unknown => "Other",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Point {
    pub id: u64,
    pub section: Section,
    pub text: String,
    /// The user does not want it to travel.
    pub left_out: bool,
    /// The user wrote it here.
    pub own: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Context {
    pub points: Vec<Point>,
    pub compacted: Option<At>,
    /// What could not be found out, so that nobody takes silence for an answer.
    pub unknown: Vec<String>,
    /// Passwords and keys that were taken out of the text.
    pub hidden: usize,
}

/// Everything the context is made from.
pub struct Sources<'a> {
    pub journal: Option<&'a Journal>,
    pub cwd: &'a Path,
    /// The changed files of the repository, as `+12 -3 src/a.rs`.
    pub changes: Vec<String>,
    /// The end of the screen, for an agent that keeps no transcript.
    pub screen: String,
}

/// What the user changed in the context of one chat.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Kept {
    #[serde(default)]
    left_out: BTreeSet<u64>,
    #[serde(default)]
    added: Vec<Ask>,
    /// The last compaction the user knows about.
    #[serde(default)]
    seen: At,
    #[serde(default)]
    at: At,
}

/// The choices of the user, by chat.
pub struct Contexts {
    file: PathBuf,
    chats: HashMap<String, Kept>,
}

impl Contexts {
    pub fn open(state_dir: &Path) -> Self {
        let file = state_dir.join("context.json");
        let text = std::fs::read(&file).unwrap_or_default();
        Self {
            chats: serde_json::from_slice(&text).unwrap_or_default(),
            file,
        }
    }

    pub fn keep(&mut self, chat: &str, id: u64, keep: bool, now: At) -> Result<(), String> {
        self.change(chat, now, |kept| {
            // One that the user wrote just goes away.
            let before = kept.added.len();
            kept.added
                .retain(|a| keep || id_of(Section::Rules, &a.text) != id);
            if keep {
                kept.left_out.remove(&id);
            } else if kept.added.len() == before {
                kept.left_out.insert(id);
            }
        })
    }

    pub fn add(&mut self, chat: &str, text: &str, now: At) -> Result<(), String> {
        let text = clip(text.trim(), MAX_TEXT);
        if text.is_empty() {
            return Ok(());
        }
        self.change(chat, now, |kept| {
            if kept.added.len() < MAX_RULES && !kept.added.iter().any(|a| a.text == text) {
                kept.added.push(Ask { text, at: now });
            }
        })
    }

    /// The user saw that the conversation was compacted.
    pub fn saw(&mut self, chat: &str, compaction: At, now: At) {
        if self.chats.get(chat).is_none_or(|k| k.seen < compaction)
            && let Err(err) = self.change(chat, now, |kept| kept.seen = compaction)
        {
            tracing::warn!("{err}");
        }
    }

    /// How many instructions and decisions a compaction may have lost, until the user looks.
    pub fn at_risk(&self, chat: &str, journal: &Journal) -> Option<u32> {
        let compacted = *journal.compactions.last()?;
        let kept = self.chats.get(chat);
        if kept.is_some_and(|k| k.seen >= compacted) {
            return None;
        }
        let points = self.points(chat, journal);
        let count = points
            .iter()
            .filter(|p| !p.left_out && matches!(p.section, Section::Rules | Section::Decisions));
        Some(count.count() as u32).filter(|n| *n > 0)
    }

    fn change(&mut self, chat: &str, now: At, how: impl FnOnce(&mut Kept)) -> Result<(), String> {
        let kept = self.chats.entry(chat.to_owned()).or_default();
        how(kept);
        kept.at = now;
        while self.chats.len() > MAX_CHATS {
            let oldest = self.chats.iter().min_by_key(|(_, k)| k.at);
            let Some(oldest) = oldest.map(|(c, _)| c.clone()) else {
                break;
            };
            self.chats.remove(&oldest);
        }
        let text = serde_json::to_vec(&self.chats).map_err(|e| e.to_string())?;
        write_private(&self.file, &text).map_err(|e| format!("It was not saved: {e}"))
    }

    /// What was told to the agent and decided with it.
    fn points(&self, chat: &str, journal: &Journal) -> Vec<Point> {
        let mut points = Points::new(self.chats.get(chat));
        if let Some(objective) = journal.objective() {
            points.add(Section::Objective, objective);
        }
        for rule in rules(&journal.asks) {
            points.add(Section::Rules, &rule);
        }
        for own in self.chats.get(chat).iter().flat_map(|k| &k.added) {
            points.add(Section::Rules, &own.text);
        }
        for decision in &journal.decisions {
            points.add(Section::Decisions, &decision.text);
        }
        points.list
    }

    pub fn of(&self, chat: &str, sources: &Sources<'_>) -> Context {
        let empty = Journal::default();
        let journal = sources.journal.unwrap_or(&empty);
        let mut points = Points {
            list: self.points(chat, journal),
            kept: self.chats.get(chat),
        };
        let latest = journal.asks.iter().skip(1).rev().take(LATEST_ASKS);
        for ask in latest.collect::<Vec<_>>().into_iter().rev() {
            points.add(Section::Requests, &ask.text);
        }
        for step in &journal.plan {
            let section = match step.progress {
                Progress::Done => Section::Done,
                _ => Section::Next,
            };
            points.add(section, &step.text);
        }
        let mut secret = BTreeSet::new();
        let mut file = |points: &mut Points<'_>, name: &str, text: &str| {
            if is_secret_file(name) {
                secret.insert(name.to_owned());
            } else {
                points.add(Section::Files, text);
            }
        };
        for change in sources.changes.iter().take(MAX_FILES) {
            let name = change.splitn(3, ' ').last().unwrap_or(change);
            file(&mut points, name, change);
        }
        let mut edited: Vec<_> = journal.files.iter().collect();
        edited.sort_by_key(|(_, f)| std::cmp::Reverse(f.last));
        for (path, _) in edited.into_iter().take(MAX_FILES) {
            let name = path.strip_prefix(sources.cwd).unwrap_or(path);
            let name = name.to_string_lossy();
            // Already told with its lines, or it was committed or lies elsewhere.
            if !sources.changes.iter().any(|c| c.ends_with(&*name)) {
                file(&mut points, &name, &format!("{name} (edited by the agent)"));
            }
        }
        for (at, command) in passed(journal) {
            let later = journal.last_edit() > at;
            let note = if later { ", before the last edits" } else { "" };
            points.add(Section::Checks, &format!("`{command}` passed{note}"));
        }
        for run in journal.failing().into_iter().rev().take(MAX_RUNS) {
            let text = match run.error.trim() {
                "" => format!("`{}`", run.command),
                error => format!("`{}`\n{error}", run.command),
            };
            points.add(Section::Failing, &text);
        }
        if !journal.last_message.is_empty() {
            points.add(Section::Status, &journal.last_message);
        }
        if sources.journal.is_none() && !sources.screen.trim().is_empty() {
            points.add(Section::Screen, sources.screen.trim());
        }

        let mut unknown = Vec::new();
        if sources.journal.is_none() {
            unknown.push(
                "This agent keeps no transcript that RULO can read: the objective, the \
                 instructions and the decisions are not known"
                    .to_owned(),
            );
        }
        if journal.partial {
            unknown.push("Parts of the oldest conversation were left out".into());
        }
        if !journal.compactions.is_empty() {
            unknown
                .push("The conversation was compacted, so the agent may have lost details".into());
        }
        if sources.journal.is_some() && journal.plan.is_empty() {
            unknown.push("The agent kept no list of steps, so what is left is not certain".into());
        }
        if !secret.is_empty() {
            unknown.push(match secret.len() {
                1 => "One changed file that may hold secrets is not listed".to_owned(),
                n => format!("{n} changed files that may hold secrets are not listed"),
            });
        }
        let hidden = points
            .list
            .iter()
            .map(|p| p.text.matches("[hidden]").count());
        Context {
            hidden: hidden.sum(),
            compacted: journal.compactions.last().copied(),
            points: points.list,
            unknown,
        }
    }
}

struct Points<'a> {
    list: Vec<Point>,
    kept: Option<&'a Kept>,
}

impl<'a> Points<'a> {
    fn new(kept: Option<&'a Kept>) -> Self {
        Self {
            list: Vec::new(),
            kept,
        }
    }

    fn add(&mut self, section: Section, text: &str) {
        let id = id_of(section, text);
        if text.trim().is_empty() || self.list.iter().any(|p| p.id == id) {
            return;
        }
        let kept = self.kept;
        self.list.push(Point {
            id,
            section,
            text: redact(&clip(text.trim(), MAX_TEXT)).0,
            left_out: kept.is_some_and(|k| k.left_out.contains(&id)),
            own: section == Section::Rules
                && kept.is_some_and(|k| k.added.iter().any(|a| a.text == text)),
        });
    }
}

impl Context {
    fn chosen(&self, section: Section) -> impl Iterator<Item = &Point> {
        let points = self.points.iter();
        points.filter(move |p| p.section == section && !p.left_out)
    }

    fn write(&self, out: &mut String, sections: &[Section]) {
        for section in sections {
            let points: Vec<_> = self.chosen(*section).collect();
            if points.is_empty() {
                continue;
            }
            let _ = write!(out, "\n## {}\n\n", section.label());
            for point in &points {
                match section {
                    Section::Objective | Section::Status => {
                        let _ = writeln!(out, "{}", point.text);
                    }
                    Section::Screen => {
                        let _ = writeln!(out, "```\n{}\n```", point.text.replace("```", "'''"));
                    }
                    _ => {
                        let _ = writeln!(out, "- {}", point.text.replace('\n', "\n  "));
                    }
                }
            }
        }
    }

    /// What another agent needs to go on with the task, as Markdown.
    pub fn handoff(&self, from: AgentKind, folder: &Path, branch: Option<&str>) -> String {
        let mut out = format!(
            "# Continue a task that {} started\n\nYou take over in `{}`",
            from.display_name(),
            folder.display()
        );
        if let Some(branch) = branch {
            let _ = write!(out, ", on the branch `{branch}`");
        }
        out.push_str(
            ". Its changes are already in the files. Look at the current state of the repository \
             before you change anything, follow the instructions and limits below, and ask when \
             something important is not clear.\n",
        );
        self.write(
            &mut out,
            &[
                Section::Objective,
                Section::Rules,
                Section::Decisions,
                Section::Requests,
                Section::Done,
                Section::Next,
                Section::Files,
                Section::Checks,
                Section::Failing,
                Section::Status,
                Section::Screen,
            ],
        );
        if !self.unknown.is_empty() {
            out.push_str("\n## What is not known\n\n");
            for unknown in &self.unknown {
                let _ = writeln!(out, "- {unknown}");
            }
        }
        out
    }

    /// What an agent that compacted its conversation should have in mind again.
    pub fn reminder(&self) -> String {
        let mut out = String::from(
            "Your conversation was compacted. Keep the following in mind while you go on; it \
             replaces nothing you still remember.\n",
        );
        self.write(
            &mut out,
            &[
                Section::Objective,
                Section::Rules,
                Section::Decisions,
                Section::Done,
                Section::Next,
                Section::Failing,
            ],
        );
        out
    }
}

/// The limits the user set, in their own words. By the way a sentence begins, in English and
/// Spanish: it misses some and takes a few too many, which is why the user sees the list.
fn rules(asks: &[Ask]) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for ask in asks {
        let mut code = false;
        for line in ask.text.lines() {
            if line.trim_start().starts_with("```") {
                code = !code;
            }
            if code || line.trim_start().starts_with(['>', '|', '#']) {
                continue;
            }
            for sentence in line.split_inclusive(['.', ';', '!', '?']) {
                let sentence = sentence.trim();
                let sentence = sentence
                    .trim_start_matches(|c: char| "-*•·".contains(c) || c.is_whitespace())
                    .trim_end_matches(['.', ';', ',']);
                if is_rule(sentence) && !found.iter().any(|f| f.eq_ignore_ascii_case(sentence)) {
                    found.push(sentence.to_owned());
                }
            }
        }
    }
    // The newest matter most.
    let extra = found.len().saturating_sub(MAX_RULES);
    found.split_off(extra)
}

fn is_rule(sentence: &str) -> bool {
    if sentence.ends_with('?') || !(6..=280).contains(&sentence.chars().count()) {
        return false;
    }
    let lower = sentence.to_lowercase().replace('\u{2019}', "'");
    let words: Vec<&str> = lower
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|w| !w.is_empty())
        .collect();
    let first = words.first().copied().unwrap_or_default();
    let second = words.get(1).copied().unwrap_or_default();
    const BEGIN: [&str; 21] = [
        "never",
        "don't",
        "avoid",
        "without",
        "only",
        "always",
        "keep",
        "must",
        "nunca",
        "evita",
        "evitá",
        "sin",
        "solamente",
        "únicamente",
        "unicamente",
        "siempre",
        "mantén",
        "manten",
        "mantené",
        "mantener",
        "jamás",
    ];
    if BEGIN.contains(&first) || (first == "do" && second == "not") || forbids(first, second) {
        return true;
    }
    // Further inside only the strong ones, and not what someone does not know.
    let inside = words.windows(3).any(|w| {
        let about_people = [
            "i", "we", "you", "they", "it", "that", "which", "who", "why",
        ];
        let strong = match w[1] {
            "don't" | "never" => true,
            "do" => w[2] == "not",
            "must" | "nunca" => return true,
            "only" | "solamente" | "únicamente" | "unicamente" => return words.len() <= 14,
            "no" => forbids("no", w[2]),
            _ => false,
        };
        strong && !about_people.contains(&w[0])
    });
    inside && words.len() <= 40
}

/// `no push`, `no modifiques`, `no añadir`; not `no funciona`.
fn forbids(first: &str, second: &str) -> bool {
    if first != "no" {
        return false;
    }
    const PLAIN: [&str; 8] = [
        "new",
        "extra",
        "push",
        "commits",
        "changes",
        "dependencies",
        "breaking",
        "debes",
    ];
    const FACTS: [&str; 12] = [
        "es", "tienes", "puedes", "sabes", "eres", "quieres", "hacer", "ves", "vas", "after",
        "other", "longer",
    ];
    if PLAIN.contains(&second) || second == "hacer" {
        return true;
    }
    let ends = ["ar", "er", "ir", "es", "as", "és", "ás"];
    second.chars().count() >= 4
        && !FACTS.contains(&second)
        && ends.iter().any(|e| second.ends_with(e))
}

fn id_of(section: Section, text: &str) -> u64 {
    // FNV-1a: the choices of the user must find their point again in the next version of RULO.
    let bytes = section
        .label()
        .bytes()
        .chain([0])
        .chain(text.trim().bytes());
    bytes.fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

fn clip(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text.to_owned(),
    }
}

/// Writes a file that only this user can read, whole or not at all.
pub(crate) fn write_private(path: &Path, content: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let draft = path.with_extension("new");
    let _ = std::fs::remove_file(&draft);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(&draft)?.write_all(content)?;
    std::fs::rename(&draft, path)
}

/// The checks that passed the last time they ran, and when.
fn passed(journal: &Journal) -> Vec<(At, String)> {
    let mut found: Vec<(At, String)> = Vec::new();
    for run in journal.commands.iter().rev() {
        if run.outcome != Outcome::Passed || found.len() >= MAX_RUNS {
            continue;
        }
        for part in proven_parts(&run.command) {
            if is_check(&part) && !found.iter().any(|(_, c)| *c == part) {
                found.push((run.at, part));
            }
        }
    }
    found
}

/// Whether a command tests, builds or examines the project.
pub(crate) fn is_check(command: &str) -> bool {
    crate::checks::Check::new(command).proves != crate::checks::Proves::Other
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::journal::{CommandRun, FileTouch, Outcome, Step};

    fn ask(text: &str) -> Ask {
        Ask {
            text: text.into(),
            at: 1,
        }
    }

    #[test]
    fn limits_are_told_from_the_rest() {
        let said = "Optimiza el renderer.\n- No modificar la estructura visual\n- No hagas push.\n\
                    - Mantener compatibilidad con macOS\n* Trabajar únicamente sobre el renderer\n\
                    No funciona el scroll. No entiendo por qué. ¿No tienes acceso?\n\
                    ```\nnever do this\n```\nI don't know why it fails. Please never add dependencies! \
                    Do not touch the API; it must stay stable. No new dependencies";
        assert_eq!(
            rules(&[ask(said), ask("no hagas push")]),
            [
                "No modificar la estructura visual",
                "No hagas push",
                "Mantener compatibilidad con macOS",
                "Trabajar únicamente sobre el renderer",
                "Please never add dependencies!",
                "Do not touch the API",
                "it must stay stable",
                "No new dependencies",
            ]
            .map(str::to_owned)
        );
    }

    fn journal() -> Journal {
        let run = |command: &str, outcome, error: &str| CommandRun {
            command: command.into(),
            cwd: "/w".into(),
            at: 50,
            ended: 60,
            outcome,
            error: error.into(),
        };
        let step = |text: &str, progress| Step {
            text: text.into(),
            progress,
            at: 40,
        };
        Journal {
            asks: vec![
                ask("Fix the login. Never push. The key is sk-abcdefghijklmnop1234"),
                ask("Also the logout"),
            ],
            decisions: vec![ask("Which store? → SQLite")],
            plan: vec![
                step("Fix it", Progress::Done),
                step("Test it", Progress::Todo),
            ],
            files: [("/w/src/a.rs", 70), ("/w/.env", 70)]
                .map(|(p, last)| {
                    let touch = FileTouch {
                        last,
                        ..FileTouch::default()
                    };
                    (PathBuf::from(p), touch)
                })
                .into(),
            commands: vec![
                run("cargo clippy", Outcome::Passed, ""),
                run("cargo test", Outcome::Failed, "1 failed"),
            ],
            compactions: vec![30],
            last_message: "The login works.".into(),
            ..Journal::default()
        }
    }

    fn open(name: &str) -> (PathBuf, Contexts) {
        let dir = std::env::temp_dir().join(format!("rulo-context-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let contexts = Contexts::open(&dir);
        (dir, contexts)
    }

    fn sources(journal: &Journal) -> Sources<'_> {
        Sources {
            journal: Some(journal),
            cwd: Path::new("/w"),
            changes: vec!["+4 -1 src/a.rs".into(), "+1 -0 .env".into()],
            screen: "not used".into(),
        }
    }

    #[test]
    fn a_handoff_has_what_the_next_agent_needs_and_no_secrets() {
        let (dir, contexts) = open("handoff");
        let journal = journal();
        let context = contexts.of("chat", &sources(&journal));
        let text = context.handoff(AgentKind::Claude, Path::new("/w"), Some("main"));
        for part in [
            "that Claude Code started",
            "on the branch `main`",
            "## Objective\n\nFix the login",
            "- Never push",
            "- Which store? → SQLite",
            "- Also the logout",
            "## Done\n\n- Fix it",
            "## Next steps\n\n- Test it",
            "- +4 -1 src/a.rs",
            "- `cargo clippy` passed, before the last edits",
            "- `cargo test`\n  1 failed",
            "The login works.",
            "was compacted",
            "One changed file that may hold secrets",
        ] {
            assert!(text.contains(part), "{part}\n---\n{text}");
        }
        assert!(
            !text.contains("sk-abc") && !text.contains("- +1 -0 .env"),
            "{text}"
        );
        assert!(!text.contains("not used"));
        assert!(context.hidden > 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn what_the_user_leaves_out_or_adds_is_remembered_by_chat() {
        let (dir, mut contexts) = open("choices");
        let journal = journal();
        assert_eq!(contexts.at_risk("chat", &journal), Some(2));
        let id = |contexts: &Contexts, text: &str| {
            let context = contexts.of("chat", &sources(&journal));
            context.points.iter().find(|p| p.text == text).unwrap().id
        };
        contexts.add("chat", "Use tabs", 5).unwrap();
        let push = id(&contexts, "Never push");
        contexts.keep("chat", push, false, 5).unwrap();
        contexts.saw("chat", 30, 5);

        let mut again = Contexts::open(&dir);
        let reminder = again.of("chat", &sources(&journal)).reminder();
        assert!(reminder.contains("- Use tabs") && !reminder.contains("Never push\n"));
        assert!(reminder.contains("SQLite"));
        assert_eq!(again.at_risk("chat", &journal), None, "seen");
        assert_eq!(again.at_risk("other", &journal), Some(2));
        let own = id(&again, "Use tabs");
        again.keep("chat", own, false, 6).unwrap();
        again.keep("chat", push, true, 6).unwrap();
        let points = again.of("chat", &sources(&journal)).points;
        assert!(!points.iter().any(|p| p.text == "Use tabs" || p.left_out));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let file = std::fs::metadata(dir.join("context.json")).unwrap();
            assert_eq!(file.permissions().mode() & 0o777, 0o600);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn without_a_transcript_the_screen_and_git_tell_what_they_can() {
        let (dir, contexts) = open("screen");
        let empty = Journal::default();
        let sources = Sources {
            journal: None,
            screen: "Edited 3 files\npassword: hunter22".into(),
            ..sources(&empty)
        };
        let text = contexts
            .of("chat", &sources)
            .handoff(AgentKind::Agy, Path::new("/w"), None);
        assert!(text.contains("```\nEdited 3 files"), "{text}");
        assert!(text.contains("keeps no transcript") && !text.contains("hunter22"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
