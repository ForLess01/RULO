use super::*;

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_warp_command_dock(
    dl: &mut DrawList,
    atlas: &mut GlyphAtlas,
    icons: &IconAtlas,
    theme: &Theme,
    pane_id: &str,
    dock_rect: Rect,
    top_pad: f32,
    chips_h: f32,
    chips_gap: f32,
    pad_x: f32,
    bot_pad: f32,
    max_cols: usize,
    focused: bool,
    session: Option<&SessionView>,
    prompt: &WarpPromptState,
    history: &CommandHistory,
    ime_preedit: Option<&str>,
) -> WarpDockLayout {
    // Floating Apple frosted-glass composer capsule (concentric with split pane corners)
    let dock_bg = if focused {
        Rgba::new(1.0, 1.0, 1.0, 0.055)
    } else {
        Rgba::new(1.0, 1.0, 1.0, 0.03)
    };
    let dock_rim = if focused {
        Rgba::new(1.0, 1.0, 1.0, 0.12)
    } else {
        Rgba::new(1.0, 1.0, 1.0, 0.06)
    };
    dl.rounded_rect(dock_rect, 8.5, dock_bg, dock_rim, 1.0, None);
    if focused {
        dl.rect(
            Rect::new(
                dock_rect.x + 9.0,
                dock_rect.y + 0.5,
                (dock_rect.w - 18.0).max(0.0),
                1.0,
            ),
            Rgba::new(1.0, 1.0, 1.0, 0.14),
            Some(dock_rect),
        );
    }

    // Row 1: Context chips — borderless subtle frosted Apple pills
    let chips_y = dock_rect.y + 1.0 + top_pad;
    let chips_cy = chips_y + chips_h * 0.5;
    let chip_bg = Rgba::new(1.0, 1.0, 1.0, 0.065);
    let chip_border = Rgba::TRANSPARENT;
    let chip_gap = 6.0f32;
    let chip_pad_x = 7.0f32;

    let ghost = prompt.ghost_suffix(history);
    let lines = prompt.wrapped_lines(max_cols);
    let right_hint: Option<&str> = if ghost.is_some() {
        Some("Tab ↹")
    } else if lines.len() > 1 {
        Some("⏎ Run · ⇧⏎ Line")
    } else {
        None
    };

    let right_limit = if let Some(hint) = right_hint.filter(|_| dock_rect.w >= 320.0) {
        let hw = atlas.measure_text(FontFace::UiTiny, hint);
        let hx = dock_rect.x + dock_rect.w - pad_x - hw;
        dl.text_vcentered(
            atlas,
            hx,
            chips_cy,
            hint,
            FontFace::UiTiny,
            theme.text_muted,
            Some(dock_rect),
        );
        hx - 10.0
    } else {
        dock_rect.x + dock_rect.w - pad_x
    };

    let mut cur_x = dock_rect.x + pad_x;

    // Chip 1: Username (emerald green)
    let username = current_username();
    if !username.is_empty() {
        let uw = atlas.measure_text(FontFace::UiSmall, username);
        let pill_w = uw + chip_pad_x * 2.0;
        if cur_x + pill_w < right_limit {
            let pill = Rect::new(cur_x, chips_y, pill_w, chips_h);
            dl.rounded_rect(pill, 5.5, chip_bg, chip_border, 0.0, Some(dock_rect));
            dl.text_centered_in(
                atlas,
                pill,
                username,
                FontFace::UiSmall,
                if focused {
                    theme.status_done
                } else {
                    theme.status_done.with_alpha(0.70)
                },
                Some(pill),
            );
            cur_x += pill_w + chip_gap;
        }
    }

    // Reserve space for Git branch chip so CWD truncates gracefully when narrow
    let branch_info = session.and_then(|s| {
        s.git_branch
            .as_deref()
            .filter(|b| !b.is_empty())
            .map(|b| (b, s.git_added, s.git_deleted))
    });
    let git_icon_w = atlas
        .get_or_rasterize(FontFace::UiSmall, NF_GIT_BRANCH)
        .advance;
    let branch_reserve = branch_info
        .map(|(b, a, d)| {
            let mut w = chip_pad_x * 2.0
                + git_icon_w
                + 4.0
                + atlas.measure_text(FontFace::UiSmall, b)
                + chip_gap;
            if a > 0 {
                w += atlas.measure_text(FontFace::UiTiny, &format!("+{a}")) + 6.0;
            }
            if d > 0 {
                w += atlas.measure_text(FontFace::UiTiny, &format!("-{d}")) + 6.0;
            }
            w
        })
        .unwrap_or(0.0);

    // Chip 2: Folder icon + CWD
    let cwd_label = session
        .map(|s| short_cwd_display(&s.cwd))
        .unwrap_or_else(|| "~".to_string());
    let folder_icon_w = 11.5f32;
    let folder_gap = 5.0f32;
    let cwd_text_natural = atlas.measure_text(FontFace::UiSmall, &cwd_label);
    let cwd_chrome_w = chip_pad_x * 2.0 + folder_icon_w + folder_gap;
    let cwd_natural_w = (cwd_chrome_w + cwd_text_natural).ceil();
    let cwd_max_pill_w = (right_limit - cur_x - branch_reserve).max(76.0);
    let cwd_pill_w = cwd_natural_w
        .min(cwd_max_pill_w)
        .min((right_limit - cur_x).max(0.0));
    if cwd_pill_w >= 44.0 {
        let pill = Rect::new(cur_x, chips_y, cwd_pill_w, chips_h);
        dl.rounded_rect(pill, 5.5, chip_bg, chip_border, 0.0, Some(dock_rect));
        dl.icon_centered(
            icons,
            cur_x + chip_pad_x + folder_icon_w * 0.5,
            chips_cy,
            folder_icon_w,
            IconId::Folder,
            if focused { 0.85 } else { 0.58 },
            Some(pill),
        );
        let text_x = cur_x + chip_pad_x + folder_icon_w + folder_gap;
        let text_budget = if cwd_pill_w >= cwd_natural_w {
            cwd_text_natural
        } else {
            (cwd_pill_w - cwd_chrome_w).max(16.0)
        };
        dl.text_vcentered_truncated(
            atlas,
            text_x,
            chips_cy,
            text_budget,
            &cwd_label,
            FontFace::UiSmall,
            if focused {
                theme.text_primary
            } else {
                theme.text_secondary
            },
            Some(pill),
        );
        cur_x += cwd_pill_w + chip_gap;
    }

    // Chip 3: Git branch icon + branch name (+ optional diff counts)
    if let Some((branch, added, deleted)) = branch_info {
        let bw = atlas.measure_text(FontFace::UiSmall, branch);
        let branch_chrome_w = chip_pad_x * 2.0 + git_icon_w + 4.0;
        let natural_w = (branch_chrome_w + bw).ceil();
        let pill_w = natural_w.min((right_limit - cur_x).max(0.0));
        if pill_w >= 36.0 {
            let pill = Rect::new(cur_x, chips_y, pill_w, chips_h);
            dl.rounded_rect(pill, 5.5, chip_bg, chip_border, 0.0, Some(dock_rect));
            let icon_x = cur_x + chip_pad_x;
            dl.text_vcentered(
                atlas,
                icon_x,
                chips_cy,
                &NF_GIT_BRANCH.to_string(),
                FontFace::UiSmall,
                theme.text_muted,
                Some(pill),
            );
            let branch_x = icon_x + git_icon_w + 4.0;
            let branch_budget = if pill_w >= natural_w {
                bw
            } else {
                (pill_w - branch_chrome_w).max(12.0)
            };
            dl.text_vcentered_truncated(
                atlas,
                branch_x,
                chips_cy,
                branch_budget,
                branch,
                FontFace::UiSmall,
                if focused {
                    theme.text_secondary
                } else {
                    theme.text_muted
                },
                Some(pill),
            );
            cur_x += pill_w + chip_gap;

            if added > 0 && cur_x + 24.0 < right_limit {
                let s = format!("+{added}");
                let sw = atlas.measure_text(FontFace::UiTiny, &s);
                dl.text_vcentered(
                    atlas,
                    cur_x,
                    chips_cy,
                    &s,
                    FontFace::UiTiny,
                    theme.status_done,
                    Some(dock_rect),
                );
                cur_x += sw + 5.0;
            }
            if deleted > 0 && cur_x + 24.0 < right_limit {
                let s = format!("-{deleted}");
                dl.text_vcentered(
                    atlas,
                    cur_x,
                    chips_cy,
                    &s,
                    FontFace::UiTiny,
                    theme.status_failed,
                    Some(dock_rect),
                );
            }
        }
    }

    // Row 2: Clean command editor directly below chips (aligned on the same left axis)
    let cell_w = atlas.term_metrics.cell_w;
    let cell_h = atlas.term_metrics.cell_h;
    let text_origin_x = dock_rect.x + pad_x;
    let text_origin_y = chips_y + chips_h + chips_gap;
    let editor_clip = Rect::new(
        dock_rect.x + 2.0,
        text_origin_y - 2.0,
        (dock_rect.w - 4.0).max(1.0),
        (dock_rect.y + dock_rect.h - text_origin_y - bot_pad * 0.5 + 2.0).max(cell_h + 2.0),
    );
    let max_vis_lines = ((dock_rect.y + dock_rect.h - text_origin_y - bot_pad + 2.0) / cell_h)
        .floor()
        .max(1.0) as usize;

    let (cur_line, cur_col) = prompt.cursor_visual_pos(max_cols);
    let scroll_line = if cur_line >= max_vis_lines {
        cur_line + 1 - max_vis_lines
    } else {
        0
    };

    if !prompt.is_empty() {
        let sel = prompt.selection_range();
        let end_line = (scroll_line + max_vis_lines).min(lines.len());
        for (vis_i, line_idx) in (scroll_line..end_line).enumerate() {
            let line = &lines[line_idx];
            let ly = text_origin_y + vis_i as f32 * cell_h;

            // Selection highlight quad
            if let Some((sel_s, sel_e)) = sel {
                if sel_e > line.byte_start && sel_s < line.byte_end {
                    let cs = sel_s.max(line.byte_start);
                    let ce = sel_e.min(line.byte_end);
                    let col_start =
                        crate::warp_prompt::str_cells(&prompt.text[line.byte_start..cs]);
                    let col_end = crate::warp_prompt::str_cells(&prompt.text[line.byte_start..ce]);
                    if col_end > col_start {
                        dl.rounded_rect(
                            Rect::new(
                                text_origin_x + col_start as f32 * cell_w,
                                ly,
                                (col_end - col_start) as f32 * cell_w,
                                cell_h,
                            ),
                            2.0,
                            theme.selection_bg,
                            Rgba::TRANSPARENT,
                            0.0,
                            Some(editor_clip),
                        );
                    }
                }
            }

            let mut col_i = 0usize;
            for ch in line.text.chars() {
                if ch != ' ' && ch != '\0' && ch != '\t' {
                    dl.cell_char(
                        atlas,
                        text_origin_x + col_i as f32 * cell_w,
                        ly,
                        ch,
                        FontFace::TermRegular,
                        theme.text_primary,
                        editor_clip,
                    );
                }
                col_i += crate::warp_prompt::char_cells(ch);
            }

            // Dim ghost autosuggestion suffix right after the caret on the last line
            if line_idx + 1 == lines.len() {
                if let Some(suffix) = ghost {
                    for ch in suffix.chars() {
                        if col_i >= max_cols {
                            break;
                        }
                        if ch != ' ' && ch != '\0' && ch != '\t' {
                            dl.cell_char(
                                atlas,
                                text_origin_x + col_i as f32 * cell_w,
                                ly,
                                ch,
                                FontFace::TermRegular,
                                theme.text_dim.with_alpha(0.75),
                                editor_clip,
                            );
                        }
                        col_i += crate::warp_prompt::char_cells(ch);
                    }
                }
            }
        }
    }

    // Crisp I-beam caret inside the bottom command editor
    let caret_vis_row = cur_line.saturating_sub(scroll_line);
    if caret_vis_row < max_vis_lines {
        let (caret_x, caret_row_y) = dock_caret_xy(
            text_origin_x,
            text_origin_y,
            scroll_line,
            cur_line,
            cur_col,
            cell_w,
            cell_h,
        );
        let caret_y = caret_row_y + 1.0;
        let caret_col = if focused {
            theme.text_primary
        } else {
            theme.text_dim.with_alpha(0.45)
        };
        dl.rounded_rect(
            Rect::new(caret_x, caret_y, 2.0, (cell_h - 2.0).max(8.0)),
            1.0,
            caret_col,
            Rgba::TRANSPARENT,
            0.0,
            Some(editor_clip),
        );
        // IME preedit: underlined composition text at the caret; committed text is untouched.
        if let Some(pre) = ime_preedit {
            draw_preedit_cells(
                dl,
                atlas,
                theme,
                pre,
                caret_x,
                caret_row_y,
                cell_w,
                cell_h,
                editor_clip,
            );
        }
    }

    WarpDockLayout {
        pane_id: pane_id.to_string(),
        text_origin_x,
        text_origin_y,
        max_cols,
        scroll_line,
    }
}
