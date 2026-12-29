use parking_lot::Mutex;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

const DEBOUNCE_WINDOW: Duration = Duration::from_millis(200);
const FALLBACK_TTL: Duration = Duration::from_secs(5);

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
    watched: bool,
    diff_loaded: bool,
}

enum WorkerMsg {
    Refresh { repo_root: PathBuf, immediate: bool },
}

/// Event-driven, non-blocking Git stats cache:
/// - Deduplicates work by canonical repository root (multiple panes in subdirectories share 1 watcher).
/// - Uses native macOS kernel FSEvents (zero extra crate dependencies) with a 200ms coalescing
///   debounce for near-instant (~250ms) updates and 0% CPU / zero subprocesses when idle.
/// - Runs `git diff --numstat HEAD` on a single background worker thread and invokes `on_update`
///   immediately whenever `(branch, added, deleted)` changes so the daemon broadcasts right away.
pub struct GitStatsCache {
    entries: Arc<Mutex<HashMap<PathBuf, CacheEntry>>>,
    cwd_to_root: HashMap<PathBuf, Option<(PathBuf, PathBuf)>>,
    watched_roots: HashSet<PathBuf>,
    #[cfg(target_os = "macos")]
    watchers: HashMap<PathBuf, macos_fsevents::RepoWatcher>,
    tx: Option<Sender<WorkerMsg>>,
}

impl Default for GitStatsCache {
    fn default() -> Self {
        Self::new(None)
    }
}

impl GitStatsCache {
    pub fn new(on_update: Option<Arc<dyn Fn() + Send + Sync>>) -> Self {
        let entries: Arc<Mutex<HashMap<PathBuf, CacheEntry>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let (tx, rx) = mpsc::channel::<WorkerMsg>();

        let worker_entries = Arc::clone(&entries);
        let spawned = thread::Builder::new()
            .name("rulo-git-stats".to_string())
            .spawn(move || {
                let mut pending_deadlines: HashMap<PathBuf, Instant> = HashMap::new();
                loop {
                    let msg = if pending_deadlines.is_empty() {
                        match rx.recv() {
                            Ok(m) => Some(m),
                            Err(_) => break,
                        }
                    } else {
                        let now = Instant::now();
                        let next_deadline =
                            pending_deadlines.values().copied().min().unwrap_or(now);
                        let wait = next_deadline.saturating_duration_since(now);
                        match rx.recv_timeout(wait) {
                            Ok(m) => Some(m),
                            Err(RecvTimeoutError::Timeout) => None,
                            Err(RecvTimeoutError::Disconnected) => break,
                        }
                    };

                    if let Some(WorkerMsg::Refresh {
                        repo_root,
                        immediate,
                    }) = msg
                    {
                        let target = if immediate {
                            Instant::now()
                        } else {
                            Instant::now() + DEBOUNCE_WINDOW
                        };
                        pending_deadlines
                            .entry(repo_root)
                            .and_modify(|existing| {
                                if immediate {
                                    *existing = target;
                                } else {
                                    *existing = (*existing).max(target);
                                }
                            })
                            .or_insert(target);
                    }

                    // Drain any extra queued messages without blocking before checking due work.
                    while let Ok(WorkerMsg::Refresh {
                        repo_root,
                        immediate,
                    }) = rx.try_recv()
                    {
                        let target = if immediate {
                            Instant::now()
                        } else {
                            Instant::now() + DEBOUNCE_WINDOW
                        };
                        pending_deadlines
                            .entry(repo_root)
                            .and_modify(|existing| {
                                if immediate {
                                    *existing = target;
                                } else {
                                    *existing = (*existing).max(target);
                                }
                            })
                            .or_insert(target);
                    }

                    let now = Instant::now();
                    let due: Vec<PathBuf> = pending_deadlines
                        .iter()
                        .filter_map(|(root, &deadline)| {
                            if deadline <= now {
                                Some(root.clone())
                            } else {
                                None
                            }
                        })
                        .collect();

                    for repo_root in due {
                        pending_deadlines.remove(&repo_root);
                        let stats = compute_git_stats(&repo_root);
                        let updated_at = Instant::now();
                        let changed = {
                            let mut map = worker_entries.lock();
                            if let Some(entry) = map.get_mut(&repo_root) {
                                let changed = entry.stats != stats;
                                entry.updated_at = updated_at;
                                entry.stats = stats;
                                entry.pending = false;
                                entry.diff_loaded = true;
                                changed
                            } else {
                                // Evicted by `retain_cwds` while the worker was running.
                                false
                            }
                        };
                        if changed {
                            if let Some(ref notify_cb) = on_update {
                                notify_cb();
                            }
                        }
                    }
                }
            })
            .is_ok();

        Self {
            entries,
            cwd_to_root: HashMap::new(),
            watched_roots: HashSet::new(),
            #[cfg(target_os = "macos")]
            watchers: HashMap::new(),
            tx: if spawned { Some(tx) } else { None },
        }
    }

    /// Pure in-memory lookup (zero syscalls, zero subprocesses) for syncing fresh background
    /// worker results into session state right before a daemon broadcast.
    pub fn peek_for_cwd(&self, cwd: &Path) -> Option<GitRepoStats> {
        let (root, _) = self.cwd_to_root.get(cwd)?.as_ref()?;
        let map = self.entries.lock();
        map.get(root).map(|e| e.stats.clone())
    }

    /// Returns cached Git stats immediately without ever spawning a subprocess on the caller thread.
    /// Attaches an OS filesystem watcher on the canonical repo root on first visit so subsequent
    /// changes refresh automatically in real time with zero polling.
    pub fn get_for_cwd(&mut self, cwd: &Path, now: Instant, refresh_diff: bool) -> GitRepoStats {
        let resolved = if let Some(cached) = self.cwd_to_root.get(cwd) {
            cached.clone()
        } else {
            let found = resolve_git_repo_root(cwd);
            self.cwd_to_root.insert(cwd.to_path_buf(), found.clone());
            found
        };
        let Some((repo_root, git_dir)) = resolved else {
            return GitRepoStats::default();
        };

        {
            let mut map = self.entries.lock();
            if let Some(entry) = map.get_mut(&repo_root) {
                if entry.watched {
                    if !entry.diff_loaded && !entry.pending && refresh_diff {
                        entry.pending = true;
                        if let Some(ref tx) = self.tx {
                            let _ = tx.send(WorkerMsg::Refresh {
                                repo_root: repo_root.clone(),
                                immediate: true,
                            });
                        }
                    }
                    return entry.stats.clone();
                }
                let fresh = now.saturating_duration_since(entry.updated_at) < FALLBACK_TTL;
                if fresh || entry.pending || !refresh_diff {
                    return entry.stats.clone();
                }
                if let Some(fast_branch) = read_git_branch_from_dir(&git_dir) {
                    entry.stats.branch = Some(fast_branch);
                    entry.pending = true;
                    if let Some(ref tx) = self.tx {
                        let _ = tx.send(WorkerMsg::Refresh {
                            repo_root: repo_root.clone(),
                            immediate: true,
                        });
                    }
                } else {
                    entry.stats = GitRepoStats::default();
                    entry.updated_at = now;
                }
                return entry.stats.clone();
            }
        }

        // First lookup for this repository root: fast `.git/HEAD` read (zero subprocesses).
        let Some(fast_branch) = read_git_branch_from_dir(&git_dir) else {
            return GitRepoStats::default();
        };

        let watched = self.ensure_watched(&repo_root, &git_dir);

        let initial = GitRepoStats {
            branch: Some(fast_branch),
            added: 0,
            deleted: 0,
        };
        let queued = refresh_diff
            && self.tx.as_ref().is_some_and(|tx| {
                tx.send(WorkerMsg::Refresh {
                    repo_root: repo_root.clone(),
                    immediate: true,
                })
                .is_ok()
            });

        self.entries.lock().insert(
            repo_root,
            CacheEntry {
                updated_at: if queued { now } else { now - FALLBACK_TTL },
                stats: initial.clone(),
                pending: queued,
                watched,
                diff_loaded: false,
            },
        );
        initial
    }

    /// Drops cached entries and OS FSEvents watchers for repositories that no longer have any
    /// active pane/session pointing to them, preventing resource growth over long daemon uptime.
    pub fn retain_cwds(&mut self, active_cwds: &HashSet<PathBuf>) {
        self.cwd_to_root.retain(|cwd, _| active_cwds.contains(cwd));
        let active_roots: HashSet<PathBuf> = self
            .cwd_to_root
            .values()
            .filter_map(|opt| opt.as_ref().map(|(root, _)| root.clone()))
            .collect();
        self.watched_roots
            .retain(|root| active_roots.contains(root));
        #[cfg(target_os = "macos")]
        {
            self.watchers.retain(|root, _| active_roots.contains(root));
        }
        self.entries
            .lock()
            .retain(|root, _| active_roots.contains(root));
    }

    fn ensure_watched(&mut self, repo_root: &Path, git_dir: &Path) -> bool {
        if self.watched_roots.contains(repo_root) {
            return true;
        }
        #[cfg(target_os = "macos")]
        {
            let Some(ref tx) = self.tx else {
                return false;
            };
            let external_git_dir = if git_dir.starts_with(repo_root) {
                None
            } else {
                Some(git_dir.to_path_buf())
            };
            if let Some(w) = macos_fsevents::RepoWatcher::start(
                repo_root.to_path_buf(),
                external_git_dir,
                tx.clone(),
            ) {
                self.watchers.insert(repo_root.to_path_buf(), w);
                self.watched_roots.insert(repo_root.to_path_buf());
                return true;
            }
            false
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (repo_root, git_dir);
            false
        }
    }
}

#[cfg(target_os = "macos")]
mod macos_fsevents {
    use super::{WorkerMsg, is_relevant_git_dir_path, is_relevant_repo_path};
    use std::ffi::{CStr, c_char, c_void};
    use std::path::PathBuf;
    use std::ptr;
    use std::sync::mpsc::Sender;

    const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
    const K_FSEVENT_STREAM_EVENT_ID_SINCE_NOW: u64 = 0xFFFF_FFFF_FFFF_FFFF;
    const K_FSEVENT_STREAM_CREATE_FLAG_NO_DEFER: u32 = 0x0000_0002;
    const K_FSEVENT_STREAM_CREATE_FLAG_FILE_EVENTS: u32 = 0x0000_0010;

    #[repr(C)]
    struct FSEventStreamContext {
        version: isize,
        info: *mut c_void,
        retain: Option<extern "C" fn(*const c_void) -> *const c_void>,
        release: Option<extern "C" fn(*const c_void)>,
        copy_description: Option<extern "C" fn(*const c_void) -> *const c_void>,
    }

    type FSEventStreamCallback = extern "C" fn(
        stream_ref: *const c_void,
        client_callback_info: *mut c_void,
        num_events: usize,
        event_paths: *mut c_void,
        event_flags: *const u32,
        event_ids: *const u64,
    );

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        static kCFTypeArrayCallBacks: c_void;
        fn CFStringCreateWithBytes(
            alloc: *const c_void,
            bytes: *const u8,
            num_bytes: isize,
            encoding: u32,
            is_external_representation: u8,
        ) -> *const c_void;
        fn CFArrayCreate(
            allocator: *const c_void,
            values: *const *const c_void,
            num_values: isize,
            call_backs: *const c_void,
        ) -> *const c_void;
        fn CFRelease(cf: *const c_void);
    }

    #[link(name = "CoreServices", kind = "framework")]
    unsafe extern "C" {
        fn FSEventStreamCreate(
            allocator: *const c_void,
            callback: FSEventStreamCallback,
            context: *mut FSEventStreamContext,
            paths_to_watch: *const c_void,
            since_when: u64,
            latency: f64,
            flags: u32,
        ) -> *mut c_void;
        fn FSEventStreamSetDispatchQueue(stream_ref: *mut c_void, q: *mut c_void);
        fn FSEventStreamStart(stream_ref: *mut c_void) -> u8;
        fn FSEventStreamStop(stream_ref: *mut c_void);
        fn FSEventStreamInvalidate(stream_ref: *mut c_void);
        fn FSEventStreamRelease(stream_ref: *mut c_void);
    }

    unsafe extern "C" {
        fn dispatch_queue_create(label: *const c_char, attr: *const c_void) -> *mut c_void;
        fn dispatch_release(object: *mut c_void);
    }

    struct CallbackState {
        repo_root: PathBuf,
        external_git_dir: Option<PathBuf>,
        tx: Sender<WorkerMsg>,
    }

    extern "C" fn release_callback_state(info: *const c_void) {
        if !info.is_null() {
            unsafe {
                drop(Box::from_raw(info as *mut CallbackState));
            }
        }
    }

    extern "C" fn fsevent_callback(
        _stream_ref: *const c_void,
        client_callback_info: *mut c_void,
        num_events: usize,
        event_paths: *mut c_void,
        _event_flags: *const u32,
        _event_ids: *const u64,
    ) {
        if client_callback_info.is_null() || event_paths.is_null() || num_events == 0 {
            return;
        }
        let state = unsafe { &*(client_callback_info as *const CallbackState) };
        let paths = event_paths as *const *const c_char;
        let mut relevant = false;
        for i in 0..num_events {
            let c_ptr = unsafe { *paths.add(i) };
            if c_ptr.is_null() {
                continue;
            }
            let Ok(path_str) = (unsafe { CStr::from_ptr(c_ptr) }).to_str() else {
                continue;
            };
            let path = std::path::Path::new(path_str);
            if is_relevant_repo_path(&state.repo_root, path) {
                relevant = true;
                break;
            }
            if let Some(ref ext_git) = state.external_git_dir {
                if is_relevant_git_dir_path(ext_git, path) {
                    relevant = true;
                    break;
                }
            }
        }
        if relevant {
            let _ = state.tx.send(WorkerMsg::Refresh {
                repo_root: state.repo_root.clone(),
                immediate: false,
            });
        }
    }

    pub struct RepoWatcher {
        stream: *mut c_void,
        queue: *mut c_void,
    }

    // FSEventStream + GCD serial dispatch queue are thread-safe to own and drop from the daemon.
    unsafe impl Send for RepoWatcher {}

    impl RepoWatcher {
        pub fn start(
            repo_root: PathBuf,
            external_git_dir: Option<PathBuf>,
            tx: Sender<WorkerMsg>,
        ) -> Option<Self> {
            unsafe {
                let mut cf_strings: Vec<*const c_void> = Vec::with_capacity(2);
                let root_bytes = repo_root.to_str()?.as_bytes();
                let root_cf = CFStringCreateWithBytes(
                    ptr::null(),
                    root_bytes.as_ptr(),
                    root_bytes.len() as isize,
                    K_CF_STRING_ENCODING_UTF8,
                    0,
                );
                if root_cf.is_null() {
                    return None;
                }
                cf_strings.push(root_cf);

                if let Some(ref ext_git) = external_git_dir {
                    if let Some(ext_str) = ext_git.to_str() {
                        let ext_cf = CFStringCreateWithBytes(
                            ptr::null(),
                            ext_str.as_bytes().as_ptr(),
                            ext_str.len() as isize,
                            K_CF_STRING_ENCODING_UTF8,
                            0,
                        );
                        if !ext_cf.is_null() {
                            cf_strings.push(ext_cf);
                        }
                    }
                }

                let paths_array = CFArrayCreate(
                    ptr::null(),
                    cf_strings.as_ptr(),
                    cf_strings.len() as isize,
                    &kCFTypeArrayCallBacks,
                );
                for s in cf_strings {
                    CFRelease(s);
                }
                if paths_array.is_null() {
                    return None;
                }

                let state = Box::new(CallbackState {
                    repo_root,
                    external_git_dir,
                    tx,
                });
                let state_ptr = Box::into_raw(state) as *mut c_void;
                let mut ctx = FSEventStreamContext {
                    version: 0,
                    info: state_ptr,
                    retain: None,
                    release: Some(release_callback_state),
                    copy_description: None,
                };

                let stream = FSEventStreamCreate(
                    ptr::null(),
                    fsevent_callback,
                    &mut ctx,
                    paths_array,
                    K_FSEVENT_STREAM_EVENT_ID_SINCE_NOW,
                    0.15,
                    K_FSEVENT_STREAM_CREATE_FLAG_NO_DEFER
                        | K_FSEVENT_STREAM_CREATE_FLAG_FILE_EVENTS,
                );
                CFRelease(paths_array);

                if stream.is_null() {
                    release_callback_state(state_ptr);
                    return None;
                }

                let label = c"dev.rendo.rulo.git-fsevents";
                let queue = dispatch_queue_create(label.as_ptr(), ptr::null());
                if queue.is_null() {
                    FSEventStreamRelease(stream);
                    return None;
                }

                FSEventStreamSetDispatchQueue(stream, queue);
                if FSEventStreamStart(stream) == 0 {
                    FSEventStreamInvalidate(stream);
                    FSEventStreamRelease(stream);
                    dispatch_release(queue);
                    return None;
                }

                Some(Self { stream, queue })
            }
        }
    }

    impl Drop for RepoWatcher {
        fn drop(&mut self) {
            unsafe {
                FSEventStreamStop(self.stream);
                FSEventStreamInvalidate(self.stream);
                FSEventStreamRelease(self.stream);
                dispatch_release(self.queue);
            }
        }
    }
}

fn is_relevant_git_dir_path(git_dir: &Path, path: &Path) -> bool {
    let Ok(rel) = path.strip_prefix(git_dir) else {
        return false;
    };
    let Some(Component::Normal(first_os)) = rel.components().next() else {
        return false;
    };
    matches!(
        first_os.to_str(),
        Some(
            "HEAD" | "index" | "ORIG_HEAD" | "MERGE_HEAD" | "REBASE_HEAD" | "packed-refs" | "refs"
        )
    )
}

/// Returns true if a filesystem event at `path` inside `repo_root` can affect `git diff --numstat HEAD`
/// or the active branch name, while filtering out noisy build caches and internal Git object churn.
fn is_relevant_repo_path(repo_root: &Path, path: &Path) -> bool {
    let Ok(rel) = path.strip_prefix(repo_root) else {
        return false;
    };
    let mut comps = rel.components();
    let Some(first) = comps.next() else {
        return false;
    };
    let Component::Normal(first_os) = first else {
        return false;
    };
    let Some(first_str) = first_os.to_str() else {
        return true;
    };

    if first_str == ".git" {
        let Some(second) = comps.next() else {
            return false;
        };
        let Component::Normal(second_os) = second else {
            return false;
        };
        return matches!(
            second_os.to_str(),
            Some(
                "HEAD"
                    | "index"
                    | "ORIG_HEAD"
                    | "MERGE_HEAD"
                    | "REBASE_HEAD"
                    | "packed-refs"
                    | "refs"
            )
        );
    }

    // Ignore common build outputs, caches, and agent metadata directories.
    !matches!(
        first_str,
        "target"
            | "node_modules"
            | ".next"
            | ".nuxt"
            | "dist"
            | "build"
            | ".venv"
            | "venv"
            | "__pycache__"
            | ".cache"
            | ".turbo"
            | ".parcel-cache"
            | ".pytest_cache"
            | ".mypy_cache"
            | "graphify-out"
            | ".graphify"
            | ".atl"
    )
}

/// Walks up from `cwd` to locate the canonical `(repo_root, git_dir)` pair
/// (handling normal repos, linked worktrees, and submodules).
/// Strips Windows extended-length verbatim prefixes (`\\?\` / `\\?\UNC\`) that
/// `fs::canonicalize` produces and Git for Windows rejects (`//?/C:/...`).
pub(crate) fn strip_windows_verbatim(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(s) = path.to_str() {
            if let Some(unc) = s.strip_prefix(r"\\?\UNC\") {
                return PathBuf::from(format!(r"\\{unc}"));
            }
            if let Some(rest) = s.strip_prefix(r"\\?\") {
                return PathBuf::from(rest);
            }
        }
    }
    path
}

pub fn resolve_git_repo_root(cwd: &Path) -> Option<(PathBuf, PathBuf)> {
    if !cwd.is_dir() {
        return None;
    }
    let mut cur = Some(cwd);
    while let Some(dir) = cur {
        let dot_git = dir.join(".git");
        if dot_git.is_dir() {
            let root =
                strip_windows_verbatim(fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf()));
            let git_dir = strip_windows_verbatim(fs::canonicalize(&dot_git).unwrap_or(dot_git));
            return Some((root, git_dir));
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
                        let root = strip_windows_verbatim(
                            fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf()),
                        );
                        let git_dir =
                            strip_windows_verbatim(fs::canonicalize(&resolved).unwrap_or(resolved));
                        return Some((root, git_dir));
                    }
                }
            }
        }
        cur = dir.parent();
    }
    None
}

fn read_git_branch_from_dir(git_dir: &Path) -> Option<String> {
    let head_path = git_dir.join("HEAD");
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

/// Walks up from `cwd` to locate the `.git` directory (handling worktrees & submodules)
/// and parses `HEAD` directly without spawning `git`.
pub fn read_git_branch_fast(cwd: &Path) -> Option<String> {
    let (_, git_dir) = resolve_git_repo_root(cwd)?;
    read_git_branch_from_dir(&git_dir)
}

pub(crate) fn git_cmd() -> Command {
    #[allow(unused_mut)]
    let mut cmd = Command::new("git");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW prevents background git calls from flashing a console window on Windows 11.
        cmd.creation_flags(0x0800_0000);
    }
    cmd
}

fn compute_git_stats(repo_root: &Path) -> GitRepoStats {
    let Some(branch) = read_git_branch_fast(repo_root) else {
        return GitRepoStats::default();
    };

    // Diff against HEAD covers both staged and unstaged changes to tracked files (excludes untracked).
    let diff_out = git_cmd()
        .args([
            "-C",
            &repo_root.to_string_lossy(),
            "diff",
            "--numstat",
            "HEAD",
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();

    let (added, deleted) = match diff_out {
        Ok(out) if out.status.success() => parse_numstat(&String::from_utf8_lossy(&out.stdout)),
        _ => {
            // Unborn HEAD fallback (brand-new repo with no commits yet)
            let staged = git_cmd()
                .args([
                    "-C",
                    &repo_root.to_string_lossy(),
                    "diff",
                    "--cached",
                    "--numstat",
                ])
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .output()
                .ok()
                .filter(|o| o.status.success())
                .map(|o| parse_numstat(&String::from_utf8_lossy(&o.stdout)))
                .unwrap_or((0, 0));
            let unstaged = git_cmd()
                .args(["-C", &repo_root.to_string_lossy(), "diff", "--numstat"])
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
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn parses_git_numstat_including_binary_files() {
        let sample = "14\t3\tsrc/main.rs\n-\t-\tassets/AppIcon.png\n28\t4\tsrc/ui.rs\n";
        assert_eq!(parse_numstat(sample), (42, 7));
    }

    #[test]
    fn reads_current_repo_branch_fast_without_spawning_git() {
        let cwd = std::env::current_dir().unwrap();
        let branch = read_git_branch_fast(&cwd);
        assert!(
            branch.is_some(),
            "expected fast git branch detection in repo"
        );
    }

    #[test]
    fn filters_noisy_paths_and_allows_source_and_git_state_events() {
        let root = Path::new("/repo");
        assert!(is_relevant_repo_path(root, Path::new("/repo/src/main.rs")));
        assert!(is_relevant_repo_path(root, Path::new("/repo/.git/HEAD")));
        assert!(is_relevant_repo_path(root, Path::new("/repo/.git/index")));
        assert!(is_relevant_repo_path(
            root,
            Path::new("/repo/.git/refs/heads/main")
        ));
        assert!(!is_relevant_repo_path(
            root,
            Path::new("/repo/.git/objects/ab/cdef")
        ));
        assert!(!is_relevant_repo_path(
            root,
            Path::new("/repo/target/debug/rulo")
        ));
        assert!(!is_relevant_repo_path(
            root,
            Path::new("/repo/node_modules/pkg/index.js")
        ));
        assert!(!is_relevant_repo_path(
            root,
            Path::new("/repo/graphify-out/graph.json")
        ));
    }

    // Real-time refresh uses FSEvents and exists only on macOS; other platforms refresh on a 5 s TTL.
    #[cfg(target_os = "macos")]
    #[test]
    fn updates_git_stats_in_real_time_on_file_edit_and_triggers_wake() {
        let tmp =
            std::env::temp_dir().join(format!("rulo-git-realtime-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        let run_git = |args: &[&str]| {
            let st = Command::new("git")
                .args(args)
                .current_dir(&tmp)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .expect("git command should execute");
            assert!(st.success(), "git {:?} failed", args);
        };

        run_git(&["init", "-b", "main"]);
        run_git(&["config", "user.email", "test@rulo.local"]);
        run_git(&["config", "user.name", "RULO Test"]);

        let file = tmp.join("hello.txt");
        fs::write(&file, "line1\nline2\n").unwrap();
        run_git(&["add", "hello.txt"]);
        run_git(&["commit", "-m", "init"]);

        let wakes = Arc::new(AtomicUsize::new(0));
        let wakes_cb = Arc::clone(&wakes);
        let mut cache = GitStatsCache::new(Some(Arc::new(move || {
            wakes_cb.fetch_add(1, Ordering::SeqCst);
        })));

        // Initial lookup attaches native FSEvents watcher & computes initial stats (0/0).
        let init = cache.get_for_cwd(&tmp, Instant::now(), true);
        assert_eq!(init.branch.as_deref(), Some("main"));
        thread::sleep(Duration::from_millis(250));

        // Modify tracked file: add 3 lines, delete 1 line.
        fs::write(&file, "line1\nchanged\nextra1\nextra2\n").unwrap();

        // Wait up to 3s for FSEvents + 200ms debounce + git diff worker to update cache & wake.
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut observed = GitRepoStats::default();
        while Instant::now() < deadline {
            if let Some(stats) = cache.peek_for_cwd(&tmp) {
                observed = stats;
                if observed.added == 3 && observed.deleted == 1 {
                    break;
                }
            }
            thread::sleep(Duration::from_millis(50));
        }

        let _ = fs::remove_dir_all(&tmp);
        assert_eq!(observed.added, 3);
        assert_eq!(observed.deleted, 1);
        assert!(
            wakes.load(Ordering::SeqCst) >= 1,
            "expected wake callback to fire when git stats changed"
        );
    }
}
