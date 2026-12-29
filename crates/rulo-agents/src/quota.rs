use crate::types::{AgentKind, AgentStatus};
use parking_lot::Mutex;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// One real rate window reported by a source: how much of it is used and when it resets.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct QuotaWindow {
    /// Percentage of the window already used (`0.0..=100.0`). Sources report "used".
    pub used_percent: f32,
    /// Human-readable time until reset (e.g. `"1h 47m"`).
    pub resets_in: Option<String>,
    /// Exact reset instant as Unix epoch seconds, when the source gives one.
    pub resets_at: Option<u64>,
}

/// A named extra window (per model / model group), e.g. Antigravity `"Gemini weekly"`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct QuotaNamedWindow {
    pub title: String,
    pub window: QuotaWindow,
}

/// Provider cost cap (e.g. Claude monthly cap `8 / 40 USD`).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct QuotaCost {
    pub used: f64,
    pub limit: f64,
    pub currency: String,
    pub period: Option<String>,
}

/// Which Orbital arc a rate window feeds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowSlot {
    FiveHour,
    Weekly,
}

/// Maps a window length to its slot: 1h..12h is the short "5h" session window, a week or more
/// is the weekly one. Anything else (daily, monthly, ...) feeds neither arc.
pub fn slot_for_minutes(minutes: u64) -> Option<WindowSlot> {
    match minutes {
        60..=720 => Some(WindowSlot::FiveHour),
        10_080.. => Some(WindowSlot::Weekly),
        _ => None,
    }
}

/// Maps a terminal-footer / legacy window label to its slot.
pub fn slot_for_label(label: &str) -> Option<WindowSlot> {
    match label.to_ascii_lowercase().as_str() {
        "5h" | "session" => Some(WindowSlot::FiveHour),
        "week" | "weekly" => Some(WindowSlot::Weekly),
        _ => None,
    }
}

#[derive(Debug, Clone)]
pub struct AgentQuota {
    /// Percentage of quota used (`0.0..=100.0`), if known.
    pub used_percent: Option<f32>,
    /// Human-readable reset window (e.g. `"1h 47m"`, `"5d 11h"`, `"Dec 8 at 9:00 AM"`).
    pub resets_in: Option<String>,
    /// Window label (e.g. `"5h"`, `"weekly"`, `"Monthly cap"`).
    pub window_label: Option<String>,
    /// True if currently rate-limited.
    pub rate_limited: bool,
    pub updated_at: Option<Instant>,
    /// Real 5-hour window, when the source reports one.
    pub five_hour: Option<QuotaWindow>,
    /// Real weekly window, when the source reports one.
    pub weekly: Option<QuotaWindow>,
    /// Per-model / per-group windows reported by the source.
    pub extra: Vec<QuotaNamedWindow>,
    /// Monthly/extra-usage cost cap, when the source reports one.
    pub cost: Option<QuotaCost>,
    /// Remaining extra credits, only when the source says credits are available.
    pub credits: Option<f64>,
    /// Subscription plan (e.g. `"plus"`, `"Pro"`), when the source reports it.
    pub plan: Option<String>,
}

impl Default for AgentQuota {
    fn default() -> Self {
        Self {
            used_percent: None,
            resets_in: None,
            window_label: None,
            rate_limited: false,
            updated_at: None,
            five_hour: None,
            weekly: None,
            extra: Vec::new(),
            cost: None,
            credits: None,
            plan: None,
        }
    }
}

impl AgentQuota {
    pub fn remaining_percent(&self) -> Option<f32> {
        if self.rate_limited {
            return Some(0.0);
        }
        self.used_percent.map(|u| (100.0 - u).clamp(0.0, 100.0))
    }

    pub fn effective_used_percent(&self) -> Option<f32> {
        if self.rate_limited {
            return Some(100.0);
        }
        self.used_percent.map(|u| u.clamp(0.0, 100.0))
    }
}

/// Every chat is looked at more often than this, so a limit not seen for longer is over.
const LIMIT_MEMORY: Duration = Duration::from_secs(10);

pub struct QuotaTracker {
    quotas: Arc<Mutex<HashMap<AgentKind, AgentQuota>>>,
    last_disk_poll: Option<Instant>,
    /// When an agent was last seen stopped at its limit.
    limit_seen: HashMap<AgentKind, Instant>,
}

impl Default for QuotaTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl QuotaTracker {
    /// Creates an empty tracker without side effects. Call [`Self::start`] to collect live data.
    pub fn new() -> Self {
        Self {
            quotas: Arc::new(Mutex::new(HashMap::new())),
            last_disk_poll: None,
            limit_seen: HashMap::new(),
        }
    }

    /// Reads local CLI telemetry once and starts the background `codexbar` poller, which runs
    /// until the process exits. Every round asks `wanted` which agents to look up; the rest are
    /// left alone. Call it once per tracker, from the real daemon only.
    pub fn start(&mut self, wanted: impl Fn() -> Vec<AgentKind> + Send + 'static) {
        self.poll_disk_sources(Instant::now());
        spawn_codexbar_poller(Arc::clone(&self.quotas), wanted);
    }

    pub fn get(&self, agent: AgentKind) -> AgentQuota {
        self.quotas.lock().get(&agent).cloned().unwrap_or_default()
    }

    /// Reads local CLI telemetry files without locking any external daemon state.
    pub fn read_disk_codex_quota(now: Instant) -> Option<AgentQuota> {
        read_latest_codex_quota(now)
    }

    /// Applies a pre-read disk Codex quota snapshot if CodexBar hasn't updated it recently.
    pub fn apply_disk_codex_quota(&self, now: Instant, codex_q: AgentQuota) {
        let mut map = self.quotas.lock();
        let prefer_disk = map
            .get(&AgentKind::Codex)
            .and_then(|q| q.updated_at)
            .map(|t| now.saturating_duration_since(t) > Duration::from_secs(60))
            .unwrap_or(true);
        if prefer_disk {
            map.insert(AgentKind::Codex, codex_q);
        }
    }

    /// Polls fast local CLI telemetry files (throttled to every 10 seconds).
    pub fn poll_disk_sources(&mut self, now: Instant) {
        if let Some(last) = self.last_disk_poll {
            if now.saturating_duration_since(last) < Duration::from_secs(10) {
                return;
            }
        }
        self.last_disk_poll = Some(now);

        if let Some(codex_q) = read_latest_codex_quota(now) {
            self.apply_disk_codex_quota(now, codex_q);
        }
    }

    /// Updates quota metrics parsed directly from a live terminal screen & agent status.
    pub fn observe_pane(
        &mut self,
        agent: AgentKind,
        status: AgentStatus,
        screen_text: &str,
        now: Instant,
    ) {
        if !agent.is_ai_agent() {
            return;
        }
        // Parse terminal bar outside `self.quotas.lock()` so background poller / snapshot readers
        // never wait on regex scanning.
        let parsed_bar = if status != AgentStatus::RateLimited {
            parse_terminal_quota_bar(agent, screen_text)
        } else {
            None
        };

        let mut map = self.quotas.lock();
        let entry = map.entry(agent).or_default();

        if status == AgentStatus::RateLimited {
            entry.rate_limited = true;
            entry.used_percent = Some(100.0);
            entry.updated_at = Some(now);
            self.limit_seen.insert(agent, now);
            return;
        }
        // No chat of this agent is stopped any more, so what is left is unknown again.
        if self
            .limit_seen
            .get(&agent)
            .is_some_and(|seen| now.saturating_duration_since(*seen) > LIMIT_MEMORY)
        {
            self.limit_seen.remove(&agent);
            if entry.rate_limited {
                entry.rate_limited = false;
                entry.used_percent = None;
            }
        }

        if let Some((used_pct, reset, window)) = parsed_bar {
            entry.used_percent = Some(used_pct);
            if reset.is_some() {
                entry.resets_in = reset;
            }
            if window.is_some() {
                entry.window_label = window;
            }
            entry.rate_limited = used_pct >= 99.5;
            entry.updated_at = Some(now);
            let slot = entry.window_label.as_deref().and_then(slot_for_label);
            let win = QuotaWindow {
                used_percent: used_pct,
                resets_in: entry.resets_in.clone(),
                resets_at: None,
            };
            match slot {
                Some(WindowSlot::FiveHour) => entry.five_hour = Some(win),
                Some(WindowSlot::Weekly) => entry.weekly = Some(win),
                None => {}
            }
        } else if status == AgentStatus::Working
            && entry.rate_limited
            && !self.limit_seen.contains_key(&agent)
        {
            entry.rate_limited = false;
        }
    }
}

fn find_codexbar_binary() -> Option<PathBuf> {
    for candidate in [
        "/opt/homebrew/bin/codexbar",
        "/usr/local/bin/codexbar",
        "/Applications/CodexBar.app/Contents/Helpers/CodexBarCLI",
    ] {
        let p = PathBuf::from(candidate);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

/// Names `codexbar` knows an agent by, in the order to try them.
fn codexbar_providers(agent: AgentKind) -> &'static [&'static str] {
    match agent {
        AgentKind::Claude => &["claude"],
        AgentKind::Codex => &["codex"],
        AgentKind::Agy => &["antigravity"],
        AgentKind::Gemini => &["gemini"],
        AgentKind::OpenCode => &["opencode", "opencodego"],
        AgentKind::Shell => &[],
    }
}

/// Looks up the quota of each of `agents`. `run` returns what `codexbar` prints for a provider.
/// Asking by name keeps it from touching the browser cookies of providers nobody wants to see.
fn poll_providers(
    agents: &[AgentKind],
    mut run: impl FnMut(&str) -> String,
) -> Vec<(AgentKind, AgentQuota)> {
    let mut found = Vec::new();
    for agent in agents {
        for provider in codexbar_providers(*agent) {
            let parsed = parse_codexbar_json(&run(provider), Instant::now());
            if !parsed.is_empty() {
                found.extend(parsed);
                break;
            }
        }
    }
    found
}

fn spawn_codexbar_poller(
    quotas: Arc<Mutex<HashMap<AgentKind, AgentQuota>>>,
    wanted: impl Fn() -> Vec<AgentKind> + Send + 'static,
) {
    let Some(bin) = find_codexbar_binary() else {
        return;
    };

    let home = std::env::var("HOME").unwrap_or_default();
    let existing_path = std::env::var("PATH").unwrap_or_default();
    let enriched_path = format!(
        "/opt/homebrew/bin:/usr/local/bin:{home}/.local/bin:{home}/.opencode/bin:{existing_path}:/usr/bin:/bin"
    );
    let run = move |provider: &str| -> String {
        // codexbar may exit with status 1 and still print valid JSON, so the status is ignored.
        // Bound execution time so a stalled keychain prompt or network hang never blocks the
        // quota poller thread permanently.
        let Ok(mut child) = Command::new(&bin)
            .args(["usage", "--provider", provider, "--json-only"])
            .env("PATH", &enriched_path)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
        else {
            return String::new();
        };
        let stdout = child.stdout.take();
        let reader = stdout.map(|mut out| {
            thread::spawn(move || {
                let mut buf = Vec::new();
                let _ = std::io::Read::read_to_end(&mut out, &mut buf);
                buf
            })
        });
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            match child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) if Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(50));
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return String::new();
                }
            }
        }
        reader
            .and_then(|h| h.join().ok())
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_default()
    };

    thread::Builder::new()
        .name("rulo-codexbar-quota".to_string())
        .spawn(move || {
            loop {
                for agent in wanted() {
                    let found = poll_providers(&[agent], &run);
                    if !found.is_empty() {
                        let mut map = quotas.lock();
                        for (kind, mut incoming) in found {
                            if let Some(prev) = map.get(&kind)
                                && prev.rate_limited
                                && incoming.used_percent.is_none()
                            {
                                incoming.rate_limited = true;
                            }
                            map.insert(kind, incoming);
                        }
                    }
                }
                thread::sleep(Duration::from_secs(45));
            }
        })
        .ok();
}

/// Parses `codexbar usage --json-only` JSON array for Antigravity, Claude, Codex, OpenCode, Gemini.
pub fn parse_codexbar_json(raw: &str, now: Instant) -> Vec<(AgentKind, AgentQuota)> {
    // Strip any non-JSON preamble (even log lines containing `[WARN]`) before the JSON array.
    let Some(items) = raw.match_indices('[').find_map(|(idx, _)| {
        match serde_json::from_str::<Value>(&raw[idx..]).ok()? {
            Value::Array(arr) => Some(arr),
            _ => None,
        }
    }) else {
        return Vec::new();
    };

    let mut results = Vec::new();
    for item in items {
        if item.get("error").is_some() {
            continue;
        }
        let Some(provider) = item.get("provider").and_then(|v| v.as_str()) else {
            continue;
        };
        let agent = match provider.to_ascii_lowercase().as_str() {
            "antigravity" | "agy" => AgentKind::Agy,
            "claude" => AgentKind::Claude,
            "codex" => AgentKind::Codex,
            "opencode" | "opencodego" => AgentKind::OpenCode,
            "gemini" => AgentKind::Gemini,
            _ => continue,
        };

        let Some(usage) = item.get("usage") else {
            continue;
        };

        if let Some(mut quota) = extract_usage_from_codexbar(usage, now) {
            if item
                .get("credits")
                .and_then(|c| c.get("creditsAvailable"))
                .and_then(|v| v.as_bool())
                == Some(true)
            {
                quota.credits = item
                    .get("credits")
                    .and_then(|c| c.get("remaining"))
                    .and_then(|v| v.as_f64());
            }
            results.push((agent, quota));
        }
    }
    results
}

fn extract_usage_from_codexbar(usage: &Value, now: Instant) -> Option<AgentQuota> {
    let mut quota = extract_headline_from_codexbar(usage, now)?;
    let (five_hour, weekly, extra) = collect_codexbar_windows(usage);
    quota.five_hour = five_hour;
    quota.weekly = weekly;
    quota.extra = extra;
    quota.plan = usage
        .get("loginMethod")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    if let Some(cost) = usage.get("providerCost").filter(|v| v.is_object()) {
        let used = cost.get("used").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let limit = cost.get("limit").and_then(|v| v.as_f64()).unwrap_or(0.0);
        if limit > 0.0 {
            quota.cost = Some(QuotaCost {
                used,
                limit,
                currency: cost
                    .get("currencyCode")
                    .and_then(|v| v.as_str())
                    .unwrap_or("USD")
                    .to_string(),
                period: cost
                    .get("period")
                    .and_then(|v| v.as_str())
                    .map(str::to_string),
            });
        }
    }
    Some(quota)
}

fn window_from_json(win: &Value) -> Option<(QuotaWindow, Option<u64>)> {
    let used = win.get("usedPercent").and_then(|v| v.as_f64())?;
    let epoch = win
        .get("resetsAt")
        .and_then(|v| v.as_str())
        .and_then(parse_iso8601_utc_to_unix)
        .filter(|e| *e > 86_400);
    let minutes = win.get("windowMinutes").and_then(|v| v.as_u64());
    Some((
        QuotaWindow {
            used_percent: (used as f32).clamp(0.0, 100.0),
            resets_in: extract_reset_label(win),
            resets_at: epoch,
        },
        minutes,
    ))
}

/// Splits the real windows of a CodexBar `usage` object into the 5h / weekly slots (by window
/// length; without a length `primary` is the short window and `secondary` the weekly one) plus
/// the named per-model windows. Slots left empty by primary/secondary are filled from extra
/// windows whose usage is known.
fn collect_codexbar_windows(
    usage: &Value,
) -> (
    Option<QuotaWindow>,
    Option<QuotaWindow>,
    Vec<QuotaNamedWindow>,
) {
    let mut five_hour: Option<QuotaWindow> = None;
    let mut weekly: Option<QuotaWindow> = None;
    let mut place = |slot: Option<WindowSlot>, w: QuotaWindow| match slot {
        Some(WindowSlot::FiveHour) if five_hour.is_none() => five_hour = Some(w),
        Some(WindowSlot::Weekly) if weekly.is_none() => weekly = Some(w),
        _ => {}
    };
    for (key, default_slot) in [
        ("primary", WindowSlot::FiveHour),
        ("secondary", WindowSlot::Weekly),
    ] {
        if let Some((w, minutes)) = usage
            .get(key)
            .filter(|v| v.is_object())
            .and_then(window_from_json)
        {
            let slot = match minutes {
                Some(m) => slot_for_minutes(m),
                None => Some(default_slot),
            };
            place(slot, w);
        }
    }
    let mut extra = Vec::new();
    if let Some(extras) = usage.get("extraRateWindows").and_then(|v| v.as_array()) {
        for e in extras {
            let Some((w, minutes)) = e
                .get("window")
                .filter(|v| v.is_object())
                .and_then(window_from_json)
            else {
                continue;
            };
            if e.get("usageKnown").and_then(|v| v.as_bool()) == Some(false) {
                continue;
            }
            place(minutes.and_then(slot_for_minutes), w.clone());
            if let Some(title) = e.get("title").and_then(|v| v.as_str()) {
                extra.push(QuotaNamedWindow {
                    title: title.to_string(),
                    window: w,
                });
            }
        }
    }
    (five_hour, weekly, extra)
}

fn extract_headline_from_codexbar(usage: &Value, now: Instant) -> Option<AgentQuota> {
    // 1. Primary rate window (e.g. Antigravity 5h window, Claude 5h, Codex 5h)
    if let Some(primary) = usage.get("primary").filter(|v| v.is_object()) {
        if let Some(used) = primary.get("usedPercent").and_then(|v| v.as_f64()) {
            let resets_in = extract_reset_label(primary);
            let window_label = primary
                .get("windowMinutes")
                .and_then(|v| v.as_u64())
                .map(format_window_minutes);
            let used_f = (used as f32).clamp(0.0, 100.0);
            return Some(AgentQuota {
                used_percent: Some(used_f),
                resets_in,
                window_label,
                rate_limited: used_f >= 99.5,
                updated_at: Some(now),
                ..Default::default()
            });
        }
    }

    // 2. Secondary rate window (e.g. Codex weekly window when primary is null)
    if let Some(secondary) = usage.get("secondary").filter(|v| v.is_object()) {
        if let Some(used) = secondary.get("usedPercent").and_then(|v| v.as_f64()) {
            let resets_in = extract_reset_label(secondary);
            let window_label = secondary
                .get("windowMinutes")
                .and_then(|v| v.as_u64())
                .map(format_window_minutes);
            let used_f = (used as f32).clamp(0.0, 100.0);
            return Some(AgentQuota {
                used_percent: Some(used_f),
                resets_in,
                window_label,
                rate_limited: used_f >= 99.5,
                updated_at: Some(now),
                ..Default::default()
            });
        }
    }

    // 3. Extra rate windows (first non-empty window)
    if let Some(extras) = usage.get("extraRateWindows").and_then(|v| v.as_array()) {
        for extra in extras {
            if let Some(win) = extra.get("window").filter(|v| v.is_object()) {
                if let Some(used) = win.get("usedPercent").and_then(|v| v.as_f64()) {
                    let used_f = (used as f32).clamp(0.0, 100.0);
                    return Some(AgentQuota {
                        used_percent: Some(used_f),
                        resets_in: extract_reset_label(win),
                        window_label: extra
                            .get("title")
                            .and_then(|v| v.as_str())
                            .map(str::to_string),
                        rate_limited: used_f >= 99.5,
                        updated_at: Some(now),
                        ..Default::default()
                    });
                }
            }
        }
    }

    // 4. Provider cost cap (e.g. Claude Monthly cap: used / limit USD)
    if let Some(cost) = usage.get("providerCost").filter(|v| v.is_object()) {
        let used = cost.get("used").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let limit = cost.get("limit").and_then(|v| v.as_f64()).unwrap_or(0.0);
        if limit > 0.0 {
            let pct = ((used / limit) * 100.0).clamp(0.0, 100.0) as f32;
            let period = cost
                .get("period")
                .and_then(|v| v.as_str())
                .map(str::to_string);
            let currency = cost
                .get("currencyCode")
                .and_then(|v| v.as_str())
                .unwrap_or("USD");
            return Some(AgentQuota {
                used_percent: Some(pct),
                resets_in: Some(format!("{used:.0}/{limit:.0} {currency}")),
                window_label: period,
                rate_limited: pct >= 99.5,
                updated_at: Some(now),
                ..Default::default()
            });
        }
    }

    None
}

fn extract_reset_label(window: &Value) -> Option<String> {
    if let Some(iso) = window.get("resetsAt").and_then(|v| v.as_str()) {
        if let Some(epoch) = parse_iso8601_utc_to_unix(iso) {
            if epoch > 86_400 {
                if let Some(delta) = format_unix_reset_delta(epoch) {
                    return Some(delta);
                }
            }
        }
    }
    window
        .get("resetDescription")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 32)
        .map(str::to_string)
}

fn format_window_minutes(mins: u64) -> String {
    if mins >= 10_080 {
        "week".to_string()
    } else if mins >= 1_440 {
        format!("{}d", mins / 1_440)
    } else if mins >= 60 {
        format!("{}h", mins / 60)
    } else {
        format!("{mins}m")
    }
}

/// Parses RFC3339/ISO-8601 UTC timestamps (`YYYY-MM-DDTHH:MM:SSZ`) into Unix epoch seconds.
pub fn parse_iso8601_utc_to_unix(s: &str) -> Option<u64> {
    let s = s.trim().strip_suffix('Z')?;
    let (date, time) = s.split_once('T')?;
    let mut d = date.split('-');
    let year: i64 = d.next()?.parse().ok()?;
    let month: i64 = d.next()?.parse().ok()?;
    let day: i64 = d.next()?.parse().ok()?;

    let time_main = time.split('.').next()?;
    let mut t = time_main.split(':');
    let hour: i64 = t.next()?.parse().ok()?;
    let min: i64 = t.next()?.parse().ok()?;
    let sec: i64 = t.next()?.parse().ok()?;

    // Howard Hinnant civil-from-days algorithm
    let y = year - if month <= 2 { 1 } else { 0 };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = month + if month > 2 { -3 } else { 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let total = days * 86_400 + hour * 3_600 + min * 60 + sec;
    if total >= 0 { Some(total as u64) } else { None }
}

fn claude_week_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)\b(week|session|5h|daily)\b[^\n]{0,36}?(\d{1,3}(?:\.\d+)?)\s*%(?:[^\n]{0,16}?([0-9]+[dhms](?:\s+[0-9]+[dhms])?))?",
        )
        .expect("valid regex")
    })
}

fn generic_used_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)(\d{1,3}(?:\.\d+)?)\s*%\s*(used|left|remaining|available|quota)\b")
            .expect("valid regex")
    })
}

fn label_before_pct_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)\b(quota|usage|remaining|limit|credits)\s*[:=]?\s*(\d{1,3}(?:\.\d+)?)\s*%")
            .expect("valid regex")
    })
}

/// True when the text right after a percentage talks about the context window
/// (`58% context left`), which is not API quota.
fn is_context_window_pct(tail: &str, pct_end: usize) -> bool {
    tail[pct_end..]
        .trim_start_matches(|c: char| c == '%' || c.is_whitespace())
        .to_ascii_lowercase()
        .starts_with("context")
}

/// Parses live quota percentages rendered in agent TUI footers (e.g. Claude's `week ━━━ 15% ↺ 5d 11h`).
pub fn parse_terminal_quota_bar(
    _agent: AgentKind,
    screen_text: &str,
) -> Option<(f32, Option<String>, Option<String>)> {
    let lines: Vec<&str> = screen_text.lines().collect();
    let start = lines.len().saturating_sub(12);
    let tail = lines[start..].join("\n");

    if let Some(caps) = claude_week_re().captures(&tail) {
        let window = caps.get(1).map(|m| m.as_str().to_ascii_lowercase());
        let pct: f32 = caps.get(2)?.as_str().parse().ok()?;
        if pct <= 100.0 && !is_context_window_pct(&tail, caps.get(2)?.end()) {
            let reset = caps.get(3).map(|m| m.as_str().trim().to_string());
            return Some((pct, reset, window));
        }
    }

    if let Some(caps) = generic_used_re().captures(&tail) {
        let pct: f32 = caps.get(1)?.as_str().parse().ok()?;
        let kind = caps.get(2)?.as_str().to_ascii_lowercase();
        if pct <= 100.0 {
            let used = if kind == "left" || kind == "remaining" || kind == "available" {
                (100.0 - pct).clamp(0.0, 100.0)
            } else {
                pct
            };
            return Some((used, None, Some(kind)));
        }
    }

    if let Some(caps) = label_before_pct_re().captures(&tail) {
        let kind = caps.get(1)?.as_str().to_ascii_lowercase();
        let pct: f32 = caps.get(2)?.as_str().parse().ok()?;
        if pct <= 100.0 && !is_context_window_pct(&tail, caps.get(2)?.end()) {
            let used = if kind == "remaining" || kind == "quota" || kind == "credits" {
                (100.0 - pct).clamp(0.0, 100.0)
            } else {
                pct
            };
            return Some((used, None, Some(kind)));
        }
    }

    None
}

fn codex_used_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#""rate_limits":\{[^\n]*?"(?:primary|secondary)":\{[^\n]*?"used_percent":([0-9]+(?:\.[0-9]+)?)"#)
            .expect("valid regex")
    })
}

fn codex_resets_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#""(?:primary|secondary)":\{[^\n]*?"resets_at":([0-9]+)"#).expect("valid regex")
    })
}

fn find_json_key<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    match v {
        Value::Object(m) => m
            .get(key)
            .or_else(|| m.values().find_map(|c| find_json_key(c, key))),
        _ => None,
    }
}

/// Reads the real `primary` / `secondary` rate windows of a Codex session `rate_limits` line
/// into the 5h / weekly slots (by `window_minutes`; without it primary is 5h, secondary weekly).
fn codex_windows_from_line(line: &str) -> (Option<QuotaWindow>, Option<QuotaWindow>) {
    let Ok(v) = serde_json::from_str::<Value>(line) else {
        return (None, None);
    };
    let Some(limits) = find_json_key(&v, "rate_limits") else {
        return (None, None);
    };
    let mut five_hour = None;
    let mut weekly = None;
    for (key, default_slot) in [
        ("primary", WindowSlot::FiveHour),
        ("secondary", WindowSlot::Weekly),
    ] {
        let Some(w) = limits.get(key).filter(|w| w.is_object()) else {
            continue;
        };
        let Some(used) = w.get("used_percent").and_then(|u| u.as_f64()) else {
            continue;
        };
        let epoch = w.get("resets_at").and_then(|r| r.as_u64());
        let win = QuotaWindow {
            used_percent: (used as f32).clamp(0.0, 100.0),
            resets_in: epoch.and_then(format_unix_reset_delta),
            resets_at: epoch,
        };
        let slot = match w.get("window_minutes").and_then(|m| m.as_u64()) {
            Some(m) => slot_for_minutes(m),
            None => Some(default_slot),
        };
        match slot {
            Some(WindowSlot::FiveHour) if five_hour.is_none() => five_hour = Some(win),
            Some(WindowSlot::Weekly) if weekly.is_none() => weekly = Some(win),
            _ => {}
        }
    }
    (five_hour, weekly)
}

fn read_latest_codex_quota(now: Instant) -> Option<AgentQuota> {
    let home = std::env::var("HOME").ok()?;
    let sessions_root = PathBuf::from(home).join(".codex").join("sessions");
    let latest_file = find_most_recent_jsonl(&sessions_root)?;
    read_codex_quota_from_file(&latest_file, now)
}

fn read_codex_quota_from_file(latest_file: &Path, now: Instant) -> Option<AgentQuota> {
    let mut file = File::open(latest_file).ok()?;
    let len = file.metadata().ok()?.len();
    let tail_bytes: u64 = 256 * 1024;
    if len > tail_bytes {
        file.seek(SeekFrom::End(-(tail_bytes as i64))).ok()?;
    }
    let mut raw = Vec::new();
    file.read_to_end(&mut raw).ok()?;
    // The seek may land mid UTF-8 char (and mid line): decode lossily and drop the
    // first, possibly partial, line.
    let decoded = String::from_utf8_lossy(&raw);
    let buf: &str = if len > tail_bytes {
        decoded.split_once('\n').map(|(_, rest)| rest).unwrap_or("")
    } else {
        &decoded
    };

    for line in buf.lines().rev() {
        if !line.contains("\"rate_limits\"") {
            continue;
        }
        if let Some(caps) = codex_used_re().captures(line) {
            if let Ok(used) = caps[1].parse::<f32>() {
                let resets_in = codex_resets_re()
                    .captures(line)
                    .and_then(|c| c[1].parse::<u64>().ok())
                    .and_then(format_unix_reset_delta);
                let (five_hour, weekly) = codex_windows_from_line(line);
                return Some(AgentQuota {
                    used_percent: Some(used.clamp(0.0, 100.0)),
                    resets_in,
                    window_label: Some("codex".to_string()),
                    rate_limited: used >= 99.5,
                    updated_at: Some(now),
                    five_hour,
                    weekly,
                    ..Default::default()
                });
            }
        }
    }
    None
}

fn find_most_recent_jsonl(root: &Path) -> Option<PathBuf> {
    if !root.is_dir() {
        return None;
    }
    let newest_year = newest_subdir(root)?;
    let newest_month = newest_subdir(&newest_year)?;
    let newest_day = newest_subdir(&newest_month)?;

    let mut best: Option<(SystemTime, PathBuf)> = None;
    for entry in fs::read_dir(&newest_day).ok()?.flatten() {
        let p = entry.path();
        if p.extension().and_then(|e| e.to_str()) != Some("jsonl") {
            continue;
        }
        let mtime = entry
            .metadata()
            .and_then(|m| m.modified())
            .unwrap_or(UNIX_EPOCH);
        if best.as_ref().map(|(t, _)| mtime > *t).unwrap_or(true) {
            best = Some((mtime, p));
        }
    }
    best.map(|(_, p)| p)
}

fn newest_subdir(dir: &Path) -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();
    dirs.pop()
}

fn format_unix_reset_delta(reset_epoch: u64) -> Option<String> {
    let now_secs = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
    if reset_epoch <= now_secs {
        return Some("resetting".to_string());
    }
    let rem = reset_epoch - now_secs;
    let days = rem / 86_400;
    let hours = (rem % 86_400) / 3_600;
    let mins = (rem % 3_600) / 60;
    if days > 0 {
        Some(format!("{days}d {hours}h"))
    } else if hours > 0 {
        Some(format!("{hours}h {mins}m"))
    } else {
        Some(format!("{mins}m"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_claude_footer_week_quota() {
        let text = "❯ \n▸▸ auto mode on ·      week ━━━━━━━ 15% ↺ 5d 11h · narrator off";
        let (used, reset, win) = parse_terminal_quota_bar(AgentKind::Claude, text).unwrap();
        assert!((used - 15.0).abs() < 0.01);
        assert_eq!(reset.as_deref(), Some("5d 11h"));
        assert_eq!(win.as_deref(), Some("week"));
    }

    #[test]
    fn parses_remaining_percentage_lines() {
        let text = "Codex status: 32% left in current window";
        let (used, _, _) = parse_terminal_quota_bar(AgentKind::Codex, text).unwrap();
        assert!((used - 68.0).abs() < 0.01);
    }

    #[test]
    fn parses_codexbar_json_for_antigravity_codex_and_claude() {
        let sample = r#"[
            {"provider":"antigravity","usage":{"primary":{"usedPercent":32.42,"windowMinutes":300,"resetsAt":"2099-01-01T00:00:00Z"}}},
            {"provider":"codex","usage":{"primary":null,"secondary":{"usedPercent":17,"windowMinutes":10080,"resetDescription":"Dec 8 at 9:00 AM"}}},
            {"provider":"claude","usage":{"primary":null,"secondary":null,"providerCost":{"used":8,"limit":40,"currencyCode":"USD","period":"Monthly cap"}}},
            {"provider":"opencode","error":{"message":"HTTP 410"}}
        ]"#;
        let parsed = parse_codexbar_json(sample, Instant::now());
        assert_eq!(parsed.len(), 3);

        let agy = parsed.iter().find(|(a, _)| *a == AgentKind::Agy).unwrap();
        assert!((agy.1.used_percent.unwrap() - 32.42).abs() < 0.05);
        assert_eq!(agy.1.window_label.as_deref(), Some("5h"));

        let codex = parsed.iter().find(|(a, _)| *a == AgentKind::Codex).unwrap();
        assert!((codex.1.used_percent.unwrap() - 17.0).abs() < 0.05);
        assert_eq!(codex.1.window_label.as_deref(), Some("week"));

        let claude = parsed
            .iter()
            .find(|(a, _)| *a == AgentKind::Claude)
            .unwrap();
        assert!((claude.1.used_percent.unwrap() - 20.0).abs() < 0.05);
        assert_eq!(claude.1.resets_in.as_deref(), Some("8/40 USD"));
    }

    #[test]
    fn context_window_percentages_are_not_quota() {
        assert!(parse_terminal_quota_bar(AgentKind::Codex, "gpt-5 · 58% context left").is_none());
        assert!(parse_terminal_quota_bar(AgentKind::Codex, "100% context left").is_none());
        assert!(parse_terminal_quota_bar(AgentKind::Claude, "session 58% context left").is_none());
        let (used, _, _) = parse_terminal_quota_bar(AgentKind::Codex, "32% left").unwrap();
        assert!((used - 68.0).abs() < 0.01);
    }

    #[test]
    fn codex_tail_read_survives_seek_into_multibyte_char() {
        let dir = std::env::temp_dir().join(format!("rulo-quota-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("s.jsonl");
        let mut json = String::from(
            r#"{"payload":{"rate_limits":{"primary":{"used_percent":42.5,"resets_at":4102444800}}}}"#,
        );
        if json.len() % 2 == 0 {
            json.push(' ');
        }
        let filler = "é".repeat(200_000);
        std::fs::write(&path, format!("{filler}\n{json}\n")).unwrap();
        let q = read_codex_quota_from_file(&path, Instant::now());
        let _ = std::fs::remove_dir_all(&dir);
        let q = q.expect("quota must survive a mid-char seek");
        assert!((q.used_percent.unwrap() - 42.5).abs() < 0.01);
        assert!(!q.rate_limited);
    }

    #[test]
    fn codexbar_splits_real_windows_into_five_hour_and_weekly() {
        let sample = r#"[
            {"provider":"claude","usage":{"loginMethod":"Pro",
              "primary":{"windowMinutes":300,"usedPercent":13,"resetsAt":"2099-01-01T00:00:00Z"},
              "secondary":{"windowMinutes":10080,"usedPercent":15,"resetDescription":"Dec 13"}}},
            {"provider":"codex","credits":{"remaining":4.5,"creditsAvailable":true},
              "usage":{"primary":null,"secondary":{"usedPercent":100,"windowMinutes":10080}}},
            {"provider":"antigravity","usage":{
              "primary":{"usedPercent":100,"windowMinutes":10080},
              "extraRateWindows":[
                {"title":"Gemini 5-hour","usageKnown":false,"window":{"usedPercent":0,"windowMinutes":300}},
                {"title":"Claude/GPT 5-hour","window":{"usedPercent":25,"windowMinutes":300}}]}}
        ]"#;
        let parsed = parse_codexbar_json(sample, Instant::now());
        let get = |a| parsed.iter().find(|(k, _)| *k == a).unwrap().1.clone();
        let claude = get(AgentKind::Claude);
        assert_eq!(claude.five_hour.as_ref().unwrap().used_percent, 13.0);
        assert_eq!(claude.weekly.as_ref().unwrap().used_percent, 15.0);
        assert!(claude.five_hour.as_ref().unwrap().resets_at.is_some());
        assert_eq!(claude.plan.as_deref(), Some("Pro"));
        // Existing headline value is unchanged (primary wins).
        assert_eq!(claude.used_percent, Some(13.0));
        let codex = get(AgentKind::Codex);
        assert!(codex.five_hour.is_none());
        assert_eq!(codex.weekly.as_ref().unwrap().used_percent, 100.0);
        assert_eq!(codex.credits, Some(4.5));
        let agy = get(AgentKind::Agy);
        // Unknown-usage extra window is ignored; the known one fills the empty 5h slot.
        assert_eq!(agy.five_hour.as_ref().unwrap().used_percent, 25.0);
        assert_eq!(agy.weekly.as_ref().unwrap().used_percent, 100.0);
        assert_eq!(agy.extra.len(), 1);
    }

    #[test]
    fn window_slots_follow_real_window_length() {
        assert_eq!(slot_for_minutes(300), Some(WindowSlot::FiveHour));
        assert_eq!(slot_for_minutes(10_080), Some(WindowSlot::Weekly));
        assert_eq!(slot_for_minutes(1_440), None);
        assert_eq!(slot_for_label("week"), Some(WindowSlot::Weekly));
        assert_eq!(slot_for_label("session"), Some(WindowSlot::FiveHour));
        assert_eq!(slot_for_label("codex"), None);
    }

    #[test]
    fn codex_session_line_yields_both_windows() {
        let line = r#"{"payload":{"rate_limits":{"primary":{"used_percent":10.0,"window_minutes":300,"resets_at":4102444800},"secondary":{"used_percent":40.0,"window_minutes":10080,"resets_at":4102444800}}}}"#;
        let (h, w) = codex_windows_from_line(line);
        assert_eq!(h.unwrap().used_percent, 10.0);
        let w = w.unwrap();
        assert_eq!(w.used_percent, 40.0);
        assert_eq!(w.resets_at, Some(4_102_444_800));
    }

    #[test]
    fn only_the_wanted_providers_are_asked_for() {
        let mut asked = Vec::new();
        let got = poll_providers(&[AgentKind::Codex, AgentKind::Agy, AgentKind::Shell], |p| {
            asked.push(p.to_string());
            format!(r#"[{{"provider":"{p}","usage":{{"primary":{{"usedPercent":12}}}}}}]"#)
        });
        assert_eq!(asked, ["codex", "antigravity"]);
        let agents: Vec<_> = got.iter().map(|(a, _)| *a).collect();
        assert_eq!(agents, [AgentKind::Codex, AgentKind::Agy]);
    }

    #[test]
    fn opencode_falls_back_to_its_paid_plan() {
        let mut asked = Vec::new();
        poll_providers(&[AgentKind::OpenCode], |p| {
            asked.push(p.to_string());
            r#"[{"provider":"opencode","error":{"message":"no cookie"}}]"#.into()
        });
        assert_eq!(asked, ["opencode", "opencodego"]);
    }

    #[test]
    fn a_new_tracker_reads_no_files_and_starts_no_poller() {
        let t = QuotaTracker::new();
        assert!(t.last_disk_poll.is_none(), "new() must not read disk");
        assert!(t.quotas.lock().is_empty());
        assert_eq!(
            Arc::strong_count(&t.quotas),
            1,
            "no poller thread may hold the quotas"
        );
    }

    #[test]
    fn a_limit_that_no_chat_shows_any_more_does_not_count_as_used_up() {
        let mut t = QuotaTracker::new();
        let start = Instant::now();
        let mut look = |status, after| {
            t.observe_pane(
                AgentKind::Claude,
                status,
                "",
                start + Duration::from_secs(after),
            );
            t.get(AgentKind::Claude).remaining_percent()
        };
        assert_eq!(look(AgentStatus::RateLimited, 0), Some(0.0));
        // Another chat of the same agent may be idle while the first one is still stopped.
        assert_eq!(look(AgentStatus::Idle, 5), Some(0.0));
        assert_eq!(look(AgentStatus::Idle, 20), None);
    }

    #[test]
    fn terminal_footer_week_fills_only_weekly_slot() {
        let mut t = QuotaTracker {
            quotas: Arc::new(Mutex::new(HashMap::new())),
            last_disk_poll: None,
            limit_seen: HashMap::new(),
        };
        t.observe_pane(
            AgentKind::Claude,
            AgentStatus::Idle,
            "week ━━━━━━━ 15% ↺ 5d 11h",
            Instant::now(),
        );
        let q = t.get(AgentKind::Claude);
        assert_eq!(q.weekly.unwrap().used_percent, 15.0);
        assert!(q.five_hour.is_none());
        assert_eq!(q.used_percent, Some(15.0));
    }

    #[test]
    fn codexbar_json_ignores_bracketed_log_preamble_and_multi_pane_limit_persists() {
        let raw = "[WARN] keychain slow\n[{\"provider\":\"claude\",\"usage\":{\"primary\":{\"usedPercent\":42}}}]";
        let parsed = parse_codexbar_json(raw, Instant::now());
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].0, AgentKind::Claude);
        assert_eq!(parsed[0].1.used_percent, Some(42.0));

        let mut t = QuotaTracker::new();
        let start = Instant::now();
        t.observe_pane(AgentKind::Claude, AgentStatus::RateLimited, "", start);
        // A second Claude pane still Working within LIMIT_MEMORY must not wipe rate_limited.
        t.observe_pane(
            AgentKind::Claude,
            AgentStatus::Working,
            "",
            start + Duration::from_secs(3),
        );
        assert!(t.get(AgentKind::Claude).rate_limited);
        assert_eq!(t.get(AgentKind::Claude).remaining_percent(), Some(0.0));
    }
}
