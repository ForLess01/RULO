use super::*;
use rulo_core::{is_es, tr};

pub(super) fn draw_sidebar(f: &mut Frame<'_>) {
    if f.inp.chrome.activity_open() {
        draw_activity(f);
    } else if !f.inp.chrome.sidebar_expanded {
        compact_rail::draw_compact_rail(f);
    } else if f.sidebar_w > 0.0 {
        expanded_sidebar::draw_expanded_sidebar(f);
    }
}

/// Project the current sessions rather than retaining prompts, drafts or terminal output.
fn draw_activity(f: &mut Frame<'_>) {
    let theme = f.inp.theme;
    let dl = &mut *f.inp.dl;
    let atlas = &mut *f.inp.atlas;
    let clip = Rect::new(
        0.0,
        TOPBAR_H + 48.0,
        f.sidebar_w - 1.0,
        (f.inp.height - TOPBAR_H - 48.0).max(0.0),
    );
    let back = Rect::new(12.0, TOPBAR_H + 8.0, clip.w - 24.0, 30.0);
    dl.rounded_rect(
        back,
        7.0,
        if back.contains(f.mx, f.my) {
            theme.row_selected_bg
        } else {
            theme.pill_active_bg
        },
        theme.control_active_border,
        1.0,
        None,
    );
    dl.text_centered_in(
        atlas,
        back,
        tr("Return to workspace", "Volver al espacio de trabajo"),
        FontFace::UiSmall,
        theme.text_primary,
        Some(back),
    );
    f.hits.push(HitRegion {
        rect: back,
        target: HitTarget::ToggleActivity,
    });
    f.sidebar_list_rect = Some(clip);
    let scroll = f.inp.chrome.sidebar_scroll;
    let mut y = clip.y - scroll;
    let view = f.inp.view;
    for (pending, label, empty) in [
        (
            true,
            tr("Needs review", "Requiere revisión"),
            tr("Nothing needs review", "Nada requiere revisión"),
        ),
        (
            false,
            tr("Recently finished", "Recién finalizadas"),
            tr("No finished sessions", "No hay sesiones finalizadas"),
        ),
    ] {
        let mut rows: Vec<_> = view
            .sessions
            .iter()
            .filter(|s| {
                !s.archived
                    && if pending {
                        s.status.is_waiting()
                    } else {
                        s.status == AgentStatus::Done
                    }
            })
            .collect();
        if !pending {
            rows.sort_by(|a, b| a.elapsed_secs.total_cmp(&b.elapsed_secs));
        }
        dl.text_vcentered_truncated(
            atlas,
            16.0,
            y + 14.0,
            clip.w - 32.0,
            &format!("{label}  {}", rows.len()),
            FontFace::UiMedium,
            theme.text_primary,
            Some(clip),
        );
        y += 32.0;
        if rows.is_empty() {
            dl.text_vcentered(
                atlas,
                16.0,
                y + 12.0,
                empty,
                FontFace::UiSmall,
                theme.text_secondary,
                Some(clip),
            );
            y += 28.0;
        }
        for s in rows {
            let r = Rect::new(8.0, y, clip.w - 16.0, 64.0);
            y += 68.0;
            let Some(vis) = intersect_rect(r, clip) else {
                continue;
            };
            let selected = view.focused_pane_id() == Some(s.pane_id.as_str());
            let hover = !f.inp.settings_open && vis.contains(f.mx, f.my);
            if selected || hover {
                dl.rounded_rect(
                    r,
                    7.0,
                    if selected {
                        theme.row_selected_bg
                    } else {
                        theme.row_hover_bg
                    },
                    if selected {
                        theme.row_selected_border
                    } else {
                        Rgba::TRANSPARENT
                    },
                    1.0,
                    Some(vis),
                );
            }
            let age = expanded_sidebar::short_elapsed(s.elapsed_secs);
            let aw = atlas.measure_text(FontFace::UiTiny, &age);
            let x = r.x + 8.0;
            dl.text_vcentered_truncated(
                atlas,
                x,
                r.y + 13.0,
                r.w - 24.0 - aw,
                &s.project,
                FontFace::UiTiny,
                theme.text_secondary,
                Some(vis),
            );
            dl.text_vcentered(
                atlas,
                r.x + r.w - 8.0 - aw,
                r.y + 13.0,
                &age,
                FontFace::UiTiny,
                theme.text_secondary,
                Some(vis),
            );
            dl.text_vcentered_truncated(
                atlas,
                x,
                r.y + 31.0,
                r.w - 16.0,
                s.display_title(),
                FontFace::UiSmall,
                theme.text_primary,
                Some(vis),
            );
            dl.text_vcentered_truncated(
                atlas,
                x,
                r.y + 50.0,
                r.w - 16.0,
                review_reason(s),
                FontFace::UiSmall,
                expanded_sidebar::status_text_color(theme, s.status),
                Some(vis),
            );
            f.hits.push(HitRegion {
                rect: vis,
                target: HitTarget::ActivityRow(s.pane_id.clone()),
            });
        }
        y += 12.0;
    }
    f.sidebar_max_scroll = (y + scroll - clip.y - clip.h).max(0.0);
}

/// Mute toggle, shared by the expanded footer and the compact rail.
pub(super) fn draw_sound_button(f: &mut Frame<'_>, rect: Rect) {
    let theme = f.inp.theme;
    let hover = !f.inp.settings_open && rect.contains(f.mx, f.my);
    let dl = &mut *f.inp.dl;
    if hover {
        dl.rounded_rect(rect, 7.0, theme.pill_hover_bg, Rgba::TRANSPARENT, 0.0, None);
    }
    dl.icon_centered(
        f.inp.icons,
        rect.x + rect.w * 0.5,
        rect.y + rect.h * 0.5,
        15.0,
        if f.inp.config.sound_enabled {
            IconId::SoundOn
        } else {
            IconId::SoundOff
        },
        if hover { 1.0 } else { 0.85 },
        None,
    );
    f.hits.push(HitRegion {
        rect,
        target: HitTarget::SoundToggleBtn,
    });
}

/// Width of the Supervisor button: an icon, plus the count while there are conflicts.
pub(super) fn supervisor_button_width(f: &mut Frame<'_>) -> f32 {
    match f.inp.view.conflicts.len() {
        0 => 26.0,
        n => 32.0 + f.inp.atlas.measure_text(FontFace::UiSmall, &n.to_string()),
    }
}

/// Opens the Supervisor on its conflicts. It is always there, unlike the notice, and also counts
/// the conflicts that are not urgent enough for one.
pub(super) fn draw_supervisor_button(f: &mut Frame<'_>, rect: Rect) {
    let theme = f.inp.theme;
    let conflicts = &f.inp.view.conflicts;
    let n = conflicts.len();
    let hover = !f.inp.settings_open && rect.contains(f.mx, f.my);
    let color = if conflicts.iter().any(|c| c.what.is_urgent()) {
        theme.status_waiting
    } else if hover {
        theme.text_primary
    } else {
        theme.text_secondary
    };
    let dl = &mut *f.inp.dl;
    let cy = rect.y + rect.h * 0.5;
    if hover {
        dl.rounded_rect(rect, 7.0, theme.pill_hover_bg, Rgba::TRANSPARENT, 0.0, None);
    }
    let icon_x = if n == 0 {
        rect.x + rect.w * 0.5
    } else {
        rect.x + 13.0
    };
    let icon = IconId::Line(LineIcon::TriangleAlert);
    dl.icon_tinted(f.inp.icons, icon_x, cy, 14.5, icon, color, None);
    if n > 0 {
        dl.text_vcentered(
            f.inp.atlas,
            rect.x + 24.0,
            cy,
            &n.to_string(),
            FontFace::UiSmall,
            color,
            None,
        );
    }
    if hover {
        let state = match n {
            0 => tr(
                "No conflicts between agents",
                "Sin conflictos entre agentes",
            )
            .to_owned(),
            n if is_es() => {
                if n == 1 {
                    "1 conflicto entre agentes".to_owned()
                } else {
                    format!("{n} conflictos entre agentes")
                }
            }
            n => format!("{} between agents", counted(n, "conflict")),
        };
        side_tooltip(f, rect, tr("Supervisor", "Supervisor").to_owned(), state);
    }
    f.hits.push(HitRegion {
        rect,
        target: HitTarget::SupervisorOpen,
    });
}

/// Hover card beside the sidebar, level with `anchor`.
pub(super) fn side_tooltip(f: &mut Frame<'_>, anchor: Rect, line1: String, line2: String) {
    let (w, h) = tooltip_size(f.inp.atlas, &line1, &line2);
    let y = (anchor.y + (anchor.h - h) * 0.5)
        .clamp(TOPBAR_H + 6.0, (f.inp.height - h - 6.0).max(TOPBAR_H + 6.0));
    f.deferred_tooltip = Some((Rect::new(f.sidebar_w + 8.0, y, w, h), line1, line2));
}

/// Remote Control services plus mirror clients running now.
pub(super) fn remote_active_count(f: &Frame<'_>) -> usize {
    remote_control::active_count(&f.inp.view.remote_controls) + f.inp.view.mirror_clients
}

/// Width of the Remote Control button: an icon, plus the count while something is active.
pub(super) fn remote_button_width(f: &mut Frame<'_>) -> f32 {
    match remote_active_count(f) {
        0 => 26.0,
        n => 32.0 + f.inp.atlas.measure_text(FontFace::UiSmall, &n.to_string()),
    }
}

/// Remote Control indicator: quiet while nothing runs, otherwise the icon and the number of
/// active services in the colour of their state. Opens the global list.
pub(super) fn draw_remote_button(f: &mut Frame<'_>, rect: Rect) {
    let theme = f.inp.theme;
    let icons = f.inp.icons;
    let n = remote_active_count(f);
    let tone = remote_control::global_tone(&f.inp.view.remote_controls, f.inp.view.mirror_clients);
    let color = remote_control::tone_color(theme, tone);
    let lit = f.inp.remote_ui.global_open || (!f.inp.settings_open && rect.contains(f.mx, f.my));
    let dl = &mut *f.inp.dl;
    let cy = rect.y + rect.h * 0.5;
    let icon_x = rect.x + 13.0;
    if lit {
        dl.rounded_rect(rect, 7.0, theme.pill_hover_bg, Rgba::TRANSPARENT, 0.0, None);
    }
    if n == 0 {
        let alpha = if lit { 1.0 } else { 0.55 };
        dl.icon_centered(icons, icon_x, cy, 14.5, IconId::Phone, alpha, None);
    } else {
        dl.icon_centered(icons, icon_x, cy, 14.5, IconId::Phone, 1.0, None);
        dl.text_vcentered(
            f.inp.atlas,
            rect.x + 24.0,
            cy,
            &n.to_string(),
            FontFace::UiSmall,
            color,
            None,
        );
        // Only the short connecting phase moves; a live service is a steady colour.
        if tone == remote_control::Tone::Amber
            && remote_control::draw_signal_waves(
                dl,
                icon_x,
                cy,
                7.2,
                13.0,
                color,
                f.inp.anim_time_secs,
                f.inp.reduce_motion,
                Some(rect),
            )
        {
            f.needs_smooth_anim = true;
        }
    }
    f.hits.push(HitRegion {
        rect,
        target: HitTarget::RemoteGlobal,
    });
    f.remote_global_anchor = Some(rect);
}
