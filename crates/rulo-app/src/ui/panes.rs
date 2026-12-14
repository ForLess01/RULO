use super::*;

/// Height of the per-pane header strip drawn on top of each pane of a split tab.
pub(super) const PANE_HEADER_H: f32 = 20.0;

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
    let window_focused = f.inp.window_focused;
    let settings_open = f.inp.settings_open;
    let selection = f.inp.selection;
    let hovered_url = f.inp.hovered_url;
    let ime_preedit = f.inp.ime_preedit;
    let dl = &mut *f.inp.dl;
    let atlas = &mut *f.inp.atlas;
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
        let (rects, dividers) = if tab.zoomed {
            (vec![(tab.focused_pane.clone(), main_rect)], Vec::new())
        } else {
            tab.root.layout(main_rect, 1.0)
        };
        let multi_pane = rects.len() > 1;
        let (pad_x, pad_y) = effective_pane_padding(config.pane_padding, multi_pane);
        let rects: Vec<(String, Option<Rect>, Rect)> = rects
            .into_iter()
            .map(|(id, full)| {
                let (header, body) = split_pane_header(full, multi_pane);
                (id, header, body)
            })
            .collect();
        // Pointer hit-testing and cell mapping work on the terminal body, never the header.
        pane_rects = rects
            .iter()
            .map(|(id, _, body)| (id.clone(), *body))
            .collect();

        let cell_w = atlas.term_metrics.cell_w;
        let cell_h = atlas.term_metrics.cell_h;
        let empty_prompt = WarpPromptState::default();

        for (pane_idx, (pane_id, header_rect, prect)) in rects.iter().enumerate() {
            let is_focused = tab.focused_pane == *pane_id;
            let session_opt = view.session(pane_id);
            if let Some(header) = header_rect {
                if draw_pane_header(
                    dl,
                    atlas,
                    icons,
                    theme,
                    *header,
                    session_opt,
                    is_focused,
                    config.active_pane_border,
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
            // Warp Command Dock automatically yields full viewport to alt-screen TUIs & AI agent TUIs!
            let warp_active = config.input_mode == TerminalInputMode::Warp
                && !is_alt_screen
                && !is_ai_agent
                && prect.h >= 120.0;

            let prompt_state = warp_prompts.get(pane_id).unwrap_or(&empty_prompt);
            let dock_pad_x = 12.0f32;
            let dock_top_pad = 8.0f32;
            let dock_chips_h = 21.0f32;
            let dock_chips_gap = 8.0f32;
            let dock_bot_pad = 12.0f32;
            let dock_header_h = dock_top_pad + dock_chips_h + dock_chips_gap;

            let (output_rect, dock_card_rect, dock_max_cols) = if warp_active {
                let text_area_w = (prect.w - dock_pad_x * 2.0).max(cell_w * 8.0);
                let max_cols = (text_area_w / cell_w).floor().max(8.0) as usize;
                let line_count = prompt_state.wrapped_lines(max_cols).len().clamp(1, 6);
                let desired_dock_h =
                    1.0 + dock_header_h + (line_count as f32 * cell_h) + dock_bot_pad;
                let max_dock_h = (prect.h * 0.42).max(66.0);
                let dock_h = desired_dock_h.min(max_dock_h);
                let out_h = (prect.h - dock_h).max(cell_h * 3.0);
                let out_r = Rect::new(prect.x, prect.y, prect.w, out_h);
                let card_r = Rect::new(
                    prect.x,
                    out_r.y + out_r.h,
                    prect.w.max(80.0),
                    (prect.h - out_h).max(56.0),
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
                    let default_bg_packed = rulo_core::ipc::pack_rgba(theme.terminal_bg);
                    let origin_x = output_rect.x + pad_x;
                    // In Warp mode, keep non-alt-screen output (both Shell above the Command Dock AND
                    // inline AI TUIs like `agy`/`claude`) anchored to the bottom so content grows UPWARD
                    // instead of jumping to the top when entering an inline AI session.
                    let bottom_anchored =
                        config.input_mode == TerminalInputMode::Warp && !is_alt_screen;
                    let origin_y = if bottom_anchored && compact.display_offset == 0 {
                        let used_rows =
                            (last_non_empty_row(compact, default_bg_packed) + 1).min(snap_rows);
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

                    // 1. Cell backgrounds & underlines — iterate CompactCell directly (zero Vec<RenderCell>
                    //    unpack allocation) and horizontally run-merge contiguous same-color cells into 1 quad!
                    for r in 0..snap_rows {
                        let cy = origin_y + r as f32 * cell_h;
                        let row_slice = &compact.cells[r * snap_cols..(r + 1) * snap_cols];

                        let mut bg_run_start = 0usize;
                        let mut bg_run_color: u32 = default_bg_packed;
                        let mut ul_run_start = 0usize;
                        let mut ul_run_color: u32 = 0;
                        let mut ul_active = false;

                        for (c, cell) in row_slice.iter().enumerate() {
                            let flags = cell.3;
                            if (flags & FLAG_WIDE_SPACER) != 0 {
                                continue;
                            }

                            let bg = cell.2;
                            if bg != bg_run_color {
                                if bg_run_color != default_bg_packed && c > bg_run_start {
                                    dl.rect(
                                        Rect::new(
                                            origin_x + bg_run_start as f32 * cell_w,
                                            cy,
                                            (c - bg_run_start) as f32 * cell_w,
                                            cell_h,
                                        ),
                                        rulo_core::ipc::unpack_rgba(bg_run_color),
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
                                        rulo_core::ipc::unpack_rgba(ul_run_color),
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
                                    rulo_core::ipc::unpack_rgba(ul_run_color),
                                    Some(output_rect),
                                );
                                ul_active = false;
                            }
                        }

                        if bg_run_color != default_bg_packed && snap_cols > bg_run_start {
                            dl.rect(
                                Rect::new(
                                    origin_x + bg_run_start as f32 * cell_w,
                                    cy,
                                    (snap_cols - bg_run_start) as f32 * cell_w,
                                    cell_h,
                                ),
                                rulo_core::ipc::unpack_rgba(bg_run_color),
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
                                rulo_core::ipc::unpack_rgba(ul_run_color),
                                Some(output_rect),
                            );
                        }

                        if let Some(((r0, c0), (r1, c1))) = pane_sel {
                            if r >= r0 && r <= r1 {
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
                                    let extra_wide = if (row_slice[ec].3 & FLAG_WIDE) != 0
                                        && ec + 1 < snap_cols
                                    {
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
                    }

                    if let Some(hp) = pane_hovered_path {
                        if hp.row < snap_rows && hp.col_start < snap_cols {
                            let cy = origin_y + hp.row as f32 * cell_h;
                            let c0 = hp.col_start;
                            let c1 = hp.col_end.min(snap_cols - 1);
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

                    if let Some((url_pid, u_row, u_c0, u_c1)) = hovered_url {
                        if url_pid == pane_id && u_row < snap_rows && u_c0 < snap_cols {
                            let cy = origin_y + u_row as f32 * cell_h;
                            let c1 = u_c1.min(snap_cols - 1);
                            let w = (c1.saturating_sub(u_c0) + 1) as f32 * cell_w;
                            let hx = origin_x + u_c0 as f32 * cell_w;
                            let link_blue = theme.link_blue;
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

                    // Cursor (suppressed in raw PTY output when Warp Command Dock owns focus)
                    let active_block_cursor = !warp_active
                        && compact.cursor_visible
                        && is_focused
                        && window_focused
                        && !chrome.search_focused
                        && !settings_open;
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

                    // 2. Cell glyphs — unpack fg color ONLY for non-blank visible characters!
                    for r in 0..snap_rows {
                        let cy = origin_y + r as f32 * cell_h;
                        let row_slice = &compact.cells[r * snap_cols..(r + 1) * snap_cols];
                        // Only a filled block inverts the glyph under it; bar/underline leave it as is.
                        let cursor_on_row = active_block_cursor
                            && compact.cursor_shape == rulo_core::terminal::CursorShapeKind::Block
                            && r == compact.cursor_row;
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
                                rulo_core::ipc::unpack_rgba(cell.1)
                            };
                            dl.cell_char(atlas, cx, cy, ch, face, fg, output_rect);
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
                    pane_id,
                    dock_rect,
                    dock_top_pad,
                    dock_chips_h,
                    dock_chips_gap,
                    dock_pad_x,
                    dock_bot_pad,
                    dock_max_cols,
                    dock_focused,
                    session_opt,
                    prompt_state,
                    &warp_prompts.history,
                    ime_preedit.filter(|p| !p.is_empty() && dock_focused),
                );
                warp_dock_layouts.push(dock_layout);
                hits.push(HitRegion {
                    rect: dock_rect,
                    target: HitTarget::WarpDock(pane_id.clone()),
                });
            }

            if multi_pane && !is_focused && config.unfocused_split_dim > 0.005 {
                dl.rect(
                    *prect,
                    Rgba::new(0.0, 0.0, 0.0, config.unfocused_split_dim),
                    Some(*prect),
                );
            }
        }

        // Split dividers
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
            let col = if hover {
                theme.accent_orange.with_alpha(0.7)
            } else {
                theme.divider
            };
            let draw_r = if hover {
                match div.direction {
                    SplitDirection::Vertical => {
                        Rect::new(div.rect.x - 0.5, div.rect.y, 2.0, div.rect.h)
                    }
                    SplitDirection::Horizontal => {
                        Rect::new(div.rect.x, div.rect.y - 0.5, div.rect.w, 2.0)
                    }
                }
            } else {
                div.rect
            };
            dl.rect(draw_r, col, None);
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

/// Smooth cosine-eased horizontal centre for the kinetic hairline trace sweeping across
/// a working pane's header (full ping-pong cycle ~3.6s).
fn kinetic_sweep_center(header: Rect, anim_time_secs: f32, span_w: f32) -> f32 {
    use std::f32::consts::TAU;
    let t = 0.5 - 0.5 * (anim_time_secs * TAU / 3.6).cos();
    let half = span_w * 0.5;
    header.x + half + (header.w - span_w).max(0.0) * t
}

/// RULO's signature orbital micro-spinner: two counter-orbiting GPU arcs echoing the
/// footer's orbital rings (no generic status dots).
fn draw_orbital_micro_spinner(
    dl: &mut DrawList,
    cx: f32,
    cy: f32,
    color: Rgba,
    anim_time_secs: f32,
    reduce_motion: bool,
    clip: Rect,
) {
    use std::f32::consts::TAU;
    let radius = 4.4;
    let stroke = 1.45;
    if reduce_motion {
        dl.arc(
            cx,
            cy,
            radius,
            stroke,
            0.0,
            TAU * 0.42,
            color.with_alpha(0.92),
            Some(clip),
        );
        return;
    }
    let primary_start = (anim_time_secs * 4.2).rem_euclid(TAU);
    let primary_sweep = TAU * (0.34 + 0.16 * (anim_time_secs * 2.3).sin());
    let echo_start = (-anim_time_secs * 2.1).rem_euclid(TAU);
    let echo_sweep = TAU * 0.18;
    dl.arc(
        cx,
        cy,
        radius,
        stroke,
        echo_start,
        echo_sweep,
        color.with_alpha(0.24),
        Some(clip),
    );
    dl.arc(
        cx,
        cy,
        radius,
        stroke,
        primary_start,
        primary_sweep,
        color.with_alpha(0.95),
        Some(clip),
    );
}

/// Breathing orbital beacon for a pane waiting on user approval/input.
fn draw_blocked_beacon(
    dl: &mut DrawList,
    cx: f32,
    cy: f32,
    color: Rgba,
    anim_time_secs: f32,
    reduce_motion: bool,
    clip: Rect,
) {
    use std::f32::consts::TAU;
    let wave = if reduce_motion {
        0.7
    } else {
        (anim_time_secs * 3.4).sin() * 0.5 + 0.5
    };
    let outer_r = 3.8 + 1.1 * wave;
    let outer_a = 0.25 + 0.55 * (1.0 - wave * 0.5);
    dl.arc(
        cx,
        cy,
        outer_r,
        1.15,
        0.0,
        TAU,
        color.with_alpha(outer_a),
        Some(clip),
    );
    dl.arc(
        cx,
        cy,
        1.8,
        1.3,
        0.0,
        TAU,
        color.with_alpha(0.95),
        Some(clip),
    );
}

/// Header strip of one pane in a split tab: slim architectural strip blended into the
/// terminal surface, with RULO's orbital micro-arc and kinetic hairline trace for active
/// work (zero generic status dots). Returns `true` when actively animating.
#[allow(clippy::too_many_arguments)]
fn draw_pane_header(
    dl: &mut DrawList,
    atlas: &mut GlyphAtlas,
    icons: &IconAtlas,
    theme: &Theme,
    header: Rect,
    session: Option<&SessionView>,
    is_focused: bool,
    show_focus_accent: bool,
    anim_time_secs: f32,
    reduce_motion: bool,
) -> bool {
    let (agent, title, status, detail) = session
        .map(|s| {
            (
                s.agent,
                s.display_title().to_string(),
                s.status,
                s.status_detail.clone(),
            )
        })
        .unwrap_or((
            AgentKind::Shell,
            "Shell".to_string(),
            AgentStatus::Idle,
            String::new(),
        ));
    let cy = header.y + header.h * 0.5;
    let accent = pane_accent(theme, agent, status);
    let mut animating = false;

    // Seamless terminal surface: unfocused panes stay flush with `terminal_bg`; focused
    // pane gets a whisper-light tint instead of a heavy boxed slab.
    dl.rect(header, theme.terminal_bg, Some(header));
    if is_focused {
        let wash = if agent.is_ai_agent() {
            accent.with_alpha(0.055)
        } else {
            theme.tab_hover_bg.with_alpha(0.32)
        };
        dl.rect(header, wash, Some(header));
    }

    // Bottom architectural hairline + kinetic energy sweep when the agent is Working.
    let hairline_y = header.y + header.h - 1.0;
    dl.rect(
        Rect::new(header.x, hairline_y, header.w, 1.0),
        if is_focused && show_focus_accent {
            accent.with_alpha(0.55)
        } else {
            theme.divider.with_alpha(0.75)
        },
        Some(header),
    );

    if agent.is_ai_agent() && status == AgentStatus::Working {
        let span_w = (header.w * 0.30).clamp(36.0, 128.0).min(header.w);
        let center_x = if reduce_motion {
            header.x + header.w * 0.5
        } else {
            animating = true;
            kinetic_sweep_center(header, anim_time_secs, span_w)
        };
        let y_mid = header.y + header.h - 1.5;
        for (frac, h, alpha) in [(1.0, 1.5, 0.22), (0.54, 1.5, 0.52), (0.22, 2.0, 0.95)] {
            let w = (span_w * frac).max(6.0);
            let y = if h > 1.5 {
                header.y + header.h - 2.0
            } else {
                y_mid
            };
            dl.rounded_rect(
                Rect::new(center_x - w * 0.5, y, w, h),
                h * 0.5,
                accent.with_alpha(alpha),
                Rgba::TRANSPARENT,
                0.0,
                Some(header),
            );
        }
    } else if agent.is_ai_agent() && status == AgentStatus::Blocked {
        let pulse = if reduce_motion {
            0.75
        } else {
            animating = true;
            0.32 + 0.58 * ((anim_time_secs * 3.4).sin() * 0.5 + 0.5)
        };
        dl.rect(
            Rect::new(header.x, header.y + header.h - 1.5, header.w, 1.5),
            theme.status_waiting.with_alpha(pulse),
            Some(header),
        );
    } else if is_focused && show_focus_accent {
        dl.rect(
            Rect::new(header.x, header.y + header.h - 1.5, header.w, 1.5),
            accent.with_alpha(0.78),
            Some(header),
        );
    }

    // Left: crisp agent icon aligned to the split-pane terminal text column.
    let icon_x = header.x + 11.0;
    dl.agent_icon(
        icons,
        icon_x,
        cy,
        12.0,
        agent,
        if is_focused { 1.0 } else { 0.58 },
        Some(header),
    );

    // Right: RULO-native live indicator (orbital micro-arc / beacon / minimal Nerd glyph).
    let mut right = header.x + header.w - 8.0;
    let status_col = match status {
        AgentStatus::Done => theme.status_done.with_alpha(0.68),
        AgentStatus::Working => accent.with_alpha(0.95),
        _ => pane_status_color(theme, status),
    };
    if !detail.is_empty() && header.w >= 200.0 {
        let max_w = (header.w * 0.38).min(165.0);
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
        right -= dw + 6.0;
    }
    if agent.is_ai_agent() {
        match status {
            AgentStatus::Working => {
                draw_orbital_micro_spinner(
                    dl,
                    right - 5.0,
                    cy,
                    accent,
                    anim_time_secs,
                    reduce_motion,
                    header,
                );
                if !reduce_motion {
                    animating = true;
                }
                right -= 14.0;
            }
            AgentStatus::Blocked => {
                draw_blocked_beacon(
                    dl,
                    right - 5.0,
                    cy,
                    theme.status_waiting,
                    anim_time_secs,
                    reduce_motion,
                    header,
                );
                if !reduce_motion {
                    animating = true;
                }
                right -= 14.0;
            }
            AgentStatus::Done | AgentStatus::Failed | AgentStatus::RateLimited => {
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
                    right -= gw + 4.0;
                }
            }
            AgentStatus::Idle => {}
        }
    }

    let title_x = icon_x + 11.0;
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
            theme.text_secondary.with_alpha(0.74)
        },
        Some(header),
    );
    animating
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn kinetic_sweep_stays_within_header_bounds_across_full_cycle() {
        let header = Rect::new(50.0, 0.0, 300.0, PANE_HEADER_H);
        let span = 90.0;
        let min_c = header.x + span * 0.5;
        let max_c = header.x + header.w - span * 0.5;
        let mut saw_left = false;
        let mut saw_right = false;
        for step in 0..72 {
            let t = step as f32 * 0.05;
            let c = kinetic_sweep_center(header, t, span);
            assert!(
                c >= min_c - 0.01 && c <= max_c + 0.01,
                "t={t} center={c} out of [{min_c}, {max_c}]"
            );
            if c < min_c + 5.0 {
                saw_left = true;
            }
            if c > max_c - 5.0 {
                saw_right = true;
            }
        }
        assert!(saw_left && saw_right);
    }
}
