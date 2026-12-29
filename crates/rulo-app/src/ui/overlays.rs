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
    let notification_auth = f.inp.notification_auth;
    // The changes panel and the Supervisor show it above themselves.
    let covered = f.inp.chrome.review.is_some() || f.inp.chrome.panel.is_some();
    let toast = f.inp.toast.filter(|_| !covered);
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
    let deferred_warp_popover = std::mem::take(&mut f.deferred_warp_popover);
    let remote_global_anchor = f.remote_global_anchor;
    let warp_prompts = f.inp.warp_prompts;

    // Draggable sidebar right border hitbox (on top of panes & sidebar!)
    hits.push(HitRegion {
        rect: sidebar_border_grab,
        target: HitTarget::SidebarResize,
    });

    // Deferred floating hover tooltips
    if let Some((tip_rect, line1, line2)) = deferred_tooltip {
        let theme = &popover_surface(dl, theme, tip_rect, SURFACE_RADIUS);
        dl.text_vcentered_truncated(
            atlas,
            tip_rect.x + 11.0,
            if line2.is_empty() {
                tip_rect.y + tip_rect.h * 0.5
            } else {
                tip_rect.y + 14.5
            },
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
        let mut rows = orbital::popover_rows(
            agent.display_name(),
            &quota,
            now_epoch,
            &orbital::local_reset_text,
        );
        let sessions = view.sessions.iter().filter(|s| s.agent == agent);
        let active = sessions.filter(|s| s.status == AgentStatus::Working);
        orbital::add_pace(&mut rows, &quota, active.count());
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
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        let mirrors = remote_control::mirror_rows(view, now.map_or(0, |d| d.as_secs()));
        let (pw, ph) = remote_control::global_size(&rows, &mirrors);
        let (px, py) = if f.inp.chrome.sidebar_expanded {
            ((anchor.x + anchor.w - pw).max(8.0), anchor.y - ph - 8.0)
        } else {
            (sidebar_w + 8.0, anchor.y + anchor.h - ph)
        };
        let rect = Rect::new(px, py.max(TOPBAR_H + 8.0), pw, ph);
        if remote_control::draw_global_popover(
            dl,
            atlas,
            theme,
            &mut hits,
            &rows,
            &mirrors,
            rect,
            mouse_pos,
            f.inp.anim_time_secs,
            f.inp.reduce_motion,
        ) {
            f.needs_smooth_anim = true;
        }
    }

    // Floating Warp Command Dock Palette (Fuzzy History Search / Smart Tab Completions)
    let mut warp_palette_rect = None;
    if !settings_open {
        if let Some(pop) = deferred_warp_popover {
            if let Some(palette) = warp_prompts
                .get(&pop.pane_id)
                .and_then(|p| p.palette.as_ref())
            {
                let rect = draw_warp_palette_popover(
                    dl,
                    &mut hits,
                    atlas,
                    icons,
                    theme,
                    &pop.pane_id,
                    pop.dock_rect,
                    palette,
                    width,
                    sidebar_w,
                    mouse_pos,
                );
                warp_palette_rect = Some((pop.pane_id, rect));
            }
        }
    }

    // Hover File Preview Floating Popover (rendered cleanly over terminal panes!)
    let mut preview_popover_rect = None;
    if !settings_open {
        if let Some(hp) = hover_preview {
            if let Some((data, scroll_offset)) = hp.card {
                preview_popover_rect = Some(draw_file_preview_popover(
                    dl,
                    &mut hits,
                    data,
                    scroll_offset,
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
    }

    // What happened meanwhile in the session the user came back to
    let focused = view.focused_pane_id().and_then(|id| view.session(id));
    if let Some(session) = focused.filter(|_| !covered && !settings_open) {
        hits.extend(super::briefing::draw_briefing(
            dl, atlas, icons, theme, session, main_rect, mouse_pos,
        ));
    }

    // Subtle Floating Feedback Toast (e.g. "Copied", "Copied path", "Revealed in Finder")
    if let Some(msg) = toast {
        draw_toast(dl, main_rect, msg, theme, atlas);
    }

    // 6. Tabbed Settings Modal Overlay
    if settings_open {
        let moves = draw_settings_modal(
            dl,
            &mut hits,
            config,
            settings_tab,
            capturing_shortcut,
            settings_scroll,
            notification_auth,
            theme,
            atlas,
            icons,
            width,
            height,
            mouse_pos,
            f.inp.anim_time_secs,
            f.inp.reduce_motion,
        );
        f.settings_move = moves;
        f.needs_smooth_anim |= moves;
    }

    f.preview_popover_rect = preview_popover_rect;
    f.warp_palette_rect = warp_palette_rect;
    f.hits = hits;
}

#[allow(clippy::too_many_arguments)]
fn draw_file_preview_popover(
    dl: &mut DrawList,
    hits: &mut Vec<HitRegion>,
    data: &FilePreviewData,
    scroll_offset: usize,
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
    let is_light = crate::syntax::is_light_surface(theme.terminal_bg);
    let min_x = sidebar_w + 10.0;
    let avail_w = (width - min_x - 12.0).max(280.0);
    let pop_w = match &data.body {
        PreviewBody::Image { .. } | PreviewBody::Pdf { .. } => 480.0f32.min(avail_w),
        PreviewBody::Directory { .. } => 500.0f32.min(avail_w),
        PreviewBody::Code { .. } => 560.0f32.min(avail_w),
        PreviewBody::Message { .. } => 440.0f32.min(avail_w),
    };

    let header_h = 56.0;
    let footer_h = 44.0;
    let max_body_h = (height - TOPBAR_H - header_h - footer_h - 44.0).clamp(96.0, 324.0);

    let (body_h, badge_accent) = match &data.body {
        PreviewBody::Code { lang, lines } => {
            let line_h = 17.5;
            let pad_y = 10.0;
            let total = lines.len();
            let max_scroll = total.saturating_sub(PREVIEW_VISIBLE_LINES);
            let scroll = scroll_offset.min(max_scroll);
            let shown = (total.saturating_sub(scroll)).clamp(1, PREVIEW_VISIBLE_LINES);
            let extra = if scroll + shown < total || data.truncated {
                18.0
            } else {
                0.0
            };
            let h = (shown as f32 * line_h + pad_y * 2.0 + extra).min(max_body_h);
            (h, lang.accent(theme.accent_orange))
        }
        PreviewBody::Directory {
            entries, bundle, ..
        } => {
            let row_h = 25.0;
            let pad_y = 8.0;
            let bundle_h = if bundle.is_some() { 58.0 } else { 0.0 };
            let total = entries.len();
            let shown = total.clamp(1, PREVIEW_DIR_VISIBLE_ROWS);
            let extra = if total > PREVIEW_DIR_VISIBLE_ROWS || data.truncated {
                18.0
            } else {
                0.0
            };
            let h = (bundle_h + shown as f32 * row_h + pad_y * 2.0 + extra).min(max_body_h);
            let accent = if bundle.is_some() {
                Rgba::new(0.68, 0.56, 0.98, 1.0)
            } else {
                theme.link_blue
            };
            (h, accent)
        }
        PreviewBody::Image { image, .. } => {
            let stage_pad = 24.0;
            let inner_w = (pop_w - stage_pad * 2.0).max(120.0);
            let aspect = image.height.max(1) as f32 / image.width.max(1) as f32;
            let natural_h = (inner_w * aspect).clamp(136.0, 268.0);
            let h = (natural_h + stage_pad * 2.0).min(max_body_h);
            (h, Rgba::new(0.24, 0.80, 0.62, 1.0))
        }
        PreviewBody::Pdf { image, .. } => {
            let stage_pad = 20.0;
            let inner_w = (pop_w - stage_pad * 2.0).max(120.0);
            let aspect = image.height.max(1) as f32 / image.width.max(1) as f32;
            let natural_h = (inner_w * aspect).clamp(180.0, 290.0);
            let h = (natural_h + stage_pad * 2.0).min(max_body_h);
            (h, Rgba::new(0.92, 0.36, 0.36, 1.0))
        }
        PreviewBody::Message { .. } => (68.0, theme.badge_binary_fg),
    };

    let pop_h = header_h + body_h + footer_h;

    // Place above anchor if space permits; otherwise below anchor.
    let pop_y = if anchor.y - pop_h - 10.0 >= TOPBAR_H + 6.0 {
        anchor.y - pop_h - 10.0
    } else {
        (anchor.y + anchor.h + 8.0).min((height - pop_h - 8.0).max(TOPBAR_H + 6.0))
    };
    let pop_x = anchor
        .x
        .clamp(min_x, (width - pop_w - 10.0).max(min_x))
        .round();
    let card = Rect::new(pop_x, pop_y.round(), pop_w, pop_h);

    let theme = &popover_surface(dl, theme, card, SHEET_RADIUS);
    hits.push(HitRegion {
        rect: card,
        target: HitTarget::PreviewCard,
    });

    // === Header: Squircle Type Badge + Filename + Line Pill + Meta + Breadcrumb Path ===
    let badge_size = 30.0;
    let badge_rect = Rect::new(
        card.x + 14.0,
        card.y + (header_h - badge_size) * 0.5,
        badge_size.max((atlas.measure_text(FontFace::UiTiny, &data.badge) + 12.0).min(46.0)),
        badge_size,
    );
    dl.rounded_rect(
        badge_rect,
        8.0,
        badge_accent.with_alpha(if is_light { 0.14 } else { 0.16 }),
        badge_accent.with_alpha(if is_light { 0.34 } else { 0.38 }),
        1.0,
        Some(card),
    );
    dl.text_centered_in(
        atlas,
        badge_rect,
        &data.badge,
        FontFace::UiTiny,
        badge_accent,
        Some(badge_rect),
    );

    let text_x = badge_rect.x + badge_rect.w + 11.0;
    let row1_cy = card.y + 20.0;
    let row2_cy = card.y + 39.0;

    let meta_w = atlas.measure_text(FontFace::UiTiny, &data.meta_summary);
    dl.text_vcentered(
        atlas,
        card.x + card.w - meta_w - 14.0,
        row1_cy,
        &data.meta_summary,
        FontFace::UiTiny,
        theme.text_muted,
        Some(card),
    );

    let line_pill_space = data
        .line_badge
        .as_deref()
        .map(|lb| atlas.measure_text(FontFace::UiTiny, lb) + 18.0)
        .unwrap_or(0.0);
    let name_max_w = (card.x + card.w - meta_w - 24.0 - line_pill_space - text_x).max(60.0);
    let name_w = atlas
        .measure_text(FontFace::UiMedium, &data.file_name)
        .min(name_max_w);
    dl.text_vcentered_truncated(
        atlas,
        text_x,
        row1_cy,
        name_max_w,
        &data.file_name,
        FontFace::UiMedium,
        theme.text_primary,
        Some(card),
    );

    if let Some(ref lb) = data.line_badge {
        let lw = atlas.measure_text(FontFace::UiTiny, lb) + 12.0;
        let pill = Rect::new(text_x + name_w + 8.0, row1_cy - 8.5, lw, 17.0);
        dl.rounded_rect(
            pill,
            5.0,
            theme.accent_orange.with_alpha(0.16),
            theme.accent_orange.with_alpha(0.40),
            1.0,
            Some(card),
        );
        dl.text_centered_in(
            atlas,
            pill,
            lb,
            FontFace::UiTiny,
            theme.accent_orange,
            Some(pill),
        );
    }

    dl.text_vcentered_truncated(
        atlas,
        text_x,
        row2_cy,
        (card.x + card.w - text_x - 14.0).max(60.0),
        &data.short_path,
        FontFace::UiTiny,
        theme.text_muted,
        Some(card),
    );

    // === Body Surface ===
    let body_rect = Rect::new(card.x + 1.0, card.y + header_h, card.w - 2.0, body_h);
    dl.rect(body_rect, theme.code_bg, Some(card));
    dl.rect(
        Rect::new(card.x + 1.0, body_rect.y, card.w - 2.0, 1.0),
        theme.code_divider,
        Some(card),
    );
    dl.rect(
        Rect::new(
            card.x + 1.0,
            body_rect.y + body_rect.h - 1.0,
            card.w - 2.0,
            1.0,
        ),
        theme.code_divider,
        Some(card),
    );

    match &data.body {
        PreviewBody::Code { lines, .. } => {
            draw_preview_code_body(
                dl,
                atlas,
                theme,
                body_rect,
                lines,
                scroll_offset,
                data.truncated,
                is_light,
            );
        }
        PreviewBody::Directory {
            entries, bundle, ..
        } => {
            draw_preview_directory_body(
                dl,
                atlas,
                icons,
                theme,
                body_rect,
                entries,
                bundle.as_ref(),
                scroll_offset,
                data.truncated,
                is_light,
            );
        }
        PreviewBody::Image { image, has_alpha } => {
            draw_preview_image_body(
                dl, atlas, theme, body_rect, image, *has_alpha, None, is_light,
            );
        }
        PreviewBody::Pdf { image, page_count } => {
            let label = if *page_count <= 1 {
                rulo_core::tr("Page 1", "Página 1").to_string()
            } else if rulo_core::is_es() {
                format!("Página 1 de {page_count}")
            } else {
                format!("Page 1 of {page_count}")
            };
            draw_preview_image_body(
                dl,
                atlas,
                theme,
                body_rect,
                image,
                false,
                Some(&label),
                is_light,
            );
        }
        PreviewBody::Message { text } => {
            dl.text_vcentered_truncated(
                atlas,
                body_rect.x + 16.0,
                body_rect.y + body_rect.h * 0.5,
                (body_rect.w - 32.0).max(60.0),
                text,
                FontFace::UiSmall,
                theme.text_secondary,
                Some(body_rect),
            );
        }
    }

    // === Footer Action Bar ===
    let footer_y = body_rect.y + body_rect.h;
    let footer_cy = footer_y + footer_h * 0.5;
    let btn_h = 26.0;
    let mut bx = card.x + 12.0;

    let mut actions: Vec<(IconId, &str, HitTarget, bool)> = Vec::with_capacity(4);
    let primary_label = match data.open_action {
        PathOpenAction::Open => rulo_core::tr("Open", "Abrir"),
        PathOpenAction::Reveal => rulo_core::tr("Reveal", "Mostrar"),
    };
    let primary_icon = match data.open_action {
        PathOpenAction::Open => IconId::OpenExternal,
        PathOpenAction::Reveal => IconId::Folder,
    };
    actions.push((
        primary_icon,
        primary_label,
        HitTarget::PreviewOpenFile,
        true,
    ));
    if !data.is_binary {
        actions.push((
            IconId::Copy,
            if data.is_dir {
                rulo_core::tr("Copy list", "Copiar lista")
            } else {
                rulo_core::tr("Copy", "Copiar")
            },
            HitTarget::PreviewCopyContent,
            false,
        ));
    }
    actions.push((
        IconId::PathLink,
        rulo_core::tr("Copy path", "Copiar ruta"),
        HitTarget::PreviewCopyPath,
        false,
    ));
    if data.open_action != PathOpenAction::Reveal {
        actions.push((
            IconId::Folder,
            "Finder",
            HitTarget::PreviewOpenFinder,
            false,
        ));
    }

    for (icon_id, label, target, is_primary) in actions {
        let lw = atlas.measure_text(FontFace::UiSmall, label);
        let bw = lw + 30.0;
        let btn = Rect::new(bx, (footer_cy - btn_h * 0.5).round(), bw, btn_h);
        let hover = btn.contains(mx, my);
        let (fill, border, fg) = if is_primary {
            (
                badge_accent.with_alpha(if hover { 0.26 } else { 0.16 }),
                badge_accent.with_alpha(if hover { 0.72 } else { 0.42 }),
                if hover {
                    theme.text_primary
                } else {
                    badge_accent.mix(theme.text_primary, 0.35)
                },
            )
        } else if hover {
            (
                theme.pill_active_bg,
                if is_light {
                    Rgba::new(0.0, 0.0, 0.0, 0.18)
                } else {
                    Rgba::new(1.0, 1.0, 1.0, 0.18)
                },
                theme.text_primary,
            )
        } else {
            (
                theme.pill_bg.with_alpha(0.85),
                theme.border.with_alpha(0.75),
                theme.text_secondary,
            )
        };
        dl.rounded_rect(btn, 7.0, fill, border, 1.0, Some(card));
        dl.icon_centered(
            icons,
            btn.x + 13.0,
            footer_cy,
            12.0,
            icon_id,
            if hover || is_primary { 0.98 } else { 0.78 },
            Some(btn),
        );
        dl.text_vcentered(
            atlas,
            btn.x + 23.0,
            footer_cy,
            label,
            FontFace::UiSmall,
            fg,
            Some(btn),
        );
        hits.push(HitRegion { rect: btn, target });
        bx += bw + 7.0;
    }

    // Subtle keycap badge on the right (`⌘ Click` / `Ctrl+Click`).
    let shortcut_hint = if cfg!(target_os = "macos") {
        rulo_core::tr("⌘ Click", "⌘ Clic")
    } else {
        rulo_core::tr("Ctrl+Click", "Ctrl+Clic")
    };
    let hint_w = atlas.measure_text(FontFace::UiTiny, shortcut_hint) + 12.0;
    let hint_x = card.x + card.w - hint_w - 12.0;
    if hint_x >= bx + 8.0 {
        let cap = Rect::new(hint_x, (footer_cy - 9.5).round(), hint_w, 19.0);
        dl.rounded_rect(
            cap,
            5.0,
            theme.pill_bg.with_alpha(0.55),
            theme.border.with_alpha(0.55),
            1.0,
            Some(card),
        );
        dl.text_centered_in(
            atlas,
            cap,
            shortcut_hint,
            FontFace::UiTiny,
            theme.text_dim,
            Some(cap),
        );
    }

    card
}

#[allow(clippy::too_many_arguments)]
fn draw_preview_code_body(
    dl: &mut DrawList,
    atlas: &mut GlyphAtlas,
    theme: &Theme,
    code_rect: Rect,
    lines: &[crate::path_preview::FilePreviewLine],
    scroll_offset: usize,
    truncated: bool,
    is_light: bool,
) {
    let line_h = 17.5;
    let pad_y = 10.0;
    let total = lines.len();
    let max_scroll = total.saturating_sub(PREVIEW_VISIBLE_LINES);
    let scroll = scroll_offset.min(max_scroll);
    let visible = &lines[scroll..(scroll + PREVIEW_VISIBLE_LINES).min(total)];
    let has_more_below = scroll + visible.len() < total || truncated;

    let has_line_nums = lines.iter().any(|l| l.number.is_some());
    let gutter_w = if has_line_nums { 44.0 } else { 14.0 };
    if has_line_nums {
        // Slightly recessed line-number gutter surface.
        dl.rect(
            Rect::new(
                code_rect.x,
                code_rect.y + 1.0,
                gutter_w - 2.0,
                code_rect.h - 2.0,
            ),
            if is_light {
                Rgba::new(0.0, 0.0, 0.0, 0.035)
            } else {
                Rgba::new(0.0, 0.0, 0.0, 0.18)
            },
            Some(code_rect),
        );
        dl.rect(
            Rect::new(
                code_rect.x + gutter_w - 2.0,
                code_rect.y + 1.0,
                1.0,
                code_rect.h - 2.0,
            ),
            theme.code_gutter_divider,
            Some(code_rect),
        );
    }

    let text_left = code_rect.x + gutter_w + 8.0;
    let text_max_x = code_rect.x + code_rect.w - if max_scroll > 0 { 16.0 } else { 12.0 };
    let mut ly = code_rect.y + pad_y;

    for line in visible {
        if ly + line_h > code_rect.y + code_rect.h - 2.0 {
            break;
        }
        let line_cy = ly + line_h * 0.5;
        if line.highlighted {
            dl.rect(
                Rect::new(code_rect.x, ly, code_rect.w, line_h),
                theme
                    .accent_orange
                    .with_alpha(if is_light { 0.12 } else { 0.14 }),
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

        if line.tokens.is_empty() {
            dl.text_vcentered_truncated(
                atlas,
                text_left,
                line_cy,
                (text_max_x - text_left).max(40.0),
                &line.text,
                FontFace::TermRegular,
                theme.text_secondary,
                Some(code_rect),
            );
        } else {
            let mut pen_x = text_left;
            let ellipsis_w = atlas.measure_text(FontFace::TermRegular, "…");
            let limit_x = (text_max_x - ellipsis_w).max(text_left + 16.0);
            for tok in &line.tokens {
                let (color, face) = crate::syntax::token_style(tok.kind, theme);
                let (next_x, clipped) = dl.text_vcentered_advance(
                    atlas,
                    pen_x,
                    line_cy,
                    limit_x,
                    &tok.text,
                    face,
                    color,
                    Some(code_rect),
                );
                pen_x = next_x;
                if clipped {
                    dl.text_vcentered(
                        atlas,
                        pen_x,
                        line_cy,
                        "…",
                        FontFace::TermRegular,
                        theme.text_dim,
                        Some(code_rect),
                    );
                    break;
                }
            }
        }
        ly += line_h;
    }

    if has_more_below && ly + 12.0 <= code_rect.y + code_rect.h {
        let hint = if max_scroll > 0 {
            if rulo_core::is_es() {
                format!(
                    "Desplaza para explorar ({}–{} de {})",
                    scroll + 1,
                    scroll + visible.len(),
                    total
                )
            } else {
                format!(
                    "Scroll to browse ({}–{} of {})",
                    scroll + 1,
                    scroll + visible.len(),
                    total
                )
            }
        } else {
            rulo_core::tr(
                "… more lines (click Open or Copy to inspect full file)",
                "… más líneas (clic en Abrir o Copiar para inspeccionar todo)",
            )
            .to_string()
        };
        dl.text_vcentered(
            atlas,
            text_left,
            ly + 7.0,
            &hint,
            FontFace::UiTiny,
            theme.text_dim,
            Some(code_rect),
        );
    }

    draw_preview_scrollbar(
        dl,
        theme,
        code_rect,
        scroll,
        max_scroll,
        PREVIEW_VISIBLE_LINES,
        total,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_preview_directory_body(
    dl: &mut DrawList,
    atlas: &mut GlyphAtlas,
    icons: &IconAtlas,
    theme: &Theme,
    body_rect: Rect,
    entries: &[crate::path_preview::DirEntryPreview],
    bundle: Option<&crate::preview_media::AppBundleMeta>,
    scroll_offset: usize,
    truncated: bool,
    is_light: bool,
) {
    let mut list_top = body_rect.y + 1.0;

    // Optional macOS `.app` bundle showcase header (real app icon + version + bundle ID).
    if let Some(meta) = bundle {
        let banner_h = 56.0;
        let banner = Rect::new(body_rect.x, list_top, body_rect.w, banner_h);
        dl.rect(
            banner,
            if is_light {
                Rgba::new(0.45, 0.35, 0.85, 0.06)
            } else {
                Rgba::new(0.55, 0.45, 0.95, 0.08)
            },
            Some(body_rect),
        );
        let mut info_x = banner.x + 14.0;
        if meta.icon.is_some() {
            let icon_r = Rect::new(banner.x + 14.0, banner.y + 8.0, 40.0, 40.0);
            dl.preview_image(icon_r, 1.0, Some(banner));
            info_x = icon_r.x + icon_r.w + 12.0;
        }
        let kind_label = rulo_core::tr("macOS Application", "Aplicación de macOS");
        let kw = atlas.measure_text(FontFace::UiTiny, kind_label);
        dl.text_vcentered(
            atlas,
            banner.x + banner.w - kw - 14.0,
            banner.y + 20.0,
            kind_label,
            FontFace::UiTiny,
            Rgba::new(0.70, 0.60, 0.98, 1.0),
            Some(banner),
        );
        let title_line = match meta.version.as_deref() {
            Some(v) => {
                if rulo_core::is_es() {
                    format!("Versión {v}")
                } else {
                    format!("Version {v}")
                }
            }
            None => rulo_core::tr("Application Bundle", "Paquete de aplicación").to_string(),
        };
        dl.text_vcentered_truncated(
            atlas,
            info_x,
            banner.y + 20.0,
            (banner.x + banner.w - kw - 26.0 - info_x).max(60.0),
            &title_line,
            FontFace::UiSmall,
            theme.text_primary,
            Some(banner),
        );
        if let Some(ref bid) = meta.bundle_id {
            dl.text_vcentered_truncated(
                atlas,
                info_x,
                banner.y + 38.0,
                (banner.x + banner.w - info_x - 14.0).max(60.0),
                bid,
                FontFace::UiTiny,
                theme.text_muted,
                Some(banner),
            );
        }
        dl.rect(
            Rect::new(banner.x, banner.y + banner_h - 1.0, banner.w, 1.0),
            theme.code_divider,
            Some(body_rect),
        );
        list_top += banner_h;
    }

    let list_rect = Rect::new(
        body_rect.x,
        list_top,
        body_rect.w,
        (body_rect.y + body_rect.h - list_top).max(20.0),
    );
    let row_h = 25.0;
    let pad_y = 6.0;
    let total = entries.len();
    let max_scroll = total.saturating_sub(PREVIEW_DIR_VISIBLE_ROWS);
    let scroll = scroll_offset.min(max_scroll);

    if entries.is_empty() {
        dl.text_vcentered(
            atlas,
            list_rect.x + 16.0,
            list_rect.y + list_rect.h * 0.5,
            rulo_core::tr("(empty folder)", "(carpeta vacía)"),
            FontFace::UiSmall,
            theme.text_dim,
            Some(list_rect),
        );
        return;
    }

    let visible = &entries[scroll..(scroll + PREVIEW_DIR_VISIBLE_ROWS).min(total)];
    let right_pad = if max_scroll > 0 { 16.0 } else { 14.0 };
    let mut ry = list_rect.y + pad_y;

    for (idx, entry) in visible.iter().enumerate() {
        if ry + row_h > list_rect.y + list_rect.h - 2.0 {
            break;
        }
        let row_cy = ry + row_h * 0.5;
        if idx % 2 == 1 {
            dl.rect(
                Rect::new(list_rect.x + 6.0, ry, list_rect.w - 12.0, row_h),
                if is_light {
                    Rgba::new(0.0, 0.0, 0.0, 0.028)
                } else {
                    Rgba::new(1.0, 1.0, 1.0, 0.025)
                },
                Some(list_rect),
            );
        }

        let icon_x = list_rect.x + 18.0;
        let name_x = list_rect.x + 34.0;
        let kind_color = dir_entry_accent(entry.kind, theme);
        if entry.is_dir {
            dl.icon_centered(
                icons,
                icon_x,
                row_cy,
                12.5,
                IconId::Folder,
                0.90,
                Some(list_rect),
            );
        } else {
            dl.circle(icon_x, row_cy, 3.2, kind_color, Some(list_rect));
        }

        let detail_w = atlas.measure_text(FontFace::UiTiny, &entry.detail);
        let detail_x = list_rect.x + list_rect.w - right_pad - detail_w;
        if !entry.detail.is_empty() {
            dl.text_vcentered(
                atlas,
                detail_x,
                row_cy,
                &entry.detail,
                FontFace::UiTiny,
                theme.text_dim,
                Some(list_rect),
            );
        }

        // Subtle extension micro-pill for files before the size column.
        let mut tag_space = 0.0;
        if !entry.is_dir && !entry.ext_tag.is_empty() {
            let tw = atlas.measure_text(FontFace::UiTiny, &entry.ext_tag) + 10.0;
            let tag_x = detail_x - tw - 10.0;
            if tag_x > name_x + 90.0 {
                let pill = Rect::new(tag_x, row_cy - 7.5, tw, 15.0);
                dl.rounded_rect(
                    pill,
                    4.0,
                    kind_color.with_alpha(0.12),
                    kind_color.with_alpha(0.28),
                    1.0,
                    Some(list_rect),
                );
                dl.text_centered_in(
                    atlas,
                    pill,
                    &entry.ext_tag,
                    FontFace::UiTiny,
                    kind_color,
                    Some(pill),
                );
                tag_space = tw + 16.0;
            }
        }

        let name_max_w = (detail_x - tag_space - 12.0 - name_x).max(60.0);
        dl.text_vcentered_truncated(
            atlas,
            name_x,
            row_cy,
            name_max_w,
            &entry.name,
            FontFace::UiSmall,
            if entry.is_dir {
                theme.dir_entry_text
            } else {
                theme.text_primary.with_alpha(0.94)
            },
            Some(list_rect),
        );
        ry += row_h;
    }

    if (max_scroll > 0 || truncated) && ry + 12.0 <= list_rect.y + list_rect.h {
        let hint = if max_scroll > 0 {
            if rulo_core::is_es() {
                format!(
                    "Desplaza para explorar ({}–{} de {})",
                    scroll + 1,
                    scroll + visible.len(),
                    total
                )
            } else {
                format!(
                    "Scroll to browse ({}–{} of {})",
                    scroll + 1,
                    scroll + visible.len(),
                    total
                )
            }
        } else {
            rulo_core::tr(
                "… more items (open in Finder to view all)",
                "… más elementos (abre en Finder para ver todos)",
            )
            .to_string()
        };
        dl.text_vcentered(
            atlas,
            list_rect.x + 16.0,
            ry + 7.0,
            &hint,
            FontFace::UiTiny,
            theme.text_dim,
            Some(list_rect),
        );
    }

    draw_preview_scrollbar(
        dl,
        theme,
        list_rect,
        scroll,
        max_scroll,
        PREVIEW_DIR_VISIBLE_ROWS,
        total,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_preview_image_body(
    dl: &mut DrawList,
    atlas: &mut GlyphAtlas,
    _theme: &Theme,
    body_rect: Rect,
    image: &crate::preview_media::PreviewImageData,
    has_alpha: bool,
    badge_label: Option<&str>,
    is_light: bool,
) {
    let pad = 16.0;
    let avail_w = (body_rect.w - pad * 2.0).max(40.0);
    let avail_h = (body_rect.h - pad * 2.0).max(40.0);
    let iw = image.width.max(1) as f32;
    let ih = image.height.max(1) as f32;
    let scale = (avail_w / iw).min(avail_h / ih).min(1.0).max(
        // Allow crisp upscaling of small icons/thumbnails up to 160px on longest side
        if iw.max(ih) < 160.0 {
            (160.0 / iw.max(ih)).min(avail_w / iw).min(avail_h / ih)
        } else {
            0.0
        },
    );
    let draw_w = (iw * scale).round().max(16.0);
    let draw_h = (ih * scale).round().max(16.0);
    let img_rect = Rect::new(
        (body_rect.x + (body_rect.w - draw_w) * 0.5).round(),
        (body_rect.y + (body_rect.h - draw_h) * 0.5).round(),
        draw_w,
        draw_h,
    );

    // Subtle elevation shadow under the image / PDF sheet.
    dl.rounded_rect(
        Rect::new(
            img_rect.x - 2.0,
            img_rect.y + 4.0,
            img_rect.w + 4.0,
            img_rect.h + 4.0,
        ),
        7.0,
        Rgba::new(0.0, 0.0, 0.0, if is_light { 0.16 } else { 0.36 }),
        Rgba::TRANSPARENT,
        0.0,
        Some(body_rect),
    );

    // Checkerboard matte behind transparent images (PNG/SVG/WebP with alpha).
    if has_alpha {
        dl.rect(
            img_rect,
            if is_light {
                Rgba::new(0.92, 0.92, 0.94, 1.0)
            } else {
                Rgba::new(0.14, 0.15, 0.18, 1.0)
            },
            Some(img_rect),
        );
        let tile = 10.0f32;
        let alt_col = if is_light {
            Rgba::new(0.84, 0.85, 0.88, 1.0)
        } else {
            Rgba::new(0.20, 0.21, 0.26, 1.0)
        };
        let cols = (img_rect.w / tile).ceil() as usize;
        let rows = (img_rect.h / tile).ceil() as usize;
        for r in 0..rows {
            for c in 0..cols {
                if (r + c) % 2 == 1 {
                    dl.rect(
                        Rect::new(
                            img_rect.x + c as f32 * tile,
                            img_rect.y + r as f32 * tile,
                            tile,
                            tile,
                        ),
                        alt_col,
                        Some(img_rect),
                    );
                }
            }
        }
    }

    dl.preview_image(img_rect, 1.0, Some(body_rect));

    // Crisp hairline frame around the preview image / PDF paper sheet.
    dl.rounded_rect(
        img_rect,
        2.0,
        Rgba::TRANSPARENT,
        if is_light {
            Rgba::new(0.0, 0.0, 0.0, 0.14)
        } else {
            Rgba::new(1.0, 1.0, 1.0, 0.14)
        },
        1.0,
        Some(body_rect),
    );

    // Floating corner pill (page count for PDF or pixel dimensions for images).
    let dim_text;
    let label = match badge_label {
        Some(lbl) => lbl,
        None => {
            dim_text = format!("{} × {}", image.orig_width, image.orig_height);
            &dim_text
        }
    };
    let lw = atlas.measure_text(FontFace::UiTiny, label) + 14.0;
    let pill = Rect::new(
        body_rect.x + body_rect.w - lw - 10.0,
        body_rect.y + body_rect.h - 26.0,
        lw,
        18.0,
    );
    dl.rounded_rect(
        pill,
        9.0,
        Rgba::new(0.06, 0.07, 0.09, 0.78),
        Rgba::new(1.0, 1.0, 1.0, 0.14),
        1.0,
        Some(body_rect),
    );
    dl.text_centered_in(
        atlas,
        pill,
        label,
        FontFace::UiTiny,
        Rgba::new(0.92, 0.93, 0.96, 1.0),
        Some(pill),
    );
}

pub(super) fn draw_preview_scrollbar(
    dl: &mut DrawList,
    theme: &Theme,
    rect: Rect,
    scroll: usize,
    max_scroll: usize,
    visible: usize,
    total: usize,
) {
    if max_scroll == 0 || total == 0 {
        return;
    }
    let track_y = rect.y + 6.0;
    let track_h = (rect.h - 12.0).max(16.0);
    let frac = (visible as f32 / total as f32).clamp(0.12, 1.0);
    let thumb_h = (track_h * frac).max(20.0);
    let pos_frac = scroll as f32 / max_scroll as f32;
    let thumb_y = track_y + (track_h - thumb_h) * pos_frac;
    dl.rounded_rect(
        Rect::new(rect.x + rect.w - 6.0, thumb_y, 3.0, thumb_h),
        1.5,
        theme.text_dim.with_alpha(0.55),
        Rgba::TRANSPARENT,
        0.0,
        Some(rect),
    );
}

fn dir_entry_accent(kind: DirEntryKind, theme: &Theme) -> Rgba {
    match kind {
        DirEntryKind::Dir => theme.link_blue,
        DirEntryKind::Code => Rgba::new(0.93, 0.56, 0.34, 1.0),
        DirEntryKind::Image => Rgba::new(0.28, 0.80, 0.62, 1.0),
        DirEntryKind::Pdf => Rgba::new(0.92, 0.38, 0.40, 1.0),
        DirEntryKind::Doc => Rgba::new(0.66, 0.56, 0.96, 1.0),
        DirEntryKind::Config => Rgba::new(0.94, 0.74, 0.36, 1.0),
        DirEntryKind::Archive => Rgba::new(0.84, 0.54, 0.46, 1.0),
        DirEntryKind::Binary => theme.badge_binary_fg,
        DirEntryKind::Other => theme.text_dim,
    }
}

pub(super) fn draw_toast(
    dl: &mut DrawList,
    main_rect: Rect,
    msg: &str,
    theme: &Theme,
    atlas: &mut GlyphAtlas,
) {
    let tw = atlas.measure_text(FontFace::UiSmall, msg);
    let check = "\u{f00c}";
    let text_x = 12.0 + atlas.measure_text(FontFace::UiTiny, check) + 6.0;
    let pw = (text_x + tw + 14.0).min(280.0);
    let ph = 28.0;
    let rect = Rect::new(
        (main_rect.x + main_rect.w - pw - 16.0).max(main_rect.x + 12.0),
        (main_rect.y + main_rect.h - ph - 16.0).max(main_rect.y + 12.0),
        pw,
        ph,
    );
    let cy = rect.y + rect.h * 0.5;
    let theme = &popover_surface(dl, theme, rect, SURFACE_RADIUS);
    dl.text_vcentered(
        atlas,
        rect.x + 12.0,
        cy,
        check,
        FontFace::UiTiny,
        theme.status_done,
        Some(rect),
    );
    dl.text_vcentered_truncated(
        atlas,
        rect.x + text_x,
        cy,
        rect.w - text_x - 12.0,
        msg,
        FontFace::UiSmall,
        theme.text_primary,
        Some(rect),
    );
}
