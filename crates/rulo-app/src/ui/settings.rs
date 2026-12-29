use super::*;
use crate::icons::LineIcon;

pub(super) fn glass_available() -> bool {
    #[cfg(all(target_os = "macos", not(feature = "wgpu-backend")))]
    {
        objc2::runtime::AnyClass::get(c"NSGlassEffectView").is_some()
    }
    #[cfg(any(not(target_os = "macos"), feature = "wgpu-backend"))]
    {
        false
    }
}

const MODE_ROWS_H: f32 = 5.0 * 36.0 + 32.0;

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_settings_modal(
    dl: &mut DrawList,
    hits: &mut Vec<HitRegion>,
    config: &AppConfig,
    tab: SettingsTab,
    capturing_shortcut: Option<&str>,
    settings_scroll: f32,
    notification_auth: rulo_notify::NotificationAuthStatus,
    theme: &Theme,
    atlas: &mut GlyphAtlas,
    icons: &IconAtlas,
    width: f32,
    height: f32,
    mouse_pos: (f32, f32),
    anim_time_secs: f32,
    reduce_motion: bool,
) -> bool {
    let mut moves = false;
    let (mx, my) = mouse_pos;
    let full = Rect::new(0.0, 0.0, width, height);
    // The scrim darkens the window, not whatever floating element was drawn before.
    dl.end_panel();
    dl.rect(full, theme.modal_scrim, None);
    hits.push(HitRegion {
        rect: full,
        target: HitTarget::SettingsBackdrop,
    });

    let card_w = 556.0f32.min(width - 40.0);
    let card_h = 544.0f32.min(height - 44.0);
    let card_x = ((width - card_w) * 0.5).round();
    let card_y = ((height - card_h) * 0.5).round();
    let card = Rect::new(card_x, card_y, card_w, card_h);

    let theme = &popover_surface(dl, theme, card, SHEET_RADIUS);
    hits.push(HitRegion {
        rect: card,
        target: HitTarget::SettingsCard,
    });

    // Header (optically centered at card.y + 23)
    let header_cy = card.y + 23.0;
    dl.icon_tinted(
        icons,
        card.x + 27.0,
        header_cy,
        17.0,
        IconId::Line(LineIcon::Gear),
        theme.accent_orange,
        Some(card),
    );
    dl.text_vcentered(
        atlas,
        card.x + 39.0,
        header_cy,
        "Settings",
        FontFace::UiMedium,
        theme.text_primary,
        Some(card),
    );
    let title_w = atlas.measure_text(FontFace::UiMedium, "Settings");
    dl.text_vcentered(
        atlas,
        card.x + 47.0 + title_w,
        header_cy,
        concat!("RULO ", env!("CARGO_PKG_VERSION")),
        FontFace::UiTiny,
        theme.text_muted,
        Some(card),
    );
    let close_rect = Rect::new(card.x + card.w - 38.0, header_cy - 12.0, 24.0, 24.0);
    if close_rect.contains(mx, my) {
        dl.rounded_rect(
            close_rect,
            6.0,
            theme.pill_hover_bg,
            Rgba::TRANSPARENT,
            0.0,
            None,
        );
    }
    dl.icon_tinted(
        icons,
        close_rect.x + 12.0,
        header_cy,
        14.0,
        IconId::Line(LineIcon::Close),
        theme.text_secondary,
        Some(card),
    );
    hits.push(HitRegion {
        rect: close_rect,
        target: HitTarget::SettingsClose,
    });

    // Tab bar: General | Appearance | Panes | Notifications | Shortcuts
    let left_x = card.x + 20.0;
    let right_edge = card.x + card.w - 20.0;
    let tab_bar_w = right_edge - left_x;
    let tab_bar = Rect::new(left_x, card.y + 46.0, tab_bar_w, 32.0);
    dl.rounded_rect(tab_bar, 7.0, theme.input_bg, theme.border, 1.0, None);

    let tabs = [
        (SettingsTab::General, LineIcon::Gear, "General"),
        (SettingsTab::Appearance, LineIcon::Palette, "Appearance"),
        (SettingsTab::Panes, LineIcon::Panes, "Panes"),
        (SettingsTab::Notifications, LineIcon::Bell, "Notifications"),
        (SettingsTab::Shortcuts, LineIcon::Keyboard, "Shortcuts"),
    ];
    let seg_w = (tab_bar.w - 6.0) / tabs.len() as f32;
    for (i, (st, icon, label)) in tabs.iter().enumerate() {
        let r = Rect::new(
            tab_bar.x + 3.0 + i as f32 * seg_w,
            tab_bar.y + 3.0,
            seg_w,
            tab_bar.h - 6.0,
        );
        let active = *st == tab;
        if active {
            dl.rounded_rect(
                r,
                5.5,
                theme.pill_active_bg,
                theme.control_active_border,
                1.0,
                None,
            );
        } else if r.contains(mx, my) {
            dl.rounded_rect(r, 5.5, theme.pill_hover_bg, Rgba::TRANSPARENT, 0.0, None);
        }
        let gw = 14.0;
        let lw = atlas.measure_text(FontFace::UiSmall, label);
        let gap = 5.0;
        let total = gw + gap + lw;
        let sx = r.x + (r.w - total) * 0.5;
        let cy = r.y + r.h * 0.5;
        dl.icon_tinted(
            icons,
            sx + gw * 0.5,
            cy,
            gw,
            IconId::Line(*icon),
            if active {
                theme.accent_orange
            } else {
                theme.text_secondary
            },
            Some(r),
        );
        dl.text_vcentered(
            atlas,
            sx + gw + gap,
            cy,
            label,
            FontFace::UiSmall,
            if active {
                theme.text_primary
            } else {
                theme.text_secondary
            },
            Some(r),
        );
        hits.push(HitRegion {
            rect: r,
            target: HitTarget::SettingsTabSelect(*st),
        });
    }

    let footer_y = card.y + card.h - 48.0;
    let body_clip = Rect::new(
        card.x + 1.0,
        card.y + 84.0,
        card.w - 2.0,
        (footer_y - (card.y + 84.0)).max(1.0),
    );
    let max_scroll = settings_max_scroll(tab, height, notification_auth);
    let scroll = settings_scroll.clamp(0.0, max_scroll);
    let mut y = card.y + 98.0;

    match tab {
        SettingsTab::General => {
            y -= SETTINGS_ROWS_LEAD;

            let font_btn = Rect::new(right_edge - 172.0, y, 172.0, 28.0);
            let row_cy = font_btn.y + font_btn.h * 0.5;
            draw_settings_row_label(
                dl,
                atlas,
                icons,
                theme,
                body_clip,
                left_x,
                row_cy,
                LineIcon::Font,
                "Font Family",
            );
            dl.rounded_rect(
                font_btn,
                6.0,
                if font_btn.contains(mx, my) {
                    theme.pill_active_bg
                } else {
                    theme.pill_bg
                },
                theme.control_active_border,
                1.0,
                None,
            );
            dl.text_centered_in(
                atlas,
                font_btn,
                &config.font_family,
                FontFace::UiSmall,
                theme.text_primary,
                Some(font_btn),
            );
            hits.push(HitRegion {
                rect: font_btn,
                target: HitTarget::SettingsCycleFont,
            });
            y += GENERAL_ROW_H;

            draw_stepper_row(
                dl,
                hits,
                theme,
                atlas,
                icons,
                body_clip,
                left_x,
                right_edge,
                y,
                LineIcon::FontSize,
                "Font Size",
                &format!("{:.1} pt", config.font_size),
                HitTarget::SettingsFontDec,
                HitTarget::SettingsFontInc,
                mouse_pos,
            );
            y += GENERAL_ROW_H;

            draw_stepper_row(
                dl,
                hits,
                theme,
                atlas,
                icons,
                body_clip,
                left_x,
                right_edge,
                y,
                LineIcon::Sidebar,
                "Sidebar Width",
                &format!("{:.0} px", config.sidebar_width),
                HitTarget::SettingsSidebarDec,
                HitTarget::SettingsSidebarInc,
                mouse_pos,
            );
            y += GENERAL_ROW_H;

            // Terminal Input Mode: Classic direct PTY vs pinned bottom Command Bar
            let im_w = 196.0;
            let im_seg = Rect::new(right_edge - im_w, y, im_w, 28.0);
            let im_cy = im_seg.y + im_seg.h * 0.5;
            draw_settings_row_label(
                dl,
                atlas,
                icons,
                theme,
                body_clip,
                left_x,
                im_cy,
                LineIcon::TerminalWindow,
                "Input Mode",
            );
            dl.rounded_rect(im_seg, 6.0, theme.input_bg, theme.border, 1.0, None);
            let classic_r = Rect::new(im_seg.x + 2.0, im_seg.y + 2.0, im_w * 0.5 - 3.0, 24.0);
            let warp_r = Rect::new(
                im_seg.x + im_w * 0.5 + 1.0,
                im_seg.y + 2.0,
                im_w * 0.5 - 3.0,
                24.0,
            );
            for (r, label, active, target) in [
                (
                    classic_r,
                    "Classic",
                    config.input_mode == TerminalInputMode::Classic,
                    HitTarget::SettingsInputClassic,
                ),
                (
                    warp_r,
                    "Command Bar",
                    config.input_mode == TerminalInputMode::Warp,
                    HitTarget::SettingsInputWarp,
                ),
            ] {
                if active {
                    dl.rounded_rect(
                        r,
                        5.0,
                        theme.pill_active_bg,
                        theme.control_active_border,
                        1.0,
                        None,
                    );
                }
                dl.text_centered_in(
                    atlas,
                    r,
                    label,
                    FontFace::UiSmall,
                    if active {
                        theme.text_primary
                    } else {
                        theme.text_secondary
                    },
                    Some(r),
                );
                hits.push(HitRegion { rect: r, target });
            }
            y += GENERAL_ROW_H;

            // Command Bar Style: Docked (flush, default) vs Floating capsule
            let ds_seg = Rect::new(right_edge - im_w, y, im_w, 28.0);
            let ds_cy = ds_seg.y + ds_seg.h * 0.5;
            draw_settings_row_label(
                dl,
                atlas,
                icons,
                theme,
                body_clip,
                left_x,
                ds_cy,
                LineIcon::PanelBottom,
                "Command Bar Style",
            );
            dl.rounded_rect(ds_seg, 6.0, theme.input_bg, theme.border, 1.0, None);
            let docked_r = Rect::new(ds_seg.x + 2.0, ds_seg.y + 2.0, im_w * 0.5 - 3.0, 24.0);
            let float_r = Rect::new(
                ds_seg.x + im_w * 0.5 + 1.0,
                ds_seg.y + 2.0,
                im_w * 0.5 - 3.0,
                24.0,
            );
            for (r, label, active, target) in [
                (
                    docked_r,
                    "Docked",
                    config.warp_dock_style == WarpDockStyle::Docked,
                    HitTarget::SettingsDockDocked,
                ),
                (
                    float_r,
                    "Floating",
                    config.warp_dock_style == WarpDockStyle::Floating,
                    HitTarget::SettingsDockFloating,
                ),
            ] {
                if active {
                    dl.rounded_rect(
                        r,
                        5.0,
                        theme.pill_active_bg,
                        theme.control_active_border,
                        1.0,
                        None,
                    );
                }
                dl.text_centered_in(
                    atlas,
                    r,
                    label,
                    FontFace::UiSmall,
                    if active {
                        theme.text_primary
                    } else {
                        theme.text_secondary
                    },
                    Some(r),
                );
                hits.push(HitRegion { rect: r, target });
            }
            y += GENERAL_ROW_H;

            draw_toggle_row(
                dl,
                hits,
                theme,
                atlas,
                icons,
                body_clip,
                left_x,
                right_edge,
                y,
                LineIcon::Download,
                "Look for Updates",
                config.check_for_updates,
                HitTarget::SettingsToggleUpdates,
                mouse_pos,
            );
            y += GENERAL_ROW_H + 9.0;

            draw_settings_section_header(
                dl,
                atlas,
                theme,
                body_clip,
                left_x,
                y,
                "Quotas in the sidebar",
            );
            y += 14.0;
            let agents = rulo_core::config::QUOTA_AGENTS;
            let gap = 6.0;
            let count = agents.len() as f32;
            let chip_w = (right_edge - left_x - gap * (count - 1.0)) / count;
            for (i, agent) in agents.into_iter().enumerate() {
                let r = Rect::new(left_x + i as f32 * (chip_w + gap), y, chip_w, 28.0);
                let on = config.sidebar_quotas.contains(&agent);
                dl.rounded_rect(
                    r,
                    6.0,
                    if r.contains(mx, my) {
                        theme.pill_hover_bg
                    } else if on {
                        theme.pill_active_bg
                    } else {
                        Rgba::TRANSPARENT
                    },
                    if on {
                        theme.accent_orange
                    } else {
                        theme.border
                    },
                    1.0,
                    None,
                );
                let name = agent_short_name(agent);
                let name_w = atlas.measure_text(FontFace::UiSmall, name);
                let x = r.x + (r.w - name_w - 19.0) * 0.5;
                let cy = r.y + r.h * 0.5;
                let icon_alpha = if on { 1.0 } else { 0.45 };
                dl.agent_icon(icons, x + 6.5, cy, 13.0, agent, icon_alpha, Some(r));
                dl.text_vcentered(
                    atlas,
                    x + 19.0,
                    cy,
                    name,
                    FontFace::UiSmall,
                    if on {
                        theme.text_primary
                    } else {
                        theme.text_muted
                    },
                    Some(r),
                );
                hits.push(HitRegion {
                    rect: r,
                    target: HitTarget::SettingsToggleQuota(agent),
                });
            }
            y += 42.0;
            dl.text_vcentered(
                atlas,
                left_x,
                y,
                "RULO only looks up the quotas shown here. OpenCode needs its browser cookie.",
                FontFace::UiTiny,
                theme.text_muted,
                Some(body_clip),
            );
        }
        SettingsTab::Appearance => {
            let mut y = y - scroll;
            let glass = config.glass;
            let supported = glass_available();
            let light = theme.is_light();
            let mut row = |name: &str, enabled: bool, options: &[(&str, bool, HitTarget)]| {
                let w = ((right_edge - left_x) * 0.60).min(288.0);
                let x = right_edge - w;
                let face = FontFace::UiSmall;
                let ink = if enabled {
                    theme.text_primary
                } else {
                    theme.text_muted
                };
                dl.text_vcentered_truncated(
                    atlas,
                    left_x,
                    y + 14.0,
                    x - left_x - 8.0,
                    name,
                    face,
                    ink,
                    Some(body_clip),
                );
                dl.rounded_rect(
                    Rect::new(x, y, w, 28.0),
                    7.0,
                    theme.input_bg,
                    theme.border,
                    1.0,
                    Some(body_clip),
                );
                let step = (w - 4.0) / options.len() as f32;
                for (i, (label, selected, target)) in options.iter().enumerate() {
                    let r = Rect::new(x + 2.0 + i as f32 * step, y + 2.0, step, 24.0);
                    let Some(vis) = intersect_rect(r, body_clip) else {
                        continue;
                    };
                    if *selected || (enabled && r.contains(mx, my)) {
                        let bg = if *selected {
                            theme.pill_active_bg
                        } else {
                            theme.pill_hover_bg
                        };
                        dl.rounded_rect(
                            r,
                            5.0,
                            bg,
                            if *selected {
                                theme.control_active_border
                            } else {
                                Rgba::TRANSPARENT
                            },
                            1.0,
                            Some(vis),
                        );
                    }
                    dl.text_centered_in(
                        atlas,
                        r,
                        label,
                        face,
                        if *selected {
                            ink
                        } else if enabled {
                            theme.text_secondary
                        } else {
                            theme.text_muted
                        },
                        Some(vis),
                    );
                    if enabled {
                        hits.push(HitRegion {
                            rect: vis,
                            target: target.clone(),
                        });
                    }
                }
                y += 36.0;
            };
            use rulo_core::config::GlassConfig;
            let choice = HitTarget::SettingsGlass;
            row(
                "Theme preset",
                true,
                &[
                    ("Light", light, HitTarget::SettingsTheme("daylight".into())),
                    (
                        "Dark",
                        !light,
                        HitTarget::SettingsTheme(rulo_core::themes::DEFAULT_THEME.into()),
                    ),
                ],
            );
            row(
                "Liquid Glass",
                supported,
                &[
                    (
                        "Off",
                        !glass.enabled || !supported,
                        choice(GlassConfig {
                            enabled: false,
                            ..glass
                        }),
                    ),
                    (
                        "On",
                        glass.enabled && supported,
                        choice(GlassConfig {
                            enabled: true,
                            ..glass
                        }),
                    ),
                ],
            );
            let enabled = supported && glass.enabled;
            row(
                "Material",
                enabled,
                &[
                    (
                        "Regular",
                        !glass.clear,
                        choice(GlassConfig {
                            clear: false,
                            ..glass
                        }),
                    ),
                    (
                        "Clear",
                        glass.clear,
                        choice(GlassConfig {
                            clear: true,
                            ..glass
                        }),
                    ),
                ],
            );
            row(
                "Glass strength",
                enabled,
                &[
                    (
                        "Low",
                        glass.level == 1,
                        choice(GlassConfig { level: 1, ..glass }),
                    ),
                    (
                        "Medium",
                        glass.level == 2,
                        choice(GlassConfig { level: 2, ..glass }),
                    ),
                    (
                        "High",
                        glass.level == 3,
                        choice(GlassConfig { level: 3, ..glass }),
                    ),
                ],
            );
            row(
                "Glass tone",
                enabled,
                &[
                    (
                        "Theme",
                        glass.light.is_none(),
                        choice(GlassConfig {
                            light: None,
                            ..glass
                        }),
                    ),
                    (
                        "Light",
                        glass.light == Some(true),
                        choice(GlassConfig {
                            light: Some(true),
                            ..glass
                        }),
                    ),
                    (
                        "Dark",
                        glass.light == Some(false),
                        choice(GlassConfig {
                            light: Some(false),
                            ..glass
                        }),
                    ),
                ],
            );
            let note = if supported {
                "Liquid Glass may increase GPU and battery use."
            } else {
                "Liquid Glass requires macOS 26 or later and the Metal renderer."
            };
            dl.text_vcentered_truncated(
                atlas,
                left_x,
                y + 6.0,
                right_edge - left_x,
                note,
                FontFace::UiSmall,
                theme.text_secondary,
                Some(body_clip),
            );
            y += 32.0;
            draw_settings_section_header(dl, atlas, theme, body_clip, left_x, y, "Theme");
            y += 20.0;

            // Theme grid: two columns of cards with name + colour swatches.
            let col_gap = 12.0;
            let cw = (right_edge - left_x - col_gap) * 0.5;
            for (i, info) in rulo_core::themes::theme_infos().iter().enumerate() {
                let col = (i % 2) as f32;
                let row = (i / 2) as f32;
                let r = Rect::new(
                    left_x + col * (cw + col_gap),
                    y + row * (THEME_CARD_H + THEME_CARD_GAP),
                    cw,
                    THEME_CARD_H,
                );
                let Some(vis) = intersect_rect(r, body_clip) else {
                    continue;
                };
                let preview = rulo_core::themes::theme_by_name(info.name);
                let active = config.theme == info.name;
                let hover = vis.contains(mx, my);
                dl.rounded_rect(
                    r,
                    7.0,
                    if hover {
                        theme.pill_hover_bg
                    } else {
                        theme.pill_bg
                    },
                    if active {
                        theme.accent_orange
                    } else {
                        theme.border
                    },
                    if active { 1.5 } else { 1.0 },
                    Some(body_clip),
                );
                dl.text_vcentered(
                    atlas,
                    r.x + 12.0,
                    r.y + r.h * 0.5,
                    info.label,
                    FontFace::UiSmall,
                    if active {
                        theme.text_primary
                    } else {
                        theme.text_secondary
                    },
                    Some(vis),
                );
                let swatches = [
                    preview.window_bg,
                    preview.sidebar_bg,
                    preview.accent_orange,
                    preview.ansi[1],
                    preview.ansi[2],
                    preview.ansi[4],
                ];
                let sw = 13.0;
                let sw_gap = 3.0;
                let strip_w = swatches.len() as f32 * (sw + sw_gap) - sw_gap;
                let sx0 = r.x + r.w - 12.0 - strip_w;
                for (k, c) in swatches.iter().enumerate() {
                    dl.rounded_rect(
                        Rect::new(
                            sx0 + k as f32 * (sw + sw_gap),
                            r.y + (r.h - sw) * 0.5,
                            sw,
                            sw,
                        ),
                        3.5,
                        *c,
                        theme.border,
                        1.0,
                        Some(body_clip),
                    );
                }
                hits.push(HitRegion {
                    rect: vis,
                    target: HitTarget::SettingsTheme(info.name.to_string()),
                });
            }
            let rows = rulo_core::themes::theme_infos().len().div_ceil(2) as f32;
            y += rows * (THEME_CARD_H + THEME_CARD_GAP) + 16.0;

            draw_settings_section_header(dl, atlas, theme, body_clip, left_x, y, "Accent color");
            y += 22.0;
            let defaults = AppConfig::default();
            let follows_theme = config.accent_color.is_empty()
                || config
                    .accent_color
                    .eq_ignore_ascii_case(&defaults.accent_color);
            let theme_pill = Rect::new(left_x, y, 58.0, 24.0);
            if let Some(vis) = intersect_rect(theme_pill, body_clip) {
                dl.rounded_rect(
                    theme_pill,
                    6.0,
                    if follows_theme {
                        theme.pill_active_bg
                    } else {
                        theme.pill_bg
                    },
                    if follows_theme {
                        theme.accent_orange
                    } else {
                        theme.border
                    },
                    1.0,
                    Some(body_clip),
                );
                dl.text_centered_in(
                    atlas,
                    theme_pill,
                    "Theme",
                    FontFace::UiSmall,
                    theme.text_primary,
                    Some(vis),
                );
                hits.push(HitRegion {
                    rect: vis,
                    target: HitTarget::SettingsAccent(String::new()),
                });
            }
            for (k, hex) in ACCENT_PRESETS.iter().enumerate() {
                let cx = left_x + 58.0 + 22.0 + k as f32 * 30.0;
                let cy = y + 12.0;
                let r = Rect::new(cx - 12.0, cy - 12.0, 24.0, 24.0);
                let Some(vis) = intersect_rect(r, body_clip) else {
                    continue;
                };
                let selected = config.accent_color.eq_ignore_ascii_case(hex);
                let col = rulo_core::parse_hex_color(hex)
                    .map(Rgba::from_hex)
                    .unwrap_or(theme.accent_orange);
                if selected {
                    dl.circle(cx, cy, 12.0, theme.text_primary, Some(body_clip));
                    dl.circle(cx, cy, 10.5, theme.terminal_bg, Some(body_clip));
                }
                dl.circle(cx, cy, 8.5, col, Some(body_clip));
                hits.push(HitRegion {
                    rect: vis,
                    target: HitTarget::SettingsAccent((*hex).to_string()),
                });
            }
            y += 36.0;

            let tint_row = Rect::new(left_x, y, right_edge - left_x, 28.0);
            if intersect_rect(tint_row, body_clip).is_some_and(|v| v.h >= 28.0) {
                draw_stepper_row(
                    dl,
                    hits,
                    theme,
                    atlas,
                    icons,
                    body_clip,
                    left_x,
                    right_edge,
                    y,
                    LineIcon::Droplet,
                    "Terminal Background Tint",
                    &format!("{:.0}%", config.terminal_bg_tint * 100.0),
                    HitTarget::SettingsTintDec,
                    HitTarget::SettingsTintInc,
                    mouse_pos,
                );
            }
            y += 48.0;

            draw_settings_section_header(dl, atlas, theme, body_clip, left_x, y, "App icon");
            y += 22.0;
            for (i, v) in crate::app_icon::VARIANTS.iter().enumerate() {
                let r = Rect::new(
                    left_x + (i % ICON_COLS) as f32 * (ICON_CELL_W + ICON_CELL_GAP),
                    y + (i / ICON_COLS) as f32 * (ICON_CELL_H + ICON_CELL_GAP),
                    ICON_CELL_W,
                    ICON_CELL_H,
                );
                let Some(vis) = intersect_rect(r, body_clip) else {
                    continue;
                };
                let active = config.app_icon == v.name;
                dl.rounded_rect(
                    r,
                    8.0,
                    if vis.contains(mx, my) {
                        theme.pill_hover_bg
                    } else {
                        theme.pill_bg
                    },
                    if active {
                        theme.accent_orange
                    } else {
                        theme.border
                    },
                    if active { 1.5 } else { 1.0 },
                    Some(body_clip),
                );
                dl.icon_centered(
                    icons,
                    r.x + r.w * 0.5,
                    r.y + 28.0,
                    44.0,
                    IconId::AppIcon(i as u8),
                    1.0,
                    Some(vis),
                );
                dl.text_centered_in(
                    atlas,
                    Rect::new(r.x, r.y + 54.0, r.w, 18.0),
                    v.label,
                    FontFace::UiTiny,
                    if active {
                        theme.text_primary
                    } else {
                        theme.text_secondary
                    },
                    Some(vis),
                );
                hits.push(HitRegion {
                    rect: vis,
                    target: HitTarget::SettingsAppIcon(v.name.to_string()),
                });
            }
            let icon_rows = crate::app_icon::VARIANTS.len().div_ceil(ICON_COLS) as f32;
            y += icon_rows * (ICON_CELL_H + ICON_CELL_GAP) + 4.0;
            dl.text_vcentered(
                atlas,
                left_x,
                y,
                "Changes the Dock icon while RULO runs; the Finder icon stays Classic.",
                FontFace::UiTiny,
                theme.text_muted,
                Some(body_clip),
            );
        }
        SettingsTab::Panes => {
            y -= SETTINGS_ROWS_LEAD + scroll;

            draw_toggle_row(
                dl,
                hits,
                theme,
                atlas,
                icons,
                body_clip,
                left_x,
                right_edge,
                y,
                LineIcon::Activity,
                "Animate Working Agents",
                config.working_animation,
                HitTarget::SettingsToggleWorking,
                mouse_pos,
            );
            y += GENERAL_ROW_H;

            // Each style as it looks, on a small pane (5-column grid).
            let styles = WorkingAnimation::ALL;
            let gap = WORKING_GRID_GAP;
            let cols = WORKING_GRID_COLS;
            let rows = styles.len().div_ceil(cols);
            let w = (right_edge - left_x + gap) / cols as f32 - gap;
            for (i, style) in styles.into_iter().enumerate() {
                let col = i % cols;
                let row = i / cols;
                let x = left_x + col as f32 * (w + gap);
                let cy = y + row as f32 * (WORKING_CARD_H + gap);
                let card = Rect::new(x, cy, w, WORKING_CARD_H);
                let Some(vis) = intersect_rect(card, body_clip) else {
                    continue;
                };
                let on = config.working_animation;
                let active = on && config.working_animation_style == style;
                dl.rounded_rect(
                    card,
                    8.0,
                    if vis.contains(mx, my) {
                        theme.pill_hover_bg
                    } else {
                        theme.pill_bg
                    },
                    if active {
                        theme.accent_orange
                    } else {
                        theme.border
                    },
                    if active { 1.5 } else { 1.0 },
                    Some(body_clip),
                );
                let pane = Rect::new(x + 6.0, cy + 6.0, w - 12.0, WORKING_CARD_H - 28.0);
                let bg = theme.terminal_bg;
                dl.rounded_rect(pane, 4.0, bg, Rgba::TRANSPARENT, 0.0, Some(body_clip));
                let still = reduce_motion || !on;
                let phase = if still {
                    0.5
                } else {
                    anim_time_secs * config.working_animation_speed / super::panes::loop_secs(style)
                };
                moves |= !still;
                let ink = theme.accent_orange.with_alpha(if on { 1.0 } else { 0.4 });
                let anim_params = crate::renderer::WorkingAnimationParams {
                    intensity: config.working_animation_intensity,
                    position: config.working_animation_position,
                    scale: config.working_animation_scale,
                };
                if style.is_full_pane() {
                    dl.loading_border_tuned(
                        style,
                        pane,
                        4.0,
                        1.5,
                        ink,
                        phase,
                        anim_params,
                        Some(body_clip),
                    );
                }
                for (line, part) in [0.5, 0.34, 0.42].into_iter().enumerate() {
                    let text = Rect::new(
                        pane.x + 13.0,
                        pane.y + 13.0 + line as f32 * 6.5,
                        pane.w * part,
                        2.0,
                    );
                    dl.rounded_rect(
                        text,
                        1.0,
                        theme.overlay(if style.is_full_pane() { 0.24 } else { 0.16 }),
                        Rgba::TRANSPARENT,
                        0.0,
                        Some(body_clip),
                    );
                }
                if !style.is_full_pane() {
                    dl.loading_border_tuned(
                        style,
                        pane,
                        4.0,
                        1.5,
                        ink,
                        phase,
                        anim_params,
                        Some(body_clip),
                    );
                }
                dl.text_centered_in(
                    atlas,
                    Rect::new(x, cy + WORKING_CARD_H - 21.0, w, 19.0),
                    style.label(),
                    FontFace::UiSmall,
                    if active {
                        theme.text_primary
                    } else {
                        theme.text_secondary
                    },
                    Some(vis),
                );
                hits.push(HitRegion {
                    rect: vis,
                    target: HitTarget::SettingsWorkingStyle(style),
                });
            }
            y += rows as f32 * WORKING_CARD_H + (rows.saturating_sub(1)) as f32 * gap + 12.0;

            // Animation position / anchor selector (labels adapt to the active style).
            let pos_w = 290.0;
            let pos_seg = Rect::new(right_edge - pos_w, y, pos_w, 28.0);
            draw_settings_row_label(
                dl,
                atlas,
                icons,
                theme,
                body_clip,
                left_x,
                pos_seg.y + 14.0,
                LineIcon::ActivePane,
                "Animation Position",
            );
            if intersect_rect(pos_seg, body_clip).is_some() {
                dl.rounded_rect(
                    pos_seg,
                    6.0,
                    theme.input_bg,
                    theme.border,
                    1.0,
                    Some(body_clip),
                );
                let positions = WorkingAnimationPosition::ALL;
                let seg_w = (pos_w - 4.0) / positions.len() as f32;
                for (i, pos) in positions.into_iter().enumerate() {
                    let r = Rect::new(
                        pos_seg.x + 2.0 + i as f32 * seg_w,
                        pos_seg.y + 2.0,
                        seg_w,
                        24.0,
                    );
                    let Some(vis) = intersect_rect(r, body_clip) else {
                        continue;
                    };
                    let active = config.working_animation_position == pos;
                    if active {
                        dl.rounded_rect(
                            r,
                            5.0,
                            theme.pill_active_bg,
                            theme.control_active_border,
                            1.0,
                            Some(body_clip),
                        );
                    }
                    dl.text_centered_in(
                        atlas,
                        r,
                        pos.label_for(config.working_animation_style),
                        FontFace::UiSmall,
                        if active {
                            theme.text_primary
                        } else {
                            theme.text_secondary
                        },
                        Some(vis),
                    );
                    hits.push(HitRegion {
                        rect: vis,
                        target: HitTarget::SettingsWorkingPosition(pos),
                    });
                }
            }
            y += GENERAL_ROW_H;

            draw_stepper_row(
                dl,
                hits,
                theme,
                atlas,
                icons,
                body_clip,
                left_x,
                right_edge,
                y,
                LineIcon::Contrast,
                "Animation Intensity",
                &format!("{:.0}%", config.working_animation_intensity * 100.0),
                HitTarget::SettingsWorkingIntensityDec,
                HitTarget::SettingsWorkingIntensityInc,
                mouse_pos,
            );
            y += GENERAL_ROW_H;

            draw_stepper_row(
                dl,
                hits,
                theme,
                atlas,
                icons,
                body_clip,
                left_x,
                right_edge,
                y,
                LineIcon::Activity,
                "Animation Speed",
                &format!("{:.1}×", config.working_animation_speed),
                HitTarget::SettingsWorkingSpeedDec,
                HitTarget::SettingsWorkingSpeedInc,
                mouse_pos,
            );
            y += GENERAL_ROW_H;

            draw_stepper_row(
                dl,
                hits,
                theme,
                atlas,
                icons,
                body_clip,
                left_x,
                right_edge,
                y,
                LineIcon::Padding,
                "Animation Scale",
                &format!("{:.0}%", config.working_animation_scale * 100.0),
                HitTarget::SettingsWorkingScaleDec,
                HitTarget::SettingsWorkingScaleInc,
                mouse_pos,
            );
            y += GENERAL_ROW_H;

            draw_stepper_row(
                dl,
                hits,
                theme,
                atlas,
                icons,
                body_clip,
                left_x,
                right_edge,
                y,
                LineIcon::Contrast,
                "Unfocused Pane Dimming",
                &format!("{:.0}%", config.unfocused_split_dim * 100.0),
                HitTarget::SettingsDimDec,
                HitTarget::SettingsDimInc,
                mouse_pos,
            );
            y += GENERAL_ROW_H;

            draw_toggle_row(
                dl,
                hits,
                theme,
                atlas,
                icons,
                body_clip,
                left_x,
                right_edge,
                y,
                LineIcon::Pointer,
                "Focus Follows Mouse Hover",
                config.focus_follows_mouse,
                HitTarget::SettingsToggleFocusMouse,
                mouse_pos,
            );
            y += GENERAL_ROW_H;

            draw_toggle_row(
                dl,
                hits,
                theme,
                atlas,
                icons,
                body_clip,
                left_x,
                right_edge,
                y,
                LineIcon::Copy,
                "Copy Selection to Clipboard",
                config.copy_on_select,
                HitTarget::SettingsToggleCopySelect,
                mouse_pos,
            );
            y += GENERAL_ROW_H;

            draw_toggle_row(
                dl,
                hits,
                theme,
                atlas,
                icons,
                body_clip,
                left_x,
                right_edge,
                y,
                LineIcon::ActivePane,
                "Active Split Accent Indicator",
                config.active_pane_border,
                HitTarget::SettingsToggleActiveBorder,
                mouse_pos,
            );
            y += GENERAL_ROW_H;

            draw_stepper_row(
                dl,
                hits,
                theme,
                atlas,
                icons,
                body_clip,
                left_x,
                right_edge,
                y,
                LineIcon::Padding,
                "Pane Inner Padding",
                &format!("{:.0} px", config.pane_padding),
                HitTarget::SettingsPaddingDec,
                HitTarget::SettingsPaddingInc,
                mouse_pos,
            );
            y += GENERAL_ROW_H;

            // Right-click behaviour: native menu, paste, or select word + copy.
            let rc_w = 252.0;
            let rc_seg = Rect::new(right_edge - rc_w, y, rc_w, 28.0);
            draw_settings_row_label(
                dl,
                atlas,
                icons,
                theme,
                body_clip,
                left_x,
                rc_seg.y + 14.0,
                LineIcon::Mouse,
                "Right-Click Action",
            );
            if intersect_rect(rc_seg, body_clip).is_some() {
                dl.rounded_rect(
                    rc_seg,
                    6.0,
                    theme.input_bg,
                    theme.border,
                    1.0,
                    Some(body_clip),
                );
                let seg_w = (rc_w - 4.0) / 3.0;
                for (i, (label, action)) in [
                    ("Menu", RightClickAction::Menu),
                    ("Paste", RightClickAction::Paste),
                    ("Select Word", RightClickAction::Select),
                ]
                .into_iter()
                .enumerate()
                {
                    let r = Rect::new(
                        rc_seg.x + 2.0 + i as f32 * seg_w,
                        rc_seg.y + 2.0,
                        seg_w,
                        24.0,
                    );
                    let Some(vis) = intersect_rect(r, body_clip) else {
                        continue;
                    };
                    let active = config.right_click_action == action;
                    if active {
                        dl.rounded_rect(
                            r,
                            5.0,
                            theme.pill_active_bg,
                            theme.control_active_border,
                            1.0,
                            Some(body_clip),
                        );
                    }
                    dl.text_centered_in(
                        atlas,
                        r,
                        label,
                        FontFace::UiSmall,
                        if active {
                            theme.text_primary
                        } else {
                            theme.text_secondary
                        },
                        Some(vis),
                    );
                    hits.push(HitRegion {
                        rect: vis,
                        target: HitTarget::SettingsRightClick(action),
                    });
                }
            }
            y += GENERAL_ROW_H;

            draw_toggle_row(
                dl,
                hits,
                theme,
                atlas,
                icons,
                body_clip,
                left_x,
                right_edge,
                y,
                LineIcon::Repeat,
                "Restore Tabs and Chats",
                config.restore_sessions,
                HitTarget::SettingsToggleRestore,
                mouse_pos,
            );
            y += GENERAL_ROW_H;

            draw_toggle_row(
                dl,
                hits,
                theme,
                atlas,
                icons,
                body_clip,
                left_x,
                right_edge,
                y,
                LineIcon::Timer,
                "Continue When a Limit Resets",
                config.continue_after_limit,
                HitTarget::SettingsToggleContinue,
                mouse_pos,
            );
            y += GENERAL_ROW_H;

            draw_toggle_row(
                dl,
                hits,
                theme,
                atlas,
                icons,
                body_clip,
                left_x,
                right_edge,
                y,
                LineIcon::Copy,
                "Checkpoints Around Each Turn",
                config.checkpoints,
                HitTarget::SettingsToggleCheckpoints,
                mouse_pos,
            );
            y += GENERAL_ROW_H;

            draw_toggle_row(
                dl,
                hits,
                theme,
                atlas,
                icons,
                body_clip,
                left_x,
                right_edge,
                y,
                LineIcon::Timer,
                "Tell What Happened While You Were Away",
                config.briefing,
                HitTarget::SettingsToggleBriefing,
                mouse_pos,
            );
            y += GENERAL_ROW_H + 8.0;

            dl.text_vcentered(
                atlas,
                left_x,
                y,
                "Tip: Drag split dividers to resize, or double-click a divider to equalize.",
                FontFace::UiTiny,
                theme.text_muted,
                Some(body_clip),
            );
        }
        SettingsTab::Notifications => {
            let mut y = y - scroll;

            if notification_auth.needs_system_settings() {
                let alert_h = 46.0;
                let alert_rect = Rect::new(left_x, y, right_edge - left_x, alert_h);
                if alert_rect.y + alert_rect.h > body_clip.y
                    && alert_rect.y < body_clip.y + body_clip.h
                {
                    dl.rounded_rect(
                        alert_rect,
                        8.0,
                        theme.status_waiting.with_alpha(0.11),
                        theme.status_waiting.with_alpha(0.45),
                        1.0,
                        Some(body_clip),
                    );
                    let (headline, hint) = match notification_auth {
                        rulo_notify::NotificationAuthStatus::BannersDisabled => (
                            "macOS banner style is set to None",
                            "Switch RULO to Banners or Alerts in System Settings",
                        ),
                        _ => (
                            "macOS is blocking RULO notifications",
                            "Enable Allow Notifications for RULO in System Settings",
                        ),
                    };
                    let btn_label = "Open Settings";
                    let btn_w = (atlas.measure_text(FontFace::UiTiny, btn_label) + 18.0).max(90.0);
                    let btn_h = 24.0;
                    let btn_rect = Rect::new(
                        alert_rect.x + alert_rect.w - btn_w - 10.0,
                        alert_rect.y + (alert_h - btn_h) * 0.5,
                        btn_w,
                        btn_h,
                    );
                    let text_max_w = (btn_rect.x - alert_rect.x - 20.0).max(80.0);
                    dl.text_vcentered_truncated(
                        atlas,
                        alert_rect.x + 12.0,
                        alert_rect.y + 15.0,
                        text_max_w,
                        headline,
                        FontFace::UiSmall,
                        theme.status_waiting,
                        Some(body_clip),
                    );
                    dl.text_vcentered_truncated(
                        atlas,
                        alert_rect.x + 12.0,
                        alert_rect.y + 32.0,
                        text_max_w,
                        hint,
                        FontFace::UiTiny,
                        theme.text_secondary,
                        Some(body_clip),
                    );
                    let btn_hover = btn_rect.contains(mx, my) && body_clip.contains(mx, my);
                    dl.rounded_rect(
                        btn_rect,
                        6.0,
                        if btn_hover {
                            theme.status_waiting.with_alpha(0.28)
                        } else {
                            theme.status_waiting.with_alpha(0.18)
                        },
                        theme.status_waiting.with_alpha(0.65),
                        1.0,
                        Some(body_clip),
                    );
                    dl.text_centered_in(
                        atlas,
                        btn_rect,
                        btn_label,
                        FontFace::UiTiny,
                        theme.text_primary,
                        Some(body_clip),
                    );
                    push_hit_clipped(
                        hits,
                        btn_rect,
                        body_clip,
                        HitTarget::SettingsOpenMacNotifications,
                    );
                }
                y += alert_h + 12.0;
            }

            y -= SETTINGS_ROWS_LEAD;

            draw_toggle_row(
                dl,
                hits,
                theme,
                atlas,
                icons,
                body_clip,
                left_x,
                right_edge,
                y,
                LineIcon::Bell,
                if cfg!(target_os = "macos") {
                    "macOS Notifications"
                } else if cfg!(target_os = "windows") {
                    "Windows Notifications"
                } else {
                    "Desktop Notifications"
                },
                config.notifications_enabled,
                HitTarget::SettingsToggleNotify,
                mouse_pos,
            );
            y += 34.0;

            // What depends on a switch that is off stays usable but steps back.
            let resting = resting_theme(theme);
            let events_theme = if config.notifications_enabled {
                theme
            } else {
                &resting
            };
            let events = [
                (
                    LineIcon::CheckCircle,
                    "Finished",
                    config.notify_on_complete,
                    HitTarget::SettingsToggleComplete,
                ),
                (
                    LineIcon::Hand,
                    "Needs you",
                    config.notify_on_blocked,
                    HitTarget::SettingsToggleBlocked,
                ),
                (
                    LineIcon::TriangleAlert,
                    "Failed",
                    config.notify_on_failed,
                    HitTarget::SettingsToggleFailed,
                ),
                (
                    LineIcon::Gauge,
                    "Rate limit",
                    config.notify_on_rate_limit,
                    HitTarget::SettingsToggleRateLimit,
                ),
                (
                    LineIcon::Timer,
                    "No progress",
                    config.notify_on_stalled,
                    HitTarget::SettingsToggleStalled,
                ),
            ];
            let grid_x = left_x + SETTINGS_INDENT;
            let col_w = (right_edge - grid_x - SETTINGS_COL_GAP) * 0.5;
            for (idx, (icon, label, enabled, target)) in events.into_iter().enumerate() {
                let x = grid_x + (idx % 2) as f32 * (col_w + SETTINGS_COL_GAP);
                draw_toggle_row(
                    dl,
                    hits,
                    events_theme,
                    atlas,
                    icons,
                    body_clip,
                    x,
                    x + col_w,
                    y + (idx / 2) as f32 * EVENT_ROW_H,
                    icon,
                    label,
                    enabled,
                    target,
                    mouse_pos,
                );
            }
            y += EVENT_ROWS * EVENT_ROW_H;
            draw_toggle_row(
                dl,
                hits,
                if config.notify_on_blocked {
                    events_theme
                } else {
                    &resting
                },
                atlas,
                icons,
                body_clip,
                grid_x,
                right_edge,
                y,
                LineIcon::AppWindow,
                "Show approval menus in the focused pane",
                config.notify_focused_approvals,
                HitTarget::SettingsToggleFocusedApprovals,
                mouse_pos,
            );
            y += 34.0 + SETTINGS_GROUP_GAP;

            draw_toggle_row(
                dl,
                hits,
                theme,
                atlas,
                icons,
                body_clip,
                left_x,
                right_edge,
                y,
                LineIcon::Message,
                "Answer Balloons in the Sidebar",
                config.answer_balloons,
                HitTarget::SettingsToggleBalloons,
                mouse_pos,
            );
            y += 34.0;
            draw_stepper_row(
                dl,
                hits,
                if config.answer_balloons {
                    theme
                } else {
                    &resting
                },
                atlas,
                icons,
                body_clip,
                left_x + SETTINGS_INDENT,
                right_edge,
                y,
                LineIcon::Timer,
                "Time on Screen",
                &format!("{} s", config.answer_balloon_secs),
                HitTarget::SettingsBalloonDec,
                HitTarget::SettingsBalloonInc,
                mouse_pos,
            );
            y += 34.0 + SETTINGS_GROUP_GAP;

            draw_toggle_row(
                dl,
                hits,
                events_theme,
                atlas,
                icons,
                body_clip,
                left_x,
                right_edge,
                y,
                LineIcon::Music,
                "Sounds",
                config.sound_enabled,
                HitTarget::SettingsToggleSound,
                mouse_pos,
            );
            y += 34.0;

            let theme = if config.sound_enabled && config.notifications_enabled {
                theme
            } else {
                &resting
            };

            draw_stepper_row(
                dl,
                hits,
                theme,
                atlas,
                icons,
                body_clip,
                left_x + SETTINGS_INDENT,
                right_edge,
                y,
                LineIcon::Volume,
                "Volume",
                &format!("{:.0}%", config.sound_volume * 100.0),
                HitTarget::SettingsVolDec,
                HitTarget::SettingsVolInc,
                mouse_pos,
            );
            y += 34.0;

            draw_stepper_row(
                dl,
                hits,
                theme,
                atlas,
                icons,
                body_clip,
                left_x + SETTINGS_INDENT,
                right_edge,
                y,
                LineIcon::Repeat,
                "Repeat",
                &format!("{}\u{d7}", config.sound_repeat),
                HitTarget::SettingsRepeatDec,
                HitTarget::SettingsRepeatInc,
                mouse_pos,
            );
            y += 34.0 + SETTINGS_GROUP_GAP;

            draw_settings_section_header(
                dl,
                atlas,
                theme,
                body_clip,
                left_x,
                y,
                "Finish sound per agent",
            );
            y += 18.0;

            let agents = [
                AgentKind::Agy,
                AgentKind::Claude,
                AgentKind::Codex,
                AgentKind::OpenCode,
                AgentKind::Gemini,
            ];
            let col_w = (right_edge - left_x - SETTINGS_COL_GAP) * 0.5;
            for (idx, agent) in agents.iter().enumerate() {
                let item_r = Rect::new(
                    left_x + (idx % 2) as f32 * (col_w + SETTINGS_COL_GAP),
                    y + (idx / 2) as f32 * AGENT_SOUND_ROW_H,
                    col_w,
                    AGENT_SOUND_ROW_H,
                );
                let Some(item_vis) = intersect_rect(
                    Rect::new(item_r.x, item_r.y, col_w + 4.0, item_r.h),
                    body_clip,
                ) else {
                    continue;
                };
                let ic_cy = item_r.y + item_r.h * 0.5;
                dl.agent_icon(
                    icons,
                    item_r.x + 7.5,
                    ic_cy,
                    14.5,
                    *agent,
                    1.0,
                    Some(item_vis),
                );
                let short_name = agent_short_name(*agent);
                dl.text_vcentered(
                    atlas,
                    item_r.x + 21.0,
                    ic_cy,
                    short_name,
                    FontFace::UiRegular,
                    theme.text_primary,
                    Some(item_vis),
                );

                // Plain text and glyph at rest; the control shows itself under the pointer.
                let play_r = Rect::new(item_r.x + item_r.w - 20.0, item_r.y + 3.0, 24.0, 24.0);
                let preset = config.sound_for_agent(agent.id());
                let preset_label = crate::context_menu::sound_label(preset);
                let name_w = atlas.measure_text(FontFace::UiSmall, preset_label) + 34.0;
                let name_r = Rect::new(play_r.x - name_w - 2.0, play_r.y, name_w, play_r.h);

                let name_hover = item_vis.contains(mx, my) && name_r.contains(mx, my);
                let play_hover = item_vis.contains(mx, my) && play_r.contains(mx, my);
                for (r, hover) in [(name_r, name_hover), (play_r, play_hover)] {
                    if hover {
                        dl.rounded_rect(
                            r,
                            6.0,
                            theme.pill_active_bg,
                            Rgba::TRANSPARENT,
                            0.0,
                            Some(item_vis),
                        );
                    }
                }
                let is_custom = !preset.eq_ignore_ascii_case("default");
                dl.text_vcentered(
                    atlas,
                    name_r.x + 8.0,
                    ic_cy,
                    preset_label,
                    FontFace::UiSmall,
                    if is_custom || name_hover {
                        theme.text_primary
                    } else {
                        theme.text_secondary
                    },
                    Some(item_vis),
                );
                dl.icon_tinted(
                    icons,
                    name_r.x + name_r.w - 13.0,
                    ic_cy,
                    13.0,
                    IconId::Line(LineIcon::ChevronDown),
                    if name_hover {
                        theme.text_primary
                    } else {
                        theme.text_dim
                    },
                    Some(item_vis),
                );
                dl.icon_tinted(
                    icons,
                    play_r.x + play_r.w * 0.5,
                    ic_cy,
                    13.0,
                    IconId::Line(LineIcon::Play),
                    if play_hover {
                        theme.accent_orange
                    } else {
                        theme.text_secondary
                    },
                    Some(item_vis),
                );
                push_hit_clipped(
                    hits,
                    play_r,
                    item_vis,
                    HitTarget::SettingsPreviewAgentSound(*agent),
                );
                push_hit_clipped(
                    hits,
                    name_r,
                    item_vis,
                    HitTarget::SettingsPickAgentSound(*agent),
                );
            }
            let agent_rows = agents.len().div_ceil(2) as f32;
            y += agent_rows * AGENT_SOUND_ROW_H + 12.0;
            dl.text_vcentered(
                atlas,
                left_x,
                y,
                "Alerts that need you keep their own sound unless the agent is Muted.",
                FontFace::UiTiny,
                theme.text_muted,
                Some(body_clip),
            );
            if notification_auth == rulo_notify::NotificationAuthStatus::Unbundled {
                y += 16.0;
                dl.text_vcentered(
                    atlas,
                    left_x,
                    y,
                    "Unbundled mode: sounds play, but macOS banners require dist/RULO.app.",
                    FontFace::UiTiny,
                    theme.accent_orange.with_alpha(0.85),
                    Some(body_clip),
                );
            }
        }
        SettingsTab::Shortcuts => {
            draw_settings_section_header(
                dl,
                atlas,
                theme,
                body_clip,
                left_x,
                y,
                "Click a shortcut to change it",
            );

            // Reset Defaults button
            let reset_r = Rect::new(right_edge - 112.0, y - 10.0, 112.0, 22.0);
            let reset_hover = reset_r.contains(mx, my);
            dl.rounded_rect(
                reset_r,
                5.5,
                if reset_hover {
                    theme.pill_active_bg
                } else {
                    theme.pill_bg
                },
                theme.control_active_border,
                1.0,
                Some(body_clip),
            );
            let rgw = 12.0;
            let rlw = atlas.measure_text(FontFace::UiTiny, "Reset Defaults");
            let rsx = reset_r.x + (reset_r.w - (rgw + 4.0 + rlw)) * 0.5;
            let rcy = reset_r.y + reset_r.h * 0.5;
            dl.icon_tinted(
                icons,
                rsx + rgw * 0.5,
                rcy,
                rgw,
                IconId::Line(LineIcon::Reset),
                if reset_hover {
                    theme.accent_orange
                } else {
                    theme.text_dim
                },
                Some(reset_r),
            );
            dl.text_vcentered(
                atlas,
                rsx + rgw + 4.0,
                rcy,
                "Reset Defaults",
                FontFace::UiTiny,
                if reset_hover {
                    theme.text_primary
                } else {
                    theme.text_secondary
                },
                Some(reset_r),
            );
            hits.push(HitRegion {
                rect: reset_r,
                target: HitTarget::SettingsResetShortcuts,
            });

            let list_top = y + SHORTCUT_HEADER_H;
            let list_clip = Rect::new(
                left_x - 2.0,
                list_top,
                (right_edge - left_x) + 4.0,
                (footer_y - list_top).max(1.0),
            );

            let row_h = SHORTCUT_ROW_H;
            let mut sy = list_top - scroll;

            for (icon, desc, action) in EDITABLE_SHORTCUTS {
                let row_r = Rect::new(left_x, sy, right_edge - left_x, row_h);
                if row_r.y + row_r.h >= list_clip.y && row_r.y <= list_clip.y + list_clip.h {
                    let is_capturing = capturing_shortcut == Some(action);
                    let row_cy = row_r.y + row_r.h * 0.5;
                    draw_settings_row_label(
                        dl, atlas, icons, theme, list_clip, left_x, row_cy, icon, desc,
                    );

                    let current_display = if is_capturing {
                        "Press keys… (Esc)".to_string()
                    } else {
                        config
                            .trigger_for_action(action)
                            .map(|t| crate::input::format_trigger_display(&t))
                            .unwrap_or_else(|| "Unbound".to_string())
                    };
                    let kw = atlas.measure_text(FontFace::UiTiny, &current_display);
                    let pill_w = (kw + 20.0).clamp(58.0, 146.0);
                    let pill_r = Rect::new(right_edge - pill_w, row_r.y + 2.0, pill_w, row_h - 4.0);
                    let pill_hover = pill_r.contains(mx, my) && list_clip.contains(mx, my);

                    dl.rounded_rect(
                        pill_r,
                        5.5,
                        if is_capturing {
                            theme.accent_orange.with_alpha(0.24)
                        } else if pill_hover {
                            theme.pill_active_bg
                        } else {
                            theme.pill_bg
                        },
                        if is_capturing {
                            theme.accent_orange
                        } else if pill_hover {
                            theme.accent_orange.with_alpha(0.60)
                        } else {
                            theme.control_active_border
                        },
                        1.0,
                        Some(list_clip),
                    );
                    dl.text_centered_in(
                        atlas,
                        pill_r,
                        &current_display,
                        FontFace::UiTiny,
                        if is_capturing {
                            theme.accent_orange
                        } else {
                            theme.text_primary
                        },
                        Some(pill_r),
                    );
                    if list_clip.contains(pill_r.x + 2.0, pill_r.y + pill_r.h * 0.5) {
                        hits.push(HitRegion {
                            rect: pill_r,
                            target: HitTarget::SettingsStartRebind(action.to_string()),
                        });
                    }
                }
                sy += row_h + SHORTCUT_ROW_GAP;
            }
        }
    }

    if max_scroll > 0.0 {
        let top = if tab == SettingsTab::Shortcuts {
            y + SHORTCUT_HEADER_H
        } else {
            body_clip.y
        };
        let track = Rect::new(body_clip.x, top, body_clip.w, footer_y - top);
        super::overlays::draw_preview_scrollbar(
            dl,
            theme,
            track,
            scroll as usize,
            max_scroll as usize,
            track.h as usize,
            (track.h + max_scroll) as usize,
        );
    }

    // Footer bar (optically centered!)
    let footer_cy = footer_y + 24.0;
    dl.rect(Rect::new(card.x, footer_y, card.w, 1.0), theme.border, None);

    let action = match tab {
        SettingsTab::General => Some((
            LineIcon::Refresh,
            "Check for Updates",
            HitTarget::SettingsCheckUpdates,
        )),
        SettingsTab::Notifications => Some((
            LineIcon::Bell,
            "Test Notification",
            HitTarget::NotifyTestBtn,
        )),
        _ => None,
    };
    let path_x = left_x + if action.is_some() { 164.0 } else { 0.0 };
    if let Some((icon, label, target)) = action {
        let action_btn = Rect::new(left_x, footer_cy - 14.0, 152.0, 28.0);
        dl.rounded_rect(
            action_btn,
            6.5,
            if action_btn.contains(mx, my) {
                theme.pill_active_bg
            } else {
                theme.pill_bg
            },
            theme.control_active_border,
            1.0,
            None,
        );
        let bgw = 14.0;
        let blw = atlas.measure_text(FontFace::UiSmall, label);
        let bsx = action_btn.x + (action_btn.w - (bgw + 5.0 + blw)) * 0.5;
        dl.icon_tinted(
            icons,
            bsx + bgw * 0.5,
            footer_cy,
            bgw,
            IconId::Line(icon),
            theme.accent_orange,
            Some(action_btn),
        );
        dl.text_vcentered(
            atlas,
            bsx + bgw + 5.0,
            footer_cy,
            label,
            FontFace::UiSmall,
            theme.text_primary,
            Some(action_btn),
        );
        hits.push(HitRegion {
            rect: action_btn,
            target,
        });
    }

    dl.text_vcentered(
        atlas,
        path_x,
        footer_cy,
        if cfg!(target_os = "macos") {
            "~/.config/rulo/config  ·  ⇧⌘, to reload"
        } else if cfg!(target_os = "windows") {
            "%APPDATA%\\RULO\\config  ·  Ctrl+Shift+, to reload"
        } else {
            "~/.config/rulo/config  ·  Ctrl+Shift+, to reload"
        },
        FontFace::UiTiny,
        theme.text_dim,
        Some(card),
    );

    let done_btn = Rect::new(right_edge - 76.0, footer_cy - 14.0, 76.0, 28.0);
    dl.rounded_rect(
        done_btn,
        6.5,
        if done_btn.contains(mx, my) {
            theme.accent_orange.with_alpha(0.85)
        } else {
            theme.accent_orange
        },
        Rgba::TRANSPARENT,
        0.0,
        None,
    );
    dl.text_centered_in(
        atlas,
        done_btn,
        "Done",
        FontFace::UiMedium,
        theme.text_on_accent,
        Some(done_btn),
    );
    hits.push(HitRegion {
        rect: done_btn,
        target: HitTarget::SettingsClose,
    });
    moves
}

const THEME_CARD_H: f32 = 40.0;
const THEME_CARD_GAP: f32 = 6.0;
/// Accent presets offered in Settings (`#RRGGBB`). "Theme" (empty) follows the theme's own accent.
pub(crate) const ACCENT_PRESETS: [&str; 7] = [
    "#5B8CFF", "#A78BFA", "#F472B6", "#4ADE80", "#2DD4BF", "#FACC15", "#F87171",
];
const ICON_CELL_W: f32 = 96.0;
const ICON_CELL_H: f32 = 78.0;
const ICON_CELL_GAP: f32 = 6.0;
const ICON_COLS: usize = 5;
/// Six rows and the quota chips fit the card at the smallest window.
const GENERAL_ROW_H: f32 = 36.0;
/// Rows of the Panes tab.
const PANE_ROWS: f32 = 15.0;
/// A working animation to choose, with its name.
const WORKING_CARD_H: f32 = 76.0;
const WORKING_GRID_COLS: usize = 5;
const WORKING_GRID_GAP: f32 = 7.0;
/// Tabs that open with a control row instead of a heading start this much higher.
const SETTINGS_ROWS_LEAD: f32 = 4.0;
/// Rows that belong to the switch above them start under its label.
const SETTINGS_INDENT: f32 = 21.0;
const SETTINGS_COL_GAP: f32 = 28.0;
const SETTINGS_GROUP_GAP: f32 = 12.0;
const EVENT_ROW_H: f32 = 30.0;
const AGENT_SOUND_ROW_H: f32 = 30.0;

/// Shortcuts the user can rebind: icon, label, action.
const EDITABLE_SHORTCUTS: [(LineIcon, &str, &str); 24] = [
    (LineIcon::SquarePlus, "New Tab", "new_tab"),
    (LineIcon::SquareX, "Close Active Pane", "close_pane"),
    (LineIcon::XCircle, "Close Tab", "close_tab"),
    (LineIcon::Reset, "Reopen Closed", "reopen_closed"),
    (
        LineIcon::SplitRight,
        "Split Right (Vertical)",
        "split_vertical",
    ),
    (
        LineIcon::SplitDown,
        "Split Down (Horizontal)",
        "split_horizontal",
    ),
    (LineIcon::Maximize, "Toggle Pane Zoom", "toggle_zoom"),
    (LineIcon::Target, "Toggle Focus", "toggle_focus"),
    (
        LineIcon::Activity,
        "Activity / Return to workspace",
        "toggle_activity",
    ),
    (
        LineIcon::Message,
        "Answers, Hidden Tabs and Quotas",
        "focus_controls",
    ),
    (LineIcon::CheckCircle, "Review Changes", "review_changes"),
    (LineIcon::Gauge, "Supervisor", "supervisor"),
    (LineIcon::Columns, "Equalize Split Sizes", "equalize_splits"),
    (LineIcon::ArrowRight, "Cycle Split Next", "cycle_pane_next"),
    (
        LineIcon::ArrowLeft,
        "Cycle Split Previous",
        "cycle_pane_prev",
    ),
    (LineIcon::ToStart, "Previous Tab", "prev_tab"),
    (LineIcon::ToEnd, "Next Tab", "next_tab"),
    (LineIcon::Sidebar, "Toggle Left Sidebar", "toggle_sidebar"),
    (
        LineIcon::Zap,
        "Jump to Waiting AI Agent",
        "jump_waiting_agent",
    ),
    (LineIcon::FolderPlus, "New Project / Space", "new_project"),
    (LineIcon::Search, "Focus Sidebar Search", "focus_search"),
    (LineIcon::Eraser, "Clear Terminal", "clear_terminal"),
    (LineIcon::Gear, "Open Settings", "open_settings"),
    (LineIcon::Refresh, "Reload Config", "reload_config"),
];
const SHORTCUT_ROW_H: f32 = 28.0;
const SHORTCUT_ROW_GAP: f32 = 4.0;
/// Header above the shortcut list, which stays put while the list scrolls.
const SHORTCUT_HEADER_H: f32 = 18.0;

/// Height of the Appearance content, first header to footnote.
fn appearance_content_h() -> f32 {
    let theme_rows = rulo_core::themes::theme_infos().len().div_ceil(2) as f32;
    let icon_rows = crate::app_icon::VARIANTS.len().div_ceil(ICON_COLS) as f32;
    MODE_ROWS_H + 20.0 + theme_rows * (THEME_CARD_H + THEME_CARD_GAP) + 16.0 // themes
        + 22.0 + 36.0 + 48.0 // accent + tint
        + 22.0 + icon_rows * (ICON_CELL_H + ICON_CELL_GAP) + 18.0 // app icon
}

/// Height of the Notifications content, first row (or permission alert) to the footnotes.
/// The events a notification can be about, two in each row.
const EVENT_ROWS: f32 = 3.0;

fn notifications_content_h(notification_auth: rulo_notify::NotificationAuthStatus) -> f32 {
    let agent_rows = 5usize.div_ceil(2) as f32;
    let perm_banner_h = if notification_auth.needs_system_settings() {
        46.0 + 12.0
    } else {
        0.0
    };
    let unbundled_note_h = if notification_auth == rulo_notify::NotificationAuthStatus::Unbundled {
        16.0
    } else {
        0.0
    };
    perm_banner_h - SETTINGS_ROWS_LEAD
        + 34.0 // notifications
        + EVENT_ROWS * EVENT_ROW_H + 34.0 + SETTINGS_GROUP_GAP
        + 34.0 * 2.0 + SETTINGS_GROUP_GAP // balloons
        + 34.0 * 3.0 + SETTINGS_GROUP_GAP // sounds, volume, repeat
        + 18.0 // agent sounds header
        + agent_rows * AGENT_SOUND_ROW_H
        + 12.0
        + 18.0
        + unbundled_note_h
}

/// How far `tab` scrolls: its content height minus what the card shows at `window_height`.
/// The General rows fit the card at the smallest window.
pub(crate) fn settings_max_scroll(
    tab: SettingsTab,
    window_height: f32,
    notification_auth: rulo_notify::NotificationAuthStatus,
) -> f32 {
    let card_h = 544.0f32.min(window_height - 44.0);
    let visible_h = (card_h - 48.0 - 98.0).max(1.0);
    let content_h = match tab {
        SettingsTab::Appearance => appearance_content_h(),
        SettingsTab::Notifications => notifications_content_h(notification_auth),
        SettingsTab::Shortcuts => {
            SHORTCUT_HEADER_H
                + EDITABLE_SHORTCUTS.len() as f32 * (SHORTCUT_ROW_H + SHORTCUT_ROW_GAP)
                + 4.0
        }
        // The rows, and the tip under them.
        SettingsTab::Panes => {
            let rows = WorkingAnimation::ALL.len().div_ceil(WORKING_GRID_COLS);
            let grid_h =
                rows as f32 * WORKING_CARD_H + rows.saturating_sub(1) as f32 * WORKING_GRID_GAP;
            PANE_ROWS * GENERAL_ROW_H + grid_h + 12.0 + 24.0 - SETTINGS_ROWS_LEAD
        }
        SettingsTab::General => 0.0,
    };
    (content_h - visible_h).max(0.0)
}

fn agent_short_name(agent: AgentKind) -> &'static str {
    match agent {
        AgentKind::Agy => "Antigravity",
        AgentKind::Claude => "Claude",
        AgentKind::Codex => "Codex",
        AgentKind::OpenCode => "OpenCode",
        AgentKind::Gemini => "Gemini",
        AgentKind::Shell => "Shell",
    }
}

/// `theme` for controls whose main switch is off.
fn resting_theme(theme: &Theme) -> Theme {
    Theme {
        text_primary: theme.text_muted,
        text_secondary: theme.text_muted,
        accent_orange: theme.accent_orange.with_alpha(0.40),
        ..theme.clone()
    }
}

fn draw_settings_section_header(
    dl: &mut DrawList,
    atlas: &mut GlyphAtlas,
    theme: &Theme,
    clip: Rect,
    x: f32,
    y: f32,
    title: &str,
) {
    dl.text_vcentered(
        atlas,
        x,
        y,
        title,
        FontFace::UiSmall,
        theme.text_secondary,
        Some(clip),
    );
}

fn draw_settings_row_label(
    dl: &mut DrawList,
    atlas: &mut GlyphAtlas,
    icons: &IconAtlas,
    theme: &Theme,
    clip: Rect,
    x: f32,
    cy: f32,
    icon: LineIcon,
    label: &str,
) {
    let ink = theme.text_secondary;
    dl.icon_tinted(
        icons,
        x + 7.5,
        cy,
        15.0,
        IconId::Line(icon),
        ink,
        Some(clip),
    );
    dl.text_vcentered(
        atlas,
        x + 21.0,
        cy,
        label,
        FontFace::UiRegular,
        theme.text_primary,
        Some(clip),
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_stepper_row(
    dl: &mut DrawList,
    hits: &mut Vec<HitRegion>,
    theme: &Theme,
    atlas: &mut GlyphAtlas,
    icons: &IconAtlas,
    clip: Rect,
    left_x: f32,
    right_edge: f32,
    y: f32,
    icon: LineIcon,
    label: &str,
    value: &str,
    dec_target: HitTarget,
    inc_target: HitTarget,
    mouse_pos: (f32, f32),
) {
    let (mx, my) = mouse_pos;
    let row_h = 28.0;
    let row_cy = y + row_h * 0.5;
    draw_settings_row_label(dl, atlas, icons, theme, clip, left_x, row_cy, icon, label);
    let dec = Rect::new(right_edge - 122.0, y, 28.0, row_h);
    let val_r = Rect::new(right_edge - 92.0, y, 62.0, row_h);
    let inc = Rect::new(right_edge - 28.0, y, 28.0, row_h);

    for (r, sym, target) in [(dec, '−', dec_target), (inc, '+', inc_target)] {
        let Some(vis) = intersect_rect(r, clip) else {
            continue;
        };
        dl.rounded_rect(
            r,
            6.0,
            if vis.contains(mx, my) {
                theme.pill_active_bg
            } else {
                theme.pill_bg
            },
            theme.control_active_border,
            1.0,
            Some(clip),
        );
        dl.glyph_centered_in(
            atlas,
            r,
            sym,
            FontFace::UiMedium,
            theme.text_primary,
            Some(vis),
        );
        hits.push(HitRegion { rect: vis, target });
    }
    if let Some(val_vis) = intersect_rect(val_r, clip) {
        dl.text_centered_in(
            atlas,
            val_r,
            value,
            FontFace::UiSmall,
            theme.text_secondary,
            Some(val_vis),
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_toggle_row(
    dl: &mut DrawList,
    hits: &mut Vec<HitRegion>,
    theme: &Theme,
    atlas: &mut GlyphAtlas,
    icons: &IconAtlas,
    clip: Rect,
    left_x: f32,
    right_edge: f32,
    y: f32,
    icon: LineIcon,
    label: &str,
    enabled: bool,
    target: HitTarget,
    mouse_pos: (f32, f32),
) {
    let (mx, my) = mouse_pos;
    let row_cy = y + 14.0;
    draw_settings_row_label(dl, atlas, icons, theme, clip, left_x, row_cy, icon, label);
    let pill = Rect::new(right_edge - 44.0, row_cy - 11.0, 44.0, 22.0);
    let Some(vis) = intersect_rect(pill, clip) else {
        return;
    };
    let bg = if enabled {
        theme.accent_orange
    } else if vis.contains(mx, my) {
        theme.pill_active_bg
    } else {
        theme.toggle_off_bg
    };
    dl.rounded_rect(
        pill,
        11.0,
        bg,
        theme.border,
        if enabled { 0.0 } else { 1.0 },
        Some(clip),
    );
    let knob_x = if enabled {
        pill.x + pill.w - 11.0
    } else {
        pill.x + 11.0
    };
    dl.circle(knob_x, row_cy, 8.0, theme.toggle_knob, Some(clip));
    hits.push(HitRegion { rect: vis, target });
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_folder_tab_content(
    dl: &mut DrawList,
    atlas: &mut GlyphAtlas,
    icons: &IconAtlas,
    theme: &Theme,
    tab_rect: Rect,
    is_active: bool,
    agent: AgentKind,
    title: &str,
    status: AgentStatus,
    is_zoomed: bool,
    git_branch: Option<&str>,
    git_added: u32,
    git_deleted: u32,
    pane_badges: &[(AgentKind, AgentStatus)],
    tab_bg: Rgba,
    anim_time_secs: f32,
    reduce_motion: bool,
    // Where the changed lines ended up, if they fit.
    changes_rect: &mut Option<Rect>,
) -> bool {
    let mut animating = false;
    let tab_cy = tab_rect.y + tab_rect.h * 0.5;
    let icon_alpha = if is_active { 1.0 } else { 0.85 };
    let (shown, overflow) = super::titlebar::pane_avatar_stack(pane_badges.len());
    let title_start = if shown > 0 {
        // Split tab: crisp overlapping avatars (leftmost on top). Active/blocked panes wear
        // RULO's orbital halo instead of noisy corner dots; done/idle icons stay clean.
        const STEP: f32 = 14.0;
        for (i, &(pane_agent, pane_status)) in pane_badges[..shown].iter().enumerate().rev() {
            let cx = tab_rect.x + 15.0 + i as f32 * STEP;
            dl.circle(cx, tab_cy, 9.2, tab_bg.with_alpha(0.65), Some(tab_rect));
            dl.agent_icon(
                icons,
                cx,
                tab_cy,
                13.0,
                pane_agent,
                icon_alpha,
                Some(tab_rect),
            );
            if draw_icon_orbital_halo(
                dl,
                theme,
                tab_rect,
                cx,
                tab_cy,
                pane_agent,
                pane_status,
                anim_time_secs + i as f32 * 0.37,
                reduce_motion,
            ) {
                animating = true;
            }
        }
        let mut end = tab_rect.x + 15.0 + (shown - 1) as f32 * STEP + 9.5;
        if overflow > 0 {
            let more = format!("+{overflow}");
            dl.text_vcentered(
                atlas,
                end + 2.0,
                tab_cy,
                &more,
                FontFace::UiTiny,
                theme.text_dim,
                Some(tab_rect),
            );
            end += atlas.measure_text(FontFace::UiTiny, &more) + 3.0;
        }
        end + 6.0
    } else {
        dl.agent_icon(
            icons,
            tab_rect.x + 15.0,
            tab_cy,
            14.0,
            agent,
            icon_alpha,
            Some(tab_rect),
        );
        if draw_icon_orbital_halo(
            dl,
            theme,
            tab_rect,
            tab_rect.x + 15.0,
            tab_cy,
            agent,
            status,
            anim_time_secs,
            reduce_motion,
        ) {
            animating = true;
        }
        tab_rect.x + 28.0
    };

    // Right-aligned badges inside folder tab: [ZOOM] [git chip] (NO close 'x'!)
    let mut right_cursor = tab_rect.x + tab_rect.w - 9.0;

    if is_zoomed && tab_rect.w >= 120.0 {
        let zr = Rect::new(right_cursor - 36.0, tab_cy - 8.0, 36.0, 16.0);
        dl.text_centered_in(
            atlas,
            zr,
            "ZOOM",
            FontFace::UiTiny,
            theme.accent_orange,
            Some(zr),
        );
        right_cursor -= 42.0;
    }

    let title_face = if is_active {
        FontFace::UiMedium
    } else {
        FontFace::UiRegular
    };
    if let Some(branch) = git_branch.filter(|b| !b.is_empty()) {
        let title_w = atlas.measure_text(title_face, title);
        (right_cursor, *changes_rect) = draw_tab_git_chip(
            dl,
            atlas,
            theme,
            tab_rect,
            right_cursor,
            title_start + 64.0,
            title_start + title_w,
            branch,
            git_added,
            git_deleted,
            is_active,
        );
    }

    let title_budget = (right_cursor - title_start - 4.0).max(20.0);
    dl.text_vcentered_truncated(
        atlas,
        title_start,
        tab_cy,
        title_budget,
        title,
        title_face,
        if is_active {
            theme.text_primary
        } else {
            theme.text_secondary
        },
        Some(tab_rect),
    );
    animating
}

/// One quiet capsule with the branch and its diff: `⎇ main │ +2.5k -1.2k`. Counts are
/// shortened (the tooltip has the exact ones), and when the tab is tight the branch name
/// goes first, then the whole chip, so the title never gets squeezed. Returns the new
/// right edge for the content to its left, and where the counts are.
#[allow(clippy::too_many_arguments)]
fn draw_tab_git_chip(
    dl: &mut DrawList,
    atlas: &mut GlyphAtlas,
    theme: &Theme,
    tab_rect: Rect,
    right_x: f32,
    min_left_x: f32,
    title_end: f32,
    branch: &str,
    git_added: u32,
    git_deleted: u32,
    is_active: bool,
) -> (f32, Option<Rect>) {
    use super::titlebar::{GitChipFit, branch_name_width, compact_count, fit_git_chip};
    const GAP: f32 = 4.0;
    const SEP: f32 = 7.0;

    let face = FontFace::UiTiny;
    let glyph = NF_GIT_BRANCH.to_string();
    let add_s = (git_added > 0).then(|| format!("+{}", compact_count(git_added)));
    let del_s = (git_deleted > 0).then(|| format!("-{}", compact_count(git_deleted)));

    let glyph_w = atlas.measure_text(face, &glyph);
    let add_w = add_s
        .as_deref()
        .map_or(0.0, |t| atlas.measure_text(face, t));
    let del_w = del_s
        .as_deref()
        .map_or(0.0, |t| atlas.measure_text(face, t));
    let has_diff = add_s.is_some() || del_s.is_some();
    let diff_w = add_w
        + del_w
        + if add_s.is_some() && del_s.is_some() {
            GAP
        } else {
            0.0
        };

    let fixed_w = glyph_w + GAP + if has_diff { SEP + diff_w } else { 0.0 };
    let name_budget = branch_name_width(
        right_x - title_end - fixed_w - 12.0,
        atlas.measure_text(face, branch),
    );
    let branch_label = truncated_text(atlas, face, branch, name_budget);
    let name_w = atlas.measure_text(face, &branch_label);
    let full_w = fixed_w + name_w;
    let diff_only_w = if has_diff {
        glyph_w + GAP + diff_w
    } else {
        f32::INFINITY
    };
    let fit = fit_git_chip(right_x - min_left_x, full_w, diff_only_w);
    let chip_w = match fit {
        GitChipFit::Full => full_w,
        GitChipFit::DiffOnly => diff_only_w,
        GitChipFit::Hidden => return (right_x, None),
    };

    let cy = tab_rect.y + tab_rect.h * 0.5;
    let fade = if is_active { 1.0 } else { 0.7 };
    let chip = Rect::new(right_x - chip_w, cy - 8.5, chip_w, 17.0);
    let text_col = theme
        .branch_chip_text
        .with_alpha(theme.branch_chip_text.a * fade);
    let mut x = chip.x;
    dl.text_vcentered(atlas, x, cy, &glyph, face, text_col, Some(chip));
    x += glyph_w + GAP;
    if fit == GitChipFit::Full {
        dl.text_vcentered(atlas, x, cy, &branch_label, face, text_col, Some(chip));
        x += name_w;
        if has_diff {
            x += SEP;
        }
    }
    let counts = has_diff.then(|| Rect::new(x - 3.0, chip.y, diff_w + 6.0, chip.h));
    if let Some(t) = add_s.as_deref() {
        dl.text_vcentered(
            atlas,
            x,
            cy,
            t,
            face,
            theme.status_done.with_alpha(fade),
            Some(chip),
        );
        x += add_w + GAP;
    }
    if let Some(t) = del_s.as_deref() {
        dl.text_vcentered(
            atlas,
            x,
            cy,
            t,
            face,
            theme.status_failed.with_alpha(fade),
            Some(chip),
        );
    }
    (chip.x - 8.0, counts)
}

/// Subtle macOS Dock-style luminous micro-bar underneath a tab's agent icon when active
/// or needing attention (zero overlap with adjacent icons in split-tab stacks).
#[allow(clippy::too_many_arguments)]
fn draw_icon_orbital_halo(
    dl: &mut DrawList,
    theme: &Theme,
    tab_rect: Rect,
    cx: f32,
    cy: f32,
    agent: AgentKind,
    status: AgentStatus,
    anim_time_secs: f32,
    reduce_motion: bool,
) -> bool {
    let bar_y = cy + 8.5;
    match status {
        AgentStatus::Working => {
            let color = if agent.is_ai_agent() {
                let [r, g, b] = agent.brand_rgb();
                theme.visible_mark(Rgba::new(r, g, b, 1.0))
            } else {
                theme.accent_orange
            };
            let (w, alpha) = if reduce_motion {
                (8.0, 0.85)
            } else {
                let wave = (anim_time_secs * 3.2).sin() * 0.5 + 0.5;
                (5.5 + 4.0 * wave, 0.45 + 0.50 * wave)
            };
            dl.rounded_rect(
                Rect::new(cx - w * 0.5, bar_y, w, 1.6),
                0.8,
                color.with_alpha(alpha),
                Rgba::TRANSPARENT,
                0.0,
                Some(tab_rect),
            );
            !reduce_motion
        }
        AgentStatus::Blocked => {
            // Steady on purpose: an approval can wait for hours, and a pulse here would keep
            // the whole window redrawing for as long.
            dl.rounded_rect(
                Rect::new(cx - 4.0, bar_y, 8.0, 1.6),
                0.8,
                theme.status_waiting.with_alpha(0.93),
                Rgba::TRANSPARENT,
                0.0,
                Some(tab_rect),
            );
            false
        }
        AgentStatus::Failed | AgentStatus::RateLimited => {
            dl.rounded_rect(
                Rect::new(cx - 4.0, bar_y, 8.0, 1.6),
                0.8,
                theme.status_failed.with_alpha(0.85),
                Rgba::TRANSPARENT,
                0.0,
                Some(tab_rect),
            );
            false
        }
        AgentStatus::Done | AgentStatus::Idle => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appearance_scroll_range_fits_every_theme_row() {
        let auth = rulo_notify::NotificationAuthStatus::Authorized;
        let max = settings_max_scroll(SettingsTab::Appearance, 840.0, auth);
        assert!(max.is_finite() && max >= 0.0);
        // 12+ themes cannot fit the standard body without scrolling.
        assert!(max > 0.0);
    }

    #[test]
    fn every_shortcut_has_its_own_icon() {
        let icons: HashSet<_> = EDITABLE_SHORTCUTS.iter().map(|(icon, ..)| *icon).collect();
        assert_eq!(icons.len(), EDITABLE_SHORTCUTS.len());
    }

    #[test]
    fn accent_presets_are_valid_hex_colours() {
        for hex in ACCENT_PRESETS {
            assert!(rulo_core::parse_hex_color(hex).is_some(), "{hex}");
        }
    }

    #[test]
    fn notifications_scroll_further_when_less_fits() {
        use rulo_notify::NotificationAuthStatus::*;
        let notifications_max_scroll =
            |h, auth| settings_max_scroll(SettingsTab::Notifications, h, auth);
        let full_height = notifications_max_scroll(840.0, Authorized);
        assert!(notifications_max_scroll(480.0, Authorized) > full_height);
        assert!(
            notifications_max_scroll(480.0, Unbundled)
                > notifications_max_scroll(480.0, Authorized)
        );
        assert!(
            notifications_max_scroll(480.0, Denied) > notifications_max_scroll(480.0, Unbundled)
        );
    }
}
