use rulo_core::CompactPaneSnapshot;
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const WIDE_SPACER_FLAG: u8 = 1 << 5;
const PREVIEW_MAX_LINES: usize = 16;
const PREVIEW_MAX_BYTES: usize = 256 * 1024;
const COPY_MAX_BYTES: usize = 2 * 1024 * 1024;
const EXISTS_TTL: Duration = Duration::from_secs(2);
const PREVIEW_TTL: Duration = Duration::from_secs(3);

/// A detected filesystem path located on a visible row of a terminal pane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedPath {
    pub pane_id: String,
    pub row: usize,
    pub col_start: usize,
    pub col_end: usize, // inclusive
    pub resolved_path: PathBuf,
    pub line_number: Option<usize>,
    pub is_dir: bool,
}

/// A detected clickable URL (`https://`, `http://`, `localhost:port`, `mailto:`) on a visible row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedUrl {
    pub pane_id: String,
    pub row: usize,
    pub col_start: usize,
    pub col_end: usize, // inclusive
    pub url: String,
}

#[derive(Debug, Clone)]
pub struct FilePreviewLine {
    pub number: Option<usize>,
    pub text: String,
    pub highlighted: bool,
}

#[derive(Debug, Clone)]
pub struct FilePreviewData {
    pub file_name: String,
    pub short_path: String,
    pub badge: String,
    pub meta_summary: String,
    pub is_dir: bool,
    pub is_binary: bool,
    pub lines: Vec<FilePreviewLine>,
    pub truncated: bool,
}

/// Cached filesystem facts for one candidate path (keyed by the cwd-joined candidate).
struct StatEntry {
    exists: bool,
    is_dir: bool,
    canonical: Option<PathBuf>,
    ts: Instant,
}

pub struct PathPreviewCache {
    exists_cache: HashMap<PathBuf, StatEntry>,
    preview_cache: HashMap<(PathBuf, Option<usize>), (FilePreviewData, Instant)>,
}

impl Default for PathPreviewCache {
    fn default() -> Self {
        Self::new()
    }
}

impl PathPreviewCache {
    pub fn new() -> Self {
        Self {
            exists_cache: HashMap::new(),
            preview_cache: HashMap::new(),
        }
    }

    /// Returns `(exists, is_dir, canonical)` for `path`, hitting the filesystem at most once per
    /// `EXISTS_TTL` so hovering across cells does not stat/canonicalize on every cell change.
    fn stat_cached(&mut self, path: &Path) -> (bool, bool, Option<PathBuf>) {
        let now = Instant::now();
        if let Some(e) = self.exists_cache.get(path) {
            if now.saturating_duration_since(e.ts) < EXISTS_TTL {
                return (e.exists, e.is_dir, e.canonical.clone());
            }
        }
        if self.exists_cache.len() > 512 {
            self.exists_cache
                .retain(|_, e| now.saturating_duration_since(e.ts) < EXISTS_TTL);
            if self.exists_cache.len() > 512 {
                self.exists_cache.clear();
            }
        }
        let (exists, is_dir, canonical) = match fs::metadata(path) {
            Ok(meta) => (true, meta.is_dir(), fs::canonicalize(path).ok()),
            Err(_) => (false, false, None),
        };
        self.exists_cache.insert(
            path.to_path_buf(),
            StatEntry {
                exists,
                is_dir,
                canonical: canonical.clone(),
                ts: now,
            },
        );
        (exists, is_dir, canonical)
    }

    /// Detects an existing filesystem path under `(row, col)` in `snap`, resolving
    /// relative paths against `cwd` (and `~/` against `$HOME`).
    pub fn detect_at(
        &mut self,
        pane_id: &str,
        snap: &CompactPaneSnapshot,
        row: usize,
        col: usize,
        cwd: &Path,
    ) -> Option<DetectedPath> {
        if row >= snap.rows || col >= snap.cols || snap.cols == 0 {
            return None;
        }
        let row_cells = extract_row_chars(snap, row);
        let idx = row_cells.iter().position(|(c, _)| *c == col)?;
        let ch = row_cells[idx].1;
        if is_hard_delimiter(ch) {
            return None;
        }

        // 1. Expand to a whitespace/box-border delimited token around `idx`
        let mut left = idx;
        while left > 0 && !is_hard_delimiter(row_cells[left - 1].1) {
            left -= 1;
        }
        let mut right = idx;
        while right + 1 < row_cells.len() && !is_hard_delimiter(row_cells[right + 1].1) {
            right += 1;
        }

        let raw_token: String = row_cells[left..=right].iter().map(|(_, c)| *c).collect();
        let col_start_raw = row_cells[left].0;
        let col_end_raw = row_cells[right].0;

        // Check if this token is wrapped from the previous line or continues to the next line
        let mut wrapped_full = raw_token.clone();
        if col_start_raw == 0 && row > 0 {
            let prev = extract_row_chars(snap, row - 1);
            if let Some(&(last_col, last_ch)) = prev.last() {
                if last_col + 1 >= snap.cols && !is_hard_delimiter(last_ch) {
                    let mut p = prev.len() - 1;
                    while p > 0 && !is_hard_delimiter(prev[p - 1].1) {
                        p -= 1;
                    }
                    let prefix: String = prev[p..].iter().map(|(_, c)| *c).collect();
                    wrapped_full = format!("{prefix}{wrapped_full}");
                }
            }
        }
        if col_end_raw + 1 >= snap.cols && row + 1 < snap.rows {
            let next = extract_row_chars(snap, row + 1);
            if let Some(&(first_col, first_ch)) = next.first() {
                if first_col == 0 && !is_hard_delimiter(first_ch) {
                    let mut n = 0;
                    while n + 1 < next.len() && !is_hard_delimiter(next[n + 1].1) {
                        n += 1;
                    }
                    let suffix: String = next[..=n].iter().map(|(_, c)| *c).collect();
                    wrapped_full.push_str(&suffix);
                }
            }
        }

        // Try wrapped candidate first (if different), then raw token, plus markdown `](...)` inner link
        let mut candidates: Vec<(String, usize, usize)> = Vec::new();
        if wrapped_full != raw_token {
            candidates.push((wrapped_full, col_start_raw, col_end_raw));
        }

        // If token looks like markdown `[label](path)` or `key=path`, extract sub-candidates
        if let Some((sub, sub_l, sub_r)) = extract_trimmed_span(&row_cells, left, right) {
            candidates.push((sub.clone(), sub_l, sub_r));
            if let Some(paren_start) = sub.find("](") {
                let inner = &sub[paren_start + 2..];
                let inner = inner.trim_end_matches(')');
                if !inner.is_empty() {
                    candidates.push((inner.to_string(), sub_l, sub_r));
                }
            }
            if let Some(eq_pos) = sub.find('=') {
                let rhs = &sub[eq_pos + 1..];
                if !rhs.is_empty() {
                    candidates.push((rhs.to_string(), sub_l + eq_pos + 1, sub_r));
                }
            }
        }

        for (cand, c_start, c_end) in candidates {
            if let Some((resolved, line_number, is_dir)) = self.resolve_candidate(&cand, cwd) {
                return Some(DetectedPath {
                    pane_id: pane_id.to_string(),
                    row,
                    col_start: c_start.min(c_end),
                    col_end: c_end.max(c_start),
                    resolved_path: resolved,
                    line_number,
                    is_dir,
                });
            }
        }

        None
    }

    fn resolve_candidate(
        &mut self,
        raw: &str,
        cwd: &Path,
    ) -> Option<(PathBuf, Option<usize>, bool)> {
        let cleaned = strip_surrounding_punct(raw);
        if cleaned.len() < 2 {
            return None;
        }
        // Ignore http(s) URLs and pure flags
        if cleaned.starts_with("http://")
            || cleaned.starts_with("https://")
            || cleaned.starts_with("--")
        {
            return None;
        }

        let (path_part, line_number) = split_path_and_line(cleaned);
        if path_part.is_empty() {
            return None;
        }

        // Guard against noisy bare words like "a", "in", "src" unless they look like a path/file
        if !looks_like_path_candidate(&path_part) {
            return None;
        }

        let mut try_paths: Vec<PathBuf> = Vec::with_capacity(4);
        if let Some(rest) = path_part.strip_prefix("file://") {
            let decoded = percent_decode_spaces(rest);
            try_paths.push(PathBuf::from(decoded));
        } else if let Some(rest) = path_part.strip_prefix("~/") {
            try_paths.push(rulo_core::home_dir().join(rest));
        } else if path_part == "~" {
            try_paths.push(rulo_core::home_dir());
        } else if path_part.starts_with('/') || Path::new(&path_part).is_absolute() {
            try_paths.push(PathBuf::from(&path_part));
        } else {
            // Relative to session cwd
            try_paths.push(cwd.join(&path_part));
            // Git diff `a/path` or `b/path` prefix
            if let Some(stripped) = path_part
                .strip_prefix("a/")
                .or_else(|| path_part.strip_prefix("b/"))
            {
                try_paths.push(cwd.join(stripped));
            }
            // Sometimes agent chats include the repo folder name (e.g. `RULO/crates/...`)
            if let Some(parent) = cwd.parent() {
                try_paths.push(parent.join(&path_part));
            }
        }

        for candidate in try_paths {
            let (exists, is_dir, canonical) = self.stat_cached(&candidate);
            if exists {
                let canonical = canonical.unwrap_or(candidate);
                return Some((canonical, line_number, is_dir));
            }
        }

        None
    }

    /// Loads (or returns cached) lightweight preview data for the given filesystem path.
    pub fn load_preview(&mut self, path: &Path, line_number: Option<usize>) -> FilePreviewData {
        let key = (path.to_path_buf(), line_number);
        let now = Instant::now();
        if let Some((data, ts)) = self.preview_cache.get(&key) {
            if now.saturating_duration_since(*ts) < PREVIEW_TTL {
                return data.clone();
            }
        }
        if self.preview_cache.len() > 64 {
            self.preview_cache
                .retain(|_, (_, ts)| now.saturating_duration_since(*ts) < PREVIEW_TTL);
        }
        let data = build_file_preview(path, line_number);
        self.preview_cache.insert(key, (data.clone(), now));
        data
    }
}

/// Extracts text between two `(row, col)` coordinates directly from the client-side snapshot.
pub fn extract_selection_from_snapshot(
    snap: &CompactPaneSnapshot,
    a: (usize, usize),
    b: (usize, usize),
) -> String {
    if snap.rows == 0 || snap.cols == 0 || snap.cells.is_empty() {
        return String::new();
    }
    let (start, end) = if a <= b { (a, b) } else { (b, a) };
    let r0 = start.0.min(snap.rows - 1);
    let r1 = end.0.min(snap.rows - 1);
    let mut lines = Vec::with_capacity(r1 - r0 + 1);

    for row in r0..=r1 {
        let c_start = if row == r0 {
            start.1.min(snap.cols - 1)
        } else {
            0
        };
        let c_end = if row == r1 {
            end.1.min(snap.cols - 1)
        } else {
            snap.cols - 1
        };
        let mut line = String::new();
        for col in c_start..=c_end {
            let idx = row * snap.cols + col;
            if let Some(cell) = snap.cells.get(idx) {
                if (cell.3 & WIDE_SPACER_FLAG) != 0 {
                    continue;
                }
                line.push(cell.0);
            }
        }
        lines.push(line.trim_end().to_string());
    }
    lines.join("\n")
}

/// Returns word/token bounds `(start, end)` for double-click selection at `(row, col)`.
pub fn select_word_bounds_in_snapshot(
    snap: &CompactPaneSnapshot,
    row: usize,
    col: usize,
) -> Option<((usize, usize), (usize, usize))> {
    if row >= snap.rows || col >= snap.cols {
        return None;
    }
    let cells = extract_row_chars(snap, row);
    let idx = cells.iter().position(|(c, _)| *c == col)?;
    let ch = cells[idx].1;
    if ch.is_whitespace() {
        return None;
    }
    let is_word = |c: char| !c.is_whitespace() && !is_word_break(c);
    if !is_word(ch) {
        return Some(((row, col), (row, col)));
    }
    let mut left = idx;
    while left > 0 && is_word(cells[left - 1].1) {
        left -= 1;
    }
    let mut right = idx;
    while right + 1 < cells.len() && is_word(cells[right + 1].1) {
        right += 1;
    }
    Some(((row, cells[left].0), (row, cells[right].0)))
}

/// Returns trimmed line bounds `(start, end)` for triple-click selection on `row`.
pub fn select_line_bounds_in_snapshot(
    snap: &CompactPaneSnapshot,
    row: usize,
) -> Option<((usize, usize), (usize, usize))> {
    if row >= snap.rows || snap.cols == 0 {
        return None;
    }
    let cells = extract_row_chars(snap, row);
    let first = cells.iter().find(|(_, ch)| !ch.is_whitespace())?.0;
    let last = cells.iter().rev().find(|(_, ch)| !ch.is_whitespace())?.0;
    Some(((row, first), (row, last)))
}

/// Copies UTF-8 text to the OS clipboard reliably (`arboard` + platform CLI fallback).
pub fn copy_to_clipboard(text: &str) -> bool {
    if text.is_empty() {
        return false;
    }
    if let Ok(mut cb) = arboard::Clipboard::new() {
        if cb.set_text(text.to_string()).is_ok() {
            return true;
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Ok(mut child) = Command::new("/usr/bin/pbcopy")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            if let Some(mut stdin) = child.stdin.take() {
                let ok = stdin.write_all(text.as_bytes()).is_ok();
                drop(stdin);
                let _ = child.wait();
                return ok;
            }
        }
    }
    #[cfg(target_os = "linux")]
    {
        for (bin, args) in [
            ("wl-copy", &[][..]),
            ("xclip", &["-selection", "clipboard"][..]),
            ("xsel", &["--clipboard", "--input"][..]),
        ] {
            if let Ok(mut child) = Command::new(bin)
                .args(args)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
            {
                if let Some(mut stdin) = child.stdin.take() {
                    let ok = stdin.write_all(text.as_bytes()).is_ok();
                    drop(stdin);
                    let _ = child.wait();
                    return ok;
                }
            }
        }
    }
    #[cfg(target_os = "windows")]
    {
        if let Ok(mut child) = Command::new("clip.exe")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            if let Some(mut stdin) = child.stdin.take() {
                let ok = stdin.write_all(text.as_bytes()).is_ok();
                drop(stdin);
                let _ = child.wait();
                return ok;
            }
        }
    }
    false
}

/// Reveals a file or directory in the OS file manager (Finder / Explorer / xdg-open).
pub fn reveal_in_finder(path: &Path) -> bool {
    #[cfg(target_os = "macos")]
    {
        Command::new("/usr/bin/open")
            .arg("-R")
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .is_ok()
    }
    #[cfg(target_os = "windows")]
    {
        Command::new("explorer.exe")
            .arg(format!("/select,{}", path.display()))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .is_ok()
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let dir = if path.is_dir() {
            path
        } else {
            path.parent().unwrap_or(path)
        };
        Command::new("xdg-open")
            .arg(dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .is_ok()
    }
}

/// What to do when the user Cmd/Ctrl+clicks a detected filesystem path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathOpenAction {
    Open,
    /// Reveal in the file manager instead of launching (executables, app bundles, scripts).
    Reveal,
}

/// Extensions that open in a viewer/editor and never execute code by double-click.
/// Anything else is revealed in the file manager instead: an allowlist cannot miss a new
/// launcher type the way a denylist can (`.dmg`, `.webloc`, `.hta`, `.reg`, bundles, ...).
const DOCUMENT_EXTENSIONS: &[&str] = &[
    "txt", "md", "markdown", "rst", "pdf", "png", "jpg", "jpeg", "gif", "webp", "svg", "bmp",
    "tiff", "ico", "heic", "mp4", "mov", "mp3", "wav", "json", "jsonl", "toml", "yaml", "yml",
    "csv", "tsv", "log", "html", "htm", "css", "scss", "less", "xml", "ini", "cfg", "conf", "lock",
    "rtf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "zip", "tar", "gz", "diff", "patch", "sql",
    "rs", "ts", "tsx", "jsx", "go", "c", "h", "cc", "cpp", "hpp", "java", "kt", "swift", "cs",
    "dart", "scala", "ex", "exs", "hs", "lua", "vue", "svelte", "proto",
];

/// Source files that Windows may associate with an interpreter (WSH, py launcher, ...);
/// on other platforms they open in an editor.
const SCRIPT_EXTENSIONS: &[&str] = &["js", "mjs", "cjs", "py", "rb", "pl", "php"];

fn is_passive_document(ext: &str) -> bool {
    DOCUMENT_EXTENSIONS.contains(&ext) || (!cfg!(windows) && SCRIPT_EXTENSIONS.contains(&ext))
}

/// Decides between opening and revealing a path. Never launches something executable just
/// because its path was printed in the terminal: only plain directories, passive documents
/// and extension-less non-executable files are opened; everything else is revealed.
pub fn path_open_action(path: &Path, is_dir: bool, has_exec_bit: bool) -> PathOpenAction {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if is_dir {
        // Directories with an extension are usually bundles (.app, .prefPane, .saver, ...).
        return if ext.is_empty() {
            PathOpenAction::Open
        } else {
            PathOpenAction::Reveal
        };
    }
    if ext.is_empty() {
        return if has_exec_bit {
            PathOpenAction::Reveal
        } else {
            PathOpenAction::Open
        };
    }
    if is_passive_document(&ext) {
        PathOpenAction::Open
    } else {
        PathOpenAction::Reveal
    }
}

/// Opens a detected path (or reveals it when opening could execute it).
pub fn open_path(path: &Path) -> bool {
    let meta = fs::metadata(path).ok();
    let is_dir = meta.as_ref().map(|m| m.is_dir()).unwrap_or(false);
    #[cfg(unix)]
    let has_exec_bit = {
        use std::os::unix::fs::PermissionsExt;
        meta.as_ref()
            .map(|m| m.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    };
    #[cfg(not(unix))]
    let has_exec_bit = false;
    match path_open_action(path, is_dir, has_exec_bit) {
        PathOpenAction::Reveal => reveal_in_finder(path),
        PathOpenAction::Open => open_target(&path.display().to_string()),
    }
}

/// Program and arguments used to open `target` on Windows without going through a shell, so
/// `&`, `|`, `%` in a printed URL cannot inject commands.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub fn windows_open_command(target: &str) -> (&'static str, Vec<String>) {
    (
        "rundll32.exe",
        vec![
            "url.dll,FileProtocolHandler".to_string(),
            target.to_string(),
        ],
    )
}

/// Opens a URL in the default browser or a file/directory in its default OS application.
pub fn open_target(target: &str) -> bool {
    if target.is_empty() {
        return false;
    }
    #[cfg(target_os = "macos")]
    {
        Command::new("/usr/bin/open")
            .arg(target)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .is_ok()
    }
    #[cfg(target_os = "windows")]
    {
        let (program, args) = windows_open_command(target);
        Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .is_ok()
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        Command::new("xdg-open")
            .arg(target)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .is_ok()
    }
}

/// Detects a clickable URL (`https://`, `http://`, `mailto:`, `localhost:<port>`) under `(row, col)`.
pub fn detect_url_at(
    pane_id: &str,
    snap: &CompactPaneSnapshot,
    row: usize,
    col: usize,
) -> Option<DetectedUrl> {
    if row >= snap.rows || col >= snap.cols || snap.cols == 0 {
        return None;
    }
    let row_cells = extract_row_chars(snap, row);
    let idx = row_cells.iter().position(|(c, _)| *c == col)?;
    if is_hard_delimiter(row_cells[idx].1) {
        return None;
    }

    let mut left = idx;
    while left > 0 && !is_hard_delimiter(row_cells[left - 1].1) {
        left -= 1;
    }
    let mut right = idx;
    while right + 1 < row_cells.len() && !is_hard_delimiter(row_cells[right + 1].1) {
        right += 1;
    }

    let raw_token: String = row_cells[left..=right].iter().map(|(_, c)| *c).collect();
    let col_start_raw = row_cells[left].0;
    let col_end_raw = row_cells[right].0;

    // Stitch wrapped URL fragments across adjacent rows if the token touches column 0 / cols-1
    let mut wrapped = raw_token.clone();
    if col_start_raw == 0 && row > 0 {
        let prev = extract_row_chars(snap, row - 1);
        if let Some(&(last_col, last_ch)) = prev.last() {
            if last_col + 1 >= snap.cols && !is_hard_delimiter(last_ch) {
                let mut p = prev.len() - 1;
                while p > 0 && !is_hard_delimiter(prev[p - 1].1) {
                    p -= 1;
                }
                let prefix: String = prev[p..].iter().map(|(_, c)| *c).collect();
                wrapped = format!("{prefix}{wrapped}");
            }
        }
    }
    if col_end_raw + 1 >= snap.cols && row + 1 < snap.rows {
        let next = extract_row_chars(snap, row + 1);
        if let Some(&(first_col, first_ch)) = next.first() {
            if first_col == 0 && !is_hard_delimiter(first_ch) {
                let mut n = 0;
                while n + 1 < next.len() && !is_hard_delimiter(next[n + 1].1) {
                    n += 1;
                }
                let suffix: String = next[..=n].iter().map(|(_, c)| *c).collect();
                wrapped.push_str(&suffix);
            }
        }
    }

    if let Some((url, trim_l, trim_r)) = extract_url_candidate(&wrapped) {
        let is_wrapped = wrapped != raw_token;
        let c_start = if is_wrapped {
            col_start_raw
        } else {
            row_cells
                .get(left + trim_l)
                .map(|(c, _)| *c)
                .unwrap_or(col_start_raw)
        };
        let c_end = if is_wrapped {
            col_end_raw
        } else {
            row_cells
                .get(right.saturating_sub(trim_r))
                .map(|(c, _)| *c)
                .unwrap_or(col_end_raw)
        };
        return Some(DetectedUrl {
            pane_id: pane_id.to_string(),
            row,
            col_start: c_start.min(c_end),
            col_end: c_end.max(c_start),
            url,
        });
    }

    None
}

/// Extracts a normalized URL plus `(leading_chars_trimmed, trailing_chars_trimmed)` from a token.
fn extract_url_candidate(raw: &str) -> Option<(String, usize, usize)> {
    // Handle markdown `[label](https://...)` or `key=https://...`
    let (inner, prefix_chars) = if let Some(pos) = raw.find("https://") {
        (&raw[pos..], raw[..pos].chars().count())
    } else if let Some(pos) = raw.find("http://") {
        (&raw[pos..], raw[..pos].chars().count())
    } else if let Some(pos) = raw.find("mailto:") {
        (&raw[pos..], raw[..pos].chars().count())
    } else {
        let trimmed = raw.trim_start_matches(is_trim_leading);
        let lead = raw.chars().count() - trimmed.chars().count();
        (trimmed, lead)
    };

    let mut s = inner;
    let mut trail_chars = 0usize;
    loop {
        let Some(last) = s.chars().last() else {
            break;
        };
        let should_strip = match last {
            '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '"' | '`' | '>' => true,
            ')' => {
                s.chars().filter(|&c| c == ')').count() > s.chars().filter(|&c| c == '(').count()
            }
            ']' => {
                s.chars().filter(|&c| c == ']').count() > s.chars().filter(|&c| c == '[').count()
            }
            '}' => {
                s.chars().filter(|&c| c == '}').count() > s.chars().filter(|&c| c == '{').count()
            }
            _ => false,
        };
        if should_strip {
            s = &s[..s.len() - last.len_utf8()];
            trail_chars += 1;
        } else {
            break;
        }
    }

    if s.starts_with("https://") || s.starts_with("http://") {
        let rest = s
            .strip_prefix("https://")
            .or_else(|| s.strip_prefix("http://"))
            .unwrap_or("");
        if rest.len() >= 3 && (rest.contains('.') || rest.starts_with("localhost")) {
            return Some((s.to_string(), prefix_chars, trail_chars));
        }
        return None;
    }
    if let Some(rest) = s.strip_prefix("mailto:") {
        if rest.contains('@') && rest.contains('.') {
            return Some((s.to_string(), prefix_chars, trail_chars));
        }
        return None;
    }
    // Convenience: bare `localhost:3000/api` or `127.0.0.1:8080`
    if let Some(rest) = s
        .strip_prefix("localhost:")
        .or_else(|| s.strip_prefix("127.0.0.1:"))
    {
        if rest
            .chars()
            .next()
            .map(|c| c.is_ascii_digit())
            .unwrap_or(false)
        {
            return Some((format!("http://{s}"), prefix_chars, trail_chars));
        }
    }
    None
}

/// Reads a file (or directory listing) safely for the popover's Copy button.
pub fn read_file_for_copy(path: &Path) -> Result<String, String> {
    let meta = fs::metadata(path).map_err(|e| format!("Cannot read: {e}"))?;
    if meta.is_dir() {
        let entries = sorted_dir_entries(path, 200);
        return Ok(entries.join("\n"));
    }
    if meta.len() as usize > COPY_MAX_BYTES {
        return Err(format!(
            "File too large ({}) to copy",
            format_bytes(meta.len())
        ));
    }
    let bytes = fs::read(path).map_err(|e| format!("Read failed: {e}"))?;
    if bytes.iter().take(2048).any(|&b| b == 0) {
        return Err("Binary file cannot be copied as text".to_string());
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn build_file_preview(path: &Path, line_number: Option<usize>) -> FilePreviewData {
    let file_name = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    let short_path = shorten_home_path(path);

    let Ok(meta) = fs::metadata(path) else {
        return FilePreviewData {
            file_name,
            short_path,
            badge: "ERR".to_string(),
            meta_summary: "Unavailable".to_string(),
            is_dir: false,
            is_binary: false,
            lines: vec![FilePreviewLine {
                number: None,
                text: "Could not read file metadata.".to_string(),
                highlighted: false,
            }],
            truncated: false,
        };
    };

    if meta.is_dir() {
        let all_entries = sorted_dir_entries(path, 200);
        let total = all_entries.len();
        let truncated = total > PREVIEW_MAX_LINES;
        let lines = all_entries
            .into_iter()
            .take(PREVIEW_MAX_LINES)
            .map(|entry| FilePreviewLine {
                number: None,
                text: entry,
                highlighted: false,
            })
            .collect();
        return FilePreviewData {
            file_name,
            short_path,
            badge: "DIR".to_string(),
            meta_summary: if total == 1 {
                "1 item".to_string()
            } else {
                format!("{total} items")
            },
            is_dir: true,
            is_binary: false,
            lines,
            truncated,
        };
    }

    let size_bytes = meta.len();
    let badge = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_uppercase())
        .filter(|e| !e.is_empty() && e.len() <= 5)
        .unwrap_or_else(|| "FILE".to_string());

    let mut buf = Vec::new();
    let read_ok = File::open(path)
        .and_then(|f| f.take(PREVIEW_MAX_BYTES as u64).read_to_end(&mut buf))
        .is_ok();

    if !read_ok {
        return FilePreviewData {
            file_name,
            short_path,
            badge,
            meta_summary: format_bytes(size_bytes),
            is_dir: false,
            is_binary: false,
            lines: vec![FilePreviewLine {
                number: None,
                text: "Permission denied or unreadable file.".to_string(),
                highlighted: false,
            }],
            truncated: false,
        };
    }

    let is_binary = buf.iter().take(2048).any(|&b| b == 0);
    if is_binary {
        return FilePreviewData {
            file_name,
            short_path,
            badge: if badge == "FILE" {
                "BIN".to_string()
            } else {
                badge
            },
            meta_summary: format!("Binary · {}", format_bytes(size_bytes)),
            is_dir: false,
            is_binary: true,
            lines: vec![FilePreviewLine {
                number: None,
                text: format!(
                    "Binary file ({}) — open in Finder or copy its path.",
                    format_bytes(size_bytes)
                ),
                highlighted: false,
            }],
            truncated: false,
        };
    }

    let text = String::from_utf8_lossy(&buf);
    let raw_lines: Vec<&str> = text.lines().collect();
    let total_lines = raw_lines.len();
    let fully_loaded = (size_bytes as usize) <= PREVIEW_MAX_BYTES;

    let start_idx = if let Some(target) = line_number {
        let zero = target.saturating_sub(1);
        let centered = zero.saturating_sub(4);
        centered.min(total_lines.saturating_sub(PREVIEW_MAX_LINES))
    } else {
        0
    };
    let end_idx = (start_idx + PREVIEW_MAX_LINES).min(total_lines);

    let mut lines: Vec<FilePreviewLine> = raw_lines[start_idx..end_idx]
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let num = start_idx + i + 1;
            let cleaned = s.replace('\t', "  ");
            FilePreviewLine {
                number: Some(num),
                text: cleaned,
                highlighted: line_number == Some(num),
            }
        })
        .collect();

    if lines.is_empty() {
        lines.push(FilePreviewLine {
            number: None,
            text: "(empty file)".to_string(),
            highlighted: false,
        });
    }

    let truncated = end_idx < total_lines || !fully_loaded;
    let lines_label = if fully_loaded {
        format!("{total_lines} lines")
    } else {
        format!("{total_lines}+ lines")
    };
    let meta_summary = match line_number {
        Some(ln) => format!("L{ln} · {} · {lines_label}", format_bytes(size_bytes)),
        None => format!("{} · {lines_label}", format_bytes(size_bytes)),
    };

    FilePreviewData {
        file_name,
        short_path,
        badge,
        meta_summary,
        is_dir: false,
        is_binary: false,
        lines,
        truncated,
    }
}

fn sorted_dir_entries(path: &Path, limit: usize) -> Vec<String> {
    let Ok(rd) = fs::read_dir(path) else {
        return Vec::new();
    };
    let mut dirs = Vec::new();
    let mut files = Vec::new();
    for entry in rd.flatten().take(limit) {
        let name = entry.file_name().to_string_lossy().into_owned();
        if entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
            dirs.push(format!("{name}/"));
        } else {
            files.push(name);
        }
    }
    dirs.sort_by_key(|s| s.to_ascii_lowercase());
    files.sort_by_key(|s| s.to_ascii_lowercase());
    dirs.extend(files);
    dirs
}

fn extract_row_chars(snap: &CompactPaneSnapshot, row: usize) -> Vec<(usize, char)> {
    let mut out = Vec::with_capacity(snap.cols);
    for col in 0..snap.cols {
        if let Some(cell) = snap.cells.get(row * snap.cols + col) {
            if (cell.3 & WIDE_SPACER_FLAG) != 0 {
                continue;
            }
            out.push((col, cell.0));
        }
    }
    out
}

fn extract_trimmed_span(
    row_cells: &[(usize, char)],
    mut left: usize,
    mut right: usize,
) -> Option<(String, usize, usize)> {
    while left <= right && is_trim_leading(row_cells[left].1) {
        left += 1;
    }
    while right >= left && is_trim_trailing(row_cells[right].1) {
        if right == 0 {
            return None;
        }
        right -= 1;
    }
    if left > right {
        return None;
    }
    let s: String = row_cells[left..=right].iter().map(|(_, c)| *c).collect();
    Some((s, row_cells[left].0, row_cells[right].0))
}

fn is_hard_delimiter(ch: char) -> bool {
    ch.is_whitespace()
        || matches!(
            ch,
            '│' | '┃'
                | '║'
                | '─'
                | '━'
                | '═'
                | '╭'
                | '╮'
                | '╰'
                | '╯'
                | '├'
                | '┤'
                | '┌'
                | '┐'
                | '└'
                | '┘'
        )
}

fn is_word_break(ch: char) -> bool {
    matches!(
        ch,
        '(' | ')'
            | '['
            | ']'
            | '{'
            | '}'
            | '<'
            | '>'
            | '"'
            | '\''
            | '`'
            | ','
            | ';'
            | '│'
            | '┃'
            | '─'
    )
}

fn is_trim_leading(ch: char) -> bool {
    matches!(
        ch,
        '"' | '\'' | '`' | '(' | '[' | '{' | '<' | ',' | ';' | '•' | '·'
    )
}

fn is_trim_trailing(ch: char) -> bool {
    matches!(
        ch,
        '"' | '\'' | '`' | ')' | ']' | '}' | '>' | ',' | ';' | '!' | '?' | '•' | '·'
    )
}

fn strip_surrounding_punct(raw: &str) -> &str {
    let s = raw.trim_start_matches(is_trim_leading);
    let s = s.trim_end_matches(is_trim_trailing);
    // Strip a trailing colon or period only when not part of `./` or `../`
    let s = s.trim_end_matches(':');
    if s.ends_with('.') && !s.ends_with("./") && s != "." && s != ".." {
        s.trim_end_matches('.')
    } else {
        s
    }
}

fn split_path_and_line(token: &str) -> (String, Option<usize>) {
    // Handle `#L123` or `#L123-L145`
    if let Some(hash_idx) = token.rfind("#L") {
        let rest = &token[hash_idx + 2..];
        let num_str: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if let Ok(line) = num_str.parse::<usize>() {
            if line > 0 {
                return (token[..hash_idx].to_string(), Some(line));
            }
        }
    }

    // Handle `:line` or `:line:col` (e.g. `src/main.rs:42` or `src/main.rs:42:10`)
    if let Some(colon1) = token.rfind(':') {
        let tail1 = &token[colon1 + 1..];
        if !tail1.is_empty() && tail1.chars().all(|c| c.is_ascii_digit()) {
            let prefix1 = &token[..colon1];
            if let Some(colon2) = prefix1.rfind(':') {
                let tail2 = &prefix1[colon2 + 1..];
                if !tail2.is_empty() && tail2.chars().all(|c| c.is_ascii_digit()) {
                    if let Ok(line) = tail2.parse::<usize>() {
                        if line > 0 {
                            return (prefix1[..colon2].to_string(), Some(line));
                        }
                    }
                }
            }
            if let Ok(line) = tail1.parse::<usize>() {
                if line > 0 {
                    return (prefix1.to_string(), Some(line));
                }
            }
        }
    }

    (token.to_string(), None)
}

fn looks_like_path_candidate(s: &str) -> bool {
    if s.starts_with('/')
        || s.starts_with("~/")
        || s.starts_with("./")
        || s.starts_with("../")
        || s.starts_with("file://")
    {
        return true;
    }
    if s.contains('/') && s.chars().any(|c| c.is_ascii_alphanumeric()) {
        return true;
    }
    // Single filename with extension like `Cargo.toml`, `ui.rs`, `README.md`
    if let Some(dot) = s.rfind('.') {
        let ext = &s[dot + 1..];
        if !ext.is_empty()
            && ext.len() <= 8
            && ext.chars().all(|c| c.is_ascii_alphanumeric())
            && s[..dot].chars().any(|c| c.is_ascii_alphanumeric())
        {
            return true;
        }
    }
    matches!(
        s,
        "Makefile" | "Dockerfile" | "LICENSE" | "CHANGELOG" | "Justfile" | "Brewfile"
    )
}

fn percent_decode_spaces(s: &str) -> String {
    s.replace("%20", " ")
}

fn shorten_home_path(path: &Path) -> String {
    let s = path.display().to_string();
    let home = rulo_core::home_dir().display().to_string();
    if !home.is_empty() {
        if let Some(rest) = s.strip_prefix(&home) {
            return format!("~{rest}");
        }
    }
    s
}

fn format_bytes(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rulo_core::CompactCell;

    fn make_snap(lines: &[&str], cols: usize) -> CompactPaneSnapshot {
        let rows = lines.len();
        let mut cells = vec![CompactCell(' ', 0xFFFFFFFF, 0x000000FF, 0); rows * cols];
        for (r, line) in lines.iter().enumerate() {
            for (c, ch) in line.chars().take(cols).enumerate() {
                cells[r * cols + c] = CompactCell(ch, 0xFFFFFFFF, 0x000000FF, 0);
            }
        }
        CompactPaneSnapshot {
            cols,
            rows,
            cells,
            cursor_col: 0,
            cursor_row: 0,
            cursor_visible: false,
            cursor_shape: Default::default(),
            display_offset: 0,
            title: String::new(),
            term_mode: 0,
            semantic_colors: false,
            hyperlinks: Vec::new(),
        }
    }

    #[test]
    fn extracts_selection_and_word_bounds_from_snapshot() {
        let snap = make_snap(
            &["hello crates/rulo-app/src/ui.rs:42 world", "second line"],
            48,
        );
        let sel = extract_selection_from_snapshot(&snap, (0, 6), (0, 34));
        assert_eq!(sel, "crates/rulo-app/src/ui.rs:42");

        let word = select_word_bounds_in_snapshot(&snap, 0, 12).expect("word bounds");
        assert_eq!(
            extract_selection_from_snapshot(&snap, word.0, word.1),
            "crates/rulo-app/src/ui.rs:42"
        );

        let line = select_line_bounds_in_snapshot(&snap, 1).expect("line bounds");
        assert_eq!(
            extract_selection_from_snapshot(&snap, line.0, line.1),
            "second line"
        );
    }

    #[test]
    fn detects_relative_and_line_annotated_paths_in_terminal() {
        let dir = std::env::temp_dir().join(format!("rulo-path-test-{}", std::process::id()));
        let _ = fs::create_dir_all(dir.join("src"));
        let file = dir.join("src/demo.rs");
        fs::write(&file, "fn one() {}\nfn two() {}\nfn three() {}\n").unwrap();

        let snap = make_snap(&["  error in `src/demo.rs:2:5` inside box│"], 60);
        let mut cache = PathPreviewCache::new();
        let detected = cache
            .detect_at("pane-1", &snap, 0, 16, &dir)
            .expect("should detect relative path");
        assert_eq!(detected.line_number, Some(2));
        assert!(!detected.is_dir);
        assert_eq!(detected.resolved_path, fs::canonicalize(&file).unwrap());

        let preview = cache.load_preview(&detected.resolved_path, detected.line_number);
        assert_eq!(preview.badge, "RS");
        assert_eq!(preview.lines.len(), 3);
        assert!(preview.lines[1].highlighted);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn executables_and_bundles_are_revealed_not_launched() {
        use PathOpenAction::*;
        assert_eq!(
            path_open_action(Path::new("/Applications/X.app"), true, true),
            Reveal
        );
        assert_eq!(
            path_open_action(Path::new("/tmp/run.command"), false, true),
            Reveal
        );
        assert_eq!(
            path_open_action(Path::new("/tmp/t.tool"), false, false),
            Reveal
        );
        assert_eq!(
            path_open_action(Path::new("/tmp/install.SH"), false, false),
            Reveal
        );
        assert_eq!(
            path_open_action(Path::new("/tmp/a.out"), false, true),
            Reveal
        );
        assert_eq!(
            path_open_action(Path::new("/tmp/mybin"), false, true),
            Reveal
        );
        // Existing behaviour: documents, plain files and directories still open.
        assert_eq!(
            path_open_action(Path::new("/tmp/notes.md"), false, false),
            Open
        );
        assert_eq!(
            path_open_action(Path::new("/tmp/notes.md"), false, true),
            Open
        );
        assert_eq!(path_open_action(Path::new("/tmp/data"), false, false), Open);
        assert_eq!(
            path_open_action(Path::new("/tmp/project"), true, true),
            Open
        );
        // Allowlist: anything not known to be a passive document is revealed, not opened.
        for risky in [
            "/tmp/i.dmg",
            "/tmp/link.webloc",
            "/tmp/x.inetloc",
            "/tmp/a.hta",
            "/tmp/a.wsf",
            "/tmp/a.reg",
            "/tmp/a.cpl",
            "/tmp/a.url",
            "/tmp/a.jse",
            "/tmp/a.mpkg",
        ] {
            assert_eq!(
                path_open_action(Path::new(risky), false, false),
                Reveal,
                "{risky}"
            );
        }
        // Bundle-like directories (.app, .prefPane, .saver, ...) are revealed.
        assert_eq!(
            path_open_action(Path::new("/tmp/X.prefPane"), true, false),
            Reveal
        );
        assert_eq!(
            path_open_action(Path::new("/tmp/Y.saver"), true, false),
            Reveal
        );
        // Source files still open on macOS/Linux; on Windows scripts may be associated with
        // an interpreter, so they are revealed there.
        let script_action = path_open_action(Path::new("/tmp/main.py"), false, false);
        if cfg!(windows) {
            assert_eq!(script_action, Reveal);
        } else {
            assert_eq!(script_action, Open);
        }
    }

    #[test]
    fn windows_open_never_uses_a_shell() {
        let url = "https://x.test/?a=1&b=2|calc%PATH%";
        let (program, args) = windows_open_command(url);
        assert_eq!(program, "rundll32.exe");
        assert_eq!(
            args,
            vec!["url.dll,FileProtocolHandler".to_string(), url.to_string()]
        );
    }

    #[test]
    fn repeated_hover_reuses_cached_stat_within_ttl() {
        let dir = std::env::temp_dir().join(format!("rulo-hover-cache-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("hover.rs");
        fs::write(&file, "x").unwrap();
        let mut cache = PathPreviewCache::new();
        let first = cache.resolve_candidate("hover.rs", &dir).unwrap();
        // Removing the file proves the second lookup did not touch the filesystem.
        fs::remove_file(&file).unwrap();
        let second = cache.resolve_candidate("hover.rs", &dir).unwrap();
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(first, second);
    }

    #[test]
    fn splits_hash_line_ranges_and_git_diff_prefixes() {
        assert_eq!(
            split_path_and_line("crates/rulo-app/src/main.rs#L120-L140"),
            ("crates/rulo-app/src/main.rs".to_string(), Some(120))
        );
        assert_eq!(
            split_path_and_line("/tmp/foo.rs:88:12"),
            ("/tmp/foo.rs".to_string(), Some(88))
        );
    }

    #[test]
    fn detects_urls_markdown_links_and_localhost() {
        let snap = make_snap(
            &[
                "See https://github.com/anomalyco/opencode/issues/1.",
                "Docs [link](https://en.wikipedia.org/wiki/Rust_(lang)) ok",
                "Server listening at localhost:3000/api, ready!",
            ],
            72,
        );
        let u1 = detect_url_at("p1", &snap, 0, 12).expect("https url");
        assert_eq!(u1.url, "https://github.com/anomalyco/opencode/issues/1");

        let u2 = detect_url_at("p1", &snap, 1, 20).expect("markdown balanced parens url");
        assert_eq!(u2.url, "https://en.wikipedia.org/wiki/Rust_(lang)");

        let u3 = detect_url_at("p1", &snap, 2, 24).expect("localhost url");
        assert_eq!(u3.url, "http://localhost:3000/api");
    }
}
