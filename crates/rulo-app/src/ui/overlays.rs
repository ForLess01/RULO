use super::*;

pub(super) fn draw_overlays(f: &mut Frame<'_>) {
    let view = f.inp.view;
    let config = f.inp.config;
    let theme = f.inp.theme;
    let icons = f.inp.icons;
    let width = f.inp.width;
    let height = f.inp.height;
    let mouse_pos = f.inp.mouse_pos;
    let settings_open = f.inp.settings_open;
    let settings_tab = f.inp.settings_tab;
    let capturing_shortcut = f.inp.capturing_shortcut;
    let settings_scroll = f.inp.settings_scroll;
    let notifications_bundled = f.inp.notifications_bundled;
    let toast = f.inp.toast;
    let dl = &mut *f.inp.dl;
    let atlas = &mut *f.inp.atlas;
    let hover_preview = &f.inp.hover_preview;
    let sidebar_w = f.sidebar_w;
    let main_rect = f.main_rect;
    let sidebar_border_grab = f.sidebar_border_grab;
    let mut hits = std::mem::take(&mut f.hits);
    let deferred_tooltip = std::mem::take(&mut f.deferred_tooltip);
    let deferred_quota_popover = std::mem::take(&mut f.deferred_quota_popover);
    let deferred_remote_popover = std::mem::take(&mut f.deferred_remote_popover);
    let remote_global_anchor = f.remote_global_anchor;

    // Draggable sidebar right border hitbox (on top of panes & sidebar!)
    hits.push(HitRegion {
        rect: sidebar_border_grab,
        target: HitTarget::SidebarResize,
    });

    // Deferred floating hover tooltips (Apple glass sheet with diffused drop shadow + specular rim)
    if let Some((tip_rect, line1, line2)) = deferred_tooltip {
        dl.rounded_rect(
            Rect::new(
                tip_rect.x - 1.0,
                tip_rect.y + 4.0,
                tip_rect.w + 2.0,
                tip_rect.h + 2.0,
            ),
            11.0,
            Rgba::new(0.0, 0.0, 0.0, 0.34),
            Rgba::TRANSPARENT,
            0.0,
            None,
        );
        dl.rounded_rect(
            tip_rect,
            9.5,
            theme.tooltip_bg.with_alpha(0.94),
            Rgba::new(1.0, 1.0, 1.0, 0.14),
            1.0,
            None,
        );
        dl.rect(
            Rect::new(
                tip_rect.x + 9.0,
                tip_rect.y + 0.5,
                (tip_rect.w - 18.0).max(0.0),
                1.0,
            ),
            Rgba::new(1.0, 1.0, 1.0, 0.18),
            Some(tip_rect),
        );
        dl.text_vcentered_truncated(
            atlas,
            tip_rect.x + 11.0,
            tip_rect.y + 14.5,
            tip_rect.w - 22.0,
            &line1,
            FontFace::UiSmall,
            theme.text_primary,
            Some(tip_rect),
        );
        dl.text_vcentered_truncated(
            atlas,
            tip_rect.x + 11.0,
            tip_rect.y + 30.5,
            tip_rect.w - 22.0,
            &line2,
            FontFace::UiTiny,
            theme.text_muted,
            Some(tip_rect),
        );
    }

    // Orbital quota popover (hover details; only data the source really reported)
    if let Some((agent, anchor, to_right)) = deferred_quota_popover {
        let quota = view.quota(agent);
        let now_epoch = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let rows = orbital::popover_rows(
            agent.display_name(),
            &quota,
            now_epoch,
            &orbital::local_reset_text,
        );
        let pw = orbital::popover_width();
        let ph = orbital::popover_height(&rows);
        let (px, py) = if to_right {
            (
                anchor.x + anchor.w + 12.0,
                (anchor.y + anchor.h * 0.5 - ph * 0.5)
                    .clamp(TOPBAR_H + 6.0, (height - ph - 6.0).max(TOPBAR_H + 6.0)),
            )
        } else {
            (
                (anchor.x + anchor.w * 0.5 - pw * 0.5).clamp(8.0, (width - pw - 8.0).max(8.0)),
                (anchor.y - ph - 8.0).max(TOPBAR_H + 8.0),
            )
        };
        orbital::draw_quota_popover(
            dl,
            atlas,
            icons,
            theme,
            agent,
            &rows,
            Rect::new(px, py, pw, ph),
        );
    }

    // Remote Control hover popover of a project header (stays open over the icon or itself).
    let remote_shown = match deferred_remote_popover {
        Some((root, name, icon)) => {
            let console_open = f.inp.remote_ui.console_open;
            let svc = view.remote_controls.iter().find(|v| v.root == root);
            let rows = remote_control::popover_rows(&name, svc, console_open);
            let (pw, ph) = remote_control::popover_size(&rows);
            let px = sidebar_w + 8.0;
            let py = (icon.y - 8.0).clamp(TOPBAR_H + 6.0, (height - ph - 6.0).max(TOPBAR_H + 6.0));
            let rect = Rect::new(px, py, pw, ph);
            remote_control::draw_popover(dl, atlas, theme, &mut hits, &rows, rect, mouse_pos);
            Some((root, rect))
        }
        None => None,
    };
    if remote_shown.is_none() {
        f.inp.remote_ui.console_open = false;
    }
    f.inp.remote_ui.popover = remote_shown;

    // Footer list of active Remote Control / Mirror sessions (opened by clicking the indicator).
    if let (true, Some(anchor)) = (f.inp.remote_ui.global_open, remote_global_anchor) {
        let rows = remote_control::global_rows(&view.remote_controls);
        let (pw, ph) = remote_control::global_size(&rows, view.mirror_clients);
        let rect = Rect::new(
            (anchor.x + anchor.w - pw).max(8.0),
            (anchor.y - ph - 8.0).max(TOPBAR_H + 8.0),
            pw,
            ph,
        );
        if remote_control::draw_global_popover(
            dl,
            atlas,
            theme,
            &mut hits,
            &rows,
            view.mirror_clients,
            rect,
            mouse_pos,
            f.inp.anim_time_secs,
            orbital::system_reduce_motion(),
        ) {
            f.needs_smooth_anim = true;
        }
    }

    // Hover File Preview Floating Popover (rendered cleanly over terminal panes!)
    let mut preview_popover_rect = None;
    if !settings_open {
        if let Some(hp) = hover_preview {
            preview_popover_rect = Some(draw_file_preview_popover(
                dl,
                &mut hits,
                hp.data,
                hp.anchor_rect,
                sidebar_w,
                width,
                height,
                mouse_pos,
                theme,
                atlas,
                icons,
            ));
        }
    }

    // Subtle Floating Feedback Toast (e.g. "Copied", "Copied path", "Revealed in Finder")
    if let Some(msg) = toast {
        draw_toast(dl, main_rect, msg, theme, atlas);
    }

    // 6. Tabbed Settings Modal Overlay
    if settings_open {
        draw_settings_modal(
            dl,
            &mut hits,
            config,
            settings_tab,
            capturing_shortcut,
            settings_scroll,
            notifications_bundled,
            theme,
            atlas,
            icons,
            width,
            height,
            mouse_pos,
        );
    }

    f.preview_popover_rect = preview_popover_rect;
    f.hits = hits;
}

#[allow(clippy::too_many_arguments)]
fn draw_file_preview_popover(
    dl: &mut DrawList,
    hits: &mut Vec<HitRegion>,
    data: &FilePreviewData,
    anchor: Rect,
    sidebar_w: f32,
    width: f32,
    height: f32,
    mouse_pos: (f32, f32),
    theme: &Theme,
    atlas: &mut GlyphAtlas,
    icons: &IconAtlas,
) -> Rect {
    let (mx, my) = mouse_pos;
    let min_x = sidebar_w + 10.0;
    let avail_w = (width - min_x - 12.0).max(260.0);
    let pop_w = 468.0f32.min(avail_w);

    let header_h = 46.0;
    let footer_h = 38.0;
    let line_h = 16.0;
    let code_pad_y = 8.0;
    let shown_lines = data.lines.len().clamp(1, 16);
    let extra_trunc = if data.truncated { 16.0 } else { 0.0 };
    let max_code_h = (height - TOPBAR_H - header_h - footer_h - 48.0).clamp(64.0, 276.0);
    let code_h = (shown_lines as f32 * line_h + code_pad_y * 2.0 + extra_trunc).min(max_code_h);
    let pop_h = header_h + code_h + footer_h;

    // Place above anchor if space permits; otherwise below anchor
    let pop_y = if anchor.y - pop_h - 8.0 >= TOPBAR_H + 6.0 {
        anchor.y - pop_h - 8.0
    } else {
        (anchor.y + anchor.h + 6.0).min((height - pop_h - 8.0).max(TOPBAR_H + 6.0))
    };
    let pop_x = anchor
        .x
        .clamp(min_x, (width - pop_w - 10.0).max(min_x))
        .round();
    let card = Rect::new(pop_x, pop_y.round(), pop_w, pop_h);

    // Subtle elevation shadow
    dl.rounded_rect(
        Rect::new(card.x - 2.0, card.y + 4.0, card.w + 4.0, card.h + 4.0),
        12.0,
        theme.card_shadow,
        Rgba::TRANSPARENT,
        0.0,
        None,
    );
    dl.rounded_rect(card, 10.0, theme.card_bg, theme.card_border, 1.0, None);
    hits.push(HitRegion {
        rect: card,
        target: HitTarget::PreviewCard,
    });

    // Header: Badge + File name + Meta summary (row 1), Short path (row 2)
    let row1_cy = card.y + 15.5;
    let row2_cy = card.y + 33.5;

    let badge_w = (atlas.measure_text(FontFace::UiTiny, &data.badge) + 12.0).clamp(28.0, 52.0);
    let badge_rect = Rect::new(card.x + 12.0, row1_cy - 8.5, badge_w, 17.0);
    let (badge_bg, badge_fg) = if data.is_dir {
        (theme.badge_dir_bg, theme.link_blue)
    } else if data.is_binary {
        (theme.badge_binary_bg, theme.badge_binary_fg)
    } else {
        (theme.badge_file_bg, theme.accent_orange)
    };
    dl.rounded_rect(
        badge_rect,
        4.5,
        badge_bg,
        badge_fg.with_alpha(0.35),
        1.0,
        Some(card),
    );
    dl.text_centered_in(
        atlas,
        badge_rect,
        &data.badge,
        FontFace::UiTiny,
        badge_fg,
        Some(badge_rect),
    );

    let meta_w = atlas.measure_text(FontFace::UiTiny, &data.meta_summary);
    dl.text_vcentered(
        atlas,
        card.x + card.w - meta_w - 12.0,
        row1_cy,
        &data.meta_summary,
        FontFace::UiTiny,
        theme.text_muted,
        Some(card),
    );

    let name_x = badge_rect.x + badge_rect.w + 8.0;
    let name_max_w = (card.x + card.w - meta_w - 22.0 - name_x).max(60.0);
    dl.text_vcentered_truncated(
        atlas,
        name_x,
        row1_cy,
        name_max_w,
        &data.file_name,
        FontFace::UiMedium,
        theme.text_primary,
        Some(card),
    );

    dl.text_vcentered_truncated(
        atlas,
        card.x + 12.0,
        row2_cy,
        card.w - 24.0,
        &data.short_path,
        FontFace::UiTiny,
        theme.text_muted,
        Some(card),
    );

    // Code / Directory Preview Area
    let code_rect = Rect::new(card.x + 1.0, card.y + header_h, card.w - 2.0, code_h);
    dl.rect(code_rect, theme.code_bg, Some(card));
    dl.rect(
        Rect::new(card.x + 1.0, code_rect.y, card.w - 2.0, 1.0),
        theme.code_divider,
        Some(card),
    );
    dl.rect(
        Rect::new(
            card.x + 1.0,
            code_rect.y + code_rect.h - 1.0,
            card.w - 2.0,
            1.0,
        ),
        theme.code_divider,
        Some(card),
    );

    let has_line_nums = data.lines.iter().any(|l| l.number.is_some());
    let gutter_w = if has_line_nums { 38.0 } else { 12.0 };
    if has_line_nums {
        dl.rect(
            Rect::new(
                code_rect.x + gutter_w - 4.0,
                code_rect.y + 1.0,
                1.0,
                code_rect.h - 2.0,
            ),
            theme.code_gutter_divider,
            Some(code_rect),
        );
    }

    let mut ly = code_rect.y + code_pad_y;
    for line in &data.lines {
        if ly + line_h > code_rect.y + code_rect.h - 2.0 {
            break;
        }
        let line_cy = ly + line_h * 0.5;
        if line.highlighted {
            dl.rect(
                Rect::new(code_rect.x, ly, code_rect.w, line_h),
                theme.accent_orange.with_alpha(0.14),
                Some(code_rect),
            );
            dl.rect(
                Rect::new(code_rect.x, ly, 2.5, line_h),
                theme.accent_orange,
                Some(code_rect),
            );
        }
        if let Some(num) = line.number {
            let num_s = num.to_string();
            let nw = atlas.measure_text(FontFace::UiTiny, &num_s);
            dl.text_vcentered(
                atlas,
                code_rect.x + gutter_w - 10.0 - nw,
                line_cy,
                &num_s,
                FontFace::UiTiny,
                if line.highlighted {
                    theme.accent_orange
                } else {
                    theme.text_dim
                },
                Some(code_rect),
            );
        }
        let text_color = if data.is_dir && line.text.ends_with('/') {
            theme.dir_entry_text
        } else if data.is_binary || line.number.is_none() && !data.is_dir {
            theme.text_secondary
        } else if line.highlighted {
            theme.text_primary
        } else {
            theme.text_primary.with_alpha(0.90)
        };
        dl.text_vcentered_truncated(
            atlas,
            code_rect.x + gutter_w + 4.0,
            line_cy,
            (code_rect.w - gutter_w - 14.0).max(40.0),
            &line.text,
            FontFace::UiSmall,
            text_color,
            Some(code_rect),
        );
        ly += line_h;
    }

    if data.truncated && ly + 12.0 <= code_rect.y + code_rect.h {
        dl.text_vcentered(
            atlas,
            code_rect.x + gutter_w + 4.0,
            ly + 6.0,
            "… more lines (click Copy or Finder to inspect full file)",
            FontFace::UiTiny,
            theme.text_dim,
            Some(code_rect),
        );
    }

    // Footer Action Bar: Copy | Copy path | Finder
    let footer_y = code_rect.y + code_rect.h;
    let footer_cy = footer_y + footer_h * 0.5;
    let btn_h = 25.0;
    let mut bx = card.x + 10.0;

    let mut actions: Vec<(IconId, &str, HitTarget)> = Vec::with_capacity(3);
    if !data.is_binary {
        actions.push((
            IconId::Copy,
            if data.is_dir { "Copy list" } else { "Copy" },
            HitTarget::PreviewCopyContent,
        ));
    }
    actions.push((IconId::PathLink, "Copy path", HitTarget::PreviewCopyPath));
    actions.push((IconId::Folder, "Finder", HitTarget::PreviewOpenFinder));

    for (icon_id, label, target) in actions {
        let lw = atlas.measure_text(FontFace::UiSmall, label);
        let bw = lw + 34.0;
        let btn = Rect::new(bx, (footer_cy - btn_h * 0.5).round(), bw, btn_h);
        let hover = btn.contains(mx, my);
        dl.rounded_rect(
            btn,
            6.5,
            if hover {
                theme.pill_active_bg
            } else {
                theme.pill_bg
            },
            if hover {
                theme.accent_orange.with_alpha(0.65)
            } else {
                theme.border
            },
            1.0,
            Some(card),
        );
        dl.icon_centered(
            icons,
            btn.x + 14.0,
            footer_cy,
            12.5,
            icon_id,
            if hover { 1.0 } else { 0.85 },
            Some(btn),
        );
        dl.text_vcentered(
            atlas,
            btn.x + 24.0,
            footer_cy,
            label,
            FontFace::UiSmall,
            if hover {
                theme.text_primary
            } else {
                theme.text_secondary
            },
            Some(btn),
        );
        hits.push(HitRegion { rect: btn, target });
        bx += bw + 8.0;
    }

    card
}

fn draw_toast(
    dl: &mut DrawList,
    main_rect: Rect,
    msg: &str,
    theme: &Theme,
    atlas: &mut GlyphAtlas,
) {
    let tw = atlas.measure_text(FontFace::UiSmall, msg);
    let pw = (tw + 32.0).clamp(84.0, 260.0);
    let ph = 28.0;
    let rect = Rect::new(
        (main_rect.x + main_rect.w - pw - 16.0).max(main_rect.x + 12.0),
        (main_rect.y + main_rect.h - ph - 16.0).max(main_rect.y + 12.0),
        pw,
        ph,
    );
    let cy = rect.y + rect.h * 0.5;
    // Soft diffused shadow + frosted Apple HUD capsule with specular top edge
    dl.rounded_rect(
        Rect::new(rect.x - 1.0, rect.y + 4.0, rect.w + 2.0, rect.h + 2.0),
        15.0,
        Rgba::new(0.0, 0.0, 0.0, 0.32),
        Rgba::TRANSPARENT,
        0.0,
        None,
    );
    dl.rounded_rect(
        rect,
        14.0,
        theme.overlay_item_bg.with_alpha(0.92),
        Rgba::new(1.0, 1.0, 1.0, 0.15),
        1.0,
        None,
    );
    dl.rect(
        Rect::new(rect.x + 12.0, rect.y + 0.5, (rect.w - 24.0).max(0.0), 1.0),
        Rgba::new(1.0, 1.0, 1.0, 0.18),
        Some(rect),
    );
    dl.text_vcentered(
        atlas,
        rect.x + 11.0,
        cy,
        "\u{f00c}",
        FontFace::UiTiny,
        theme.status_done,
        Some(rect),
    );
    dl.text_vcentered_truncated(
        atlas,
        rect.x + 24.0,
        cy,
        rect.w - 32.0,
        msg,
        FontFace::UiSmall,
        theme.text_primary,
        Some(rect),
    );
}
