use crate::preview_media::{
    AppBundleMeta, PreviewImageData, is_image_extension, is_pdf_extension, load_app_bundle_meta,
    load_image_preview, load_pdf_preview,
};
use crate::syntax::{SyntaxLang, SyntaxToken, highlight_lines};
use rulo_core::{CELL_FLAG_WRAPLINE, CompactHyperlinkSpan, CompactPaneSnapshot};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const WIDE_SPACER_FLAG: u8 = 1 << 5;
pub const PREVIEW_VISIBLE_LINES: usize = 16;
pub const PREVIEW_DIR_VISIBLE_ROWS: usize = 11;
const PREVIEW_BUFFER_LINES: usize = 160;
const PREVIEW_MAX_BYTES: usize = 256 * 1024;
const PREVIEW_MEDIA_MAX_DIM: u32 = 960;
const COPY_MAX_BYTES: usize = 2 * 1024 * 1024;
const EXISTS_TTL: Duration = Duration::from_secs(2);
const PROJECT_ROOT_TTL: Duration = Duration::from_secs(5);
const PREVIEW_TTL: Duration = Duration::from_secs(3);

/// Inclusive column range on a single visible terminal row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CellSpan {
    pub row: usize,
    pub col_start: usize,
    pub col_end: usize,
}

/// A detected filesystem path located on one or more visible rows of a terminal pane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedPath {
    pub pane_id: String,
    pub row: usize,
    pub col_start: usize,
    pub col_end: usize, // inclusive, on the hovered row
    /// Every row segment belonging to this path (for multi-row wraps and OSC 8 spans).
    pub spans: Vec<CellSpan>,
    pub resolved_path: PathBuf,
    pub line_number: Option<usize>,
    pub end_line: Option<usize>,
    pub is_dir: bool,
}

/// A detected clickable URL (`https://`, `http://`, `localhost:port`, `mailto:`) on visible rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedUrl {
    pub pane_id: String,
    pub row: usize,
    pub col_start: usize,
    pub col_end: usize, // inclusive, on the hovered row
    pub spans: Vec<CellSpan>,
    pub url: String,
}

#[derive(Debug, Clone)]
pub struct FilePreviewLine {
    pub number: Option<usize>,
    pub text: String,
    pub tokens: Vec<SyntaxToken>,
    pub highlighted: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirEntryKind {
    Dir,
    Code,
    Image,
    Pdf,
    Doc,
    Config,
    Archive,
    Binary,
    Other,
}

#[derive(Debug, Clone)]
pub struct DirEntryPreview {
    pub name: String,
    pub is_dir: bool,
    pub kind: DirEntryKind,
    pub ext_tag: String,
    pub detail: String,
}

#[derive(Debug, Clone)]
pub enum PreviewBody {
    Code {
        lang: SyntaxLang,
        lines: Vec<FilePreviewLine>,
    },
    Directory {
        entries: Vec<DirEntryPreview>,
        bundle: Option<AppBundleMeta>,
    },
    Image {
        image: PreviewImageData,
        has_alpha: bool,
    },
    Pdf {
        image: PreviewImageData,
        page_count: usize,
    },
    Message {
        text: String,
    },
}

#[derive(Debug, Clone)]
pub struct FilePreviewData {
    pub file_name: String,
    pub short_path: String,
    pub badge: String,
    pub line_badge: Option<String>,
    pub meta_summary: String,
    pub open_action: PathOpenAction,
    pub is_dir: bool,
    pub is_binary: bool,
    pub body: PreviewBody,
    /// Default first visible index inside scrollable bodies (centers around `line_number`).
    pub initial_scroll: usize,
    pub truncated: bool,
}

impl FilePreviewData {
    /// Returns the GPU-uploadable image thumbnail if this preview carries one (image, PDF, or `.app` icon).
    pub fn preview_image(&self) -> Option<&PreviewImageData> {
        match &self.body {
            PreviewBody::Image { image, .. } | PreviewBody::Pdf { image, .. } => Some(image),
            PreviewBody::Directory {
                bundle: Some(meta), ..
            } => meta.icon.as_ref(),
            _ => None,
        }
    }

    pub fn scrollable_len(&self) -> usize {
        match &self.body {
            PreviewBody::Code { lines, .. } => lines.len(),
            PreviewBody::Directory { entries, .. } => entries.len(),
            _ => 0,
        }
    }

    pub fn visible_capacity(&self) -> usize {
        match &self.body {
            PreviewBody::Code { .. } => PREVIEW_VISIBLE_LINES,
            PreviewBody::Directory { .. } => PREVIEW_DIR_VISIBLE_ROWS,
            _ => 0,
        }
    }
}

/// Cached filesystem facts for one candidate path (keyed by the cwd-joined candidate).
struct StatEntry {
    exists: bool,
    is_dir: bool,
    canonical: Option<PathBuf>,
    ts: Instant,
}

type PreviewCacheKey = (PathBuf, Option<usize>, Option<usize>);

pub struct PathPreviewCache {
    exists_cache: HashMap<PathBuf, StatEntry>,
    project_root_cache: HashMap<PathBuf, (PathBuf, Instant)>,
    preview_cache: HashMap<PreviewCacheKey, (FilePreviewData, Instant)>,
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
            project_root_cache: HashMap::new(),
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

    fn project_root_cached(&mut self, cwd: &Path) -> PathBuf {
        let now = Instant::now();
        if let Some((root, ts)) = self.project_root_cache.get(cwd) {
            if now.saturating_duration_since(*ts) < PROJECT_ROOT_TTL {
                return root.clone();
            }
        }
        if self.project_root_cache.len() > 64 {
            self.project_root_cache
                .retain(|_, (_, ts)| now.saturating_duration_since(*ts) < PROJECT_ROOT_TTL);
        }
        let root = rulo_core::resolve_project_root(cwd);
        self.project_root_cache
            .insert(cwd.to_path_buf(), (root.clone(), now));
        root
    }

    /// Returns cached preview data if still fresh, without touching disk.
    pub fn cached_preview(
        &self,
        path: &Path,
        line_number: Option<usize>,
        end_line: Option<usize>,
    ) -> Option<FilePreviewData> {
        let key = (path.to_path_buf(), line_number, end_line);
        let now = Instant::now();
        self.preview_cache
            .get(&key)
            .filter(|(_, ts)| now.saturating_duration_since(*ts) < PREVIEW_TTL)
            .map(|(data, _)| data.clone())
    }

    /// Stores a preview produced by a background worker in the cache.
    pub fn insert_preview(
        &mut self,
        path: PathBuf,
        line_number: Option<usize>,
        end_line: Option<usize>,
        data: FilePreviewData,
    ) {
        const MAX_PREVIEW_CACHE_ENTRIES: usize = 16;
        let now = Instant::now();
        // Always purge expired previews so decoded RGBA image/PDF thumbnails cannot accumulate.
        self.preview_cache
            .retain(|_, (_, ts)| now.saturating_duration_since(*ts) < PREVIEW_TTL);
        while self.preview_cache.len() >= MAX_PREVIEW_CACHE_ENTRIES {
            let Some(oldest_key) = self
                .preview_cache
                .iter()
                .min_by_key(|(_, (_, ts))| *ts)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            self.preview_cache.remove(&oldest_key);
        }
        self.preview_cache
            .insert((path, line_number, end_line), (data, now));
    }

    /// Loads (or returns cached) lightweight preview data synchronously. Prefer `cached_preview` +
    /// background `build_file_preview` on the UI thread; this helper remains useful for tests.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn load_preview(
        &mut self,
        path: &Path,
        line_number: Option<usize>,
        end_line: Option<usize>,
    ) -> FilePreviewData {
        if let Some(cached) = self.cached_preview(path, line_number, end_line) {
            return cached;
        }
        let data = build_file_preview(path, line_number, end_line);
        self.insert_preview(path.to_path_buf(), line_number, end_line, data.clone());
        data
    }

    /// Detects an existing filesystem path under `(row, col)` in `snap`, honoring OSC 8
    /// hyperlinks first, then wrapped/TUI-padded/quoted/annotated tokens resolved against
    /// `cwd` and its project/git root.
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

        // 0. Native OSC 8 hyperlink takes precedence (handles basename labels like `hover.rs`
        //    pointing to `file:///.../crates/rulo-app/src/app/hover.rs#L123-L145`).
        if let Some((uri, spans)) = osc8_hyperlink_at(snap, row, col) {
            if is_web_or_mail_uri(uri) {
                return None;
            }
            if let Some((resolved, line_number, end_line, is_dir)) =
                self.resolve_candidate(uri, cwd)
            {
                let hovered_span =
                    spans
                        .iter()
                        .find(|s| s.row == row)
                        .copied()
                        .unwrap_or(CellSpan {
                            row,
                            col_start: col,
                            col_end: col,
                        });
                return Some(DetectedPath {
                    pane_id: pane_id.to_string(),
                    row: hovered_span.row,
                    col_start: hovered_span.col_start,
                    col_end: hovered_span.col_end,
                    spans,
                    resolved_path: resolved,
                    line_number,
                    end_line,
                    is_dir,
                });
            }
        }

        let row_cells = extract_row_chars(snap, row);
        let idx = row_cells.iter().position(|(c, _)| *c == col)?;
        let ch = row_cells[idx].1;
        if is_hard_delimiter(ch) {
            return None;
        }

        // 1. Expand to a whitespace/box-border delimited token around `idx`.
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

        // Candidate list: `(candidate_text, spans_across_rows, hovered_row_span, after_idx_on_row)`
        let mut candidates: Vec<(String, Vec<CellSpan>, CellSpan, Option<usize>)> = Vec::new();

        // 2. Soft-wrapped token stitching (uses `WRAPLINE` flag + edge fallback across 2+ rows).
        if let Some((wrapped_text, wrapped_spans)) =
            stitch_soft_wrapped_token(snap, row, &row_cells, left, right)
        {
            if wrapped_text != raw_token {
                let hovered = wrapped_spans
                    .iter()
                    .find(|s| s.row == row)
                    .copied()
                    .unwrap_or(CellSpan {
                        row,
                        col_start: col_start_raw,
                        col_end: col_end_raw,
                    });
                let after = wrapped_spans
                    .last()
                    .is_some_and(|s| s.row == row)
                    .then_some(right);
                candidates.push((wrapped_text, wrapped_spans, hovered, after));
            }
        }

        // 3. TUI-padded / box-bordered wrap stitching (e.g. indented chat bubbles in Claude/Agy).
        for (tui_text, tui_spans) in stitch_tui_wrapped_tokens(snap, row, &row_cells, left, right) {
            let hovered = tui_spans
                .iter()
                .find(|s| s.row == row)
                .copied()
                .unwrap_or(CellSpan {
                    row,
                    col_start: col_start_raw,
                    col_end: col_end_raw,
                });
            let after = tui_spans
                .last()
                .is_some_and(|s| s.row == row)
                .then_some(right);
            candidates.push((tui_text, tui_spans, hovered, after));
        }

        // 4. Current-row token + markdown `[label](path)` + `key=path` sub-candidates.
        if let Some((sub, sub_l, sub_r, trim_left_idx)) =
            extract_trimmed_span(&row_cells, left, right)
        {
            let span = CellSpan {
                row,
                col_start: sub_l,
                col_end: sub_r,
            };
            candidates.push((sub.clone(), vec![span], span, Some(right)));

            if let Some(paren_start) = sub.find("](") {
                let inner = sub[paren_start + 2..].trim_end_matches(')');
                if !inner.is_empty() {
                    let prefix_chars = sub[..paren_start + 2].chars().count();
                    let inner_chars = inner.chars().count();
                    let c_start = row_cells
                        .get(trim_left_idx + prefix_chars)
                        .map(|(c, _)| *c)
                        .unwrap_or(sub_l);
                    let c_end = row_cells
                        .get(trim_left_idx + prefix_chars + inner_chars.saturating_sub(1))
                        .map(|(c, _)| *c)
                        .unwrap_or(sub_r);
                    let inner_span = CellSpan {
                        row,
                        col_start: c_start.min(c_end),
                        col_end: c_end.max(c_start),
                    };
                    candidates.push((inner.to_string(), vec![inner_span], inner_span, Some(right)));
                }
            }

            if let Some(eq_pos) = sub.find('=') {
                let rhs = &sub[eq_pos + 1..];
                if !rhs.is_empty() {
                    let prefix_chars = sub[..eq_pos + 1].chars().count();
                    let rhs_start = row_cells
                        .get(trim_left_idx + prefix_chars)
                        .map(|(c, _)| *c)
                        .unwrap_or(sub_l);
                    let rhs_span = CellSpan {
                        row,
                        col_start: rhs_start.min(sub_r),
                        col_end: sub_r.max(rhs_start),
                    };
                    candidates.push((rhs.to_string(), vec![rhs_span], rhs_span, Some(right)));
                }
            }
        }

        // 5. Quoted paths with spaces on the same row (e.g. `"my folder/notes.md"` or `` `a b.rs` ``).
        if let Some((quoted, q_start, q_end, close_quote_idx)) =
            extract_quoted_path_span(&row_cells, idx)
        {
            let q_span = CellSpan {
                row,
                col_start: q_start,
                col_end: q_end,
            };
            candidates.push((quoted, vec![q_span], q_span, Some(close_quote_idx)));
        }

        for (cand, spans, hovered, after_idx) in candidates {
            if let Some((resolved, line_number, end_line, is_dir)) =
                self.resolve_candidate(&cand, cwd)
            {
                let (final_line, final_end) = match line_number {
                    Some(l) => (Some(l), end_line),
                    None => match after_idx
                        .and_then(|idx_after| parse_adjacent_line_annotation(&row_cells, idx_after))
                    {
                        Some((al, ae)) => (Some(al), ae),
                        None => (None, None),
                    },
                };
                return Some(DetectedPath {
                    pane_id: pane_id.to_string(),
                    row: hovered.row,
                    col_start: hovered.col_start.min(hovered.col_end),
                    col_end: hovered.col_end.max(hovered.col_start),
                    spans,
                    resolved_path: resolved,
                    line_number: final_line,
                    end_line: final_end,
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
    ) -> Option<(PathBuf, Option<usize>, Option<usize>, bool)> {
        let cleaned = strip_surrounding_punct(raw);
        if cleaned.len() < 2 {
            return None;
        }
        // Ignore web/mail URLs and pure CLI flags.
        if is_web_or_mail_uri(cleaned) || cleaned.starts_with("--") {
            return None;
        }

        let (path_part, line_number, end_line) = split_path_and_line(cleaned);
        if path_part.is_empty() {
            return None;
        }

        // Guard against noisy bare words like "a", "in", "src" unless they look like a path/file.
        if !looks_like_path_candidate(&path_part) {
            return None;
        }

        let mut try_paths: Vec<PathBuf> = Vec::with_capacity(6);
        if path_part.starts_with("file://") {
            if let Some(decoded) = decode_file_uri(&path_part) {
                try_paths.push(decoded);
            } else {
                return None;
            }
        } else if let Some(rest) = path_part.strip_prefix("~/") {
            try_paths.push(rulo_core::home_dir().join(rest));
        } else if path_part == "~" {
            try_paths.push(rulo_core::home_dir());
        } else if path_part.starts_with('/') || Path::new(&path_part).is_absolute() {
            try_paths.push(PathBuf::from(&path_part));
        } else {
            // 1. Relative to session cwd
            try_paths.push(cwd.join(&path_part));

            // 2. Relative to git/project root (when shell cd'd into a subdir while the agent
            //    prints repo-root-relative paths like `crates/rulo-app/src/main.rs`).
            let project_root = self.project_root_cached(cwd);
            if project_root != cwd {
                try_paths.push(project_root.join(&path_part));
            }

            // 3. Git diff `a/path` or `b/path` prefix
            if let Some(stripped) = path_part
                .strip_prefix("a/")
                .or_else(|| path_part.strip_prefix("b/"))
            {
                try_paths.push(cwd.join(stripped));
                if project_root != cwd {
                    try_paths.push(project_root.join(stripped));
                }
            }

            // 4. Repo-name-prefixed paths (e.g. `RULO/crates/...`)
            if let Some(parent) = cwd.parent() {
                try_paths.push(parent.join(&path_part));
            }
            if project_root != cwd {
                if let Some(parent) = project_root.parent() {
                    try_paths.push(parent.join(&path_part));
                }
            }
        }

        for candidate in try_paths {
            let (exists, is_dir, canonical) = self.stat_cached(&candidate);
            if exists {
                let canonical = canonical.unwrap_or(candidate);
                return Some((canonical, line_number, end_line, is_dir));
            }
        }

        None
    }
}

/// Returns `(uri, all_spans_for_this_hyperlink)` when `(row, col)` falls on an OSC 8 link.
fn osc8_hyperlink_at(
    snap: &CompactPaneSnapshot,
    row: usize,
    col: usize,
) -> Option<(&str, Vec<CellSpan>)> {
    let hit = snap
        .hyperlinks
        .iter()
        .find(|h| h.row == row && col >= h.col_start && col <= h.col_end)?;

    let mut spans: Vec<CellSpan> = if let Some(ref id) = hit.id {
        snap.hyperlinks
            .iter()
            .filter(|h| h.uri == hit.uri && h.id.as_deref() == Some(id.as_str()))
            .map(|h| CellSpan {
                row: h.row,
                col_start: h.col_start,
                col_end: h.col_end,
            })
            .collect()
    } else {
        collect_adjacent_same_uri_spans(&snap.hyperlinks, hit)
    };
    spans.sort_by_key(|s| (s.row, s.col_start));
    if spans.is_empty() {
        spans.push(CellSpan {
            row: hit.row,
            col_start: hit.col_start,
            col_end: hit.col_end,
        });
    }
    Some((hit.uri.as_str(), spans))
}

fn collect_adjacent_same_uri_spans(
    all: &[CompactHyperlinkSpan],
    hit: &CompactHyperlinkSpan,
) -> Vec<CellSpan> {
    let mut spans = vec![CellSpan {
        row: hit.row,
        col_start: hit.col_start,
        col_end: hit.col_end,
    }];
    let mut cur_row = hit.row;
    while cur_row > 0 {
        let prev_row = cur_row - 1;
        if let Some(prev) = all
            .iter()
            .rev()
            .find(|h| h.row == prev_row && h.uri == hit.uri && h.id.is_none())
        {
            spans.push(CellSpan {
                row: prev.row,
                col_start: prev.col_start,
                col_end: prev.col_end,
            });
            cur_row = prev_row;
        } else {
            break;
        }
    }
    cur_row = hit.row;
    loop {
        let next_row = cur_row + 1;
        if let Some(next) = all
            .iter()
            .find(|h| h.row == next_row && h.uri == hit.uri && h.id.is_none())
        {
            spans.push(CellSpan {
                row: next.row,
                col_start: next.col_start,
                col_end: next.col_end,
            });
            cur_row = next_row;
        } else {
            break;
        }
    }
    spans
}

fn is_web_or_mail_uri(s: &str) -> bool {
    s.starts_with("http://") || s.starts_with("https://") || s.starts_with("mailto:")
}

/// Checks whether `row` soft-wrapped into `row + 1` via `CELL_FLAG_WRAPLINE` (or falls back
/// to checking that the rightmost cell is non-delimiter when an older daemon omits the bit).
fn row_continues_to_next(snap: &CompactPaneSnapshot, row: usize) -> bool {
    if row + 1 >= snap.rows || snap.cols == 0 {
        return false;
    }
    let last_idx = row * snap.cols + (snap.cols - 1);
    let Some(last_cell) = snap.cells.get(last_idx) else {
        return false;
    };
    if (last_cell.3 & CELL_FLAG_WRAPLINE) != 0 {
        return true;
    }
    // Fallback for snapshots produced before `CELL_FLAG_WRAPLINE` existed.
    !is_hard_delimiter(last_cell.0)
}

/// Stitches a soft-wrapped token across up to 4 rows in each direction using `WRAPLINE` / edge
/// continuity, returning the concatenated text and per-row `CellSpan`s.
fn stitch_soft_wrapped_token(
    snap: &CompactPaneSnapshot,
    row: usize,
    row_cells: &[(usize, char)],
    left: usize,
    right: usize,
) -> Option<(String, Vec<CellSpan>)> {
    let cur_start = row_cells[left].0;
    let cur_end = row_cells[right].0;
    let cur_text: String = row_cells[left..=right].iter().map(|(_, c)| *c).collect();

    let mut before: Vec<(String, CellSpan)> = Vec::new();
    let mut r = row;
    let mut starts_at_zero = cur_start == 0;
    while starts_at_zero && r > 0 && before.len() < 4 && row_continues_to_next(snap, r - 1) {
        let prev = extract_row_chars(snap, r - 1);
        let Some(&(last_col, last_ch)) = prev.last() else {
            break;
        };
        if last_col + 1 < snap.cols || is_hard_delimiter(last_ch) {
            break;
        }
        let mut p = prev.len() - 1;
        while p > 0 && !is_hard_delimiter(prev[p - 1].1) {
            p -= 1;
        }
        let piece: String = prev[p..].iter().map(|(_, c)| *c).collect();
        let span = CellSpan {
            row: r - 1,
            col_start: prev[p].0,
            col_end: last_col,
        };
        starts_at_zero = prev[p].0 == 0;
        before.push((piece, span));
        r -= 1;
    }

    let mut after: Vec<(String, CellSpan)> = Vec::new();
    let mut r = row;
    let mut touches_right = cur_end + 1 >= snap.cols;
    while touches_right && r + 1 < snap.rows && after.len() < 4 && row_continues_to_next(snap, r) {
        let next = extract_row_chars(snap, r + 1);
        let Some(&(first_col, first_ch)) = next.first() else {
            break;
        };
        if first_col != 0 || is_hard_delimiter(first_ch) {
            break;
        }
        let mut n = 0;
        while n + 1 < next.len() && !is_hard_delimiter(next[n + 1].1) {
            n += 1;
        }
        let piece: String = next[..=n].iter().map(|(_, c)| *c).collect();
        let span = CellSpan {
            row: r + 1,
            col_start: 0,
            col_end: next[n].0,
        };
        touches_right = next[n].0 + 1 >= snap.cols;
        after.push((piece, span));
        r += 1;
    }

    if before.is_empty() && after.is_empty() {
        return None;
    }

    let mut full = String::new();
    let mut spans = Vec::with_capacity(before.len() + 1 + after.len());
    for (piece, span) in before.into_iter().rev() {
        full.push_str(&piece);
        spans.push(span);
    }
    full.push_str(&cur_text);
    spans.push(CellSpan {
        row,
        col_start: cur_start,
        col_end: cur_end,
    });
    for (piece, span) in after {
        full.push_str(&piece);
        spans.push(span);
    }
    Some((full, spans))
}

/// Handles paths wrapped inside padded/indented/box-bordered TUI chat layouts where the path
/// does not touch column `0` or `snap.cols - 1` (e.g. `│  crates/rulo-app/src/` followed on the
/// next row by `│  path_preview.rs:42`).
fn stitch_tui_wrapped_tokens(
    snap: &CompactPaneSnapshot,
    row: usize,
    row_cells: &[(usize, char)],
    left: usize,
    right: usize,
) -> Vec<(String, Vec<CellSpan>)> {
    let mut out = Vec::new();
    let cur_text: String = row_cells[left..=right].iter().map(|(_, c)| *c).collect();
    let cur_span = CellSpan {
        row,
        col_start: row_cells[left].0,
        col_end: row_cells[right].0,
    };

    // Is this token the first token inside the TUI's left gutter on `row`?
    let is_first_in_row = row_cells[..left]
        .iter()
        .all(|(_, ch)| is_tui_gutter_char(*ch));
    // Is this token the last token before trailing spaces / right box border on `row`?
    let is_last_in_row = row_cells[right + 1..]
        .iter()
        .all(|(_, ch)| is_tui_gutter_char(*ch));

    // Look backward to previous row's last token.
    let prev_part = if is_first_in_row && row > 0 {
        last_content_token_on_row(snap, row - 1).filter(|(txt, _)| looks_like_wrapped_prefix(txt))
    } else {
        None
    };

    // Look forward to next row's first token.
    let next_part = if is_last_in_row && row + 1 < snap.rows && looks_like_wrapped_prefix(&cur_text)
    {
        first_content_token_on_row(snap, row + 1)
    } else {
        None
    };

    if let (Some((p_txt, p_span)), Some((n_txt, n_span))) = (&prev_part, &next_part) {
        out.push((
            format!("{p_txt}{cur_text}{n_txt}"),
            vec![*p_span, cur_span, *n_span],
        ));
    }
    if let Some((p_txt, p_span)) = prev_part {
        out.push((format!("{p_txt}{cur_text}"), vec![p_span, cur_span]));
    }
    if let Some((n_txt, n_span)) = next_part {
        out.push((format!("{cur_text}{n_txt}"), vec![cur_span, n_span]));
    }
    out
}

fn is_tui_gutter_char(ch: char) -> bool {
    is_hard_delimiter(ch)
        || matches!(
            ch,
            '•' | '·' | '▸' | '›' | '❯' | '●' | '⎿' | '└' | '├' | '>'
        )
}

fn looks_like_wrapped_prefix(token: &str) -> bool {
    let t = strip_surrounding_punct(token);
    t.contains('/')
        || t.starts_with("~/")
        || t.starts_with("./")
        || t.starts_with("../")
        || t.starts_with("file://")
        || t.starts_with('@')
}

fn first_content_token_on_row(
    snap: &CompactPaneSnapshot,
    row: usize,
) -> Option<(String, CellSpan)> {
    let cells = extract_row_chars(snap, row);
    let start = cells.iter().position(|(_, ch)| !is_tui_gutter_char(*ch))?;
    let mut end = start;
    while end + 1 < cells.len() && !is_hard_delimiter(cells[end + 1].1) {
        end += 1;
    }
    let text: String = cells[start..=end].iter().map(|(_, c)| *c).collect();
    Some((
        text,
        CellSpan {
            row,
            col_start: cells[start].0,
            col_end: cells[end].0,
        },
    ))
}

fn last_content_token_on_row(snap: &CompactPaneSnapshot, row: usize) -> Option<(String, CellSpan)> {
    let cells = extract_row_chars(snap, row);
    let end = cells.iter().rposition(|(_, ch)| !is_tui_gutter_char(*ch))?;
    let mut start = end;
    while start > 0 && !is_hard_delimiter(cells[start - 1].1) {
        start -= 1;
    }
    let text: String = cells[start..=end].iter().map(|(_, c)| *c).collect();
    Some((
        text,
        CellSpan {
            row,
            col_start: cells[start].0,
            col_end: cells[end].0,
        },
    ))
}

/// If `idx` lies inside matching quotes (`"..."`, `'...'`, or `` `...` ``) on the same row,
/// returns `(inner_text, col_start, col_end, closing_quote_idx)`.
fn extract_quoted_path_span(
    row_cells: &[(usize, char)],
    idx: usize,
) -> Option<(String, usize, usize, usize)> {
    for quote in ['"', '\'', '`'] {
        let left = (0..idx).rev().find(|&i| {
            let ch = row_cells[i].1;
            ch == quote || is_box_border(ch)
        });
        let Some(l) = left.filter(|&i| row_cells[i].1 == quote) else {
            continue;
        };
        let right = (idx + 1..row_cells.len()).find(|&i| {
            let ch = row_cells[i].1;
            ch == quote || is_box_border(ch)
        });
        let Some(r) = right.filter(|&i| row_cells[i].1 == quote) else {
            continue;
        };
        if r <= l + 1 {
            continue;
        }
        let inner: String = row_cells[l + 1..r].iter().map(|(_, c)| *c).collect();
        if inner.contains(' ') {
            return Some((inner, row_cells[l + 1].0, row_cells[r - 1].0, r));
        }
    }
    None
}

/// Recognizes an adjacent line-number parenthetical right after a path token on the same row,
/// such as `src/main.rs (line 42)`, `src/main.rs (L42)`, or `src/main.rs (lines 42-58)`.
fn parse_adjacent_line_annotation(
    row_cells: &[(usize, char)],
    right_idx: usize,
) -> Option<(usize, Option<usize>)> {
    let mut i = right_idx + 1;
    while i < row_cells.len() && row_cells[i].1 == ' ' {
        i += 1;
    }
    if i >= row_cells.len() || row_cells[i].1 != '(' {
        return None;
    }
    let close = (i + 1..row_cells.len().min(i + 28)).find(|&k| row_cells[k].1 == ')')?;
    let inner: String = row_cells[i + 1..close].iter().map(|(_, c)| *c).collect();
    let trimmed = inner.trim();
    let rest = trimmed
        .strip_prefix("lines ")
        .or_else(|| trimmed.strip_prefix("line "))
        .or_else(|| trimmed.strip_prefix("Lines "))
        .or_else(|| trimmed.strip_prefix("Line "))
        .or_else(|| trimmed.strip_prefix('L'))
        .or_else(|| trimmed.strip_prefix('l'))?;
    parse_line_or_range(rest.trim())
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

/// What to do when the user Cmd/Ctrl+clicks or chooses Open on a detected filesystem path.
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

/// Detects a clickable URL (`https://`, `http://`, `mailto:`, `localhost:<port>`) under
/// `(row, col)`, honoring OSC 8 hyperlinks first.
pub fn detect_url_at(
    pane_id: &str,
    snap: &CompactPaneSnapshot,
    row: usize,
    col: usize,
) -> Option<DetectedUrl> {
    if row >= snap.rows || col >= snap.cols || snap.cols == 0 {
        return None;
    }

    // 0. Native OSC 8 web/mailto hyperlinks take precedence (handles `[docs](https://...)`).
    if let Some((uri, spans)) = osc8_hyperlink_at(snap, row, col) {
        if let Some((url, _, _)) = extract_url_candidate(uri) {
            let hovered = spans
                .iter()
                .find(|s| s.row == row)
                .copied()
                .unwrap_or(CellSpan {
                    row,
                    col_start: col,
                    col_end: col,
                });
            return Some(DetectedUrl {
                pane_id: pane_id.to_string(),
                row: hovered.row,
                col_start: hovered.col_start,
                col_end: hovered.col_end,
                spans,
                url,
            });
        }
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

    if let Some((wrapped, spans)) = stitch_soft_wrapped_token(snap, row, &row_cells, left, right) {
        if let Some((url, _, _)) = extract_url_candidate(&wrapped) {
            let hovered = spans
                .iter()
                .find(|s| s.row == row)
                .copied()
                .unwrap_or(CellSpan {
                    row,
                    col_start: col_start_raw,
                    col_end: col_end_raw,
                });
            return Some(DetectedUrl {
                pane_id: pane_id.to_string(),
                row: hovered.row,
                col_start: hovered.col_start,
                col_end: hovered.col_end,
                spans,
                url,
            });
        }
    }

    if let Some((url, trim_l, trim_r)) = extract_url_candidate(&raw_token) {
        let c_start = row_cells
            .get(left + trim_l)
            .map(|(c, _)| *c)
            .unwrap_or(col_start_raw);
        let c_end = row_cells
            .get(right.saturating_sub(trim_r))
            .map(|(c, _)| *c)
            .unwrap_or(col_end_raw);
        let span = CellSpan {
            row,
            col_start: c_start.min(c_end),
            col_end: c_end.max(c_start),
        };
        return Some(DetectedUrl {
            pane_id: pane_id.to_string(),
            row,
            col_start: span.col_start,
            col_end: span.col_end,
            spans: vec![span],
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
    let meta = fs::metadata(path).map_err(|e| {
        if rulo_core::is_es() {
            format!("No se puede leer: {e}")
        } else {
            format!("Cannot read: {e}")
        }
    })?;
    if meta.is_dir() {
        let entries = sorted_dir_entries(path, 200);
        return Ok(entries.join("\n"));
    }
    if meta.len() as usize > COPY_MAX_BYTES {
        return Err(if rulo_core::is_es() {
            format!(
                "Archivo demasiado grande ({}) para copiar",
                format_bytes(meta.len())
            )
        } else {
            format!("File too large ({}) to copy", format_bytes(meta.len()))
        });
    }
    let bytes = fs::read(path).map_err(|e| {
        if rulo_core::is_es() {
            format!("Error de lectura: {e}")
        } else {
            format!("Read failed: {e}")
        }
    })?;
    if bytes.iter().take(2048).any(|&b| b == 0) {
        return Err(rulo_core::tr(
            "Binary file cannot be copied as text",
            "No se puede copiar un archivo binario como texto",
        )
        .to_string());
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Builds a rich scrollable preview for code, images, SVGs, PDFs, folders, and `.app` bundles.
/// Safe to execute on a background worker thread.
pub fn build_file_preview(
    path: &Path,
    line_number: Option<usize>,
    end_line: Option<usize>,
) -> FilePreviewData {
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
            line_badge: None,
            meta_summary: rulo_core::tr("Unavailable", "No disponible").to_string(),
            open_action: PathOpenAction::Reveal,
            is_dir: false,
            is_binary: false,
            body: PreviewBody::Message {
                text: rulo_core::tr(
                    "Could not read file metadata.",
                    "No se pudieron leer los metadatos del archivo.",
                )
                .to_string(),
            },
            initial_scroll: 0,
            truncated: false,
        };
    };

    #[cfg(unix)]
    let has_exec_bit = {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    };
    #[cfg(not(unix))]
    let has_exec_bit = false;
    let open_action = path_open_action(path, meta.is_dir(), has_exec_bit);

    if meta.is_dir() {
        let bundle = load_app_bundle_meta(path);
        let inspect_dir = if bundle.is_some() && path.join("Contents").is_dir() {
            path.join("Contents")
        } else {
            path.to_path_buf()
        };
        let (all_entries, folder_count, file_count) = collect_rich_dir_entries(&inspect_dir, 200);
        let total = all_entries.len();
        let truncated = total > PREVIEW_BUFFER_LINES;
        let entries: Vec<DirEntryPreview> =
            all_entries.into_iter().take(PREVIEW_BUFFER_LINES).collect();
        let badge = if bundle.is_some() {
            "APP".to_string()
        } else {
            "DIR".to_string()
        };
        let meta_summary = if bundle.is_some() {
            format_dir_counts(folder_count, file_count, true)
        } else {
            format_dir_counts(folder_count, file_count, false)
        };
        return FilePreviewData {
            file_name,
            short_path,
            badge,
            line_badge: None,
            meta_summary,
            open_action,
            is_dir: true,
            is_binary: false,
            body: PreviewBody::Directory { entries, bundle },
            initial_scroll: 0,
            truncated,
        };
    }

    let size_bytes = meta.len();
    let ext_lower = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();
    let badge = if !ext_lower.is_empty() && ext_lower.len() <= 5 {
        ext_lower.to_ascii_uppercase()
    } else {
        "FILE".to_string()
    };

    // 1. Visual Image / SVG Preview
    if is_image_extension(&ext_lower)
        && let Some(image) = load_image_preview(path, PREVIEW_MEDIA_MAX_DIM)
    {
        let has_alpha = image
            .pixels
            .chunks_exact(4)
            .step_by(7)
            .any(|px| px[3] < 250);
        let meta_summary = format!(
            "{}×{} · {}",
            image.orig_width,
            image.orig_height,
            format_bytes(size_bytes)
        );
        return FilePreviewData {
            file_name,
            short_path,
            badge,
            line_badge: None,
            meta_summary,
            open_action,
            is_dir: false,
            is_binary: true,
            body: PreviewBody::Image { image, has_alpha },
            initial_scroll: 0,
            truncated: false,
        };
    }

    // 2. Visual PDF Document Preview (page 1 rendered via CoreGraphics on macOS)
    if is_pdf_extension(&ext_lower)
        && let Some((image, page_count)) = load_pdf_preview(path, PREVIEW_MEDIA_MAX_DIM)
    {
        let pages_label = if rulo_core::is_es() {
            if page_count == 1 {
                "1 página".to_string()
            } else {
                format!("{page_count} páginas")
            }
        } else if page_count == 1 {
            "1 page".to_string()
        } else {
            format!("{page_count} pages")
        };
        return FilePreviewData {
            file_name,
            short_path,
            badge: "PDF".to_string(),
            line_badge: None,
            meta_summary: format!("{pages_label} · {}", format_bytes(size_bytes)),
            open_action,
            is_dir: false,
            is_binary: true,
            body: PreviewBody::Pdf { image, page_count },
            initial_scroll: 0,
            truncated: false,
        };
    }

    // 3. Text / Source Code Preview with Syntax Highlighting
    let mut buf = Vec::new();
    let read_ok = File::open(path)
        .and_then(|f| f.take(PREVIEW_MAX_BYTES as u64).read_to_end(&mut buf))
        .is_ok();

    if !read_ok {
        return FilePreviewData {
            file_name,
            short_path,
            badge,
            line_badge: None,
            meta_summary: format_bytes(size_bytes),
            open_action,
            is_dir: false,
            is_binary: false,
            body: PreviewBody::Message {
                text: rulo_core::tr(
                    "Permission denied or unreadable file.",
                    "Permiso denegado o archivo ilegible.",
                )
                .to_string(),
            },
            initial_scroll: 0,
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
            line_badge: None,
            meta_summary: if rulo_core::is_es() {
                format!("Binario · {}", format_bytes(size_bytes))
            } else {
                format!("Binary · {}", format_bytes(size_bytes))
            },
            open_action,
            is_dir: false,
            is_binary: true,
            body: PreviewBody::Message {
                text: if rulo_core::is_es() {
                    format!(
                        "Archivo binario ({}) — muéstralo en Finder o copia su ruta.",
                        format_bytes(size_bytes)
                    )
                } else {
                    format!(
                        "Binary file ({}) — reveal in Finder or copy its path.",
                        format_bytes(size_bytes)
                    )
                },
            },
            initial_scroll: 0,
            truncated: false,
        };
    }

    let text = String::from_utf8_lossy(&buf);
    let raw_lines: Vec<&str> = text.lines().collect();
    let total_lines = raw_lines.len();
    let fully_loaded = (size_bytes as usize) <= PREVIEW_MAX_BYTES;

    let buf_start = if let Some(target) = line_number {
        let zero = target.saturating_sub(1);
        let centered = zero.saturating_sub(PREVIEW_BUFFER_LINES / 3);
        centered.min(total_lines.saturating_sub(PREVIEW_BUFFER_LINES))
    } else {
        0
    };
    let buf_end = (buf_start + PREVIEW_BUFFER_LINES).min(total_lines);

    let hl_end = end_line
        .zip(line_number)
        .map(|(e, s)| e.max(s))
        .or(line_number);

    let lang = SyntaxLang::from_path(path);
    let cleaned_lines: Vec<String> = raw_lines[buf_start..buf_end]
        .iter()
        .map(|s| s.replace('\t', "  "))
        .collect();
    let cleaned_refs: Vec<&str> = cleaned_lines.iter().map(String::as_str).collect();
    let token_lines = highlight_lines(lang, &cleaned_refs);

    let mut lines: Vec<FilePreviewLine> = cleaned_lines
        .into_iter()
        .zip(token_lines)
        .enumerate()
        .map(|(i, (cleaned, tokens))| {
            let num = buf_start + i + 1;
            let highlighted = match (line_number, hl_end) {
                (Some(s_ln), Some(e_ln)) => num >= s_ln && num <= e_ln,
                _ => false,
            };
            FilePreviewLine {
                number: Some(num),
                text: cleaned,
                tokens,
                highlighted,
            }
        })
        .collect();

    if lines.is_empty() {
        lines.push(FilePreviewLine {
            number: None,
            text: rulo_core::tr("(empty file)", "(archivo vacío)").to_string(),
            tokens: Vec::new(),
            highlighted: false,
        });
    }

    let max_scroll = lines.len().saturating_sub(PREVIEW_VISIBLE_LINES);
    let initial_scroll = if let Some(target) = line_number {
        let rel = target.saturating_sub(buf_start + 1);
        rel.saturating_sub(4).min(max_scroll)
    } else {
        0
    };

    let truncated = buf_end < total_lines || !fully_loaded;
    let lines_label = if rulo_core::is_es() {
        if fully_loaded {
            if total_lines == 1 {
                "1 línea".to_string()
            } else {
                format!("{total_lines} líneas")
            }
        } else {
            format!("{total_lines}+ líneas")
        }
    } else if fully_loaded {
        format!("{total_lines} lines")
    } else {
        format!("{total_lines}+ lines")
    };
    let line_badge = match (line_number, end_line) {
        (Some(s), Some(e)) if e > s => Some(format!("L{s}-{e}")),
        (Some(ln), _) => Some(format!("L{ln}")),
        (None, _) => None,
    };
    let meta_summary = format!(
        "{} · {} · {lines_label}",
        lang.display_name(),
        format_bytes(size_bytes)
    );

    FilePreviewData {
        file_name,
        short_path,
        badge,
        line_badge,
        meta_summary,
        open_action,
        is_dir: false,
        is_binary: false,
        body: PreviewBody::Code { lang, lines },
        initial_scroll,
        truncated,
    }
}

fn format_dir_counts(folders: usize, files: usize, is_bundle: bool) -> String {
    if rulo_core::is_es() {
        let prefix = if is_bundle { "Contenido · " } else { "" };
        return match (folders, files) {
            (0, 0) => format!("{prefix}Vacío"),
            (1, 0) => format!("{prefix}1 carpeta"),
            (f, 0) => format!("{prefix}{f} carpetas"),
            (0, 1) => format!("{prefix}1 archivo"),
            (0, n) => format!("{prefix}{n} archivos"),
            (f, n) => {
                let fl = if f == 1 { "carpeta" } else { "carpetas" };
                let nl = if n == 1 { "archivo" } else { "archivos" };
                format!("{prefix}{f} {fl} · {n} {nl}")
            }
        };
    }
    let prefix = if is_bundle { "Contents · " } else { "" };
    match (folders, files) {
        (0, 0) => format!("{prefix}Empty"),
        (f, 0) if f == 1 => format!("{prefix}1 folder"),
        (f, 0) => format!("{prefix}{f} folders"),
        (0, n) if n == 1 => format!("{prefix}1 file"),
        (0, n) => format!("{prefix}{n} files"),
        (f, n) => {
            let fl = if f == 1 { "folder" } else { "folders" };
            let nl = if n == 1 { "file" } else { "files" };
            format!("{prefix}{f} {fl} · {n} {nl}")
        }
    }
}

fn classify_dir_entry(path: &Path, is_dir: bool) -> (DirEntryKind, String) {
    if is_dir {
        return (DirEntryKind::Dir, "DIR".to_string());
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();
    let tag = if !ext.is_empty() && ext.len() <= 5 {
        ext.clone()
    } else {
        String::new()
    };
    let kind = if is_image_extension(&ext) {
        DirEntryKind::Image
    } else if is_pdf_extension(&ext) {
        DirEntryKind::Pdf
    } else if matches!(
        ext.as_str(),
        "rs" | "ts"
            | "tsx"
            | "js"
            | "jsx"
            | "mjs"
            | "cjs"
            | "py"
            | "go"
            | "swift"
            | "c"
            | "h"
            | "cc"
            | "cpp"
            | "hpp"
            | "java"
            | "kt"
            | "cs"
            | "rb"
            | "sh"
            | "zsh"
            | "bash"
            | "sql"
            | "wgsl"
            | "msl"
            | "html"
            | "css"
            | "scss"
            | "vue"
            | "svelte"
    ) {
        DirEntryKind::Code
    } else if matches!(
        ext.as_str(),
        "md" | "markdown" | "txt" | "rst" | "rtf" | "doc" | "docx"
    ) {
        DirEntryKind::Doc
    } else if matches!(
        ext.as_str(),
        "json"
            | "jsonl"
            | "toml"
            | "yaml"
            | "yml"
            | "ini"
            | "cfg"
            | "conf"
            | "plist"
            | "xml"
            | "lock"
    ) {
        DirEntryKind::Config
    } else if matches!(
        ext.as_str(),
        "zip" | "tar" | "gz" | "tgz" | "xz" | "7z" | "dmg"
    ) {
        DirEntryKind::Archive
    } else if matches!(
        ext.as_str(),
        "dylib" | "so" | "a" | "o" | "wasm" | "exe" | "app"
    ) {
        DirEntryKind::Binary
    } else {
        DirEntryKind::Other
    };
    (kind, tag)
}

fn collect_rich_dir_entries(path: &Path, limit: usize) -> (Vec<DirEntryPreview>, usize, usize) {
    let Ok(rd) = fs::read_dir(path) else {
        return (Vec::new(), 0, 0);
    };
    let mut dirs = Vec::new();
    let mut files = Vec::new();
    for entry in rd.flatten().take(limit) {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name == ".DS_Store" {
            continue;
        }
        let ep = entry.path();
        let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
        let (kind, ext_tag) = classify_dir_entry(&ep, is_dir);
        if is_dir {
            let detail = if dirs.len() < 24 {
                fs::read_dir(&ep)
                    .map(|sub| {
                        let count = sub.flatten().take(100).count();
                        if rulo_core::is_es() {
                            if count >= 100 {
                                "99+ elementos".to_string()
                            } else if count == 1 {
                                "1 elemento".to_string()
                            } else {
                                format!("{count} elementos")
                            }
                        } else if count >= 100 {
                            "99+ items".to_string()
                        } else if count == 1 {
                            "1 item".to_string()
                        } else {
                            format!("{count} items")
                        }
                    })
                    .unwrap_or_else(|_| rulo_core::tr("folder", "carpeta").to_string())
            } else {
                rulo_core::tr("folder", "carpeta").to_string()
            };
            dirs.push(DirEntryPreview {
                name: format!("{name}/"),
                is_dir: true,
                kind,
                ext_tag,
                detail,
            });
        } else {
            let detail = entry
                .metadata()
                .map(|m| format_bytes(m.len()))
                .unwrap_or_default();
            files.push(DirEntryPreview {
                name,
                is_dir: false,
                kind,
                ext_tag,
                detail,
            });
        }
    }
    dirs.sort_by_key(|e| e.name.to_ascii_lowercase());
    files.sort_by_key(|e| e.name.to_ascii_lowercase());
    let folder_count = dirs.len();
    let file_count = files.len();
    dirs.extend(files);
    (dirs, folder_count, file_count)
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
) -> Option<(String, usize, usize, usize)> {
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
    Some((s, row_cells[left].0, row_cells[right].0, left))
}

fn is_box_border(ch: char) -> bool {
    matches!(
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

fn is_hard_delimiter(ch: char) -> bool {
    ch.is_whitespace() || is_box_border(ch)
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
        '"' | '\''
            | '`'
            | '('
            | '['
            | '{'
            | '<'
            | ','
            | ';'
            | '•'
            | '·'
            | '@'
            | '*'
            | '▸'
            | '›'
            | '→'
            | '⎿'
    )
}

fn is_trim_trailing(ch: char) -> bool {
    matches!(
        ch,
        '"' | '\'' | '`' | ')' | ']' | '}' | '>' | ',' | ';' | '!' | '?' | '•' | '·' | '*'
    )
}

fn strip_surrounding_punct(raw: &str) -> &str {
    let mut s = raw.trim_start_matches(is_trim_leading);
    // Keep balanced `(42)` / `(42,10)` line suffix before trimming trailing `)`.
    let keep_line_paren = has_trailing_line_paren(s);
    if !keep_line_paren {
        s = s.trim_end_matches(is_trim_trailing);
    } else {
        s = s.trim_end_matches(|c| is_trim_trailing(c) && c != ')');
    }
    // Strip markdown `__bold__` wrappers.
    if let Some(inner) = s.strip_prefix("__").and_then(|x| x.strip_suffix("__")) {
        s = inner;
    }
    // Strip a trailing colon or period only when not part of `./` or `../`.
    s = s.trim_end_matches(':');
    if s.ends_with('.') && !s.ends_with("./") && s != "." && s != ".." {
        s.trim_end_matches('.')
    } else {
        s
    }
}

fn has_trailing_line_paren(s: &str) -> bool {
    let Some(stripped) = s.strip_suffix(')') else {
        return false;
    };
    let Some(open) = stripped.rfind('(') else {
        return false;
    };
    let inner = &stripped[open + 1..];
    !inner.is_empty()
        && inner
            .chars()
            .all(|c| c.is_ascii_digit() || c == ',' || c == ':')
        && inner.chars().next().is_some_and(|c| c.is_ascii_digit())
}

fn parse_line_or_range(spec: &str) -> Option<(usize, Option<usize>)> {
    if let Some((a, b)) = spec.split_once('-') {
        let start = parse_leading_line_num(a)?;
        let b_clean = b
            .strip_prefix('L')
            .or_else(|| b.strip_prefix('l'))
            .unwrap_or(b);
        let end = parse_leading_line_num(b_clean);
        return Some((start, end.filter(|&e| e >= start)));
    }
    let start = parse_leading_line_num(spec)?;
    Some((start, None))
}

fn parse_leading_line_num(s: &str) -> Option<usize> {
    let digits: String = s.chars().take_while(|c| c.is_ascii_digit()).collect();
    let n = digits.parse::<usize>().ok()?;
    (n > 0).then_some(n)
}

fn split_path_and_line(token: &str) -> (String, Option<usize>, Option<usize>) {
    // 1. `#L123`, `#L123-L145`, `#L123-145`, `#L123C10`
    if let Some(hash_idx) = token.rfind("#L").or_else(|| token.rfind("#l")) {
        let rest = &token[hash_idx + 2..];
        if let Some((start, end)) = parse_line_or_range(rest) {
            return (token[..hash_idx].to_string(), Some(start), end);
        }
    }

    // 2. Compiler style `src/main.rs(42)` or `src/main.rs(42,10)`
    if has_trailing_line_paren(token) {
        if let Some(open) = token.rfind('(') {
            let prefix = &token[..open];
            let inner = &token[open + 1..token.len() - 1];
            if !prefix.is_empty() {
                if let Some(line) = parse_leading_line_num(inner) {
                    return (prefix.to_string(), Some(line), None);
                }
            }
        }
    }

    // 3. `:line`, `:line:col`, `:line-end`, `:line:col-end:col`
    if let Some(colon1) = token.rfind(':') {
        let tail1 = &token[colon1 + 1..];
        let prefix1 = &token[..colon1];

        // `file.rs:42:10-58:20` -> `tail1` is `"20"`, `prefix1` ends with `:42:10-58`
        if !tail1.is_empty() && tail1.chars().all(|c| c.is_ascii_digit()) {
            if let Some(dash) = prefix1.rfind('-') {
                let end_str = &prefix1[dash + 1..];
                let before_dash = &prefix1[..dash];
                if !end_str.is_empty() && end_str.chars().all(|c| c.is_ascii_digit()) {
                    if let Some(c_col) = before_dash.rfind(':') {
                        let col_part = &before_dash[c_col + 1..];
                        let before_col = &before_dash[..c_col];
                        if !col_part.is_empty() && col_part.chars().all(|c| c.is_ascii_digit()) {
                            if let Some(c_line) = before_col.rfind(':') {
                                let start_str = &before_col[c_line + 1..];
                                if let (Ok(s), Ok(e)) =
                                    (start_str.parse::<usize>(), end_str.parse::<usize>())
                                {
                                    if s > 0 {
                                        return (
                                            before_col[..c_line].to_string(),
                                            Some(s),
                                            (e >= s).then_some(e),
                                        );
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // `file.rs:42:10`
            if let Some(colon2) = prefix1.rfind(':') {
                let tail2 = &prefix1[colon2 + 1..];
                if !tail2.is_empty() && tail2.chars().all(|c| c.is_ascii_digit()) {
                    if let Ok(line) = tail2.parse::<usize>() {
                        if line > 0 {
                            return (prefix1[..colon2].to_string(), Some(line), None);
                        }
                    }
                }
            }

            // `file.rs:42`
            if let Ok(line) = tail1.parse::<usize>() {
                if line > 0 {
                    return (prefix1.to_string(), Some(line), None);
                }
            }
        } else if let Some((a, b)) = tail1.split_once('-') {
            // `file.rs:42-58`
            if !a.is_empty()
                && !b.is_empty()
                && a.chars().all(|c| c.is_ascii_digit())
                && b.chars().all(|c| c.is_ascii_digit())
            {
                if let (Ok(s), Ok(e)) = (a.parse::<usize>(), b.parse::<usize>()) {
                    if s > 0 {
                        return (prefix1.to_string(), Some(s), (e >= s).then_some(e));
                    }
                }
            }
        }
    }

    (token.to_string(), None, None)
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

/// Decodes a local `file://` URI (`file:///...` or `file://localhost/...`) with full UTF-8
/// percent-decoding while rejecting remote hosts and NUL bytes.
fn decode_file_uri(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let slash = rest.find('/')?;
    let host = &rest[..slash];
    if !host.is_empty() && !host.eq_ignore_ascii_case("localhost") {
        return None;
    }
    let raw_path = &rest[slash..];
    let decoded = percent_decode_utf8(raw_path)?;
    if decoded.contains('\0') {
        return None;
    }
    #[cfg(windows)]
    {
        let bytes = decoded.as_bytes();
        if bytes.len() >= 3
            && bytes[0] == b'/'
            && bytes[1].is_ascii_alphabetic()
            && bytes[2] == b':'
        {
            return Some(PathBuf::from(&decoded[1..]));
        }
    }
    Some(PathBuf::from(decoded))
}

fn percent_decode_utf8(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return None;
            }
            let hi = from_hex(bytes[i + 1])?;
            let lo = from_hex(bytes[i + 2])?;
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn from_hex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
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
            blocks: Vec::new(),
            spare_rows: Vec::new(),
            filled_rows: 0,
            top_line: None,
            spare_skip: 0,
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

        let preview = cache.load_preview(
            &detected.resolved_path,
            detected.line_number,
            detected.end_line,
        );
        assert_eq!(preview.badge, "RS");
        let PreviewBody::Code { lang, lines } = preview.body else {
            panic!("expected syntax-highlighted code preview");
        };
        assert_eq!(lang, SyntaxLang::Rust);
        assert_eq!(lines.len(), 3);
        assert!(lines[1].highlighted);
        assert!(!lines[1].tokens.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn detects_osc8_file_and_web_hyperlinks_with_basename_labels() {
        let dir = std::env::temp_dir().join(format!("rulo-osc8-test-{}", std::process::id()));
        let _ = fs::create_dir_all(dir.join("nested/deep"));
        let file = dir.join("nested/deep/hover.rs");
        fs::write(&file, "l1\nl2\nl3\nl4\nl5\n").unwrap();
        // `C:\dir\hover.rs` is written `file:///C:/dir/hover.rs`.
        let slashed = file.display().to_string().replace('\\', "/");
        let uri_path = format!("/{}", slashed.trim_start_matches('/'));

        let mut snap = make_snap(&["See hover.rs and docs for details"], 50);
        snap.hyperlinks.push(CompactHyperlinkSpan {
            row: 0,
            col_start: 4,
            col_end: 11,
            uri: format!("file://{uri_path}#L2-L4"),
            id: Some("hl-1".to_string()),
        });
        snap.hyperlinks.push(CompactHyperlinkSpan {
            row: 0,
            col_start: 17,
            col_end: 20,
            uri: "https://example.com/guide".to_string(),
            id: Some("hl-2".to_string()),
        });

        let mut cache = PathPreviewCache::new();
        let detected = cache
            .detect_at("p1", &snap, 0, 6, &dir)
            .expect("should resolve OSC 8 file URI from basename label");
        assert_eq!(detected.resolved_path, fs::canonicalize(&file).unwrap());
        assert_eq!(detected.line_number, Some(2));
        assert_eq!(detected.end_line, Some(4));
        assert_eq!(detected.col_start, 4);
        assert_eq!(detected.col_end, 11);

        let preview = build_file_preview(
            &detected.resolved_path,
            detected.line_number,
            detected.end_line,
        );
        let PreviewBody::Code { lines, .. } = preview.body else {
            panic!("expected code preview");
        };
        assert!(!lines[0].highlighted);
        assert!(lines[1].highlighted);
        assert!(lines[2].highlighted);
        assert!(lines[3].highlighted);
        assert!(!lines[4].highlighted);

        // OSC 8 web link is ignored by path detector and picked up by URL detector.
        assert!(cache.detect_at("p1", &snap, 0, 18, &dir).is_none());
        let url = detect_url_at("p1", &snap, 0, 18).expect("should resolve OSC 8 web URI");
        assert_eq!(url.url, "https://example.com/guide");
        assert_eq!(url.col_start, 17);
        assert_eq!(url.col_end, 20);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn detects_tui_wrapped_at_mentions_line_ranges_and_quoted_spaces() {
        let dir = std::env::temp_dir().join(format!("rulo-tui-paths-{}", std::process::id()));
        let _ = fs::create_dir_all(dir.join("crates/app/src"));
        let _ = fs::create_dir_all(dir.join("my folder"));
        let file = dir.join("crates/app/src/hover.rs");
        let spaced = dir.join("my folder/design notes.md");
        fs::write(&file, "a\nb\nc\nd\ne\n").unwrap();
        fs::write(&spaced, "# notes\n").unwrap();

        let snap = make_snap(
            &[
                "│  Updated @crates/app/src/hover.rs:2-4 nicely │",
                "│  Wrapped crates/app/src/                     │",
                "│  hover.rs(3,5) inside TUI box                │",
                "│  See \"my folder/design notes.md\" (line 1)    │",
            ],
            52,
        );
        let mut cache = PathPreviewCache::new();

        // @mention + :start-end range
        let d1 = cache
            .detect_at("p1", &snap, 0, 18, &dir)
            .expect("@mention with line range");
        assert_eq!(d1.resolved_path, fs::canonicalize(&file).unwrap());
        assert_eq!(d1.line_number, Some(2));
        assert_eq!(d1.end_line, Some(4));

        // TUI-padded wrapped path spanning rows 1 and 2 (hovering either row resolves both spans!)
        let d2 = cache
            .detect_at("p1", &snap, 2, 5, &dir)
            .expect("TUI-wrapped path");
        assert_eq!(d2.resolved_path, fs::canonicalize(&file).unwrap());
        assert_eq!(d2.line_number, Some(3));
        assert_eq!(d2.spans.len(), 2);
        assert_eq!(d2.spans[0].row, 1);
        assert_eq!(d2.spans[1].row, 2);

        // Quoted path with spaces + adjacent `(line 1)`
        let d3 = cache
            .detect_at("p1", &snap, 3, 14, &dir)
            .expect("quoted path with spaces");
        assert_eq!(d3.resolved_path, fs::canonicalize(&spaced).unwrap());
        assert_eq!(d3.line_number, Some(1));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolves_repo_relative_path_from_nested_cwd() {
        let dir = std::env::temp_dir().join(format!("rulo-git-root-{}", std::process::id()));
        let _ = fs::create_dir_all(dir.join(".git"));
        let _ = fs::create_dir_all(dir.join("crates/sub"));
        let file = dir.join("Cargo.toml");
        fs::write(&file, "[workspace]\n").unwrap();

        let nested_cwd = dir.join("crates/sub");
        let snap = make_snap(&["Check Cargo.toml for deps"], 40);
        let mut cache = PathPreviewCache::new();
        let detected = cache
            .detect_at("p1", &snap, 0, 8, &nested_cwd)
            .expect("should resolve relative to git root from nested cwd");
        assert_eq!(detected.resolved_path, fs::canonicalize(&file).unwrap());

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
    fn splits_hash_line_ranges_parens_and_col_ranges() {
        assert_eq!(
            split_path_and_line("crates/rulo-app/src/main.rs#L120-L140"),
            (
                "crates/rulo-app/src/main.rs".to_string(),
                Some(120),
                Some(140)
            )
        );
        assert_eq!(
            split_path_and_line("/tmp/foo.rs:88:12"),
            ("/tmp/foo.rs".to_string(), Some(88), None)
        );
        assert_eq!(
            split_path_and_line("src/ui.rs:10-24"),
            ("src/ui.rs".to_string(), Some(10), Some(24))
        );
        assert_eq!(
            split_path_and_line("src/ui.rs:10:2-24:8"),
            ("src/ui.rs".to_string(), Some(10), Some(24))
        );
        assert_eq!(
            split_path_and_line("src/ui.rs(42,7)"),
            ("src/ui.rs".to_string(), Some(42), None)
        );
    }

    #[test]
    fn decodes_local_file_uris_with_utf8_and_rejects_remote_hosts() {
        assert_eq!(
            decode_file_uri("file:///tmp/caf%C3%A9%20notes.md"),
            Some(PathBuf::from("/tmp/café notes.md"))
        );
        assert_eq!(
            decode_file_uri("file://localhost/tmp/demo.rs"),
            Some(PathBuf::from("/tmp/demo.rs"))
        );
        assert_eq!(decode_file_uri("file://remote.host/tmp/demo.rs"), None);
        assert_eq!(decode_file_uri("file:///tmp/bad%00.rs"), None);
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
