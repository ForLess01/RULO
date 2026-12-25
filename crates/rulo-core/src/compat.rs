//! What works with the agents that are installed. Agents change without notice, so nothing here is
//! a promise: it is what was seen to work with the version that is there now, and with the one
//! before it.

use crate::checks;
use crate::context::write_private;
use crate::journal::At;
use crate::secrets;
use regex::Regex;
use rulo_agents::{AgentKind, AgentStatus};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime};

pub const AGENTS: [AgentKind; 5] = [
    AgentKind::Claude,
    AgentKind::Codex,
    AgentKind::Agy,
    AgentKind::Gemini,
    AgentKind::OpenCode,
];
/// How often the installed versions are looked at while nobody asks.
pub const LOOK_EVERY: Duration = Duration::from_secs(30 * 60);
/// Where the shell finds programs is asked again after this long.
const PATH_IS_NEW: Duration = Duration::from_secs(10 * 60);
const ANSWER_WITHIN: Duration = Duration::from_secs(10);
/// How often a sign that keeps showing is written down again.
const NOTE_AGAIN: At = 3600;
const MARK: char = '\u{1e}';

/// Something RULO does with an agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ability {
    Status,
    Questions,
    Quota,
    Activity,
    Reopen,
    #[serde(other)]
    Unknown,
}

impl Ability {
    const ALL: [Self; 5] = [
        Self::Status,
        Self::Questions,
        Self::Quota,
        Self::Activity,
        Self::Reopen,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Status => "Status",
            Self::Questions => "Questions",
            Self::Quota => "Quota",
            Self::Activity => "What it did",
            Self::Reopen => "Reopening its conversation",
            Self::Unknown => "Something else",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Standing {
    Works,
    /// In another way, or only in part.
    Partly,
    /// Not seen with this version, which does not say that it fails.
    NotSeen,
    /// The agent offers no way to do it.
    Missing,
    #[serde(other)]
    Unknown,
}

impl Standing {
    pub fn label(self) -> &'static str {
        match self {
            Self::Works => "Works",
            Self::Partly => "Partly",
            Self::NotSeen => "Not seen yet",
            Self::Missing => "Not offered",
            Self::Unknown => "",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Finding {
    pub ability: Ability,
    pub standing: Standing,
    /// How it is done, or what is done instead.
    pub how: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentCompat {
    pub agent: AgentKind,
    /// Whether its program was found.
    pub installed: bool,
    #[serde(default)]
    pub version: Option<String>,
    /// The version before this one, and when this one was first seen.
    #[serde(default)]
    pub changed: Option<(String, At)>,
    /// Other versions that sessions still run.
    #[serde(default)]
    pub still_running: Vec<String>,
    #[serde(default)]
    pub findings: Vec<Finding>,
}

/// Something that was seen to work, or not to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Sign {
    /// It did some work, so whatever it tells while it works had its chance.
    Worked,
    /// It told its own state.
    Reports,
    /// What it told and its screen did not agree.
    Disagrees,
    /// A question whose answers RULO can offer.
    Answerable,
    /// A question that can only be answered in the session.
    Unreadable,
    Quota,
    /// Its own record of the conversation could be read.
    Record,
    /// Which conversation is open is known.
    Chat,
    #[serde(other)]
    Other,
}

/// What was seen with one version.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Seen {
    version: String,
    since: At,
    #[serde(default)]
    signs: HashMap<Sign, At>,
}

impl Seen {
    fn has(&self, sign: Sign) -> bool {
        self.signs.contains_key(&sign)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Versions {
    now: Seen,
    #[serde(default)]
    before: Option<Seen>,
}

/// What a session shows of its agent at one moment.
#[derive(Debug, Clone)]
pub struct Observed<'a> {
    pub pane_id: &'a str,
    pub agent: AgentKind,
    pub status: AgentStatus,
    /// The version its own record names.
    pub running: Option<&'a str>,
    /// When the agent started.
    pub since: At,
    /// Whether what it tells about itself agrees with its screen; `None` when it tells nothing.
    pub agrees: Option<bool>,
    /// Whether its open question can be answered from RULO.
    pub answerable: Option<bool>,
    pub record: bool,
    pub chat: bool,
}

/// What was seen of every agent, kept in `<state>/agents.json`.
pub struct Compat {
    file: PathBuf,
    agents: HashMap<AgentKind, Versions>,
    missing: HashSet<AgentKind>,
    /// The version each session runs, when it tells it.
    running: HashMap<String, (AgentKind, String)>,
    /// Sessions that disagreed with their screen the last time too.
    doubtful: HashSet<String>,
}

impl Compat {
    pub fn open(state_dir: &Path) -> Self {
        let file = state_dir.join("agents.json");
        let text = std::fs::read(&file).unwrap_or_default();
        Self {
            agents: serde_json::from_slice(&text).unwrap_or_default(),
            file,
            missing: HashSet::new(),
            running: HashMap::new(),
            doubtful: HashSet::new(),
        }
    }

    /// The agents that are known not to be on this computer.
    pub fn missing(&self) -> Vec<AgentKind> {
        let all = AGENTS.into_iter();
        all.filter(|a| self.missing.contains(a)).collect()
    }

    /// Takes in what is installed now.
    pub fn installed(&mut self, found: &[Installed], now: At) {
        let mut changed = false;
        for one in found {
            if one.path.is_none() {
                self.missing.insert(one.agent);
                continue;
            }
            self.missing.remove(&one.agent);
            let Some(version) = &one.version else {
                continue;
            };
            let known = self.agents.entry(one.agent).or_default();
            if known.now.version == *version {
                continue;
            }
            let new = Seen {
                version: version.clone(),
                since: now,
                ..Seen::default()
            };
            let old = std::mem::replace(&mut known.now, new);
            if !old.version.is_empty() {
                known.before = Some(old);
            }
            changed = true;
        }
        if changed {
            self.save();
        }
    }

    /// Takes in what the open sessions show.
    pub fn observe(&mut self, sessions: &[Observed], now: At) {
        self.running.clear();
        let mut doubtful = HashSet::new();
        let mut changed = false;
        for s in sessions {
            if let Some(version) = s.running {
                let runs = (s.agent, version.to_owned());
                self.running.insert(s.pane_id.to_owned(), runs);
            }
            let mut signs = Vec::new();
            if s.status == AgentStatus::Working {
                signs.push(Sign::Worked);
            }
            if s.agrees.is_some() {
                signs.push(Sign::Reports);
            }
            if s.agrees == Some(false) {
                // The two never change at the same instant, so once says nothing.
                if self.doubtful.contains(s.pane_id) {
                    signs.push(Sign::Disagrees);
                }
                doubtful.insert(s.pane_id.to_owned());
            }
            match s.answerable {
                Some(true) => signs.push(Sign::Answerable),
                Some(false) => signs.push(Sign::Unreadable),
                None => {}
            }
            if s.record {
                signs.push(Sign::Record);
            }
            if s.chat {
                signs.push(Sign::Chat);
            }
            let Some(known) = self.agents.get_mut(&s.agent) else {
                continue;
            };
            // What an older version still does in its session says nothing about the new one.
            let ours = match s.running {
                Some(version) => version == known.now.version,
                None => known.before.is_none() || s.since >= known.now.since,
            };
            if ours {
                changed |= note(&mut known.now, &signs, now);
            }
        }
        self.doubtful = doubtful;
        if changed {
            self.save();
        }
    }

    /// The agents whose quota was told just now.
    pub fn quotas(&mut self, told: &[AgentKind], now: At) {
        let mut changed = false;
        for agent in told {
            if let Some(known) = self.agents.get_mut(agent) {
                changed |= note(&mut known.now, &[Sign::Quota], now);
            }
        }
        if changed {
            self.save();
        }
    }

    pub fn report(&self) -> Vec<AgentCompat> {
        let all = AGENTS.into_iter();
        all.map(|agent| {
            let known = self.agents.get(&agent);
            let version = known.map(|k| k.now.version.clone());
            let running = self.running.values().filter(|(a, _)| *a == agent);
            let mut still: Vec<String> = running
                .map(|(_, v)| v.clone())
                .filter(|v| version.as_ref().is_some_and(|now| now != v))
                .collect();
            still.sort();
            still.dedup();
            let before = known.and_then(|k| k.before.as_ref());
            AgentCompat {
                agent,
                installed: !self.missing.contains(&agent),
                changed: known
                    .zip(before)
                    .map(|(k, b)| (b.version.clone(), k.now.since)),
                still_running: still,
                findings: if self.missing.contains(&agent) {
                    Vec::new()
                } else {
                    let known = known.cloned().unwrap_or_default();
                    let all = Ability::ALL.into_iter();
                    all.map(|a| judge(agent, a, &known)).collect()
                },
                version,
            }
        })
        .collect()
    }

    fn save(&self) {
        let saved = serde_json::to_vec(&self.agents)
            .map_err(std::io::Error::other)
            .and_then(|text| write_private(&self.file, &text));
        if let Err(err) = saved {
            tracing::warn!("cannot keep what works with the agents: {err}");
        }
    }
}

/// Writes signs down. Returns whether it is worth saving.
fn note(seen: &mut Seen, signs: &[Sign], now: At) -> bool {
    let mut changed = false;
    for sign in signs {
        let last = seen.signs.get(sign);
        if last.is_none_or(|at| at.saturating_add(NOTE_AGAIN) <= now) {
            seen.signs.insert(*sign, now);
            changed = true;
        }
    }
    changed
}

fn judge(agent: AgentKind, ability: Ability, known: &Versions) -> Finding {
    use Standing::{Missing, NotSeen, Partly, Works};
    let now = &known.now;
    // It worked before the update and this version had its chance to show it.
    let lost = |sign| {
        let before = known.before.as_ref().filter(|b| b.has(sign));
        before.filter(|_| now.has(Sign::Worked) && !now.has(sign))
    };
    let not_seen = |sign: Sign| {
        let before = known.before.as_ref().filter(|b| b.has(sign));
        match before {
            Some(b) => (NotSeen, format!("It worked in {}", b.version)),
            None => (NotSeen, "It shows once a session uses it".to_owned()),
        }
    };
    let say = |standing, how: &str| (standing, how.to_owned());
    let (standing, how) = match ability {
        Ability::Status => match lost(Sign::Reports) {
            Some(before) => (
                Partly,
                format!(
                    "It told its state in {} and no longer does. RULO reads it from the screen",
                    before.version
                ),
            ),
            None if now.has(Sign::Disagrees) => say(
                Partly,
                "It tells its state, but not always the right one. RULO checks it against the screen",
            ),
            None if now.has(Sign::Reports) => say(Works, "It tells RULO its own state"),
            None if now.has(Sign::Worked) => {
                say(Partly, "It does not tell it. RULO reads it from the screen")
            }
            None => not_seen(Sign::Worked),
        },
        Ability::Questions => match (now.has(Sign::Answerable), now.has(Sign::Unreadable)) {
            (true, false) => say(Works, "You can answer them from RULO"),
            (true, true) => say(
                Works,
                "You can answer most from RULO and some only in the session",
            ),
            (false, true) => say(Partly, "RULO sees them, but you answer in the session"),
            _ => not_seen(Sign::Answerable),
        },
        Ability::Quota => match lost(Sign::Quota) {
            Some(before) => (
                Partly,
                format!("Not told since the update from {}", before.version),
            ),
            None if now.has(Sign::Quota) => say(Works, "Told by its provider or by the agent"),
            None => not_seen(Sign::Quota),
        },
        Ability::Activity if !matches!(agent, AgentKind::Claude | AgentKind::Codex) => say(
            Partly,
            "RULO cannot read its record of the conversation, so it uses Git and the screen",
        ),
        Ability::Activity => match lost(Sign::Record) {
            Some(before) => (
                Partly,
                format!(
                    "Its record could be read in {} and not since. RULO uses Git and the screen",
                    before.version
                ),
            ),
            None if now.has(Sign::Record) => say(Works, "Read from its record of the conversation"),
            None => not_seen(Sign::Record),
        },
        Ability::Reopen if agent == AgentKind::Gemini && !now.has(Sign::Chat) => {
            say(Missing, "It does not tell which conversation is open")
        }
        Ability::Reopen => match lost(Sign::Chat) {
            Some(before) => (
                Partly,
                format!(
                    "Which conversation is open was known in {} and not since",
                    before.version
                ),
            ),
            None if now.has(Sign::Chat) => {
                say(Works, "Its conversation comes back after a restart")
            }
            None => not_seen(Sign::Chat),
        },
        Ability::Unknown => say(Standing::Unknown, ""),
    };
    Finding {
        ability,
        standing,
        how,
    }
}

/// What is installed of one agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    pub agent: AgentKind,
    pub path: Option<PathBuf>,
    pub version: Option<String>,
}

/// Finds the agents and asks each its version, again only when its program changed.
#[derive(Default)]
pub struct Finder {
    /// Where the user's shell finds programs, and when it was asked.
    search: Option<(String, Instant)>,
    known: HashMap<PathBuf, (SystemTime, Option<String>)>,
}

impl Finder {
    /// It takes seconds the first time. `None` when the shell does not tell where programs are.
    pub fn look(&mut self) -> Option<Vec<Installed>> {
        let old = |(_, at): &(String, Instant)| at.elapsed() >= PATH_IS_NEW;
        if self.search.as_ref().is_none_or(old) {
            self.search = Some((shell_path()?, Instant::now()));
        }
        let (search, _) = self.search.clone()?;
        Some(self.look_in(&search))
    }

    fn look_in(&mut self, search: &str) -> Vec<Installed> {
        let known = &mut self.known;
        // Each one on its own, because some take a second to answer.
        let found: Vec<(AgentKind, Option<PathBuf>)> = AGENTS
            .into_iter()
            .map(|a| (a, a.launch_command().and_then(|name| find(name, search))))
            .collect();
        let ask: Vec<_> = found
            .iter()
            .filter_map(|(_, path)| {
                let path = path.as_ref()?;
                let written = std::fs::metadata(path).ok()?.modified().ok()?;
                let same = known.get(path).is_some_and(|(at, _)| *at == written);
                (!same).then_some((path, written))
            })
            .collect();
        let told: Vec<_> = std::thread::scope(|scope| {
            let asked: Vec<_> = ask
                .iter()
                .map(|(path, _)| scope.spawn(|| version_of(path, search)))
                .collect();
            asked.into_iter().map(|a| a.join().ok().flatten()).collect()
        });
        for ((path, written), version) in ask.into_iter().zip(told) {
            known.insert(path.clone(), (written, version));
        }
        found
            .into_iter()
            .map(|(agent, path)| Installed {
                agent,
                version: path
                    .as_ref()
                    .and_then(|p| known.get(p))
                    .and_then(|(_, v)| v.clone()),
                path,
            })
            .collect()
    }
}

/// Where the user's own shell looks for programs. The daemon may have been started by the
/// desktop, which knows less.
fn shell_path() -> Option<String> {
    #[cfg(windows)]
    return std::env::var("PATH").ok();
    #[cfg(unix)]
    {
        let ask = format!("printf '%s{MARK}' \"$(printenv PATH)\"");
        let told = checks::output_of(checks::shell(&ask), ANSWER_WITHIN)?;
        let path = told.split(MARK).nth(1)?.trim();
        (!path.is_empty()).then(|| path.to_owned())
    }
}

/// The program itself, without the aliases and functions that a shell may have for it.
fn find(name: &str, search: &str) -> Option<PathBuf> {
    let names: &[String] = &if cfg!(windows) {
        ["exe", "cmd"].map(|e| format!("{name}.{e}")).to_vec()
    } else {
        vec![name.to_owned()]
    };
    let mut places = std::env::split_paths(search)
        .filter(|dir| dir.is_absolute())
        .flat_map(|dir| names.iter().map(move |n| dir.join(n)));
    let path = places.find(|path| is_program(path))?;
    Some(std::fs::canonicalize(&path).unwrap_or(path))
}

fn is_program(path: &Path) -> bool {
    let Ok(about) = std::fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        about.is_file() && about.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    about.is_file()
}

fn version_of(program: &Path, search: &str) -> Option<String> {
    let mut cmd = Command::new(program);
    cmd.arg("--version")
        .env("PATH", search)
        .env("NO_COLOR", "1")
        .current_dir(crate::home_dir())
        .stdin(Stdio::null());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut cmd, 0x0800_0000);
    version_in(&checks::output_of(cmd, ANSWER_WITHIN)?)
}

/// `2.1.358` out of `2.1.358 (Claude Code)`.
fn version_in(text: &str) -> Option<String> {
    static VERSION: OnceLock<Option<Regex>> = OnceLock::new();
    let shape = VERSION.get_or_init(|| Regex::new(r"\d+\.\d+(?:\.\d+)*(?:-[0-9A-Za-z.]+)?").ok());
    let found = shape.as_ref()?.find(text)?.as_str();
    (found.len() <= 40).then(|| found.to_owned())
}

/// What to tell in a report about a problem. It names no folder, project or person.
pub fn diagnostics(rulo: &str, agents: &[AgentCompat], now: At) -> String {
    let mut out = format!(
        "RULO {rulo} on {} {}\n",
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    for one in agents {
        let name = one.agent.display_name();
        if !one.installed {
            out.push_str(&format!("\n{name}: not installed\n"));
            continue;
        }
        let version = one.version.as_deref().unwrap_or("unknown version");
        out.push_str(&format!("\n{name} {version}"));
        if let Some((before, at)) = &one.changed {
            let days = now.saturating_sub(*at) / 86_400;
            out.push_str(&format!(" (was {before}, changed {days} days ago)"));
        }
        out.push('\n');
        if !one.still_running.is_empty() {
            let still = one.still_running.join(", ");
            out.push_str(&format!("- Sessions still run {still}\n"));
        }
        for f in &one.findings {
            let (label, standing) = (f.ability.label(), f.standing.label());
            out.push_str(&format!("- {label}: {standing}. {}\n", f.how));
        }
    }
    out
}

/// A screen as a sample for the tests in `rulo-agents/tests/screens`.
pub struct Sample {
    pub agent: AgentKind,
    pub version: Option<String>,
    pub status: AgentStatus,
    /// The state the agent told, in the words of its protocol.
    pub told: Option<String>,
    pub screen: String,
    pub cwd: PathBuf,
}

/// The text of a sample without what tells whose it is, as far as that can be known.
pub fn sample(from: &Sample) -> String {
    let mut names = Vec::new();
    let mut name = |text: Option<String>, instead: &'static str| {
        names.extend(
            text.filter(|t| t.chars().count() >= 3)
                .map(|t| (t, instead)),
        );
    };
    let home = crate::home_dir();
    let leaf = |p: &Path| p.file_name().map(|n| n.to_string_lossy().into_owned());
    // The longest first: a folder holds the names of the ones above it.
    name(Some(from.cwd.to_string_lossy().into_owned()), "~/project");
    if let Ok(inside) = from.cwd.strip_prefix(&home) {
        name(Some(format!("~/{}", inside.display())), "~/project");
    }
    name(Some(home.to_string_lossy().into_owned()), "~");
    if from.cwd != home {
        name(leaf(&from.cwd), "project");
    }
    name(leaf(&home), "user");
    let screen = secrets::anonymous(&from.screen, &names);
    let lines: Vec<&str> = screen.lines().map(str::trim_end).collect();
    let mut out = format!("agent: {}\n", from.agent.id());
    if let Some(version) = &from.version {
        out.push_str(&format!("version: {version}\n"));
    }
    if let Some(told) = &from.told {
        out.push_str(&format!("told: state={told}\n"));
    }
    let status = format!("{:?}", from.status).to_ascii_lowercase();
    out.push_str(&format!(
        "shown: {status}\n---\n{}\n",
        lines.join("\n").trim_end()
    ));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Dir(PathBuf);

    impl Dir {
        fn new(name: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("rulo-compat-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn is(agent: AgentKind, version: &str) -> Installed {
        Installed {
            agent,
            path: Some("/bin/agent".into()),
            version: Some(version.into()),
        }
    }

    fn session(status: AgentStatus) -> Observed<'static> {
        Observed {
            pane_id: "p1",
            agent: AgentKind::Codex,
            status,
            running: None,
            since: 100,
            agrees: None,
            answerable: None,
            record: false,
            chat: false,
        }
    }

    fn standing(all: &Compat, ability: Ability) -> (Standing, String) {
        let report = all.report();
        let codex = report.iter().find(|a| a.agent == AgentKind::Codex).unwrap();
        let found = codex.findings.iter().find(|f| f.ability == ability);
        let found = found.unwrap();
        (found.standing, found.how.clone())
    }

    #[test]
    fn what_works_is_what_was_seen_and_it_is_remembered() {
        let dir = Dir::new("seen");
        let mut all = Compat::open(&dir.0);
        all.installed(&[is(AgentKind::Codex, "1.0")], 100);
        for ability in Ability::ALL {
            assert_eq!(standing(&all, ability).0, Standing::NotSeen, "{ability:?}");
        }
        let mut seen = session(AgentStatus::Working);
        (seen.agrees, seen.record, seen.chat) = (Some(true), true, true);
        all.observe(&[seen], 110);
        let mut asks = session(AgentStatus::Blocked);
        asks.answerable = Some(false);
        all.observe(&[asks.clone()], 120);
        assert_eq!(standing(&all, Ability::Questions).0, Standing::Partly);
        asks.answerable = Some(true);
        all.observe(&[asks], 130);
        all.quotas(&[AgentKind::Codex], 140);

        let all = Compat::open(&dir.0);
        for ability in Ability::ALL {
            assert_eq!(standing(&all, ability).0, Standing::Works, "{ability:?}");
        }
    }

    #[test]
    fn a_new_version_has_to_show_it_again_and_tells_what_it_lost() {
        let dir = Dir::new("update");
        let mut all = Compat::open(&dir.0);
        all.installed(&[is(AgentKind::Codex, "1.0")], 100);
        let mut good = session(AgentStatus::Working);
        (good.agrees, good.record, good.chat) = (Some(true), true, true);
        all.observe(&[good.clone()], 110);

        all.installed(&[is(AgentKind::Codex, "2.0")], 200);
        // The session that was open runs the old one still.
        all.observe(&[good.clone()], 210);
        let (level, how) = standing(&all, Ability::Status);
        assert_eq!(
            (level, how.as_str()),
            (Standing::NotSeen, "It worked in 1.0")
        );
        let (level, how) = standing(&all, Ability::Reopen);
        assert_eq!(
            (level, how.as_str()),
            (Standing::NotSeen, "It worked in 1.0")
        );

        let mut new = session(AgentStatus::Working);
        new.since = 220;
        all.observe(&[new], 230);
        let (level, how) = standing(&all, Ability::Status);
        assert_eq!(level, Standing::Partly);
        assert!(how.contains("in 1.0") && how.contains("screen"), "{how}");
        assert_eq!(standing(&all, Ability::Activity).0, Standing::Partly);

        let report = all.report();
        let codex = report.iter().find(|a| a.agent == AgentKind::Codex).unwrap();
        assert_eq!(codex.changed, Some(("1.0".into(), 200)));
    }

    #[test]
    fn a_session_that_names_its_version_counts_for_that_one() {
        let dir = Dir::new("running");
        let mut all = Compat::open(&dir.0);
        all.installed(&[is(AgentKind::Codex, "2.0")], 100);
        let mut old = session(AgentStatus::Working);
        (old.running, old.since, old.agrees) = (Some("1.9"), 300, Some(true));
        all.observe(&[old], 310);
        assert_eq!(standing(&all, Ability::Status).0, Standing::NotSeen);
        let report = all.report();
        let codex = report.iter().find(|a| a.agent == AgentKind::Codex).unwrap();
        assert_eq!(codex.still_running, ["1.9"]);
    }

    #[test]
    fn a_report_that_differs_from_the_screen_for_a_moment_is_not_a_fault() {
        let dir = Dir::new("doubt");
        let mut all = Compat::open(&dir.0);
        all.installed(&[is(AgentKind::Codex, "1.0")], 100);
        let mut wrong = session(AgentStatus::Blocked);
        wrong.agrees = Some(false);
        let mut right = session(AgentStatus::Working);
        right.agrees = Some(true);
        all.observe(&[wrong.clone()], 110);
        all.observe(&[right], 112);
        all.observe(&[wrong.clone()], 114);
        assert_eq!(standing(&all, Ability::Status).0, Standing::Works);
        all.observe(&[wrong], 116);
        assert_eq!(standing(&all, Ability::Status).0, Standing::Partly);
    }

    #[test]
    fn agents_that_are_not_there_are_told_apart_from_unknown_ones() {
        let dir = Dir::new("missing");
        let mut all = Compat::open(&dir.0);
        assert!(all.missing().is_empty(), "nobody looked yet");
        let gone = Installed {
            agent: AgentKind::Gemini,
            path: None,
            version: None,
        };
        all.installed(&[gone], 100);
        assert_eq!(all.missing(), [AgentKind::Gemini]);
        let report = all.report();
        let gemini = report.iter().find(|a| a.agent == AgentKind::Gemini);
        assert!(gemini.is_some_and(|g| !g.installed && g.findings.is_empty()));
        all.installed(&[is(AgentKind::Gemini, "0.42.0")], 200);
        assert!(all.missing().is_empty());
    }

    #[test]
    fn versions_are_read_from_what_each_agent_answers() {
        for (told, version) in [
            ("2.1.358 (Claude Code)", Some("2.1.358")),
            ("codex-cli 0.180.0", Some("0.180.0")),
            ("opencode v2.6.7\n", Some("2.6.7")),
            ("codex-cli 0.181.0-alpha.3", Some("0.181.0-alpha.3")),
            ("command not found", None),
        ] {
            assert_eq!(version_in(told).as_deref(), version, "{told}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_program_is_asked_again_only_after_it_changed() {
        use std::os::unix::fs::PermissionsExt;
        let dir = Dir::new("finder");
        let program = dir.0.join("codex");
        let install = |version: &str, at: u64| {
            let asked = dir.0.join("asked");
            let text = format!(
                "#!/bin/sh\necho x >> '{}'\necho codex-cli {version}\n",
                asked.display()
            );
            std::fs::write(&program, text).unwrap();
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
            let file = std::fs::File::options().write(true).open(&program).unwrap();
            let at = SystemTime::UNIX_EPOCH + Duration::from_secs(at);
            file.set_modified(at).unwrap();
        };
        let times = || {
            std::fs::read_to_string(dir.0.join("asked"))
                .unwrap()
                .lines()
                .count()
        };
        let search = format!("{}:/bin:/usr/bin", dir.0.display());
        let mut finder = Finder::default();
        let version = |found: Vec<Installed>| {
            let codex = found.into_iter().find(|i| i.agent == AgentKind::Codex);
            codex.and_then(|c| c.version)
        };
        install("1.0", 1_000);
        assert_eq!(version(finder.look_in(&search)).as_deref(), Some("1.0"));
        assert_eq!(version(finder.look_in(&search)).as_deref(), Some("1.0"));
        assert_eq!(times(), 1);
        install("2.0", 2_000);
        assert_eq!(version(finder.look_in(&search)).as_deref(), Some("2.0"));
        assert_eq!(times(), 2);
    }

    #[test]
    fn a_sample_does_not_tell_whose_it_is() {
        let home = crate::home_dir();
        let who = home.file_name().unwrap().to_string_lossy().into_owned();
        let cwd = home.join("dev/hush-hush");
        let text = sample(&Sample {
            agent: AgentKind::Codex,
            version: Some("0.180.0".into()),
            status: AgentStatus::Blocked,
            told: Some("working".into()),
            screen: format!(
                "{}/src  ~/dev/hush-hush  {who}@mac  ana@corp.io\nhush-hush main\n\n› 1. Yes   \n",
                cwd.display()
            ),
            cwd,
        });
        for private in ["hush-hush", "ana@corp", &*home.to_string_lossy()] {
            assert!(!text.contains(private), "{private} in {text}");
        }
        assert!(text.starts_with("agent: codex\nversion: 0.180.0\ntold: state=working\nshown: blocked\n---\n~/project/src  ~/project"), "{text}");
        assert!(text.ends_with("› 1. Yes\n"), "{text}");
    }

    #[test]
    fn the_diagnosis_tells_versions_and_what_works() {
        let dir = Dir::new("text");
        let mut all = Compat::open(&dir.0);
        all.installed(&[is(AgentKind::Codex, "1.0")], 0);
        all.installed(&[is(AgentKind::Codex, "2.0")], 86_400);
        let text = diagnostics("0.9.0", &all.report(), 86_400 * 4);
        assert!(text.starts_with("RULO 0.9.0 on "), "{text}");
        assert!(
            text.contains("Codex 2.0 (was 1.0, changed 3 days ago)"),
            "{text}"
        );
        assert!(text.contains("- Status: Not seen yet"), "{text}");
        assert!(!text.contains(&*dir.0.to_string_lossy()));
    }
}
