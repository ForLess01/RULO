use super::*;
use crate::renderer::{GlyphInstance, QuadInstance};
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
    origin_x: u32,
    origin_y: u32,
    cell_w: u32,
    cell_h: u32,
    clip: [u32; 4],
    cursor_invert: Option<(usize, usize)>,
}

struct CachedPaneGeometry {
    key: PaneCacheKey,
    bg_quads: Vec<QuadInstance>,
    glyphs: Vec<GlyphInstance>,
    color_glyphs: Vec<GlyphInstance>,
}

/// Retains per-pane compiled `DrawList` slices across UI-only redraws (spinner ticks, sidebar
/// hovers, path preview popovers, dragging selections) while invalidating automatically on any
/// new terminal snapshot, atlas eviction, resize, theme change, or block-cursor move.
#[derive(Default)]
pub struct PaneCellCache {
    snapshot_gens: HashMap<String, u64>,
    entries: HashMap<String, CachedPaneGeometry>,
}

impl PaneCellCache {
    pub fn mark_pane_dirty(&mut self, pane_id: &str) {
        let entry = self.snapshot_gens.entry(pane_id.to_string()).or_insert(0);
        *entry = entry.wrapping_add(1);
    }

    pub fn retain_panes(&mut self, live_ids: &HashSet<&str>) {
        self.snapshot_gens
            .retain(|id, _| live_ids.contains(id.as_str()));
        self.entries.retain(|id, _| live_ids.contains(id.as_str()));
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

/// Height of the frameless floating header inside each rounded pane of a split tab.
pub(super) const PANE_HEADER_H: f32 = 26.0;
/// Corner radius of each split-pane viewport (Arc / macOS Tahoe split style).
const SPLIT_PANE_RADIUS: f32 = 10.0;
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
    let reduce_motion = orbital::system_reduce_motion();
    let mut needs_smooth_anim = f.needs_smooth_anim;

    // 5. Main Terminal Split Panes (Classic direct PTY & Warp-style bottom-docked command bar)
    if let Some(tab) = view.active_tab() {
        let is_split = !tab.zoomed && tab.root.pane_ids().len() > 1;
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
                if draw_split_pane_surface(
                    dl,
                    theme,
                    *full_rect,
                    session_opt,
                    is_focused,
                    config.active_pane_border,
                    anim_time_secs + pane_idx as f32 * 0.43,
                    reduce_motion,
                ) {
                    needs_smooth_anim = true;
                }
            }
            if let Some(header) = header_rect {
                if draw_pane_header(
                    dl,
                    atlas,
                    icons,
                    theme,
                    *header,
                    session_opt,
                    is_focused,
                    anim_time_secs + pane_idx as f32 * 0.43,
                    reduce_motion,
                ) {
                    needs_smooth_anim = true;
                }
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

                    let pane_sel = selection.and_then(|(sel_pid, a, b)| {
                        if sel_pid == pane_id {
                            Some(if a <= b { (a, b) } else { (b, a) })
                        } else {
                            None
                        }
                    });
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
                    let mut built_bg_quads: Option<Vec<QuadInstance>> = None;
                    if cache_hit {
                        if let Some(entry) = pane_cell_cache.entries.get(pane_id) {
                            dl.extend_quads(&entry.bg_quads);
                        }
                    } else {
                        let bg_start = dl.quads.len();
                        for r in 0..visible_row_limit {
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
                        }
                        built_bg_quads = Some(dl.quads[bg_start..].to_vec());
                    }

                    // Active selection highlight (drawn over cell backgrounds without busting cache)
                    if let Some(((r0, c0), (r1, c1))) = pane_sel {
                        let r_start = r0.min(snap_rows - 1);
                        let r_end = r1.min(snap_rows - 1);
                        for r in r_start..=r_end {
                            let cy = origin_y + r as f32 * cell_h;
                            let row_slice = &compact.cells[r * snap_cols..(r + 1) * snap_cols];
                            let sc = if r == r0 {
                                selection_start_col(
                                    c0.min(snap_cols - 1),
                                    row_slice[c0.min(snap_cols - 1)].3,
                                )
                            } else {
                                0
                            };
                            let ec = if r == r1 {
                                c1.min(snap_cols - 1)
                            } else {
                                snap_cols - 1
                            };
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
                        let glyphs_start = dl.glyphs.len();
                        let color_start = dl.color_glyphs.len();
                        for r in 0..visible_row_limit {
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
                                dl.cell_char(atlas, cx, cy, ch, face, fg, output_rect);
                            }
                        }
                        if !atlas.atlas_overflowed() {
                            if let Some(bg_quads) = built_bg_quads {
                                pane_cell_cache.entries.insert(
                                    pane_id.clone(),
                                    CachedPaneGeometry {
                                        key: cache_key,
                                        bg_quads,
                                        glyphs: dl.glyphs[glyphs_start..].to_vec(),
                                        color_glyphs: dl.color_glyphs[color_start..].to_vec(),
                                    },
                                );
                            }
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

                    if compact.display_offset > 0 {
                        let label = "Jump to bottom (click) ↓";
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
                    Rgba::new(0.0, 0.0, 0.0, config.unfocused_split_dim),
                    Rgba::TRANSPARENT,
                    0.0,
                    Some(*full_rect),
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
                    Rgba::new(1.0, 1.0, 1.0, 0.48),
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
    }

    f.hits = hits;
    f.pane_rects = pane_rects;
    f.pane_output_layouts = pane_output_layouts;
    f.warp_dock_layouts = warp_dock_layouts;
    f.pane_sizes = pane_sizes;
    f.needs_smooth_anim = needs_smooth_anim;
}

/// Accent of a pane: its agent's brand colour, the shell accent for plain shells, and the
/// alert colours when the agent needs attention.
fn pane_accent(theme: &Theme, agent: AgentKind, status: AgentStatus) -> Rgba {
    match status {
        AgentStatus::Failed | AgentStatus::RateLimited => theme.status_failed,
        AgentStatus::Blocked => theme.status_waiting,
        _ if agent.is_ai_agent() => {
            let [r, g, b] = agent.brand_rgb();
            Rgba::new(r, g, b, 1.0)
        }
        _ => theme.tab_shell_accent,
    }
}

/// Colour of a pane's live status, matching the sidebar session rows.
pub(super) fn pane_status_color(theme: &Theme, status: AgentStatus) -> Rgba {
    match status {
        AgentStatus::Done => theme.status_done.with_alpha(0.82),
        AgentStatus::Blocked => theme.status_waiting,
        AgentStatus::Failed | AgentStatus::RateLimited => theme.status_failed,
        AgentStatus::Working => theme.accent_orange.with_alpha(0.95),
        AgentStatus::Idle => theme.text_dim,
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

/// Draws one split pane's Apple rounded viewport surface: deep high-contrast fill and a
/// continuous 1px machined-glass rim. When an AI agent is Working or Blocked, the continuous
/// rim gently breathes in luminance instead of slapping a sliding bar segment onto the border.
#[allow(clippy::too_many_arguments)]
fn draw_split_pane_surface(
    dl: &mut DrawList,
    theme: &Theme,
    full: Rect,
    session: Option<&SessionView>,
    is_focused: bool,
    show_focus_accent: bool,
    anim_time_secs: f32,
    reduce_motion: bool,
) -> bool {
    let (agent, status) = session
        .map(|s| (s.agent, s.status))
        .unwrap_or((AgentKind::Shell, AgentStatus::Idle));
    let accent = pane_accent(theme, agent, status);
    let fill = if cfg!(target_os = "macos") {
        theme.terminal_bg.with_alpha(0.97)
    } else {
        theme.terminal_bg
    };
    let mut animating = false;
    let rim = if matches!(status, AgentStatus::Failed | AgentStatus::RateLimited) {
        accent.with_alpha(if is_focused { 0.42 } else { 0.25 })
    } else if agent.is_ai_agent() && status == AgentStatus::Blocked {
        let wave = if reduce_motion {
            0.65
        } else {
            animating = true;
            (anim_time_secs * 3.0).sin() * 0.5 + 0.5
        };
        theme.status_waiting.with_alpha(0.18 + 0.26 * wave)
    } else if agent.is_ai_agent() && status == AgentStatus::Working {
        let wave = if reduce_motion {
            0.55
        } else {
            animating = true;
            (anim_time_secs * 2.4).sin() * 0.5 + 0.5
        };
        let tint = accent.mix(Rgba::new(1.0, 1.0, 1.0, 1.0), 0.35);
        tint.with_alpha(if is_focused {
            0.16 + 0.16 * wave
        } else {
            0.10 + 0.12 * wave
        })
    } else if is_focused {
        if show_focus_accent {
            accent
                .mix(Rgba::new(1.0, 1.0, 1.0, 1.0), 0.55)
                .with_alpha(0.24)
        } else {
            Rgba::new(1.0, 1.0, 1.0, 0.14)
        }
    } else {
        Rgba::new(1.0, 1.0, 1.0, 0.06)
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
    animating
}

/// Frameless minimalist header floating cleanly inside the top of a rounded split pane.
/// No bordered status pills, no sliding bars: live work uses borderless silk-wave bars +
/// softly breathing typography.
#[allow(clippy::too_many_arguments)]
fn draw_pane_header(
    dl: &mut DrawList,
    atlas: &mut GlyphAtlas,
    icons: &IconAtlas,
    theme: &Theme,
    header: Rect,
    session: Option<&SessionView>,
    is_focused: bool,
    anim_time_secs: f32,
    reduce_motion: bool,
) -> bool {
    let (agent, title, status, detail, bg_tasks, bg_detail) = session
        .map(|s| {
            (
                s.agent,
                s.display_title().to_string(),
                s.status,
                s.display_status_detail().to_string(),
                s.background_tasks,
                s.background_detail.clone(),
            )
        })
        .unwrap_or((
            AgentKind::Shell,
            "Shell".to_string(),
            AgentStatus::Idle,
            String::new(),
            0,
            String::new(),
        ));
    let cy = header.y + header.h * 0.5 + 0.5;
    let accent = pane_accent(theme, agent, status);
    let mut animating = false;

    // Whisper-subtle inset hairline separating the floating header from terminal lines
    dl.rect(
        Rect::new(
            header.x + 12.0,
            header.y + header.h - 1.0,
            (header.w - 24.0).max(0.0),
            1.0,
        ),
        Rgba::new(1.0, 1.0, 1.0, if is_focused { 0.05 } else { 0.03 }),
        Some(header),
    );

    // Left: crisp agent icon + SF Pro title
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

    // Right: borderless live status — silk-wave + breathing text for Working, quiet glyphs at rest
    let mut right = header.x + header.w - 12.0;
    let show_detail = !detail.is_empty() && header.w >= 200.0;
    if agent.is_ai_agent() && status == AgentStatus::Working {
        let shimmer = if reduce_motion {
            0.82
        } else {
            animating = true;
            0.54 + 0.36 * ((anim_time_secs * 2.6).sin() * 0.5 + 0.5)
        };
        let label_col = accent.mix(theme.text_primary, 0.35).with_alpha(shimmer);
        if show_detail {
            let max_w = (header.w * 0.36).min(155.0);
            let dw = atlas.measure_text(FontFace::UiTiny, &detail).min(max_w);
            dl.text_vcentered_truncated(
                atlas,
                right - dw,
                cy,
                max_w,
                &detail,
                FontFace::UiTiny,
                label_col,
                Some(header),
            );
            right -= dw + 7.0;
        }
        draw_silk_wave(
            dl,
            right - 9.0,
            cy,
            accent,
            anim_time_secs,
            reduce_motion,
            header,
        );
        right -= 15.0;
    } else if agent.is_ai_agent() && status == AgentStatus::Blocked {
        let pulse = if reduce_motion {
            0.88
        } else {
            animating = true;
            0.52 + 0.44 * ((anim_time_secs * 3.2).sin() * 0.5 + 0.5)
        };
        let col = theme.status_waiting.with_alpha(pulse);
        if show_detail {
            let max_w = (header.w * 0.36).min(155.0);
            let dw = atlas.measure_text(FontFace::UiTiny, &detail).min(max_w);
            dl.text_vcentered_truncated(
                atlas,
                right - dw,
                cy,
                max_w,
                &detail,
                FontFace::UiTiny,
                col,
                Some(header),
            );
            right -= dw + 6.0;
        }
        let glyph = "\u{f071}";
        let gw = atlas.measure_text(FontFace::UiTiny, glyph).max(9.0);
        dl.text_vcentered(
            atlas,
            right - gw,
            cy,
            glyph,
            FontFace::UiTiny,
            col,
            Some(header),
        );
        right -= gw + 6.0;
    } else if agent.is_ai_agent() {
        let status_col = match status {
            AgentStatus::Done => theme
                .status_done
                .with_alpha(if is_focused { 0.62 } else { 0.42 }),
            _ => pane_status_color(theme, status),
        };
        if show_detail {
            let max_w = (header.w * 0.36).min(155.0);
            let dw = atlas.measure_text(FontFace::UiTiny, &detail).min(max_w);
            dl.text_vcentered_truncated(
                atlas,
                right - dw,
                cy,
                max_w,
                &detail,
                FontFace::UiTiny,
                status_col,
                Some(header),
            );
            right -= dw + 5.0;
        }
        let glyph = match status {
            AgentStatus::Done => "\u{f00c}",
            AgentStatus::Failed => "\u{f00d}",
            AgentStatus::RateLimited => "\u{f017}",
            _ => "",
        };
        if !glyph.is_empty() {
            let gw = atlas.measure_text(FontFace::UiTiny, glyph).max(8.0);
            dl.text_vcentered(
                atlas,
                right - gw,
                cy,
                glyph,
                FontFace::UiTiny,
                status_col,
                Some(header),
            );
            right -= gw + 6.0;
        }
    } else if show_detail {
        let max_w = (header.w * 0.32).min(120.0);
        let dw = atlas.measure_text(FontFace::UiTiny, &detail).min(max_w);
        dl.text_vcentered_truncated(
            atlas,
            right - dw,
            cy,
            max_w,
            &detail,
            FontFace::UiTiny,
            theme
                .text_dim
                .with_alpha(if is_focused { 0.72 } else { 0.48 }),
            Some(header),
        );
        right -= dw + 8.0;
    }

    if status != AgentStatus::Working && bg_tasks > 0 && header.w >= 210.0 {
        const BG_SPINNER: [char; 10] = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];
        let sp_char = if reduce_motion {
            '◦'
        } else {
            animating = true;
            BG_SPINNER[(anim_time_secs * 10.0) as usize % BG_SPINNER.len()]
        };
        let mut sp_buf = [0u8; 4];
        let sp_str = sp_char.encode_utf8(&mut sp_buf);
        let label = if bg_detail.is_empty() {
            format!("{bg_tasks} bg")
        } else {
            bg_detail
        };
        let sp_w = atlas.measure_text(FontFace::UiTiny, sp_str).max(7.5);
        let lw = atlas.measure_text(FontFace::UiTiny, &label).min(90.0);
        let pill_w = (sp_w + 3.0 + lw + 10.0).ceil();
        let pill_h = 14.5;
        let pill_x = right - pill_w;
        if pill_x > icon_x + 70.0 {
            let pill = Rect::new(pill_x, cy - pill_h * 0.5, pill_w, pill_h);
            let bg_accent = theme.link_blue;
            dl.rounded_rect(
                pill,
                4.5,
                bg_accent.with_alpha(0.14),
                bg_accent.with_alpha(0.36),
                1.0,
                Some(header),
            );
            dl.text_vcentered(
                atlas,
                pill.x + 5.0,
                cy,
                sp_str,
                FontFace::UiTiny,
                bg_accent,
                Some(header),
            );
            dl.text_vcentered_truncated(
                atlas,
                pill.x + 5.0 + sp_w + 3.0,
                cy,
                lw,
                &label,
                FontFace::UiTiny,
                bg_accent.mix(theme.text_primary, 0.28),
                Some(header),
            );
            right = pill_x - 8.0;
        }
    }

    let title_x = icon_x + 12.0;
    dl.text_vcentered_truncated(
        atlas,
        title_x,
        cy,
        (right - title_x - 4.0).max(16.0),
        &title,
        if is_focused {
            FontFace::UiMedium
        } else {
            FontFace::UiSmall
        },
        if is_focused {
            theme.text_primary
        } else {
            theme.text_secondary.with_alpha(0.68)
        },
        Some(header),
    );
    animating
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
        cache.mark_pane_dirty("p1");
        cache.mark_pane_dirty("p1");
        cache.mark_pane_dirty("p2");
        assert_eq!(cache.snapshot_gen("p1"), 2);
        assert_eq!(cache.snapshot_gen("p2"), 1);

        let live: HashSet<&str> = ["p1"].into_iter().collect();
        cache.retain_panes(&live);
        assert_eq!(cache.snapshot_gen("p1"), 2);
        assert_eq!(cache.snapshot_gen("p2"), 0);

        let dark = Theme::default();
        let mut tinted = Theme::default();
        tinted.terminal_bg = Rgba::new(0.1, 0.2, 0.3, 1.0);
        assert_ne!(theme_terminal_sig(&dark), theme_terminal_sig(&tinted));
    }
}
