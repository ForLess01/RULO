//! How fast the quotas go down and where the tokens go.
//!
//! Three kinds of facts that are never mixed: the percentages come from the provider, the
//! tokens are counted in the transcripts on this computer, and rates and times left are
//! estimates made here. Tokens are not converted into quota: nobody publishes how.

use crate::journal::At;
use rulo_agents::AgentKind;
use rulo_agents::quota::QuotaWindow;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::path::{Path, PathBuf};

const MINUTE: u64 = 60;
const HOUR: u64 = 3600;
const DAY: u64 = 24 * HOUR;
const KEPT: u64 = 35 * DAY;
/// An unchanged quota is noted down this often, to tell "unused" from "not looking".
const HEARTBEAT: u64 = 15 * MINUTE;
/// The rate is measured over this long.
const RECENT: u64 = HOUR;
const SHORTEST: u64 = 10 * MINUTE;
const FLUSH: u64 = 10 * MINUTE;
/// A fall in used percentage larger than this is a reset, not a correction.
const RESET: f32 = 3.0;
const SUDDEN: u64 = 15 * MINUTE;
const SUDDEN_POINTS: f32 = 8.0;
const SUDDEN_TIMES: f32 = 3.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Slot {
    FiveHour,
    Weekly,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Entry {
    /// What a provider said.
    Quota {
        at: At,
        agent: AgentKind,
        slot: Slot,
        used: f32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        resets: Option<At>,
    },
    /// What the transcripts show.
    Tokens {
        at: At,
        agent: AgentKind,
        project: String,
        model: String,
        count: u64,
    },
}

impl Entry {
    fn at(&self) -> At {
        match self {
            Self::Quota { at, .. } | Self::Tokens { at, .. } => *at,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Risk {
    Low,
    Medium,
    High,
}

impl Risk {
    pub fn label(self) -> &'static str {
        match self {
            Self::Low => "Low",
            Self::Medium => "Medium",
            Self::High => "High",
        }
    }
}

/// An estimate for the shortest window an agent reports.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Pace {
    /// Points of the quota for each hour, over the last one.
    pub per_hour: f32,
    /// Seconds until nothing is left at this rate.
    pub left: Option<u64>,
    /// Of using it all before it resets.
    pub risk: Option<Risk>,
    /// Points that went in the last minutes, far more than what is usual.
    pub sudden: Option<(u32, u32)>,
}

/// What was used over a span of time.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Span {
    pub hours: u32,
    /// Points of the weekly quota, when it is known.
    pub week_points: Option<f32>,
    pub tokens: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentUsage {
    pub agent: AgentKind,
    pub pace: Option<Pace>,
    pub spans: Vec<Span>,
    /// Tokens of the last seven days, the largest first.
    pub projects: Vec<(String, u64)>,
    pub models: Vec<(String, u64)>,
    /// Tokens of the last hour by session.
    pub sessions: Vec<(String, u64)>,
    /// Since when there are records.
    pub since: At,
}

/// Follows quotas and tokens, and remembers them for some weeks.
pub struct Usage {
    file: PathBuf,
    entries: Vec<Entry>,
    /// Not written yet.
    fresh: Vec<Entry>,
    /// Tokens by session for the last hour, in memory only.
    sessions: Vec<(At, AgentKind, String, u64)>,
    /// What each chat had used when it was last looked at, with last-seen timestamp for eviction.
    seen: HashMap<String, (At, BTreeMap<String, u64>)>,
    opened: At,
    flushed: At,
    compacted: At,
}

/// The tokens of a chat, as its transcript counts them.
pub struct ChatTokens<'a> {
    pub pane_id: &'a str,
    pub chat: &'a str,
    pub agent: AgentKind,
    pub project: &'a str,
    /// When the chat began.
    pub began: At,
    pub models: &'a BTreeMap<String, u64>,
}

impl Usage {
    pub fn open(state_dir: &Path, now: At) -> Self {
        let file = state_dir.join("usage.jsonl");
        let text = std::fs::read_to_string(&file).unwrap_or_default();
        let lines = text.lines();
        let all: Vec<Entry> = lines.filter_map(|l| serde_json::from_str(l).ok()).collect();
        let before = all.len();
        let mut entries: Vec<Entry> = all
            .into_iter()
            .filter(|e| e.at() + KEPT >= now && e.at() <= now)
            .collect();
        entries.sort_by_key(Entry::at);
        let usage = Self {
            file,
            entries,
            fresh: Vec::new(),
            sessions: Vec::new(),
            seen: HashMap::new(),
            opened: now,
            flushed: now,
            compacted: now,
        };
        if usage.entries.len() < before {
            usage.rewrite();
        }
        usage
    }

    /// Notes down what a provider says about its quota.
    pub fn quota(
        &mut self,
        agent: AgentKind,
        five_hour: Option<&QuotaWindow>,
        weekly: Option<&QuotaWindow>,
        now: At,
    ) {
        for (slot, window) in [(Slot::FiveHour, five_hour), (Slot::Weekly, weekly)] {
            let Some(window) = window else { continue };
            let last = self.quotas(agent, slot).next_back();
            let same = last.is_some_and(|q| {
                (q.used - window.used_percent).abs() < 0.05 && now < q.at + HEARTBEAT
            });
            if !same {
                self.add(Entry::Quota {
                    at: now,
                    agent,
                    slot,
                    used: window.used_percent,
                    resets: window.resets_at,
                });
            }
        }
        self.flush(now);
    }

    /// Notes down what a chat used since the last time.
    pub fn tokens(&mut self, chat: &ChatTokens<'_>, now: At) {
        let before = match self.seen.get(chat.chat) {
            Some((_, before)) => before.clone(),
            // All of a chat that began under our eyes counts; of an older one, what comes.
            None if chat.began >= self.opened => BTreeMap::new(),
            None => chat.models.clone(),
        };
        for (model, used) in chat.models {
            let count = used.saturating_sub(before.get(model).copied().unwrap_or(0));
            if count == 0 {
                continue;
            }
            self.sessions
                .push((now, chat.agent, chat.pane_id.to_owned(), count));
            self.add(Entry::Tokens {
                at: now,
                agent: chat.agent,
                project: chat.project.to_owned(),
                model: model.clone(),
                count,
            });
        }
        match self.seen.get_mut(chat.chat) {
            Some((last_at, prev_models)) => {
                *last_at = now;
                if prev_models != chat.models {
                    *prev_models = chat.models.clone();
                }
            }
            None => {
                self.seen
                    .insert(chat.chat.to_owned(), (now, chat.models.clone()));
            }
        }
        self.sessions.retain(|(at, ..)| at + HOUR >= now);
        self.flush(now);
    }

    fn add(&mut self, entry: Entry) {
        // One entry for each minute is enough for the tokens.
        if let Entry::Tokens {
            at,
            agent,
            project,
            model,
            count,
        } = &entry
        {
            let mut latest = self.fresh.iter_mut().rev().take(12);
            let same = latest.find_map(|e| match e {
                Entry::Tokens {
                    at: a,
                    agent: g,
                    project: p,
                    model: m,
                    count,
                } if *a / MINUTE == at / MINUTE && g == agent && p == project && m == model => {
                    Some(count)
                }
                _ => None,
            });
            if let Some(sum) = same {
                *sum += count;
                return;
            }
        }
        self.fresh.push(entry);
    }

    /// Everything known, the oldest first.
    fn all(&self) -> impl DoubleEndedIterator<Item = &Entry> {
        self.entries.iter().chain(&self.fresh)
    }

    fn flush(&mut self, now: At) {
        if now < self.flushed + FLUSH || self.fresh.is_empty() {
            return;
        }
        self.flushed = now;
        let lines = lines_of(&self.fresh);
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.file);
        if let Err(err) = file.and_then(|mut f| f.write_all(lines.as_bytes())) {
            tracing::warn!("the usage was not written: {err}");
        }
        self.entries.append(&mut self.fresh);
        let old = self.entries.iter().take_while(|e| e.at() + KEPT < now);
        let old = old.count();
        self.entries.drain(..old);
        self.seen.retain(|_, (last_at, _)| *last_at + DAY >= now);
        if old > 0 && now >= self.compacted + DAY {
            self.compacted = now;
            self.rewrite();
        }
    }

    fn rewrite(&self) {
        let draft = self.file.with_extension("jsonl.new");
        let written = std::fs::write(&draft, lines_of(&self.entries))
            .and_then(|()| std::fs::rename(&draft, &self.file));
        if let Err(err) = written {
            tracing::warn!("the usage was not tidied: {err}");
        }
    }

    fn quotas(&self, agent: AgentKind, slot: Slot) -> impl DoubleEndedIterator<Item = Quota> {
        self.all().filter_map(move |e| match e {
            Entry::Quota {
                at,
                agent: a,
                slot: s,
                used,
                resets,
            } if *a == agent && *s == slot => Some(Quota {
                at: *at,
                used: *used,
                resets: *resets,
            }),
            _ => None,
        })
    }

    /// The estimate for the shortest window of an agent. `None` while there is too little to go by.
    pub fn pace(&self, agent: AgentKind, now: At) -> Option<Pace> {
        let slots = [Slot::FiveHour, Slot::Weekly];
        slots.into_iter().find_map(|slot| {
            // Check freshness from the tail in O(1) before allocating a history Vec.
            let latest = self.quotas(agent, slot).next_back()?;
            if latest.at + HEARTBEAT * 2 < now {
                return None;
            }
            let known: Vec<Quota> = self.quotas(agent, slot).collect();
            pace(&known, now)
        })
    }

    pub fn report(&self, now: At) -> Vec<AgentUsage> {
        let mut agents: Vec<AgentKind> = Vec::new();
        for entry in self.all() {
            let (Entry::Quota { agent, .. } | Entry::Tokens { agent, .. }) = entry;
            if !agents.contains(agent) {
                agents.push(*agent);
            }
        }
        agents.sort_by_key(|a| a.display_name());
        let since = self.all().next().map_or(now, Entry::at);
        let of = |agent: AgentKind| {
            let weekly: Vec<Quota> = self.quotas(agent, Slot::Weekly).collect();
            let spans = [24, 7 * 24, 30 * 24].map(|hours| {
                let from = now.saturating_sub(u64::from(hours) * HOUR);
                Span {
                    hours,
                    week_points: (!weekly.is_empty()).then(|| rises(&weekly, from, now)),
                    tokens: self.sum(agent, from, |_, _| "").values().sum(),
                }
            });
            let week = now.saturating_sub(7 * DAY);
            let mut sessions: BTreeMap<String, u64> = BTreeMap::new();
            for (_, _, pane, count) in self.sessions.iter().filter(|s| s.1 == agent) {
                *sessions.entry(pane.clone()).or_default() += count;
            }
            AgentUsage {
                agent,
                pace: self.pace(agent, now),
                spans: spans.to_vec(),
                projects: largest(self.sum(agent, week, |project, _| project)),
                models: largest(self.sum(agent, week, |_, model| model)),
                sessions: largest(sessions),
                since,
            }
        };
        agents.into_iter().map(of).collect()
    }

    fn sum(
        &self,
        wanted: AgentKind,
        from: At,
        by: impl for<'a> Fn(&'a str, &'a str) -> &'a str,
    ) -> BTreeMap<String, u64> {
        let mut sums = BTreeMap::new();
        for entry in self.all() {
            if let Entry::Tokens {
                at,
                agent,
                project,
                model,
                count,
            } = entry
                && *agent == wanted
                && *at >= from
            {
                *sums.entry(by(project, model).to_owned()).or_default() += count;
            }
        }
        sums
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Quota {
    at: At,
    used: f32,
    resets: Option<At>,
}

fn pace(known: &[Quota], now: At) -> Option<Pace> {
    let last = known.last()?;
    // Only since the last reset.
    let reset = known
        .windows(2)
        .rposition(|w| w[1].used + RESET < w[0].used);
    let window = &known[reset.map_or(0, |at| at + 1)..];
    let recent: Vec<&Quota> = window.iter().filter(|q| q.at + RECENT >= now).collect();
    let first = recent.first()?;
    let span = now.saturating_sub(first.at);
    if span < SHORTEST {
        return None;
    }
    let per_hour = ((last.used - first.used).max(0.0)) * HOUR as f32 / span as f32;
    let remaining = (100.0 - last.used).max(0.0);
    let left = (per_hour > 0.0).then(|| (remaining / per_hour * HOUR as f32) as u64);
    let resets = last.resets.filter(|at| *at > now).map(|at| at - now);
    let risk = match (left, resets) {
        (Some(left), Some(resets)) if left < resets => Some(Risk::High),
        // The rate is an estimate, so a narrow margin is not a safe one.
        (Some(left), Some(resets)) if left < resets + resets / 4 => Some(Risk::Medium),
        (_, Some(_)) => Some(Risk::Low),
        (Some(left), None) if left < HOUR => Some(Risk::High),
        _ => None,
    };
    Some(Pace {
        per_hour,
        left,
        risk,
        sudden: sudden(known, window, now),
    })
}

/// Much more than what usually goes in as much time.
fn sudden(known: &[Quota], window: &[Quota], now: At) -> Option<(u32, u32)> {
    let last = window.last()?;
    let mut since = window.iter().rev().take_while(|q| q.at + SUDDEN >= now);
    let first = since.by_ref().last()?;
    let points = last.used - first.used;
    if points < SUDDEN_POINTS {
        return None;
    }
    // The usual: quarters of an hour of the last week in which something was used.
    let (mut slots, mut sum): (BTreeMap<u64, f32>, f32) = (BTreeMap::new(), 0.0);
    for pair in known.windows(2) {
        let rise = pair[1].used - pair[0].used;
        let past = pair[1].at + 7 * DAY >= now && pair[1].at + HOUR < now;
        if past && rise > 0.0 && pair[1].at - pair[0].at <= HEARTBEAT * 2 {
            *slots.entry(pair[1].at / SUDDEN).or_default() += rise;
            sum += rise;
        }
    }
    let usual = sum / slots.len().max(1) as f32;
    let enough = slots.len() >= 8 && points >= usual * SUDDEN_TIMES;
    let minutes = (now.saturating_sub(first.at) / MINUTE).max(1) as u32;
    enough.then_some((points.round() as u32, minutes))
}

/// Points used in a span of time, across resets.
fn rises(known: &[Quota], from: At, now: At) -> f32 {
    let pairs = known
        .windows(2)
        .filter(|w| w[1].at >= from && w[1].at <= now);
    pairs
        .map(|w| match w[1].used - w[0].used {
            rise if rise >= 0.0 => rise,
            fall if -fall > RESET => w[1].used,
            _ => 0.0,
        })
        .sum()
}

fn largest(sums: BTreeMap<String, u64>) -> Vec<(String, u64)> {
    let mut all: Vec<_> = sums.into_iter().filter(|(_, n)| *n > 0).collect();
    all.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    all.truncate(8);
    all
}

fn lines_of(entries: &[Entry]) -> String {
    let lines = entries.iter().filter_map(|e| serde_json::to_string(e).ok());
    lines.map(|l| l + "\n").collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: At = 1_800_000_000;
    const CLAUDE: AgentKind = AgentKind::Claude;

    fn quotas(points: &[(u64, f32)]) -> Vec<Quota> {
        let quota = |&(minutes_ago, used): &(u64, f32)| Quota {
            at: NOW - minutes_ago * MINUTE,
            used,
            resets: Some(NOW + 4 * HOUR),
        };
        points.iter().map(quota).collect()
    }

    #[test]
    fn the_pace_tells_how_long_the_quota_lasts() {
        // 12 points in the last hour, and 34 left: 2 h 50 min, before the reset in 4 h.
        let found = pace(&quotas(&[(60, 54.0), (30, 60.0), (2, 66.0)]), NOW).unwrap();
        assert_eq!(found.per_hour.round(), 12.0);
        assert_eq!(found.left.unwrap() / MINUTE, 170);
        assert_eq!(found.risk, Some(Risk::High));

        let slow = pace(&quotas(&[(60, 54.0), (2, 56.0)]), NOW).unwrap();
        assert_eq!(slow.risk, Some(Risk::Low));
        let close = pace(&quotas(&[(60, 50.0), (2, 60.0)]), NOW).unwrap();
        assert_eq!(
            (close.left, close.risk),
            (Some(4 * HOUR), Some(Risk::Medium))
        );
        let still = pace(&quotas(&[(60, 54.0), (2, 54.0)]), NOW).unwrap();
        assert_eq!((still.left, still.risk), (None, Some(Risk::Low)));

        assert!(
            pace(&quotas(&[(5, 10.0), (2, 20.0)]), NOW).is_none(),
            "too little to go by"
        );
        // What came before a reset belongs to another window.
        let reset = pace(&quotas(&[(55, 80.0), (30, 95.0), (20, 2.0), (1, 4.0)]), NOW).unwrap();
        assert_eq!(reset.per_hour.round(), 6.0);
    }

    #[test]
    fn a_sudden_fall_is_told_only_against_what_is_usual() {
        // Two points every quarter of an hour, for some hours.
        let usual: Vec<(u64, f32)> = (0..12).map(|n| (300 - n * 15, n as f32 * 2.0)).collect();
        let with = |last: &[(u64, f32)]| pace(&quotas(&[&usual[..], last].concat()), NOW).unwrap();
        assert_eq!(with(&[(12, 30.0), (1, 48.0)]).sudden, Some((18, 12)));
        assert_eq!(with(&[(12, 30.0), (1, 34.0)]).sudden, None);
        // Without a past there is nothing unusual about it.
        let alone = pace(&quotas(&[(12, 30.0), (1, 48.0)]), NOW).unwrap();
        assert_eq!(alone.sudden, None);
    }

    fn dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rulo-usage-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn chat<'a>(id: &'a str, began: At, models: &'a BTreeMap<String, u64>) -> ChatTokens<'a> {
        ChatTokens {
            pane_id: "p1",
            chat: id,
            agent: CLAUDE,
            project: "api",
            began,
            models,
        }
    }

    #[test]
    fn tokens_are_counted_once_and_outlive_the_daemon() {
        let dir = dir("tokens");
        let used = |n| BTreeMap::from([("opus".to_owned(), n)]);
        let mut usage = Usage::open(&dir, NOW);
        // An old chat that is opened again brings its past with it.
        usage.tokens(&chat("old", NOW - DAY, &used(9_000)), NOW + 1);
        usage.tokens(&chat("old", NOW - DAY, &used(9_500)), NOW + 2);
        usage.tokens(&chat("new", NOW + 1, &used(100)), NOW + 3);
        usage.tokens(&chat("new", NOW + 1, &used(100)), NOW + 4);
        let told = &usage.report(NOW + 5)[0];
        assert_eq!(told.spans[0].tokens, 600);
        assert_eq!(told.projects, [("api".to_owned(), 600)]);
        assert_eq!(told.models, [("opus".to_owned(), 600)]);
        assert_eq!(told.sessions, [("p1".to_owned(), 600)]);

        let later = NOW + FLUSH + 10;
        usage.tokens(&chat("new", NOW + 1, &used(150)), later);
        let again = Usage::open(&dir, later + DAY + HOUR);
        let told = &again.report(later + DAY + HOUR)[0];
        assert_eq!((told.spans[0].tokens, told.spans[1].tokens), (0, 650));
        assert!(told.sessions.is_empty(), "sessions do not");
        assert!(
            Usage::open(&dir, NOW + KEPT + DAY)
                .report(NOW + KEPT + DAY)
                .is_empty()
        );
        let left = std::fs::read_to_string(dir.join("usage.jsonl")).unwrap();
        assert!(left.is_empty(), "old records go away");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_quota_is_noted_when_it_changes_and_now_and_then() {
        let dir = dir("quota");
        let mut usage = Usage::open(&dir, NOW);
        let window = |used_percent| QuotaWindow {
            used_percent,
            resets_in: None,
            resets_at: Some(NOW + DAY),
        };
        for minute in 0..40 {
            let used = if minute < 20 { 10.0 } else { 14.0 };
            let at = NOW + minute * MINUTE;
            usage.quota(CLAUDE, None, Some(&window(used)), at);
        }
        assert_eq!(usage.quotas(CLAUDE, Slot::Weekly).count(), 4);
        let now = NOW + 40 * MINUTE;
        let told = &usage.report(now)[0];
        assert_eq!(told.spans[0].week_points, Some(4.0));
        assert_eq!(told.pace.as_ref().unwrap().per_hour.round(), 6.0);
        assert!(
            usage.pace(CLAUDE, now + 2 * HOUR).is_none(),
            "nobody looked since"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn use_is_summed_across_resets() {
        let known = quotas(&[(90, 90.0), (60, 95.0), (30, 1.0), (10, 6.0)]);
        assert_eq!(rises(&known, NOW - 2 * HOUR, NOW), 11.0);
        assert_eq!(rises(&known, NOW - 20 * MINUTE, NOW), 5.0);
    }
}
