use super::*;

pub(super) fn draw_sidebar(f: &mut Frame<'_>) {
    if !f.inp.chrome.sidebar_expanded {
        compact_rail::draw_compact_rail(f);
    } else if f.sidebar_w > 0.0 {
        expanded_sidebar::draw_expanded_sidebar(f);
    }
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
                orbital::system_reduce_motion(),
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
