use super::*;
use crate::renderer::{GlyphInstance, QuadInstance};
use crate::selection::{columns_in, rows_in};
use rulo_core::ipc::CompactCell;
use rulo_core::tr;
use std::collections::{HashMap, HashSet};

/// Per-pane geometry key: when every field matches the previous frame, the terminal cell grid
/// (background runs, underlines, and all cell glyphs) is replayed from cache in one memcpy
/// instead of re-iterating every terminal cell and hashing every glyph.
#[derive(Debug, Clone, PartialEq, Eq)]
struct PaneCacheKey {
    snapshot_gen: u64,
    atlas_gen: u64,
    theme_sig: u64,
    cols: usize,
    rows: usize,
    visible_rows: usize,
    semantic_colors: bool,
    origin_x: u32,
    origin_y: u32,
    cell_w: u32,
    cell_h: u32,
    clip: [u32; 4],
    cursor_invert: Option<(usize, usize)>,
}

impl PaneCacheKey {
    /// Whether rows built for `other` land on the same spot with the same look, so the ones
    /// whose cells did not change can be reused.
    fn same_layout(&self, other: &Self) -> bool {
        let settled = |key: &Self| Self {
            snapshot_gen: 0,
            cursor_invert: None,
            ..key.clone()
        };
        settled(self) == settled(other)
    }
}

/// Where a terminal row's instances end inside a [`CachedPaneGeometry`].
#[derive(Debug, Clone, Copy, Default)]
struct RowEnd {
    quads: usize,
    glyphs: usize,
    color_glyphs: usize,
}

struct CachedPaneGeometry {
    key: PaneCacheKey,
    bg_quads: Vec<QuadInstance>,
    glyphs: Vec<GlyphInstance>,
    color_glyphs: Vec<GlyphInstance>,
    rows: Vec<RowEnd>,
    /// The cells this was built from, kept once a newer snapshot replaced them.
    cells: Option<Vec<CompactCell>>,
}

impl CachedPaneGeometry {
    fn row(&self, r: usize) -> (RowEnd, RowEnd) {
        let start = r.checked_sub(1).map_or(RowEnd::default(), |p| self.rows[p]);
        (start, self.rows[r])
    }

    /// For each visible row, whether its geometry is still right for `cells` under `key`.
    fn reusable_rows(&self, key: &PaneCacheKey, cells: &[CompactCell]) -> Vec<bool> {
        let Some(old) = self
            .cells
            .as_ref()
            .filter(|old| old.len() == cells.len() && self.key.same_layout(key))
        else {
            return vec![false; key.visible_rows];
        };
        let same_cursor = key.cursor_invert == self.key.cursor_invert;
        let inverted = |k: &PaneCacheKey, r: usize| k.cursor_invert.is_some_and(|(cr, _)| cr == r);
        (0..key.visible_rows)
            .map(|r| {
                let row = r * key.cols..(r + 1) * key.cols;
                r < self.rows.len()
                    && (same_cursor || (!inverted(key, r) && !inverted(&self.key, r)))
                    && old[row.clone()] == cells[row]
            })
            .collect()
    }
}

/// Retains per-pane compiled `DrawList` slices across UI-only redraws (spinner ticks, sidebar
/// hovers, path preview popovers, dragging selections) while invalidating automatically on any
/// new terminal snapshot, atlas eviction, resize, theme change, or block-cursor move.
#[derive(Default)]
pub struct PaneCellCache {
    snapshot_gens: HashMap<String, u64>,
    entries: HashMap<String, CachedPaneGeometry>,
    #[cfg(test)]
    pub rows_built: usize,
}

impl PaneCellCache {
    /// A newer snapshot of the pane arrived; `replaced` are the cells it takes the place of.
    pub fn mark_pane_dirty(&mut self, pane_id: &str, replaced: Option<Vec<CompactCell>>) {
        let current = self.snapshot_gens.entry(pane_id.to_string()).or_insert(0);
        // Cells that were never drawn say nothing about the cached geometry.
        if let Some(entry) = self.entries.get_mut(pane_id)
            && entry.key.snapshot_gen == *current
        {
            entry.cells = replaced;
        }
        *current = current.wrapping_add(1);
    }

    /// Forgets closed panes, and the geometry of panes that are not `on_screen`: it takes
    /// about half a megabyte each and is rebuilt in a fraction of a millisecond.
    pub fn retain_panes(&mut self, live_ids: &HashSet<&str>, on_screen: impl Fn(&str) -> bool) {
        self.snapshot_gens
            .retain(|id, _| live_ids.contains(id.as_str()));
        self.entries
            .retain(|id, _| live_ids.contains(id.as_str()) && on_screen(id));
    }

    fn snapshot_gen(&self, pane_id: &str) -> u64 {
        self.snapshot_gens.get(pane_id).copied().unwrap_or(0)
    }
}

fn theme_terminal_sig(theme: &Theme) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    let mut mix = |c: Rgba| {
        let v = rulo_core::ipc::pack_rgba(c) as u64;
        h ^= v;
        h = h.wrapping_mul(0x100000001b3);
    };
    mix(theme.terminal_bg);
    mix(theme.terminal_fg);
    mix(theme.cursor_bg);
    mix(theme.cursor_fg);
    for c in theme.ansi {
        mix(c);
    }
    h
}

/// Height of the compact header inside each pane of a split tab.
pub(super) const PANE_HEADER_H: f32 = 26.0;
/// The fill, dimmer and loading track must all meet at the same square corner.
const SPLIT_PANE_RADIUS: f32 = 0.0;
/// Stroke of the loading border.
const LOADING_BORDER_W: f32 = 1.75;
/// Breathing channel between split panes so each viewport reads as a crisp Apple surface.
const SPLIT_DIVIDER_GAP: f32 = 6.0;

/// Effective `(pad_x, pad_y)` inside a terminal pane. Multi-pane split views tighten both
/// axes so side-by-side panes keep their columns instead of losing space to wide gutters.
pub(crate) fn effective_pane_padding(configured: f32, multi_pane: bool) -> (f32, f32) {
    let base = configured.clamp(2.0, 24.0);
    if multi_pane {
        let px = (base * 0.5).clamp(3.0, 10.0).round();
        let py = (base * 0.35).clamp(2.0, 6.0).round();
        (px, py)
    } else {
        let px = base.round();
        let py = (base * 0.55).clamp(3.0, 12.0).round();
        (px, py)
    }
}

/// Splits a pane's layout rect into its header strip and its terminal body. Only split
/// tabs get a header (a lone pane already has the tab itself as its label), and a pane
/// too short to spare the strip keeps its whole rect for the terminal.
pub(super) fn split_pane_header(rect: Rect, multi_pane: bool) -> (Option<Rect>, Rect) {
    if !multi_pane || rect.h <= PANE_HEADER_H * 2.0 {
        return (None, rect);
    }
    let header = Rect::new(rect.x, rect.y, rect.w, PANE_HEADER_H);
    let body = Rect::new(
        rect.x,
        rect.y + PANE_HEADER_H,
        rect.w,
        rect.h - PANE_HEADER_H,
    );
    (Some(header), body)
}

pub(super) fn draw_panes(f: &mut Frame<'_>) {
    let view = f.inp.view;
    let chrome = f.inp.chrome;
    let config = f.inp.config;
    let theme = f.inp.theme;
    let icons = f.inp.icons;
    let warp_prompts = f.inp.warp_prompts;
    let warp_blocks = &mut *f.inp.warp_blocks;
    let window_focused = f.inp.window_focused;
    let settings_open = f.inp.settings_open;
    let selection = f.inp.selection;
    let hovered_url = f.inp.hovered_url;
    let ime_preedit = f.inp.ime_preedit;
    let dl = &mut *f.inp.dl;
    let atlas = &mut *f.inp.atlas;
    let pane_cell_cache = &mut *f.inp.pane_cell_cache;
    let hover_preview = &f.inp.hover_preview;
    let mx = f.mx;
    let my = f.my;
    let main_rect = f.main_rect;
    let mut hits = std::mem::take(&mut f.hits);
    let mut pane_rects = std::mem::take(&mut f.pane_rects);
    let mut pane_output_layouts = std::mem::take(&mut f.pane_output_layouts);
    let mut warp_dock_layouts = std::mem::take(&mut f.warp_dock_layouts);
    let mut pane_sizes = std::mem::take(&mut f.pane_sizes);

    let anim_time_secs = f.inp.anim_time_secs;
    let reduce_motion = f.inp.reduce_motion;
    let mut needs_smooth_anim = f.needs_smooth_anim;

    // 5. Main Terminal Split Panes (Classic direct PTY & Warp-style bottom-docked command bar)
    if let Some(tab) = view.active_tab() {
        // Focus is local to this window; never change the daemon's zoom or split ratios.
        let is_split = f.inp.chrome.focus.is_none() && !tab.zoomed && tab.root.pane_ids().len() > 1;
        let (rects, dividers) = if !is_split {
            (vec![(tab.focused_pane.clone(), main_rect)], Vec::new())
        } else {
            let split_bounds = Rect::new(
                main_rect.x + 6.0,
                main_rect.y + 5.0,
                (main_rect.w - 12.0).max(1.0),
                (main_rect.h - 11.0).max(1.0),
            );
            tab.root.layout(split_bounds, SPLIT_DIVIDER_GAP)
        };
        let multi_pane = rects.len() > 1;
        let (pad_x, pad_y) = effective_pane_padding(config.pane_padding, multi_pane);
        let rects: Vec<(String, Rect, Option<Rect>, Rect)> = rects
            .into_iter()
            .map(|(id, full)| {
                let (header, body) = split_pane_header(full, multi_pane);
                (id, full, header, body)
            })
            .collect();
        // Pointer hit-testing and cell mapping work on the terminal body, never the header.
        pane_rects = rects
            .iter()
            .map(|(id, _, _, body)| (id.clone(), *body))
            .collect();

        let cell_w = atlas.term_metrics.cell_w;
        let cell_h = atlas.term_metrics.cell_h;
        let empty_prompt = WarpPromptState::default();

        for (pane_idx, (pane_id, full_rect, header_rect, prect)) in rects.iter().enumerate() {
            let is_focused = tab.focused_pane == *pane_id;
            let session_opt = view.session(pane_id);
            if multi_pane {
                draw_split_pane_surface(
                    dl,
                    theme,
                    *full_rect,
                    session_opt,
                    is_focused,
                    config.active_pane_border,
                );
            }
            // Full-pane working animations paint behind the header and terminal cells so glyphs
            // stay razor-sharp.
            if config.working_animation_style.is_full_pane()
                && let Some(session) = session_opt
            {
                needs_smooth_anim |= draw_loading_border(
                    dl,
                    theme,
                    loading_border_rect(*full_rect, multi_pane),
                    session,
                    is_focused,
                    anim_time_secs + pane_idx as f32 * 0.43,
                    reduce_motion,
                    config,
                );
            }
            if let Some(header) = header_rect {
                draw_pane_header(dl, atlas, icons, theme, *header, session_opt, is_focused);
                hits.push(HitRegion {
                    rect: *header,
                    target: HitTarget::PaneHeader(pane_id.clone()),
                });
            }
            let is_ai_agent = session_opt.map(|s| s.agent.is_ai_agent()).unwrap_or(false);
            let compact_opt = view.visible_panes.get(pane_id);
            let is_alt_screen = compact_opt.map(|c| c.is_alt_screen()).unwrap_or(false);
            let yields_to_tui = compact_opt
                .map(|c| warp_dock_yields_to(c.mode()))
                .unwrap_or(false);
            // Warp Command Dock yields the viewport and keyboard to TUIs (alt-screen or inline
            // pickers) and AI agent TUIs.
            let warp_active = config.input_mode == TerminalInputMode::Warp
                && !yields_to_tui
                && !is_ai_agent
                && prect.h >= 120.0;

            let prompt_state = warp_prompts.get(pane_id).unwrap_or(&empty_prompt);
            let (output_rect, dock_card_rect, dock_max_cols) = if warp_active {
                let (out_r, card_r, max_cols) = WarpDockMetrics::layout(
                    *prect,
                    multi_pane,
                    config.warp_dock_style,
                    cell_w,
                    cell_h,
                    prompt_state,
                );
                (out_r, Some(card_r), max_cols)
            } else {
                (*prect, None, 80usize)
            };

            hits.push(HitRegion {
                rect: output_rect,
                target: HitTarget::Pane(pane_id.clone()),
            });

            let content_w = (output_rect.w - pad_x * 2.0).max(cell_w * 4.0);
            let content_h = (output_rect.h - pad_y * 2.0).max(cell_h * 2.0);
            let cols = (content_w / cell_w).floor().max(10.0) as usize;
            let rows = (content_h / cell_h).floor().max(4.0) as usize;
            pane_sizes.push((pane_id.clone(), cols, rows));

            if let Some(compact) = compact_opt {
                let snap_rows = compact.rows;
                let snap_cols = compact.cols;
                if snap_rows > 0 && snap_cols > 0 && compact.cells.len() >= snap_rows * snap_cols {
                    let semantic_colors = compact.semantic_colors;
                    let default_bg_packed = rulo_core::ipc::pack_rgba(theme.terminal_bg);
                    let visible_blocks = if warp_active {
                        let resolved =
                            warp_blocks.resolve_visible_blocks(pane_id, compact, session_opt);
                        warp_blocks.set_visible_blocks(pane_id, resolved.clone());
                        resolved
                    } else {
                        Vec::new()
                    };
                    // In Warp mode, suppress the trailing idle shell prompt (e.g. Starship's
                    // `╭─ ... ─╮ / ╰─❯` waiting for the next command) because the Warp Command
                    // Dock already serves as the active prompt. Executed blocks stay visible.
                    let hidden_prompt_start = if warp_active && compact.display_offset == 0 {
                        crate::warp_blocks::trailing_idle_prompt_start(compact, &visible_blocks)
                    } else {
                        None
                    };
                    let visible_row_limit = hidden_prompt_start.unwrap_or(snap_rows).min(snap_rows);

                    let origin_x = output_rect.x + pad_x;
                    // In Warp mode, keep non-alt-screen output (both Shell above the Command Dock AND
                    // inline AI TUIs like `agy`/`claude`) anchored to the bottom so content grows UPWARD
                    // instead of jumping to the top when entering an inline AI session.
                    let bottom_anchored =
                        config.input_mode == TerminalInputMode::Warp && !is_alt_screen;
                    let origin_y = if bottom_anchored && compact.display_offset == 0 {
                        let used_rows = if hidden_prompt_start.is_some() {
                            last_non_empty_row_before(compact, default_bg_packed, visible_row_limit)
                                .map(|r| (r + 1).min(visible_row_limit))
                                .unwrap_or(0)
                        } else {
                            (last_non_empty_row(compact, default_bg_packed) + 1).min(snap_rows)
                        };
                        let avail_h = (output_rect.h - pad_y * 2.0).max(cell_h);
                        let used_h = (used_rows as f32 * cell_h).min(avail_h);
                        (output_rect.y + output_rect.h - pad_y - used_h).max(output_rect.y + pad_y)
                    } else {
                        output_rect.y + pad_y
                    };
                    pane_output_layouts.push((pane_id.clone(), output_rect, origin_y));

                    let pane_sel = selection.filter(|s| s.pane_id == *pane_id);
                    let pane_hovered_path = hover_preview
                        .as_ref()
                        .map(|hp| hp.detected)
                        .filter(|d| d.pane_id == *pane_id);

                    // Cursor state is determined up front so the pane geometry cache knows whether
                    // a filled block cursor inverts one glyph cell's foreground colour.
                    let active_block_cursor = !warp_active
                        && compact.cursor_visible
                        && is_focused
                        && window_focused
                        && !chrome.search_focused
                        && !settings_open;
                    let cursor_invert = if active_block_cursor
                        && compact.cursor_shape == rulo_core::terminal::CursorShapeKind::Block
                        && compact.cursor_row < snap_rows
                        && compact.cursor_col < snap_cols
                    {
                        Some((compact.cursor_row, compact.cursor_col))
                    } else {
                        None
                    };

                    let cache_key = PaneCacheKey {
                        snapshot_gen: pane_cell_cache.snapshot_gen(pane_id),
                        atlas_gen: atlas.generation(),
                        theme_sig: theme_terminal_sig(theme),
                        cols: snap_cols,
                        rows: snap_rows,
                        visible_rows: visible_row_limit,
                        semantic_colors,
                        origin_x: origin_x.to_bits(),
                        origin_y: origin_y.to_bits(),
                        cell_w: cell_w.to_bits(),
                        cell_h: cell_h.to_bits(),
                        clip: [
                            output_rect.x.to_bits(),
                            output_rect.y.to_bits(),
                            output_rect.w.to_bits(),
                            output_rect.h.to_bits(),
                        ],
                        cursor_invert,
                    };
                    let cache_hit = pane_cell_cache
                        .entries
                        .get(pane_id)
                        .is_some_and(|e| e.key == cache_key);

                    let selected_block_ref = warp_blocks
                        .selected
                        .as_ref()
                        .map(|(pid, bid)| (pid.as_str(), *bid));
                    if !visible_blocks.is_empty()
                        && crate::warp_blocks::draw_warp_blocks_underlay(
                            dl,
                            theme,
                            pane_id,
                            &visible_blocks,
                            output_rect,
                            origin_x,
                            origin_y,
                            cell_h,
                            (mx, my),
                            settings_open,
                            selected_block_ref,
                            anim_time_secs,
                            reduce_motion,
                        )
                    {
                        needs_smooth_anim = true;
                    }

                    // 1. Cell backgrounds & underlines — replay from cache when unchanged, else
                    //    horizontally run-merge contiguous same-color cells into minimal quads.
                    let mut previous = None;
                    let mut reusable = Vec::new();
                    let mut row_ends = Vec::new();
                    let bg_start = dl.quads.len();
                    if cache_hit {
                        if let Some(entry) = pane_cell_cache.entries.get(pane_id) {
                            dl.extend_quads(&entry.bg_quads);
                        }
                    } else {
                        previous = pane_cell_cache.entries.remove(pane_id);
                        reusable = previous.as_ref().map_or_else(
                            || vec![false; visible_row_limit],
                            |old| old.reusable_rows(&cache_key, &compact.cells),
                        );
                        row_ends.resize(visible_row_limit, RowEnd::default());
                        for r in 0..visible_row_limit {
                            if let Some(old) = previous.as_ref().filter(|_| reusable[r]) {
                                let (from, to) = old.row(r);
                                dl.extend_quads(&old.bg_quads[from.quads..to.quads]);
                                row_ends[r].quads = dl.quads.len() - bg_start;
                                continue;
                            }
                            #[cfg(test)]
                            {
                                pane_cell_cache.rows_built += 1;
                            }
                            let cy = origin_y + r as f32 * cell_h;
                            let row_slice = &compact.cells[r * snap_cols..(r + 1) * snap_cols];

                            let mut bg_run_start = 0usize;
                            let mut bg_run_color: Option<u32> = None;
                            let mut ul_run_start = 0usize;
                            let mut ul_run_color: u32 = 0;
                            let mut ul_active = false;

                            for (c, cell) in row_slice.iter().enumerate() {
                                let flags = cell.3;
                                if (flags & FLAG_WIDE_SPACER) != 0 {
                                    continue;
                                }

                                let bg = if rulo_core::ipc::is_default_cell_bg(
                                    cell.2,
                                    semantic_colors,
                                    default_bg_packed,
                                ) {
                                    None
                                } else {
                                    Some(cell.2)
                                };
                                if bg != bg_run_color {
                                    if let Some(run_col) = bg_run_color.filter(|_| c > bg_run_start)
                                    {
                                        dl.rect(
                                            Rect::new(
                                                origin_x + bg_run_start as f32 * cell_w,
                                                cy,
                                                (c - bg_run_start) as f32 * cell_w,
                                                cell_h,
                                            ),
                                            rulo_core::ipc::resolve_cell_color(
                                                run_col,
                                                semantic_colors,
                                                theme,
                                            ),
                                            Some(output_rect),
                                        );
                                    }
                                    bg_run_start = c;
                                    bg_run_color = bg;
                                }

                                let has_ul = (flags & FLAG_UNDERLINE) != 0;
                                if has_ul {
                                    let fg = cell.1;
                                    if !ul_active {
                                        ul_active = true;
                                        ul_run_start = c;
                                        ul_run_color = fg;
                                    } else if fg != ul_run_color {
                                        dl.rect(
                                            Rect::new(
                                                origin_x + ul_run_start as f32 * cell_w,
                                                cy + cell_h - 1.5,
                                                (c - ul_run_start) as f32 * cell_w,
                                                1.0,
                                            ),
                                            rulo_core::ipc::resolve_cell_color(
                                                ul_run_color,
                                                semantic_colors,
                                                theme,
                                            ),
                                            Some(output_rect),
                                        );
                                        ul_run_start = c;
                                        ul_run_color = fg;
                                    }
                                } else if ul_active {
                                    dl.rect(
                                        Rect::new(
                                            origin_x + ul_run_start as f32 * cell_w,
                                            cy + cell_h - 1.5,
                                            (c - ul_run_start) as f32 * cell_w,
                                            1.0,
                                        ),
                                        rulo_core::ipc::resolve_cell_color(
                                            ul_run_color,
                                            semantic_colors,
                                            theme,
                                        ),
                                        Some(output_rect),
                                    );
                                    ul_active = false;
                                }
                            }

                            if let Some(run_col) = bg_run_color.filter(|_| snap_cols > bg_run_start)
                            {
                                dl.rect(
                                    Rect::new(
                                        origin_x + bg_run_start as f32 * cell_w,
                                        cy,
                                        (snap_cols - bg_run_start) as f32 * cell_w,
                                        cell_h,
                                    ),
                                    rulo_core::ipc::resolve_cell_color(
                                        run_col,
                                        semantic_colors,
                                        theme,
                                    ),
                                    Some(output_rect),
                                );
                            }
                            if ul_active && snap_cols > ul_run_start {
                                dl.rect(
                                    Rect::new(
                                        origin_x + ul_run_start as f32 * cell_w,
                                        cy + cell_h - 1.5,
                                        (snap_cols - ul_run_start) as f32 * cell_w,
                                        1.0,
                                    ),
                                    rulo_core::ipc::resolve_cell_color(
                                        ul_run_color,
                                        semantic_colors,
                                        theme,
                                    ),
                                    Some(output_rect),
                                );
                            }
                            row_ends[r].quads = dl.quads.len() - bg_start;
                        }
                    }
                    let bg_end = dl.quads.len();

                    // Active selection highlight (drawn over cell backgrounds without busting cache)
                    if let Some((start, end)) = pane_sel.map(|s| s.range()) {
                        for r in rows_in(compact, start, end) {
                            let cy = origin_y + r as f32 * cell_h;
                            let row_slice = &compact.cells[r * snap_cols..(r + 1) * snap_cols];
                            let (first, ec) = columns_in(compact, r, start, end);
                            let sc = selection_start_col(first, row_slice[first].3);
                            if ec >= sc {
                                let extra_wide =
                                    if (row_slice[ec].3 & FLAG_WIDE) != 0 && ec + 1 < snap_cols {
                                        1
                                    } else {
                                        0
                                    };
                                dl.rect(
                                    Rect::new(
                                        origin_x + sc as f32 * cell_w,
                                        cy,
                                        (ec - sc + 1 + extra_wide) as f32 * cell_w,
                                        cell_h,
                                    ),
                                    theme.selection_bg,
                                    Some(output_rect),
                                );
                            }
                        }
                    }

                    if let Some(hp) = pane_hovered_path {
                        for span in &hp.spans {
                            if span.row < snap_rows && span.col_start < snap_cols {
                                let cy = origin_y + span.row as f32 * cell_h;
                                let c0 = span.col_start;
                                let c1 = span.col_end.min(snap_cols - 1);
                                let w = (c1.saturating_sub(c0) + 1) as f32 * cell_w;
                                let hx = origin_x + c0 as f32 * cell_w;
                                dl.rect(
                                    Rect::new(hx, cy, w, cell_h),
                                    theme.accent_orange.with_alpha(0.11),
                                    Some(output_rect),
                                );
                                dl.rect(
                                    Rect::new(hx, cy + cell_h - 1.5, w, 1.5),
                                    theme.accent_orange.with_alpha(0.88),
                                    Some(output_rect),
                                );
                            }
                        }
                    }

                    if let Some((url_pid, url_spans)) = hovered_url {
                        if url_pid == pane_id {
                            let link_blue = theme.link_blue;
                            for span in url_spans {
                                if span.row < snap_rows && span.col_start < snap_cols {
                                    let cy = origin_y + span.row as f32 * cell_h;
                                    let c1 = span.col_end.min(snap_cols - 1);
                                    let w = (c1.saturating_sub(span.col_start) + 1) as f32 * cell_w;
                                    let hx = origin_x + span.col_start as f32 * cell_w;
                                    dl.rect(
                                        Rect::new(hx, cy, w, cell_h),
                                        link_blue.with_alpha(0.12),
                                        Some(output_rect),
                                    );
                                    dl.rect(
                                        Rect::new(hx, cy + cell_h - 1.5, w, 1.5),
                                        link_blue.with_alpha(0.92),
                                        Some(output_rect),
                                    );
                                }
                            }
                        }
                    }

                    // Cursor (suppressed in raw PTY output when Warp Command Dock owns focus)
                    if !warp_active
                        && compact.cursor_visible
                        && compact.cursor_row < snap_rows
                        && compact.cursor_col < snap_cols
                    {
                        let cur_x = origin_x + compact.cursor_col as f32 * cell_w;
                        let cur_y = origin_y + compact.cursor_row as f32 * cell_h;
                        let cur_flags =
                            compact.cells[compact.cursor_row * snap_cols + compact.cursor_col].3;
                        let cur_w = if compact.cursor_col + cursor_cell_span(cur_flags) <= snap_cols
                        {
                            cursor_cell_span(cur_flags) as f32 * cell_w
                        } else {
                            cell_w
                        };
                        let cd = cursor_draw(
                            compact.cursor_shape,
                            active_block_cursor,
                            cur_x,
                            cur_y,
                            cur_w,
                            cell_h,
                        );
                        if cd.filled {
                            dl.rounded_rect(
                                cd.rect,
                                cd.radius,
                                theme.cursor_bg.with_alpha(0.88),
                                Rgba::TRANSPARENT,
                                0.0,
                                Some(output_rect),
                            );
                        } else {
                            dl.rounded_rect(
                                cd.rect,
                                cd.radius,
                                Rgba::TRANSPARENT,
                                theme.cursor_bg.with_alpha(0.55),
                                1.0,
                                Some(output_rect),
                            );
                        }
                    }

                    // 2. Cell glyphs — replay from cache on hit, or build + cache on miss!
                    if cache_hit {
                        if let Some(entry) = pane_cell_cache.entries.get(pane_id) {
                            dl.extend_glyphs(&entry.glyphs);
                            dl.extend_color_glyphs(&entry.color_glyphs);
                        }
                    } else {
                        // Build mono and colour glyphs into separated buffers first so:
                        // 1) `DrawList` emits at most 2 batched draw calls (never interleaving
                        //    pipeline switches per emoji on cache miss), and
                        // 2) we move the vectors straight into `CachedPaneGeometry` with zero
                        //    second copy back out of `DrawList`.
                        let (prev_glyphs_cap, prev_color_cap) = previous
                            .as_ref()
                            .map(|old| (old.glyphs.len(), old.color_glyphs.len()))
                            .unwrap_or((visible_row_limit * snap_cols / 2, 0));
                        let mut next_glyphs = Vec::with_capacity(prev_glyphs_cap);
                        let mut next_color_glyphs = Vec::with_capacity(prev_color_cap);
                        for r in 0..visible_row_limit {
                            if let Some(old) = previous.as_ref().filter(|_| reusable[r]) {
                                let (from, to) = old.row(r);
                                next_glyphs.extend_from_slice(&old.glyphs[from.glyphs..to.glyphs]);
                                next_color_glyphs.extend_from_slice(
                                    &old.color_glyphs[from.color_glyphs..to.color_glyphs],
                                );
                                row_ends[r].glyphs = next_glyphs.len();
                                row_ends[r].color_glyphs = next_color_glyphs.len();
                                continue;
                            }
                            let cy = origin_y + r as f32 * cell_h;
                            let row_slice = &compact.cells[r * snap_cols..(r + 1) * snap_cols];
                            let cursor_on_row = cursor_invert.is_some_and(|(cr, _)| cr == r);
                            for (c, cell) in row_slice.iter().enumerate() {
                                let ch = cell.0;
                                let flags = cell.3;
                                if ch == ' ' || ch == '\0' || (flags & FLAG_WIDE_SPACER) != 0 {
                                    continue;
                                }
                                let cx = origin_x + c as f32 * cell_w;
                                let face = terminal_face(flags);
                                let fg = if cursor_on_row && c == compact.cursor_col {
                                    theme.cursor_fg
                                } else {
                                    rulo_core::ipc::resolve_cell_color(
                                        cell.1,
                                        semantic_colors,
                                        theme,
                                    )
                                };
                                if let Some((is_color, inst)) = DrawList::cell_glyph_instance(
                                    atlas,
                                    cx,
                                    cy,
                                    ch,
                                    face,
                                    fg,
                                    output_rect,
                                ) {
                                    if is_color {
                                        next_color_glyphs.push(inst);
                                    } else {
                                        next_glyphs.push(inst);
                                    }
                                }
                            }
                            row_ends[r].glyphs = next_glyphs.len();
                            row_ends[r].color_glyphs = next_color_glyphs.len();
                        }
                        dl.extend_glyphs(&next_glyphs);
                        dl.extend_color_glyphs(&next_color_glyphs);
                        if !atlas.atlas_overflowed() {
                            let mut bg_quads = previous.map(|old| old.bg_quads).unwrap_or_default();
                            bg_quads.clear();
                            bg_quads.extend_from_slice(&dl.quads[bg_start..bg_end]);
                            pane_cell_cache.entries.insert(
                                pane_id.clone(),
                                CachedPaneGeometry {
                                    key: cache_key,
                                    bg_quads,
                                    glyphs: next_glyphs,
                                    color_glyphs: next_color_glyphs,
                                    rows: row_ends,
                                    cells: None,
                                },
                            );
                        }
                    }

                    // IME preedit: underlined composition text drawn over the cursor cell.
                    if let Some(pre) = ime_preedit.filter(|p| {
                        !p.is_empty() && is_focused && !warp_active && !chrome.search_focused
                    }) && compact.cursor_row < snap_rows
                    {
                        let px = origin_x + compact.cursor_col as f32 * cell_w;
                        let py = origin_y + compact.cursor_row as f32 * cell_h;
                        draw_preedit_cells(
                            dl,
                            atlas,
                            theme,
                            pre,
                            px,
                            py,
                            cell_w,
                            cell_h,
                            output_rect,
                        );
                    }

                    // Warp execution block status badges & interactive hover/selected action toolbar
                    if !visible_blocks.is_empty() {
                        crate::warp_blocks::draw_warp_blocks_overlay(
                            dl,
                            atlas,
                            icons,
                            theme,
                            &mut hits,
                            pane_id,
                            &visible_blocks,
                            output_rect,
                            origin_x,
                            origin_y,
                            cell_h,
                            (mx, my),
                            settings_open,
                            selected_block_ref,
                            anim_time_secs,
                            reduce_motion,
                        );
                    }

                    let mirror_sized = is_focused
                        && (snap_cols, snap_rows) != (cols, rows)
                        && view.mirrors.iter().any(|m| m.sizes_panes);
                    if mirror_sized {
                        draw_mirror_size_notice(
                            dl,
                            atlas,
                            theme,
                            &mut hits,
                            output_rect,
                            if compact.display_offset > 0 {
                                output_rect.y + output_rect.h - 46.0
                            } else {
                                output_rect.y + output_rect.h - 12.0
                            },
                            Some((mx, my)).filter(|_| !settings_open),
                        );
                    }

                    if compact.display_offset > 0 {
                        let label = tr("Jump to bottom (click) ↓", "Ir al final (clic) ↓");
                        let lw = atlas.measure_text(FontFace::UiSmall, label);
                        let pw = lw + 24.0;
                        let ph = 26.0;
                        let pill_rect = Rect::new(
                            output_rect.x + (output_rect.w - pw) * 0.5,
                            output_rect.y + output_rect.h - ph - 12.0,
                            pw,
                            ph,
                        );
                        let hover = !settings_open && pill_rect.contains(mx, my);
                        dl.rounded_rect(
                            pill_rect,
                            13.0,
                            if hover {
                                theme.pill_active_bg
                            } else {
                                theme.pill_bg.with_alpha(0.95)
                            },
                            theme.border,
                            1.0,
                            Some(output_rect),
                        );
                        dl.text_centered_in(
                            atlas,
                            pill_rect,
                            label,
                            FontFace::UiSmall,
                            theme.text_primary,
                            Some(pill_rect),
                        );
                        hits.push(HitRegion {
                            rect: pill_rect,
                            target: HitTarget::JumpToBottom(pane_id.clone()),
                        });
                    }
                }
            }

            // 3. Pinned Bottom Command Bar
            if let Some(dock_rect) = dock_card_rect {
                let dock_focused =
                    is_focused && window_focused && !chrome.search_focused && !settings_open;
                let dock_layout = draw_warp_command_dock(
                    dl,
                    atlas,
                    icons,
                    theme,
                    &mut hits,
                    WarpDockInput {
                        pane_id,
                        dock_rect,
                        style: config.warp_dock_style,
                        max_cols: dock_max_cols,
                        focused: dock_focused,
                        mouse_pos: (mx, my),
                        settings_open,
                        session: session_opt,
                        prompt: prompt_state,
                        history: &warp_prompts.history,
                        ime_preedit: ime_preedit.filter(|p| !p.is_empty() && dock_focused),
                    },
                );
                warp_dock_layouts.push(dock_layout);
                if dock_focused && prompt_state.has_open_palette() {
                    f.deferred_warp_popover = Some(DeferredWarpPopover {
                        pane_id: pane_id.clone(),
                        dock_rect,
                    });
                }
            }

            if multi_pane && !is_focused && config.unfocused_split_dim > 0.005 {
                dl.rounded_rect(
                    *full_rect,
                    SPLIT_PANE_RADIUS,
                    theme.well(config.unfocused_split_dim),
                    Rgba::TRANSPARENT,
                    0.0,
                    Some(*full_rect),
                );
            }
            // Border animations draw last so the light stays bright over unfocused pane dimming.
            if !config.working_animation_style.is_full_pane()
                && let Some(session) = session_opt
            {
                needs_smooth_anim |= draw_loading_border(
                    dl,
                    theme,
                    loading_border_rect(*full_rect, multi_pane),
                    session,
                    is_focused,
                    anim_time_secs + pane_idx as f32 * 0.43,
                    reduce_motion,
                    config,
                );
            }
        }

        // Apple Split Dividers: clean open channel at rest; soft centered pill handle on hover
        for div in dividers {
            let grab = match div.direction {
                SplitDirection::Vertical => {
                    Rect::new(div.rect.x - 3.0, div.rect.y, div.rect.w + 6.0, div.rect.h)
                }
                SplitDirection::Horizontal => {
                    Rect::new(div.rect.x, div.rect.y - 3.0, div.rect.w, div.rect.h + 6.0)
                }
            };
            let hover = !settings_open && grab.contains(mx, my);
            if hover {
                let handle = match div.direction {
                    SplitDirection::Vertical => {
                        let cx = div.rect.x + div.rect.w * 0.5;
                        let cy = div.rect.y + div.rect.h * 0.5;
                        let h = (div.rect.h * 0.16).clamp(32.0, 64.0);
                        Rect::new(cx - 1.5, cy - h * 0.5, 3.0, h)
                    }
                    SplitDirection::Horizontal => {
                        let cx = div.rect.x + div.rect.w * 0.5;
                        let cy = div.rect.y + div.rect.h * 0.5;
                        let w = (div.rect.w * 0.16).clamp(32.0, 64.0);
                        Rect::new(cx - w * 0.5, cy - 1.5, w, 3.0)
                    }
                };
                dl.rounded_rect(
                    handle,
                    1.5,
                    theme.overlay(0.48),
                    Rgba::TRANSPARENT,
                    0.0,
                    None,
                );
            }
            hits.push(HitRegion {
                rect: grab,
                target: HitTarget::Divider {
                    path: div.path,
                    direction: div.direction,
                    container_rect: div.container_rect,
                },
            });
        }
    } else {
        let cy = main_rect.y + main_rect.h * 0.45;
        let w = main_rect.w.min(400.0);
        let x = main_rect.x + (main_rect.w - w) * 0.5;
        let r = Rect::new(x, cy - 42.0, w, 32.0);
        dl.text_centered_in(
            atlas,
            r,
            tr("Start a session", "Inicia una sesión"),
            FontFace::UiMedium,
            theme.text_primary,
            Some(main_rect),
        );
        let keybinds = crate::input::KeybindTable::from_config(&config.keybinds);
        let key = keybinds
            .shortcut_label(&crate::command::Command::NewSession)
            .unwrap_or_default();
        let r = Rect::new(x, cy, w, 32.0);
        dl.rounded_rect(
            r,
            7.0,
            if r.contains(f.mx, f.my) {
                theme.row_selected_bg
            } else {
                theme.pill_active_bg
            },
            theme.control_active_border,
            1.0,
            Some(main_rect),
        );
        dl.text_centered_in(
            atlas,
            r,
            &format!("{}  {key}", tr("New terminal", "Nueva terminal")),
            FontFace::UiSmall,
            theme.text_primary,
            Some(r),
        );
        hits.push(HitRegion {
            rect: r,
            target: HitTarget::NewSessionBtn,
        });
        let r = Rect::new(x, cy + 44.0, w, 24.0);
        dl.text_centered_in(
            atlas,
            r,
            tr("Start an agent", "Iniciar un agente"),
            FontFace::UiSmall,
            theme.text_secondary,
            Some(r),
        );
        let agents = rulo_core::config::QUOTA_AGENTS;
        let step = w / agents.len() as f32;
        for (i, agent) in agents.into_iter().enumerate() {
            let rect = Rect::new(x + i as f32 * step, cy + 72.0, step, 36.0);
            if rect.contains(f.mx, f.my) {
                dl.rounded_rect(
                    rect,
                    6.0,
                    theme.pill_hover_bg,
                    Rgba::TRANSPARENT,
                    0.0,
                    Some(main_rect),
                );
            }
            dl.agent_icon(
                icons,
                rect.x + step * 0.5,
                rect.y + 10.0,
                16.0,
                agent,
                1.0,
                Some(rect),
            );
            dl.text_centered_in(
                atlas,
                Rect::new(rect.x, rect.y + 20.0, rect.w, 16.0),
                agent.display_name(),
                FontFace::UiTiny,
                theme.text_secondary,
                Some(rect),
            );
            push_hit_clipped(&mut hits, rect, main_rect, HitTarget::QuickAgent(agent));
        }
    }

    f.hits = hits;
    f.pane_rects = pane_rects;
    f.pane_output_layouts = pane_output_layouts;
    f.warp_dock_layouts = warp_dock_layouts;
    f.pane_sizes = pane_sizes;
    f.needs_smooth_anim = needs_smooth_anim;
}

/// Says why the text is smaller than the pane while a mirror was used last, and offers the
/// size back. Its bottom edge goes at `bottom`.
fn draw_mirror_size_notice(
    dl: &mut DrawList,
    atlas: &mut GlyphAtlas,
    theme: &Theme,
    hits: &mut Vec<HitRegion>,
    pane: Rect,
    bottom: f32,
    mouse: Option<(f32, f32)>,
) {
    let label = tr("Sized for phone", "Ajustado al teléfono");
    let action = tr("Use this size", "Usar este tamaño");
    const PAD: f32 = 12.0;
    let label_w = atlas.measure_text(FontFace::UiSmall, label);
    let action_w = atlas.measure_text(FontFace::UiSmall, action) + PAD * 2.0;
    let (w, h) = (PAD + label_w + PAD + action_w + 4.0, 30.0);
    let card = Rect::new(pane.x + (pane.w - w) * 0.5, bottom - h, w, h);
    let clip = Some(pane);
    let radius = h * 0.5;
    dl.rounded_rect(
        card,
        radius,
        theme.pill_bg.with_alpha(0.97),
        theme.border,
        1.0,
        clip,
    );
    dl.text_vcentered(
        atlas,
        card.x + PAD,
        card.y + h * 0.5,
        label,
        FontFace::UiSmall,
        theme.text_secondary,
        clip,
    );
    let button = Rect::new(card.x + w - action_w - 4.0, card.y + 4.0, action_w, h - 8.0);
    let hover = mouse.is_some_and(|(x, y)| button.contains(x, y));
    let fill = if hover {
        theme.pill_active_bg
    } else {
        theme.pill_hover_bg
    };
    dl.rounded_rect(button, button.h * 0.5, fill, Rgba::TRANSPARENT, 0.0, clip);
    dl.text_centered_in(
        atlas,
        button,
        action,
        FontFace::UiSmall,
        theme.text_primary,
        clip,
    );
    push_hit_clipped(hits, button, pane, HitTarget::UseMySize);
}

/// Accent of a pane: its agent's brand colour, the shell accent for plain shells, and the
/// alert colours when the agent needs attention.
fn pane_accent(theme: &Theme, agent: AgentKind, status: AgentStatus) -> Rgba {
    match status {
        AgentStatus::Failed | AgentStatus::RateLimited => theme.status_failed,
        AgentStatus::Blocked => theme.status_waiting,
        _ if agent.is_ai_agent() => {
            let [r, g, b] = agent.brand_rgb();
            theme.visible_mark(Rgba::new(r, g, b, 1.0))
        }
        _ => theme.tab_shell_accent,
    }
}

/// Three ultra-delicate vertical silk-wave bars (Apple Live Activity / Siri waveform style):
/// borderless, crisp on Retina, zero clunky progress bars or circular C-spinners.
fn silk_wave_bar_height(bar_idx: usize, anim_time_secs: f32, reduce_motion: bool) -> f32 {
    if reduce_motion {
        return match bar_idx {
            1 => 8.5,
            _ => 5.0,
        };
    }
    let phase = anim_time_secs * 5.0 + bar_idx as f32 * 1.15;
    let wave = phase.sin() * 0.5 + 0.5;
    3.2 + 6.4 * wave
}

pub(crate) fn draw_silk_wave(
    dl: &mut DrawList,
    left_x: f32,
    cy: f32,
    color: Rgba,
    anim_time_secs: f32,
    reduce_motion: bool,
    clip: Rect,
) {
    for i in 0..3 {
        let h = silk_wave_bar_height(i, anim_time_secs, reduce_motion);
        let alpha = 0.48 + 0.44 * ((h - 3.2) / 6.4).clamp(0.0, 1.0);
        let x = left_x + i as f32 * 3.5;
        dl.rounded_rect(
            Rect::new(x, cy - h * 0.5, 1.6, h),
            0.8,
            color.with_alpha(alpha),
            Rgba::TRANSPARENT,
            0.0,
            Some(clip),
        );
    }
}

/// Draws one split pane's viewport surface: deep high-contrast fill and a
/// continuous 1px machined-glass rim. A Blocked agent gets a steady amber rim, since it can wait
/// for hours; a Working one gets [`draw_loading_border`] on top.
#[allow(clippy::too_many_arguments)]
fn draw_split_pane_surface(
    dl: &mut DrawList,
    theme: &Theme,
    full: Rect,
    session: Option<&SessionView>,
    is_focused: bool,
    show_focus_accent: bool,
) {
    let (agent, status) = session
        .map(|s| (s.agent, s.status))
        .unwrap_or((AgentKind::Shell, AgentStatus::Idle));
    let accent = pane_accent(theme, agent, status);
    let fill = theme.terminal_bg;
    let rim = if matches!(status, AgentStatus::Failed | AgentStatus::RateLimited) {
        accent.with_alpha(if is_focused { 0.42 } else { 0.25 })
    } else if agent.is_ai_agent() && status == AgentStatus::Blocked {
        theme.status_waiting.with_alpha(0.40)
    } else if is_focused {
        if show_focus_accent {
            accent.mix(theme.overlay(1.0), 0.55).with_alpha(0.24)
        } else {
            theme.overlay(0.14)
        }
    } else {
        theme.overlay(0.06)
    };
    dl.rounded_rect(full, SPLIT_PANE_RADIUS, fill, rim, 1.0, None);
    // Subtle 1px machined-glass top specular edge on the focused split viewport
    if is_focused {
        dl.rect(
            Rect::new(
                full.x + SPLIT_PANE_RADIUS,
                full.y + 0.5,
                (full.w - SPLIT_PANE_RADIUS * 2.0).max(0.0),
                1.0,
            ),
            Rgba::new(1.0, 1.0, 1.0, 0.14),
            Some(full),
        );
    }
}

/// Split headers pair a short title with the active program or agent state.
#[allow(clippy::too_many_arguments)]
fn draw_pane_header(
    dl: &mut DrawList,
    atlas: &mut GlyphAtlas,
    icons: &IconAtlas,
    theme: &Theme,
    header: Rect,
    session: Option<&SessionView>,
    is_focused: bool,
) {
    let (agent, title) = session.map_or((AgentKind::Shell, tr("Shell", "Terminal")), |s| {
        (s.agent, s.display_title())
    });
    let cy = header.y + header.h * 0.5 + 0.5;

    // Whisper-subtle inset hairline separating the floating header from terminal lines
    dl.rect(
        Rect::new(
            header.x + 12.0,
            header.y + header.h - 1.0,
            (header.w - 24.0).max(0.0),
            1.0,
        ),
        theme.overlay(if is_focused { 0.05 } else { 0.03 }),
        Some(header),
    );

    let icon_x = header.x + 14.0;
    dl.agent_icon(
        icons,
        icon_x,
        cy,
        12.5,
        agent,
        if is_focused { 0.96 } else { 0.55 },
        Some(header),
    );
    let title_x = icon_x + 12.0;
    let mut title_end = header.x + header.w - 12.0;
    if header.w >= 172.0
        && let Some(s) = session
    {
        let label = if agent.is_ai_agent() {
            super::review_reason(s)
        } else {
            tr("Shell", "Terminal")
        };
        let w = atlas.measure_text(FontFace::UiSmall, label);
        if w < header.w * 0.52 {
            dl.text_vcentered(
                atlas,
                title_end - w,
                cy,
                label,
                FontFace::UiSmall,
                super::expanded_sidebar::status_text_color(theme, s.status),
                Some(header),
            );
            title_end -= w + 12.0;
        }
    }
    dl.text_vcentered_truncated(
        atlas,
        title_x,
        cy,
        (title_end - title_x).max(16.0),
        title,
        if is_focused {
            FontFace::UiMedium
        } else {
            FontFace::UiSmall
        },
        if is_focused {
            theme.text_primary
        } else {
            theme.text_secondary
        },
        Some(header),
    );
}

/// Outline of a pane that the loading border follows. A lone pane has no surface of its own, so
/// its border sits just inside the window's rounded corners.
fn loading_border_rect(full: Rect, multi_pane: bool) -> Rect {
    if multi_pane {
        return full;
    }
    const INSET: f32 = 3.0;
    Rect::new(
        full.x + INSET,
        full.y + INSET,
        (full.w - INSET * 2.0).max(1.0),
        (full.h - INSET * 2.0).max(1.0),
    )
}

/// How long a loading border takes to start over.
pub(super) fn loop_secs(style: WorkingAnimation) -> f32 {
    match style {
        WorkingAnimation::Aurora => 14.0,
        WorkingAnimation::Liquid => 10.0,
        WorkingAnimation::Pixels => 8.0,
        WorkingAnimation::Pulse => 3.4,
        WorkingAnimation::Comet => 5.0,
        WorkingAnimation::Mercury => 11.0,
        WorkingAnimation::Silk => 14.0,
        WorkingAnimation::Neuro => 12.0,
        WorkingAnimation::Rays => 13.0,
        WorkingAnimation::Contour => 16.0,
        WorkingAnimation::Prism => 6.0,
        WorkingAnimation::Electric => 4.5,
        WorkingAnimation::Brackets => 5.0,
        WorkingAnimation::Horizon => 10.0,
        WorkingAnimation::Dither => 9.0,
        WorkingAnimation::Orb => 11.0,
        WorkingAnimation::Mesh => 15.0,
        WorkingAnimation::Threads => 9.0,
        WorkingAnimation::Scanner => 5.5,
        WorkingAnimation::Ripple => 8.0,
    }
}

/// Loading border of a pane whose agent is working. Returns whether it needs more frames.
fn draw_loading_border(
    dl: &mut DrawList,
    theme: &Theme,
    outline: Rect,
    session: &SessionView,
    is_focused: bool,
    anim_time_secs: f32,
    reduce_motion: bool,
    config: &AppConfig,
) -> bool {
    if !config.working_animation {
        return false;
    }
    if !session.agent.is_ai_agent() || session.status != AgentStatus::Working {
        return false;
    }
    let color = pane_accent(theme, session.agent, session.status);
    if reduce_motion {
        dl.rounded_rect(
            outline,
            SPLIT_PANE_RADIUS,
            Rgba::TRANSPARENT,
            color.with_alpha(0.6),
            LOADING_BORDER_W,
            None,
        );
        return false;
    }
    let style = config.working_animation_style;
    let params = crate::renderer::WorkingAnimationParams {
        intensity: config.working_animation_intensity,
        position: config.working_animation_position,
        scale: config.working_animation_scale,
    };
    dl.loading_border_tuned(
        style,
        outline,
        SPLIT_PANE_RADIUS,
        LOADING_BORDER_W,
        color.with_alpha(if is_focused { 1.0 } else { 0.8 }),
        anim_time_secs * config.working_animation_speed / loop_secs(style),
        params,
        None,
    );
    true
}

/// Whether the Warp Command Dock must step aside so keys reach the foreground program raw.
///
/// Alt-screen TUIs are the obvious case. Inline interactive prompts (inquirer, clack, gum)
/// stay on the primary screen but hide the cursor while they own the keyboard; a shell
/// prompt never does.
fn warp_dock_yields_to(mode: alacritty_terminal::term::TermMode) -> bool {
    use alacritty_terminal::term::TermMode;
    mode.contains(TermMode::ALT_SCREEN) || !mode.contains(TermMode::SHOW_CURSOR)
}

/// Shows the scrollback in the rows that an agent leaves empty, where the screen hangs from the
/// bottom of the pane: otherwise the lines that its last menu pushed out look cut off. Returns
/// the panes that changed.
pub(crate) fn fill_agent_panes(view: &mut WorkspaceView, mode: TerminalInputMode) -> Vec<String> {
    let panes = &mut view.visible_panes;
    let changed = view.sessions.iter().filter(|s| {
        let fill = mode == TerminalInputMode::Warp && s.agent.is_ai_agent();
        panes
            .get_mut(&s.pane_id)
            .is_some_and(|snap| snap.fill_empty_rows(fill))
    });
    changed.map(|s| s.pane_id.clone()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use alacritty_terminal::term::TermMode;

    #[test]
    fn warp_dock_stays_for_a_shell_prompt_with_a_visible_cursor() {
        assert!(!warp_dock_yields_to(TermMode::default()));
    }

    #[test]
    fn warp_dock_yields_to_alt_screen_tuis() {
        assert!(warp_dock_yields_to(
            TermMode::default() | TermMode::ALT_SCREEN
        ));
    }

    #[test]
    fn warp_dock_yields_to_inline_prompts_that_hide_the_cursor() {
        // Inline pickers (inquirer, clack, gum) hide the cursor and need raw arrow keys.
        assert!(warp_dock_yields_to(
            TermMode::default() - TermMode::SHOW_CURSOR
        ));
    }

    #[test]
    fn split_pane_gets_a_header_strip_above_its_terminal_body() {
        let full = Rect::new(10.0, 20.0, 400.0, 300.0);
        let (header, body) = split_pane_header(full, true);
        let header = header.expect("split panes get a header");
        assert_eq!(header, Rect::new(10.0, 20.0, 400.0, PANE_HEADER_H));
        assert_eq!(
            body,
            Rect::new(10.0, 20.0 + PANE_HEADER_H, 400.0, 300.0 - PANE_HEADER_H)
        );
    }

    #[test]
    fn single_pane_keeps_its_full_rect_without_header() {
        let full = Rect::new(10.0, 20.0, 400.0, 300.0);
        assert_eq!(split_pane_header(full, false), (None, full));
    }

    #[test]
    fn pane_too_short_for_a_header_keeps_its_full_rect() {
        let full = Rect::new(0.0, 0.0, 400.0, PANE_HEADER_H * 2.0);
        assert_eq!(split_pane_header(full, true), (None, full));
    }

    #[test]
    fn split_view_tightens_pane_padding_compared_to_single_pane() {
        let (single_x, single_y) = effective_pane_padding(12.0, false);
        let (split_x, split_y) = effective_pane_padding(12.0, true);
        assert!(split_x < single_x, "split_x={split_x} single_x={single_x}");
        assert!(split_y < single_y, "split_y={split_y} single_y={single_y}");
        assert_eq!((split_x, split_y), (6.0, 4.0));
        assert_eq!(effective_pane_padding(2.0, true), (3.0, 2.0));
    }

    #[test]
    fn silk_wave_bars_oscillate_within_refined_bounds() {
        for i in 0..3 {
            let mut min_h = f32::INFINITY;
            let mut max_h = 0.0f32;
            for step in 0..64 {
                let h = silk_wave_bar_height(i, step as f32 * 0.05, false);
                assert!((3.0..=10.0).contains(&h), "bar {i} height {h}");
                min_h = min_h.min(h);
                max_h = max_h.max(h);
            }
            assert!(max_h - min_h > 4.0);
        }
    }

    #[test]
    fn pane_cell_cache_tracks_dirty_generations_prunes_and_detects_theme_changes() {
        let mut cache = PaneCellCache::default();
        assert_eq!(cache.snapshot_gen("p1"), 0);
        cache.mark_pane_dirty("p1", None);
        cache.mark_pane_dirty("p1", None);
        cache.mark_pane_dirty("p2", None);
        assert_eq!(cache.snapshot_gen("p1"), 2);
        assert_eq!(cache.snapshot_gen("p2"), 1);

        let live: HashSet<&str> = ["p1"].into_iter().collect();
        cache.retain_panes(&live, |_| true);
        assert_eq!(cache.snapshot_gen("p1"), 2);
        assert_eq!(cache.snapshot_gen("p2"), 0);

        let dark = Theme::default();
        let mut tinted = Theme::default();
        tinted.terminal_bg = Rgba::new(0.1, 0.2, 0.3, 1.0);
        assert_ne!(theme_terminal_sig(&dark), theme_terminal_sig(&tinted));
    }
}
