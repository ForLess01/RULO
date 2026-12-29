//! Warp-style command execution blocks: authoritative OSC 133 projection + smart client-side
//! fallback detection for older daemons or shells without OSC 133, plus block text extraction
//! and rendering helpers.

use crate::glyphs::{FontFace, GlyphAtlas};
use crate::icons::{IconAtlas, IconId};
use crate::renderer::DrawList;
use crate::ui::{HitRegion, HitTarget};
use rulo_core::{
    CELL_FLAG_WRAPLINE, CompactCommandBlock, CompactPaneSnapshot, Rect, Rgba, SessionView, Theme,
};
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::time::Instant;

const MAX_RECENT_SUBMISSIONS_PER_PANE: usize = 48;

#[derive(Debug, Clone)]
struct SubmittedRecord {
    command: String,
    cwd: String,
    submitted_at: Instant,
}

/// Client-side metadata & selection store for Warp execution blocks.
#[derive(Default)]
pub struct WarpBlockStore {
    submissions: HashMap<String, Vec<SubmittedRecord>>,
    /// Currently selected `(pane_id, block_id)` for keyboard/toolbar actions.
    pub selected: Option<(String, u64)>,
    /// Last resolved visible blocks per pane (used by click handlers & keyboard shortcuts).
    visible_cache: HashMap<String, Vec<CompactCommandBlock>>,
}

impl WarpBlockStore {
    pub fn record_submission(&mut self, pane_id: &str, command: &str, cwd: &str) {
        let trimmed = command.trim();
        if trimmed.is_empty() {
            return;
        }
        let list = self.submissions.entry(pane_id.to_string()).or_default();
        list.push(SubmittedRecord {
            command: trimmed.to_string(),
            cwd: cwd.to_string(),
            submitted_at: Instant::now(),
        });
        if list.len() > MAX_RECENT_SUBMISSIONS_PER_PANE {
            let drop_n = list.len() - MAX_RECENT_SUBMISSIONS_PER_PANE;
            list.drain(..drop_n);
        }
    }

    pub fn set_visible_blocks(&mut self, pane_id: &str, blocks: Vec<CompactCommandBlock>) {
        self.visible_cache.insert(pane_id.to_string(), blocks);
    }

    pub fn find_block(&self, pane_id: &str, block_id: u64) -> Option<&CompactCommandBlock> {
        self.visible_cache
            .get(pane_id)?
            .iter()
            .find(|b| b.id == block_id)
    }

    pub fn visible_blocks(&self, pane_id: &str) -> &[CompactCommandBlock] {
        self.visible_cache
            .get(pane_id)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    pub fn block_id_at_row(&self, pane_id: &str, row: usize) -> Option<u64> {
        self.visible_cache
            .get(pane_id)?
            .iter()
            .find(|b| row >= b.row_start && row <= b.row_end)
            .map(|b| b.id)
    }

    pub fn select_prev_block(&mut self, pane_id: &str) -> bool {
        let blocks = self.visible_blocks(pane_id);
        if blocks.is_empty() {
            return false;
        }
        let next_id = match self.selected.as_ref() {
            Some((pid, cur_id)) if pid == pane_id => {
                let pos = blocks.iter().position(|b| b.id == *cur_id);
                match pos {
                    Some(0) => blocks[0].id,
                    Some(i) => blocks[i - 1].id,
                    None => blocks.last().unwrap().id,
                }
            }
            _ => blocks.last().unwrap().id,
        };
        self.selected = Some((pane_id.to_string(), next_id));
        true
    }

    pub fn select_next_block(&mut self, pane_id: &str) -> bool {
        let blocks = self.visible_blocks(pane_id);
        if blocks.is_empty() {
            self.selected = None;
            return false;
        }
        let Some((pid, cur_id)) = self.selected.as_ref() else {
            return false;
        };
        if pid != pane_id {
            return false;
        }
        let Some(pos) = blocks.iter().position(|b| b.id == *cur_id) else {
            self.selected = None;
            return true;
        };
        if pos + 1 < blocks.len() {
            self.selected = Some((pane_id.to_string(), blocks[pos + 1].id));
        } else {
            // Stepping past the newest block returns focus cleanly to the composer.
            self.selected = None;
        }
        true
    }

    pub fn clear_selection(&mut self) -> bool {
        self.selected.take().is_some()
    }

    pub fn retain_panes(&mut self, active_ids: &HashSet<&str>) {
        self.submissions
            .retain(|k, _| active_ids.contains(k.as_str()));
        self.visible_cache
            .retain(|k, _| active_ids.contains(k.as_str()));
        if let Some((ref pid, _)) = self.selected
            && !active_ids.contains(pid.as_str())
        {
            self.selected = None;
        }
    }

    /// Resolves visible Warp execution blocks for `pane_id`.
    /// Prefers authoritative daemon OSC 133 blocks when present; falls back cleanly to smart
    /// prompt-boundary segmentation so live sessions on older daemons get full block cards too.
    pub fn resolve_visible_blocks(
        &self,
        pane_id: &str,
        compact: &CompactPaneSnapshot,
        session: Option<&SessionView>,
    ) -> Vec<CompactCommandBlock> {
        if compact.is_alt_screen() || compact.rows == 0 || compact.cols == 0 {
            return Vec::new();
        }
        if !compact.blocks.is_empty() {
            return compact.blocks.clone();
        }
        let cwd = session
            .map(|s| s.cwd.display().to_string())
            .unwrap_or_default();
        let subs = self
            .submissions
            .get(pane_id)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        detect_fallback_blocks(compact, &cwd, subs)
    }
}

/// Extracts a single row's trimmed text from a `CompactPaneSnapshot`.
fn row_text(compact: &CompactPaneSnapshot, row: usize) -> String {
    let cols = compact.cols;
    let start = row * cols;
    let end = (start + cols).min(compact.cells.len());
    let mut s = String::with_capacity(cols);
    for cell in &compact.cells[start..end] {
        let ch = if cell.0 == '\0' { ' ' } else { cell.0 };
        s.push(ch);
    }
    s.trim_end().to_string()
}

/// Extracts clean text from `[row_start..=row_end]`, joining soft-wrapped lines cleanly.
pub fn extract_rows_text(
    compact: &CompactPaneSnapshot,
    row_start: usize,
    row_end: usize,
) -> String {
    if compact.rows == 0 || compact.cols == 0 || row_start > row_end {
        return String::new();
    }
    let cols = compact.cols;
    let last_r = row_end.min(compact.rows - 1);
    let mut out = String::new();
    for r in row_start..=last_r {
        let start = r.saturating_mul(cols);
        let end = (r + 1).saturating_mul(cols).min(compact.cells.len());
        let Some(slice) = compact.cells.get(start..end) else {
            break;
        };
        let wrapped_next = slice
            .last()
            .map(|c| (c.3 & CELL_FLAG_WRAPLINE) != 0)
            .unwrap_or(false);
        let mut line = String::with_capacity(cols);
        for cell in slice {
            // Skip wide-char spacers (`FLAG_WIDE_SPACER = 1 << 5`)
            if (cell.3 & (1 << 5)) != 0 {
                continue;
            }
            line.push(if cell.0 == '\0' { ' ' } else { cell.0 });
        }
        if wrapped_next && r < last_r {
            out.push_str(&line);
        } else {
            out.push_str(line.trim_end());
            if r < last_r {
                out.push('\n');
            }
        }
    }
    out.trim_end_matches('\n').to_string()
}

/// Extracts only the command output portion of a block (falling back to the full block if single-row).
pub fn extract_block_output(compact: &CompactPaneSnapshot, block: &CompactCommandBlock) -> String {
    let start = block
        .output_row_start
        .filter(|&o| o <= block.row_end)
        .unwrap_or(block.row_start);
    let out = extract_rows_text(compact, start, block.row_end);
    if !out.is_empty() {
        out
    } else {
        extract_rows_text(compact, block.row_start, block.row_end)
    }
}

#[derive(Debug)]
struct PromptHit {
    start_row: usize,
    cmd_row: usize,
    command: String,
}

fn is_box_top_prompt(trimmed_start: &str) -> bool {
    let trimmed = trimmed_start.trim();
    let Some(first) = trimmed.chars().next() else {
        return false;
    };
    let last = trimmed.chars().last().unwrap_or(first);
    (matches!(first, '╭' | '┌' | '┏' | '╔') || matches!(last, '╮' | '┐' | '┓' | '╗'))
        && trimmed.chars().count() >= 4
}

/// Returns the first row of a trailing idle shell prompt (e.g. Starship's 2-line `╭─...╮` +
/// `╰─❯` or a bare `❯` / `➜` / `~ %` waiting for the user's next command), so Warp mode can
/// hide it from the terminal canvas — because the Warp Command Dock already owns the active
/// prompt! Returns `None` when a command is running or output occupies the bottom row.
pub fn trailing_idle_prompt_start(
    compact: &CompactPaneSnapshot,
    blocks: &[CompactCommandBlock],
) -> Option<usize> {
    if compact.is_alt_screen() || compact.rows == 0 || compact.cols == 0 {
        return None;
    }
    if blocks.last().is_some_and(|b| b.running) {
        return None;
    }
    // Scan backward from the bottom row without allocating a `Vec<String>` for the entire screen.
    let min_allowed = blocks.last().map(|b| b.row_end + 1).unwrap_or(0);
    let mut last_non_empty = None;
    let mut last_line = String::new();
    for r in (min_allowed..compact.rows).rev() {
        let text = row_text(compact, r);
        if !text.trim().is_empty() {
            last_non_empty = Some(r);
            last_line = text;
            break;
        }
    }
    let last_non_empty = last_non_empty?;

    // The bottom-most non-empty row must be an empty/idle prompt line with nothing typed after it.
    let is_idle_prompt_line = match parse_prompt_command_line(&last_line) {
        Some(cmd) => cmd.is_empty(),
        None => {
            // Also recognize bare trailing `>` / `▶` / `▸` only when the live cursor sits on it.
            let t = last_line.trim();
            compact.cursor_row == last_non_empty && matches!(t, ">" | "▶" | "▸" | "$" | "%" | "#")
        }
    };
    if !is_idle_prompt_line {
        return None;
    }

    let mut start = last_non_empty;
    // Walk up at most 2 rows to absorb Starship/P10k multi-line prompt headers (e.g. `╭─ ... ─╮`)
    // without ever touching the previous execution block.
    for _ in 0..2 {
        if start <= min_allowed {
            break;
        }
        let prev = start - 1;
        let prev_text = row_text(compact, prev);
        let prev_trimmed = prev_text.trim();
        if prev_trimmed.is_empty() {
            break;
        }
        if is_box_top_prompt(prev_trimmed) || looks_like_prompt_meta_header(prev_trimmed) {
            start = prev;
        } else {
            break;
        }
    }
    Some(start)
}

fn looks_like_prompt_meta_header(trimmed: &str) -> bool {
    let first = trimmed.chars().next().unwrap_or(' ');
    if matches!(first, '│' | '┃' | '├' | '╠') {
        return true;
    }
    // Common 2-line prompts without box-drawing (e.g. `~/Developer/RULO on main` above `❯`)
    let has_path = trimmed.contains("~/") || trimmed.contains("…/") || trimmed.contains(".../");
    let has_prompt_sep = trimmed.contains(" ─ ")
        || trimmed.contains(" - ")
        || trimmed.contains(" on ")
        || trimmed.contains(" in ")
        || trimmed.contains('\u{f418}');
    has_path && has_prompt_sep
}

fn parse_prompt_command_line(line: &str) -> Option<String> {
    let trimmed = line.trim_start();
    if trimmed.is_empty() {
        return None;
    }
    // Boxed bottom prompt lines (Starship / P10k): `╰❯ cmd`, `└─❯ cmd`, `╰─$ cmd`
    let first = trimmed.chars().next()?;
    let is_box_bottom = matches!(first, '╰' | '└' | '┗' | '╚');
    for glyph in ['❯', '➜', '›', 'λ'] {
        if let Some(idx) = trimmed.find(glyph) {
            // Ensure glyph sits near the prompt prefix (left portion of the line), not mid-output.
            if idx <= 48 || is_box_bottom {
                let after = trimmed[idx + glyph.len_utf8()..].trim();
                return Some(after.to_string());
            }
        }
    }
    if is_box_bottom {
        for sep in ["% ", "$ ", "# "] {
            if let Some(idx) = trimmed.find(sep) {
                return Some(trimmed[idx + sep.len()..].trim().to_string());
            }
        }
        return Some(String::new());
    }
    // Single-line classic prompts: `user@host dir % cmd` or `~ % cmd`
    for sep in [" % ", " $ "] {
        if let Some(idx) = trimmed.find(sep) {
            let prefix = &trimmed[..idx];
            if idx <= 44
                && !prefix.is_empty()
                && (prefix.contains('@') || prefix.contains('~') || prefix.contains('/'))
            {
                return Some(trimmed[idx + sep.len()..].trim().to_string());
            }
        }
    }
    None
}

fn detect_fallback_blocks(
    compact: &CompactPaneSnapshot,
    default_cwd: &str,
    submissions: &[SubmittedRecord],
) -> Vec<CompactCommandBlock> {
    let rows = compact.rows;
    let lines: Vec<String> = (0..rows).map(|r| row_text(compact, r)).collect();

    // Find last non-empty row on screen
    let Some(last_non_empty) = lines.iter().rposition(|l| !l.trim().is_empty()) else {
        return Vec::new();
    };

    let mut prompts: Vec<PromptHit> = Vec::new();
    let mut r = 0usize;
    while r <= last_non_empty {
        let trimmed = lines[r].trim_start();
        if is_box_top_prompt(trimmed) && r + 1 <= last_non_empty {
            if let Some(cmd) = parse_prompt_command_line(&lines[r + 1]) {
                prompts.push(PromptHit {
                    start_row: r,
                    cmd_row: r + 1,
                    command: cmd,
                });
                r += 2;
                continue;
            }
        }
        if let Some(cmd) = parse_prompt_command_line(&lines[r]) {
            prompts.push(PromptHit {
                start_row: r,
                cmd_row: r,
                command: cmd,
            });
        }
        r += 1;
    }

    if prompts.is_empty() {
        return Vec::new();
    }

    let mut out = Vec::new();
    for (idx, p) in prompts.iter().enumerate() {
        let next_start = prompts
            .get(idx + 1)
            .map(|n| n.start_row)
            .unwrap_or(last_non_empty + 1);
        let mut row_end = next_start.saturating_sub(1);
        while row_end > p.cmd_row && lines[row_end].trim().is_empty() {
            row_end -= 1;
        }
        let has_output = row_end > p.cmd_row;
        let is_last = idx + 1 == prompts.len();

        // Skip the trailing idle prompt (no command typed and no output yet).
        if is_last && p.command.is_empty() && !has_output {
            continue;
        }

        let output_row_start = has_output.then_some(p.cmd_row + 1);

        // Enrich with client-side submitted command record when available.
        let matched_sub = if !p.command.is_empty() {
            submissions
                .iter()
                .rev()
                .find(|s| s.command == p.command || s.command.starts_with(&p.command))
        } else {
            None
        };
        let command = matched_sub
            .map(|s| s.command.clone())
            .unwrap_or_else(|| p.command.clone());
        let cwd = matched_sub
            .map(|s| s.cwd.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| default_cwd.to_string());

        // Conservative failure detection for fallback mode (only unambiguous shell/build failures).
        let exit_code = if has_output && has_unambiguous_error(&lines[p.cmd_row + 1..=row_end]) {
            Some(1)
        } else if !is_last {
            // Finished block followed by a fresh prompt with no obvious error.
            Some(0)
        } else {
            None
        };

        let running = is_last
            && matched_sub
                .map(|s| s.submitted_at.elapsed().as_secs() < 120)
                .unwrap_or(false)
            && !p.command.is_empty();

        let id = stable_fallback_id(p.start_row, &command);
        out.push(CompactCommandBlock {
            id,
            row_start: p.start_row,
            row_end,
            output_row_start,
            top_clipped: false,
            bottom_clipped: false,
            command,
            cwd,
            exit_code: if running { None } else { exit_code },
            running,
            duration_ms: None,
        });
    }

    out
}

fn has_unambiguous_error(output_lines: &[String]) -> bool {
    output_lines.iter().any(|line| {
        let l = line.trim_start();
        l.starts_with("zsh: ")
            || l.starts_with("bash: ")
            || l.starts_with("fatal: ")
            || l.starts_with("error:")
            || l.starts_with("error[E")
            || l.starts_with("panic:")
            || l.contains("command not found")
    })
}

fn stable_fallback_id(row_start: usize, command: &str) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    row_start.hash(&mut h);
    command.hash(&mut h);
    h.finish().max(1)
}

pub fn format_block_duration(ms: u64) -> String {
    if ms < 1_000 {
        format!("{ms}ms")
    } else if ms < 60_000 {
        format!("{:.1}s", ms as f64 / 1_000.0)
    } else {
        let secs = ms / 1_000;
        format!("{}m{}s", secs / 60, secs % 60)
    }
}

fn block_card_rect(
    block: &CompactCommandBlock,
    output_rect: Rect,
    origin_x: f32,
    origin_y: f32,
    cell_h: f32,
) -> Rect {
    let side_pad = (origin_x - output_rect.x).min(8.0).max(4.0);
    let x = (origin_x - side_pad).max(output_rect.x + 3.0);
    let right = (output_rect.x + output_rect.w - (x - output_rect.x)).max(x + 80.0);
    let top_y = origin_y + block.row_start as f32 * cell_h - 3.0;
    let bot_y = origin_y + (block.row_end + 1) as f32 * cell_h + 2.0;
    Rect::new(x, top_y, right - x, (bot_y - top_y).max(cell_h + 4.0))
}

fn block_status_tone(block: &CompactCommandBlock, theme: &Theme) -> Rgba {
    if block.running {
        theme.accent_orange
    } else if let Some(code) = block.exit_code {
        if code == 0 {
            theme.status_done
        } else {
            theme.status_failed
        }
    } else {
        theme.accent_orange.mix(theme.text_muted, 0.55)
    }
}

/// Draws the Warp-style execution block surfaces, borders, left status rails, and header dividers
/// BEHIND the terminal cell layer so cell geometry & selection stay 100% pixel-aligned.
/// Returns `true` if a running block is animating.
#[allow(clippy::too_many_arguments)]
pub fn draw_warp_blocks_underlay(
    dl: &mut DrawList,
    theme: &Theme,
    pane_id: &str,
    blocks: &[CompactCommandBlock],
    output_rect: Rect,
    origin_x: f32,
    origin_y: f32,
    cell_h: f32,
    mouse_pos: (f32, f32),
    settings_open: bool,
    selected_block: Option<(&str, u64)>,
    anim_time_secs: f32,
    reduce_motion: bool,
) -> bool {
    if blocks.is_empty() {
        return false;
    }
    let (mx, my) = mouse_pos;
    let is_light = crate::syntax::is_light_surface(theme.terminal_bg);
    let mut animating = false;

    for block in blocks {
        let card = block_card_rect(block, output_rect, origin_x, origin_y, cell_h);
        if card.y + card.h < output_rect.y || card.y > output_rect.y + output_rect.h {
            continue;
        }
        let is_selected = selected_block == Some((pane_id, block.id));
        let is_hovered = !settings_open && card.contains(mx, my);
        let is_failed = block.exit_code.is_some_and(|c| c != 0);
        let tone = block_status_tone(block, theme);

        let fill = if is_failed {
            theme.status_failed.with_alpha(if is_selected {
                0.085
            } else if is_hovered {
                0.065
            } else {
                0.045
            })
        } else if is_light {
            Rgba::new(
                0.0,
                0.0,
                0.0,
                if is_selected {
                    0.05
                } else if is_hovered {
                    0.036
                } else {
                    0.022
                },
            )
        } else {
            Rgba::new(
                1.0,
                1.0,
                1.0,
                if is_selected {
                    0.056
                } else if is_hovered {
                    0.040
                } else {
                    0.025
                },
            )
        };

        let border = if is_selected {
            theme.accent_orange.with_alpha(0.58)
        } else if block.running {
            let wave = if reduce_motion {
                0.65
            } else {
                animating = true;
                (anim_time_secs * 2.8).sin() * 0.5 + 0.5
            };
            theme.accent_orange.with_alpha(0.24 + 0.22 * wave)
        } else if is_failed {
            theme
                .status_failed
                .with_alpha(if is_hovered { 0.45 } else { 0.25 })
        } else if is_hovered {
            if is_light {
                Rgba::new(0.0, 0.0, 0.0, 0.14)
            } else {
                Rgba::new(1.0, 1.0, 1.0, 0.14)
            }
        } else if is_light {
            Rgba::new(0.0, 0.0, 0.0, 0.075)
        } else {
            Rgba::new(1.0, 1.0, 1.0, 0.065)
        };

        dl.rounded_rect(card, 10.0, fill, border, 1.0, Some(output_rect));

        // Subtle header wash + hairline divider separating prompt/command from command output
        if !block.top_clipped
            && let Some(out_row) = block.output_row_start
            && out_row > block.row_start
        {
            let sep_y = origin_y + out_row as f32 * cell_h - 1.5;
            let header_h = (sep_y - card.y).max(0.0);
            if header_h > 4.0 {
                let wash = if is_light {
                    Rgba::new(0.0, 0.0, 0.0, 0.022)
                } else {
                    Rgba::new(1.0, 1.0, 1.0, 0.024)
                };
                dl.rect(
                    Rect::new(
                        card.x + 1.0,
                        card.y + 1.0,
                        (card.w - 2.0).max(0.0),
                        header_h,
                    ),
                    wash,
                    Some(card),
                );
                dl.rect(
                    Rect::new(card.x + 10.0, sep_y, (card.w - 20.0).max(0.0), 1.0),
                    if is_light {
                        Rgba::new(0.0, 0.0, 0.0, 0.06)
                    } else {
                        Rgba::new(1.0, 1.0, 1.0, 0.055)
                    },
                    Some(output_rect),
                );
            }
        }

        // Crisp left status rail
        let rail_h = (card.h - 10.0).max(8.0);
        dl.rounded_rect(
            Rect::new(card.x + 1.0, card.y + (card.h - rail_h) * 0.5, 2.5, rail_h),
            1.25,
            tone.with_alpha(if is_selected || is_hovered || is_failed || block.running {
                0.85
            } else {
                0.48
            }),
            Rgba::TRANSPARENT,
            0.0,
            Some(output_rect),
        );
    }

    animating
}

/// Draws each block's top-right status badge and interactive hover/selected action toolbar
/// (`Copy`, `Edit`, `Run`) cleanly ABOVE the terminal glyphs, using RULO's bespoke SVG icons
/// and native silk-wave indicator.
#[allow(clippy::too_many_arguments)]
pub fn draw_warp_blocks_overlay(
    dl: &mut DrawList,
    atlas: &mut GlyphAtlas,
    icons: &IconAtlas,
    theme: &Theme,
    hits: &mut Vec<HitRegion>,
    pane_id: &str,
    blocks: &[CompactCommandBlock],
    output_rect: Rect,
    origin_x: f32,
    origin_y: f32,
    cell_h: f32,
    mouse_pos: (f32, f32),
    settings_open: bool,
    selected_block: Option<(&str, u64)>,
    anim_time_secs: f32,
    reduce_motion: bool,
) {
    if blocks.is_empty() {
        return;
    }
    let (mx, my) = mouse_pos;
    let is_light = crate::syntax::is_light_surface(theme.terminal_bg);
    let interactive = !settings_open;

    for block in blocks {
        if block.top_clipped {
            continue;
        }
        let card = block_card_rect(block, output_rect, origin_x, origin_y, cell_h);
        if card.y + 24.0 < output_rect.y || card.y > output_rect.y + output_rect.h {
            continue;
        }
        let is_selected = selected_block == Some((pane_id, block.id));
        let is_hovered = interactive && card.contains(mx, my);
        let tone = block_status_tone(block, theme);

        let pill_h = 22.0f32;
        let bar_y = (card.y + 3.0).round();
        let bar_cy = bar_y + pill_h * 0.5;
        let mut right_x = card.x + card.w - 7.0;

        let pill_surface = if is_light {
            theme.card_bg.with_alpha(0.96)
        } else {
            theme.dock_bg.mix(theme.card_bg, 0.6).with_alpha(0.96)
        };
        let pill_border = if is_light {
            Rgba::new(0.0, 0.0, 0.0, 0.14)
        } else {
            Rgba::new(1.0, 1.0, 1.0, 0.14)
        };

        // Hover / Selected interactive action buttons (right-to-left: Run, Edit, Copy)
        if (is_hovered || is_selected) && card.w >= 220.0 {
            let has_cmd = !block.command.is_empty();
            let compact_btns = card.w < 340.0;

            if has_cmd {
                // Re-run button (native RULO circular arrow SVG + optional "Run")
                let rlabel = rulo_core::tr("Run", "Ejecutar");
                let rw = if compact_btns {
                    24.0
                } else {
                    (atlas.measure_text(FontFace::UiTiny, rlabel) + 25.0).ceil()
                };
                let rrect = Rect::new(right_x - rw, bar_y, rw, pill_h);
                let rh = interactive && rrect.contains(mx, my);
                dl.rounded_rect(
                    rrect,
                    6.0,
                    if rh {
                        theme.accent_orange.with_alpha(0.24)
                    } else {
                        pill_surface
                    },
                    if rh {
                        theme.accent_orange.with_alpha(0.66)
                    } else {
                        pill_border
                    },
                    1.0,
                    Some(output_rect),
                );
                if compact_btns {
                    dl.icon_centered(
                        icons,
                        rrect.x + rrect.w * 0.5,
                        bar_cy,
                        11.5,
                        IconId::Rerun,
                        if rh { 0.98 } else { 0.80 },
                        Some(rrect),
                    );
                } else {
                    dl.icon_centered(
                        icons,
                        rrect.x + 11.0,
                        bar_cy,
                        11.0,
                        IconId::Rerun,
                        if rh { 0.98 } else { 0.82 },
                        Some(rrect),
                    );
                    dl.text_vcentered(
                        atlas,
                        rrect.x + 20.0,
                        bar_cy,
                        rlabel,
                        FontFace::UiTiny,
                        if rh {
                            theme.text_primary
                        } else {
                            theme.text_secondary
                        },
                        Some(rrect),
                    );
                }
                hits.push(HitRegion {
                    rect: rrect,
                    target: HitTarget::BlockRerun(pane_id.to_string(), block.id),
                });
                right_x = rrect.x - 4.0;

                // Load into Dock (`Edit` button with bespoke pencil SVG)
                let elabel = rulo_core::tr("Edit", "Editar");
                let ew = if compact_btns {
                    24.0
                } else {
                    (atlas.measure_text(FontFace::UiTiny, elabel) + 25.0).ceil()
                };
                let erect = Rect::new(right_x - ew, bar_y, ew, pill_h);
                let eh = interactive && erect.contains(mx, my);
                dl.rounded_rect(
                    erect,
                    6.0,
                    if eh {
                        theme.pill_active_bg
                    } else {
                        pill_surface
                    },
                    if eh {
                        theme.accent_orange.with_alpha(0.45)
                    } else {
                        pill_border
                    },
                    1.0,
                    Some(output_rect),
                );
                if compact_btns {
                    dl.icon_centered(
                        icons,
                        erect.x + erect.w * 0.5,
                        bar_cy,
                        11.0,
                        IconId::BlockEdit,
                        if eh { 0.98 } else { 0.78 },
                        Some(erect),
                    );
                } else {
                    dl.icon_centered(
                        icons,
                        erect.x + 11.0,
                        bar_cy,
                        10.5,
                        IconId::BlockEdit,
                        if eh { 0.98 } else { 0.80 },
                        Some(erect),
                    );
                    dl.text_vcentered(
                        atlas,
                        erect.x + 20.0,
                        bar_cy,
                        elabel,
                        FontFace::UiTiny,
                        if eh {
                            theme.text_primary
                        } else {
                            theme.text_secondary
                        },
                        Some(erect),
                    );
                }
                hits.push(HitRegion {
                    rect: erect,
                    target: HitTarget::BlockEdit(pane_id.to_string(), block.id),
                });
                right_x = erect.x - 4.0;
            }

            // Copy Output button (native RULO Copy SVG)
            let clabel = rulo_core::tr("Copy", "Copiar");
            let cw = if compact_btns {
                24.0
            } else {
                (atlas.measure_text(FontFace::UiTiny, clabel) + 25.0).ceil()
            };
            let crect = Rect::new(right_x - cw, bar_y, cw, pill_h);
            let ch = interactive && crect.contains(mx, my);
            dl.rounded_rect(
                crect,
                6.0,
                if ch {
                    theme.pill_active_bg
                } else {
                    pill_surface
                },
                if ch {
                    theme.accent_orange.with_alpha(0.45)
                } else {
                    pill_border
                },
                1.0,
                Some(output_rect),
            );
            if compact_btns {
                dl.icon_centered(
                    icons,
                    crect.x + crect.w * 0.5,
                    bar_cy,
                    11.0,
                    IconId::Copy,
                    if ch { 0.98 } else { 0.78 },
                    Some(crect),
                );
            } else {
                dl.icon_centered(
                    icons,
                    crect.x + 11.0,
                    bar_cy,
                    10.5,
                    IconId::Copy,
                    if ch { 0.98 } else { 0.80 },
                    Some(crect),
                );
                dl.text_vcentered(
                    atlas,
                    crect.x + 20.0,
                    bar_cy,
                    clabel,
                    FontFace::UiTiny,
                    if ch {
                        theme.text_primary
                    } else {
                        theme.text_secondary
                    },
                    Some(crect),
                );
            }
            hits.push(HitRegion {
                rect: crect,
                target: HitTarget::BlockCopyOutput(pane_id.to_string(), block.id),
            });
            right_x = crect.x - 5.0;
        }

        // Status + duration badge using native RULO icons (silk-wave for running, bespoke SVGs for exit)
        if block.running {
            let dur_label = match block.duration_ms {
                Some(ms) if ms >= 500 => format_block_duration(ms),
                _ => rulo_core::tr("Running", "Ejecutando").to_string(),
            };
            let tw = atlas.measure_text(FontFace::UiTiny, &dur_label);
            let sw = (14.0 + 14.0 + tw).ceil();
            let srect = Rect::new(right_x - sw, bar_y, sw, pill_h);
            if srect.x > card.x + 100.0 {
                let sh = interactive && srect.contains(mx, my);
                dl.rounded_rect(
                    srect,
                    6.0,
                    if is_selected || sh {
                        tone.with_alpha(0.20)
                    } else {
                        pill_surface
                    },
                    tone.with_alpha(if is_selected || sh { 0.60 } else { 0.36 }),
                    1.0,
                    Some(output_rect),
                );
                crate::ui::draw_silk_wave(
                    dl,
                    srect.x + 7.5,
                    bar_cy,
                    tone,
                    anim_time_secs,
                    reduce_motion,
                    srect,
                );
                dl.text_vcentered(
                    atlas,
                    srect.x + 21.0,
                    bar_cy,
                    &dur_label,
                    FontFace::UiTiny,
                    tone.mix(theme.text_primary, 0.28),
                    Some(srect),
                );
                hits.push(HitRegion {
                    rect: srect,
                    target: HitTarget::BlockSelect(pane_id.to_string(), block.id),
                });
            }
        } else if let Some(code) = block.exit_code {
            let icon_id = if code == 0 {
                IconId::BlockSuccess
            } else {
                IconId::BlockError
            };
            let detail = match (code, block.duration_ms) {
                (0, Some(ms)) => format_block_duration(ms),
                (0, None) => String::new(),
                (c, Some(ms)) => format!("{c} · {}", format_block_duration(ms)),
                (c, None) => format!("{c}"),
            };
            let has_text = !detail.is_empty();
            let sw = if has_text {
                (atlas.measure_text(FontFace::UiTiny, &detail) + 25.0).ceil()
            } else {
                23.0
            };
            let srect = Rect::new(right_x - sw, bar_y, sw, pill_h);
            if srect.x > card.x + 100.0 {
                let sh = interactive && srect.contains(mx, my);
                dl.rounded_rect(
                    srect,
                    6.0,
                    if is_selected || sh {
                        tone.with_alpha(0.18)
                    } else {
                        pill_surface
                    },
                    tone.with_alpha(if is_selected || sh { 0.56 } else { 0.30 }),
                    1.0,
                    Some(output_rect),
                );
                if has_text {
                    dl.icon_centered(
                        icons,
                        srect.x + 10.5,
                        bar_cy,
                        11.5,
                        icon_id,
                        0.96,
                        Some(srect),
                    );
                    dl.text_vcentered(
                        atlas,
                        srect.x + 19.5,
                        bar_cy,
                        &detail,
                        FontFace::UiTiny,
                        tone.mix(theme.text_primary, 0.25),
                        Some(srect),
                    );
                } else {
                    dl.icon_centered(
                        icons,
                        srect.x + srect.w * 0.5,
                        bar_cy,
                        12.0,
                        icon_id,
                        0.95,
                        Some(srect),
                    );
                }
                hits.push(HitRegion {
                    rect: srect,
                    target: HitTarget::BlockSelect(pane_id.to_string(), block.id),
                });
            }
        } else if is_hovered || is_selected {
            let sw = 23.0f32;
            let srect = Rect::new(right_x - sw, bar_y, sw, pill_h);
            if srect.x > card.x + 100.0 {
                let sh = interactive && srect.contains(mx, my);
                dl.rounded_rect(
                    srect,
                    6.0,
                    if is_selected || sh {
                        tone.with_alpha(0.18)
                    } else {
                        pill_surface
                    },
                    tone.with_alpha(if is_selected || sh { 0.52 } else { 0.28 }),
                    1.0,
                    Some(output_rect),
                );
                dl.icon_centered(
                    icons,
                    srect.x + srect.w * 0.5,
                    bar_cy,
                    11.5,
                    IconId::Shell,
                    0.85,
                    Some(srect),
                );
                hits.push(HitRegion {
                    rect: srect,
                    target: HitTarget::BlockSelect(pane_id.to_string(), block.id),
                });
            }
        }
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
            cursor_row: rows.saturating_sub(1),
            cursor_visible: true,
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
    fn detects_starship_two_line_blocks_and_skips_trailing_idle_prompt() {
        let snap = make_snap(
            &[
                "╭ developer1 - ~/RULO - main",
                "╰❯ cargo check",
                "    Finished dev profile in 0.42s",
                "╭ developer1 - ~/RULO - main",
                "╰❯ git status",
                "On branch main",
                "nothing to commit",
                "╭ developer1 - ~/RULO - main",
                "╰❯ ",
            ],
            60,
        );
        let store = WarpBlockStore::default();
        let blocks = store.resolve_visible_blocks("p1", &snap, None);
        assert_eq!(blocks.len(), 2);

        assert_eq!(blocks[0].command, "cargo check");
        assert_eq!((blocks[0].row_start, blocks[0].row_end), (0, 2));
        assert_eq!(blocks[0].output_row_start, Some(2));
        assert_eq!(blocks[0].exit_code, Some(0));

        assert_eq!(blocks[1].command, "git status");
        assert_eq!((blocks[1].row_start, blocks[1].row_end), (3, 6));
        assert_eq!(blocks[1].output_row_start, Some(5));
        assert_eq!(
            extract_block_output(&snap, &blocks[1]),
            "On branch main\nnothing to commit"
        );
    }

    #[test]
    fn prefers_authoritative_daemon_blocks_over_fallback() {
        let mut snap = make_snap(&["echo hi", "hi"], 20);
        snap.blocks.push(CompactCommandBlock {
            id: 42,
            row_start: 0,
            row_end: 1,
            output_row_start: Some(1),
            top_clipped: false,
            bottom_clipped: false,
            command: "echo hi".into(),
            cwd: "/tmp".into(),
            exit_code: Some(0),
            running: false,
            duration_ms: Some(12),
        });
        let store = WarpBlockStore::default();
        let blocks = store.resolve_visible_blocks("p1", &snap, None);
        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0].id, 42);
        assert_eq!(blocks[0].duration_ms, Some(12));
    }

    #[test]
    fn detects_unambiguous_shell_error_in_fallback_block() {
        let snap = make_snap(
            &[
                "╭ developer1 - ~/RULO",
                "╰❯ foobar",
                "zsh: command not found: foobar",
                "╭ developer1 - ~/RULO",
                "╰❯ ",
            ],
            60,
        );
        let store = WarpBlockStore::default();
        let blocks = store.resolve_visible_blocks("p1", &snap, None);
        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0].exit_code, Some(1));
    }

    #[test]
    fn hides_trailing_idle_starship_prompt_on_fresh_tab_and_after_blocks() {
        // Fresh tab: only the idle 2-line Starship prompt is present -> hide from row 0.
        let fresh = make_snap(
            &[
                "╭─ developer1 ─ …/RULO ─ main 7 ⇡7 ─ v1.96.0 ─ 17:04 ─╮",
                "╰─❯ ",
                "",
                "",
            ],
            70,
        );
        let store = WarpBlockStore::default();
        let fresh_blocks = store.resolve_visible_blocks("p1", &fresh, None);
        assert!(fresh_blocks.is_empty());
        assert_eq!(trailing_idle_prompt_start(&fresh, &fresh_blocks), Some(0));

        // After 1 completed block: keep block rows 0..=2, hide trailing idle prompt rows 3..=4.
        let after_one = make_snap(
            &[
                "╭─ developer1 ─ …/RULO ─ main ─╮",
                "╰─❯ ls",
                "Cargo.toml  crates  docs",
                "╭─ developer1 ─ …/RULO ─ main ─╮",
                "╰─❯ ",
            ],
            60,
        );
        let blocks = store.resolve_visible_blocks("p1", &after_one, None);
        assert_eq!(blocks.len(), 1);
        assert_eq!(trailing_idle_prompt_start(&after_one, &blocks), Some(3));

        // While a block is actively running: never hide output rows.
        let mut running = blocks;
        running[0].running = true;
        assert_eq!(trailing_idle_prompt_start(&after_one, &running), None);
    }
}
