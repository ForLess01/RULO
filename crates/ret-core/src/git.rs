use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GitRepoStats {
    pub branch: Option<String>,
    pub added: u32,
    pub deleted: u32,
}

pub struct GitStatsCache {
    entries: HashMap<PathBuf, (Instant, GitRepoStats)>,
    ttl: Duration,
}

impl Default for GitStatsCache {
    fn default() -> Self {
        Self::new()
    }
}

impl GitStatsCache {
    pub fn new() -> Self {
        Self {
            entries: HashMap::new(),
            ttl: Duration::from_secs(8),
        }
    }

    pub fn get_for_cwd(&mut self, cwd: &Path, now: Instant) -> GitRepoStats {
        if let Some((ts, cached)) = self.entries.get(cwd) {
            if now.saturating_duration_since(*ts) < self.ttl {
                return cached.clone();
            }
        }
        let fresh = compute_git_stats(cwd);
        self.entries.insert(cwd.to_path_buf(), (now, fresh.clone()));
        fresh
    }
}

fn compute_git_stats(cwd: &Path) -> GitRepoStats {
    if !cwd.is_dir() {
        return GitRepoStats::default();
    }

    let branch_out = Command::new("git")
        .args(["-C", &cwd.to_string_lossy(), "rev-parse", "--abbrev-ref", "HEAD"])
        .output();

    let Ok(branch_out) = branch_out else {
        return GitRepoStats::default();
    };
    if !branch_out.status.success() {
        return GitRepoStats::default();
    }

    let mut branch = String::from_utf8_lossy(&branch_out.stdout)
        .trim()
        .to_string();
    if branch == "HEAD" {
        // Detached HEAD -> short commit hash
        if let Ok(short) = Command::new("git")
            .args(["-C", &cwd.to_string_lossy(), "rev-parse", "--short", "HEAD"])
            .output()
        {
            if short.status.success() {
                let s = String::from_utf8_lossy(&short.stdout).trim().to_string();
                if !s.is_empty() {
                    branch = s;
                }
            }
        }
    }
    if branch.is_empty() {
        return GitRepoStats::default();
    }

    // Diff against HEAD covers both staged and unstaged changes to tracked files
    let diff_out = Command::new("git")
        .args(["-C", &cwd.to_string_lossy(), "diff", "--numstat", "HEAD"])
        .output();

    let (added, deleted) = match diff_out {
        Ok(out) if out.status.success() => {
            parse_numstat(&String::from_utf8_lossy(&out.stdout))
        }
        _ => {
            // Unborn HEAD fallback (brand-new repo with no commits yet)
            let staged = Command::new("git")
                .args(["-C", &cwd.to_string_lossy(), "diff", "--cached", "--numstat"])
                .output()
                .ok()
                .filter(|o| o.status.success())
                .map(|o| parse_numstat(&String::from_utf8_lossy(&o.stdout)))
                .unwrap_or((0, 0));
            let unstaged = Command::new("git")
                .args(["-C", &cwd.to_string_lossy(), "diff", "--numstat"])
                .output()
                .ok()
                .filter(|o| o.status.success())
                .map(|o| parse_numstat(&String::from_utf8_lossy(&o.stdout)))
                .unwrap_or((0, 0));
            (staged.0 + unstaged.0, staged.1 + unstaged.1)
        }
    };

    GitRepoStats {
        branch: Some(branch),
        added,
        deleted,
    }
}

pub fn parse_numstat(output: &str) -> (u32, u32) {
    let mut added = 0u32;
    let mut deleted = 0u32;
    for line in output.lines() {
        let mut parts = line.split('\t');
        let Some(a_str) = parts.next() else {
            continue;
        };
        let Some(d_str) = parts.next() else {
            continue;
        };
        if let Ok(a) = a_str.trim().parse::<u32>() {
            added = added.saturating_add(a);
        }
        if let Ok(d) = d_str.trim().parse::<u32>() {
            deleted = deleted.saturating_add(d);
        }
    }
    (added, deleted)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_git_numstat_including_binary_files() {
        let sample = "14\t3\tsrc/main.rs\n-\t-\tassets/AppIcon.png\n28\t4\tsrc/ui.rs\n";
        assert_eq!(parse_numstat(sample), (42, 7));
    }
}
