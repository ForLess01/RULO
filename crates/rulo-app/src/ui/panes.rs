use super::*;

/// Height of the per-pane header strip drawn on top of each pane of a split tab.
pub(super) const PANE_HEADER_H: f32 = 24.0;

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

    // 5. Main Terminal Split Panes (Classic direct PTY & Warp-style bottom-docked command bar)
    let pad_x = config.pane_padding;
    let pad_y = (config.pane_padding * 0.85).max(6.0);

    if let Some(tab) = view.active_tab() {
        let (rects, dividers) = if tab.zoomed {
            (vec![(tab.focused_pane.clone(), main_rect)], Vec::new())
        } else {
            tab.root.layout(main_rect, 1.0)
        };
        let multi_pane = rects.len() > 1;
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

        for (pane_id, header_rect, prect) in &rects {
            let is_focused = tab.focused_pane == *pane_id;
            let session_opt = view.session(pane_id);
            if let Some(header) = header_rect {
                draw_pane_header(
                    dl,
                    atlas,
                    icons,
                    theme,
                    *header,
                    session_opt,
                    is_focused,
                    config.active_pane_border,
                );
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

/// Header strip of one pane in a split tab: agent icon, title and live status, so every
/// chat sharing the tab is labelled and the focused one is marked with its agent accent.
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
) {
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

    dl.rect(
        header,
        if is_focused {
            theme.tab_hover_bg
        } else {
            theme.tab_idle_bg
        },
        Some(header),
    );
    let underline = if is_focused && show_focus_accent {
        Rect::new(header.x, header.y + header.h - 2.0, header.w, 2.0)
    } else {
        Rect::new(header.x, header.y + header.h - 1.0, header.w, 1.0)
    };
    dl.rect(
        underline,
        if is_focused && show_focus_accent {
            accent.with_alpha(0.9)
        } else {
            theme.divider
        },
        Some(header),
    );

    let icon_x = header.x + 14.0;
    dl.agent_icon(
        icons,
        icon_x,
        cy,
        13.0,
        agent,
        if is_focused { 1.0 } else { 0.6 },
        Some(header),
    );

    // Right side: status dot + live status detail ("Responding", "Done", ...).
    let mut right = header.x + header.w - 10.0;
    let status_col = pane_status_color(theme, status);
    if !detail.is_empty() && header.w >= 220.0 {
        let max_w = (header.w * 0.38).min(170.0);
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
        right -= dw + 7.0;
    }
    if agent.is_ai_agent() {
        dl.circle(right - 3.0, cy, 3.0, status_col, Some(header));
        right -= 12.0;
    }

    let title_x = icon_x + 13.0;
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
            theme.text_secondary.with_alpha(0.8)
        },
        Some(header),
    );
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
}
