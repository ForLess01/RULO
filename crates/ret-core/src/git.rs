use parking_lot::Mutex;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Sender};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GitRepoStats {
    pub branch: Option<String>,
    pub added: u32,
    pub deleted: u32,
}

struct CacheEntry {
    updated_at: Instant,
    stats: GitRepoStats,
    pending: bool,
}

/// Lock-free (non-blocking) Git stats cache:
/// - Reads `.git/HEAD` directly from disk (~5µs, zero subprocesses) for instant branch names.
/// - Runs `git diff --numstat` asynchronously on a single background worker thread so
///   the main daemon mutex is NEVER stalled by spawning `git` subprocesses.
pub struct GitStatsCache {
    entries: Arc<Mutex<HashMap<PathBuf, CacheEntry>>>,
    tx: Option<Sender<PathBuf>>,
    ttl: Duration,
}

impl Default for GitStatsCache {
    fn default() -> Self {
        Self::new()
    }
}

impl GitStatsCache {
    pub fn new() -> Self {
        let entries: Arc<Mutex<HashMap<PathBuf, CacheEntry>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let (tx, rx) = mpsc::channel::<PathBuf>();
        let worker_entries = Arc::clone(&entries);

        let spawned = thread::Builder::new()
            .name("ret-git-stats".to_string())
            .spawn(move || {
                while let Ok(repo_dir) = rx.recv() {
                    let stats = compute_git_stats(&repo_dir);
                    let now = Instant::now();
                    let mut map = worker_entries.lock();
                    map.insert(
                        repo_dir,
                        CacheEntry {
                            updated_at: now,
                            stats,
                            pending: false,
                        },
                    );
                }
            })
            .is_ok();

        Self {
            entries,
            tx: if spawned { Some(tx) } else { None },
            ttl: Duration::from_secs(15),
        }
    }

    /// Returns cached Git stats immediately without ever spawning a subprocess on the caller thread.
    /// When `refresh_diff` is true and the cache entry is missing or stale, schedules an async
    /// background diff refresh while returning the live branch name read directly from `.git/HEAD`.
    pub fn get_for_cwd(&mut self, cwd: &Path, now: Instant, refresh_diff: bool) -> GitRepoStats {
        let mut map = self.entries.lock();
        if let Some(entry) = map.get_mut(cwd) {
            let fresh = now.saturating_duration_since(entry.updated_at) < self.ttl;
            if fresh || entry.pending || !refresh_diff {
                return entry.stats.clone();
            }
            // Refresh branch immediately from `.git/HEAD` (~5µs) while diff updates asynchronously
            if let Some(fast_branch) = read_git_branch_fast(cwd) {
                entry.stats.branch = Some(fast_branch);
                entry.pending = true;
                if let Some(ref tx) = self.tx {
                    let _ = tx.send(cwd.to_path_buf());
                }
            } else {
                entry.stats = GitRepoStats::default();
                entry.updated_at = now;
            }
            return entry.stats.clone();
        }

        // First lookup for this directory: fast `.git/HEAD` read (zero subprocesses!)
        let Some(fast_branch) = read_git_branch_fast(cwd) else {
            map.insert(
                cwd.to_path_buf(),
                CacheEntry {
                    updated_at: now,
                    stats: GitRepoStats::default(),
                    pending: false,
                },
            );
            return GitRepoStats::default();
        };

        let initial = GitRepoStats {
            branch: Some(fast_branch),
            added: 0,
            deleted: 0,
        };
        let queued = refresh_diff && self.tx.as_ref().is_some_and(|tx| tx.send(cwd.to_path_buf()).is_ok());
        map.insert(
            cwd.to_path_buf(),
            CacheEntry {
                updated_at: if queued { now } else { now - self.ttl },
                stats: initial.clone(),
                pending: queued,
            },
        );
        initial
    }
}

/// Walks up from `cwd` to locate the `.git` directory (handling worktrees & submodules)
/// and parses `HEAD` directly without spawning `git`.
pub fn read_git_branch_fast(cwd: &Path) -> Option<String> {
    if !cwd.is_dir() {
        return None;
    }
    let mut cur = Some(cwd);
    let mut git_dir = None;
    while let Some(dir) = cur {
        let dot_git = dir.join(".git");
        if dot_git.is_dir() {
            git_dir = Some(dot_git);
            break;
        }
        if dot_git.is_file() {
            // Worktree or submodule: `.git` contains `gitdir: <path>`
            if let Ok(content) = fs::read_to_string(&dot_git) {
                if let Some(rel) = content.trim().strip_prefix("gitdir:") {
                    let rel_path = PathBuf::from(rel.trim());
                    let resolved = if rel_path.is_absolute() {
                        rel_path
                    } else {
                        dir.join(rel_path)
                    };
                    if resolved.is_dir() {
                        git_dir = Some(resolved);
                        break;
                    }
                }
            }
        }
        cur = dir.parent();
    }

    let head_path = git_dir?.join("HEAD");
    let head = fs::read_to_string(head_path).ok()?;
    let trimmed = head.trim();
    if let Some(ref_path) = trimmed.strip_prefix("ref:") {
        let r = ref_path.trim();
        let branch = r
            .strip_prefix("refs/heads/")
            .or_else(|| r.strip_prefix("refs/tags/"))
            .unwrap_or(r);
        if !branch.is_empty() {
            return Some(branch.to_string());
        }
    } else if trimmed.len() >= 7 && trimmed.chars().all(|c| c.is_ascii_hexdigit()) {
        return Some(trimmed[..7].to_string());
    }
    None
}

fn compute_git_stats(cwd: &Path) -> GitRepoStats {
    let Some(branch) = read_git_branch_fast(cwd) else {
        return GitRepoStats::default();
    };

    // Diff against HEAD covers both staged and unstaged changes to tracked files
    let diff_out = Command::new("git")
        .args(["-C", &cwd.to_string_lossy(), "diff", "--numstat", "HEAD"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();

    let (added, deleted) = match diff_out {
        Ok(out) if out.status.success() => {
            parse_numstat(&String::from_utf8_lossy(&out.stdout))
        }
        _ => {
            // Unborn HEAD fallback (brand-new repo with no commits yet)
            let staged = Command::new("git")
                .args(["-C", &cwd.to_string_lossy(), "diff", "--cached", "--numstat"])
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .output()
                .ok()
                .filter(|o| o.status.success())
                .map(|o| parse_numstat(&String::from_utf8_lossy(&o.stdout)))
                .unwrap_or((0, 0));
            let unstaged = Command::new("git")
                .args(["-C", &cwd.to_string_lossy(), "diff", "--numstat"])
                .stdin(Stdio::null())
                .stderr(Stdio::null())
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

    #[test]
    fn reads_current_repo_branch_fast_without_spawning_git() {
        let cwd = std::env::current_dir().unwrap();
        let branch = read_git_branch_fast(&cwd);
        assert!(branch.is_some(), "expected fast git branch detection in repo");
    }
}
