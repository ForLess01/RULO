use crate::types::{AgentKind, AgentStatus};
use regex::Regex;
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone)]
pub struct AgentQuota {
    /// Percentage of quota used (`0.0..=100.0`), if known.
    pub used_percent: Option<f32>,
    /// Human-readable reset window (e.g. `"5d 11h"` or `"42m"`).
    pub resets_in: Option<String>,
    /// Window label (e.g. `"week"`, `"5h"`, `"live"`).
    pub window_label: Option<String>,
    /// True if currently rate-limited.
    pub rate_limited: bool,
    pub updated_at: Option<Instant>,
}

impl Default for AgentQuota {
    fn default() -> Self {
        Self {
            used_percent: None,
            resets_in: None,
            window_label: None,
            rate_limited: false,
            updated_at: None,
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

pub struct QuotaTracker {
    quotas: HashMap<AgentKind, AgentQuota>,
    last_disk_poll: Option<Instant>,
}

impl Default for QuotaTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl QuotaTracker {
    pub fn new() -> Self {
        let mut tracker = Self {
            quotas: HashMap::new(),
            last_disk_poll: None,
        };
        tracker.poll_disk_sources(Instant::now());
        tracker
    }

    pub fn get(&self, agent: AgentKind) -> AgentQuota {
        self.quotas.get(&agent).cloned().unwrap_or_default()
    }

    /// Polls local CLI telemetry files (throttled to every 10 seconds).
    pub fn poll_disk_sources(&mut self, now: Instant) {
        if let Some(last) = self.last_disk_poll {
            if now.saturating_duration_since(last) < Duration::from_secs(10) {
                return;
            }
        }
        self.last_disk_poll = Some(now);

        if let Some(codex_q) = read_latest_codex_quota(now) {
            self.quotas.insert(AgentKind::Codex, codex_q);
        }
    }

    /// Updates quota metrics parsed directly from a live terminal screen & agent status.
    pub fn observe_pane(&mut self, agent: AgentKind, status: AgentStatus, screen_text: &str, now: Instant) {
        if !agent.is_ai_agent() {
            return;
        }
        let entry = self.quotas.entry(agent).or_default();

        if status == AgentStatus::RateLimited {
            entry.rate_limited = true;
            entry.used_percent = Some(100.0);
            entry.updated_at = Some(now);
            return;
        }

        if let Some((used_pct, reset, window)) = parse_terminal_quota_bar(agent, screen_text) {
            entry.used_percent = Some(used_pct);
            if reset.is_some() {
                entry.resets_in = reset;
            }
            if window.is_some() {
                entry.window_label = window;
            }
            entry.rate_limited = used_pct >= 99.5;
            entry.updated_at = Some(now);
        } else if status == AgentStatus::Working && entry.rate_limited {
            // Agent resumed working after a previous rate limit
            entry.rate_limited = false;
        }
    }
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
        Regex::new(r"(?i)(\d{1,3}(?:\.\d+)?)\s*%\s*(used|left|remaining|quota|context)\b")
            .expect("valid regex")
    })
}

/// Parses live quota percentages rendered in agent TUI footers (e.g. Claude's `week ━━━ 15% ↺ 5d 11h`).
pub fn parse_terminal_quota_bar(
    _agent: AgentKind,
    screen_text: &str,
) -> Option<(f32, Option<String>, Option<String>)> {
    let lines: Vec<&str> = screen_text.lines().collect();
    let start = lines.len().saturating_sub(10);
    let tail = lines[start..].join("\n");

    if let Some(caps) = claude_week_re().captures(&tail) {
        let window = caps.get(1).map(|m| m.as_str().to_ascii_lowercase());
        let pct: f32 = caps.get(2)?.as_str().parse().ok()?;
        if pct <= 100.0 {
            let reset = caps.get(3).map(|m| m.as_str().trim().to_string());
            return Some((pct, reset, window));
        }
    }

    if let Some(caps) = generic_used_re().captures(&tail) {
        let pct: f32 = caps.get(1)?.as_str().parse().ok()?;
        let kind = caps.get(2)?.as_str().to_ascii_lowercase();
        if pct <= 100.0 {
            let used = if kind == "left" || kind == "remaining" {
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
        Regex::new(r#""rate_limits":\{[^\n]*?"primary":\{[^\n]*?"used_percent":([0-9]+(?:\.[0-9]+)?)"#)
            .expect("valid regex")
    })
}

fn codex_resets_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#""primary":\{[^\n]*?"resets_at":([0-9]+)"#).expect("valid regex")
    })
}

fn read_latest_codex_quota(now: Instant) -> Option<AgentQuota> {
    let home = std::env::var("HOME").ok()?;
    let sessions_root = PathBuf::from(home).join(".codex").join("sessions");
    let latest_file = find_most_recent_jsonl(&sessions_root)?;

    let mut file = File::open(&latest_file).ok()?;
    let len = file.metadata().ok()?.len();
    let tail_bytes: u64 = 256 * 1024;
    if len > tail_bytes {
        file.seek(SeekFrom::End(-(tail_bytes as i64))).ok()?;
    }
    let mut buf = String::new();
    file.read_to_string(&mut buf).ok()?;

    // Scan matching lines from newest to oldest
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
                return Some(AgentQuota {
                    used_percent: Some(used.clamp(0.0, 100.0)),
                    resets_in,
                    window_label: Some("codex".to_string()),
                    rate_limited: used >= 99.5,
                    updated_at: Some(now),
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
    // Walk ~/.codex/sessions/YYYY/MM/DD picking lexicographically newest directories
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
}
