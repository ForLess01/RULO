//! The "Connect phone" sheet: what is ready, what is missing and the command to run.

use super::*;
use crate::icons::LineIcon;
use crate::phone_setup::{Step, StepState};

const W: f32 = 520.0;
const PAD: f32 = 20.0;
const HEADER_H: f32 = 52.0;
const STEP_H: f32 = 50.0;
const COMMAND_H: f32 = 36.0;
const FOOTER_H: f32 = 52.0;

pub(super) fn draw_phone_setup(f: &mut Frame<'_>, pointer: (f32, f32)) {
    let Some(setup) = &f.inp.chrome.phone else {
        return;
    };
    let (width, height) = (f.inp.width, f.inp.height);
    let mirrors = &f.inp.view.mirrors;
    let icons = f.inp.icons;
    let dl = &mut *f.inp.dl;
    let atlas = &mut *f.inp.atlas;
    let hits = &mut f.hits;

    dl.end_panel();
    let full = Rect::new(0.0, 0.0, width, height);
    dl.rect(full, f.inp.theme.modal_scrim, None);
    hits.push(HitRegion {
        rect: full,
        target: HitTarget::PhoneClose,
    });
    let w = W.min(width - 32.0);
    let h = HEADER_H + STEP_H * 5.0 + COMMAND_H + 14.0 + FOOTER_H;
    let card = Rect::new(
        ((width - w) * 0.5).round(),
        ((height - h) * 0.5).max(8.0).round(),
        w,
        h,
    );
    let theme = &popover_surface(dl, f.inp.theme, card, SHEET_RADIUS);
    let clip = Some(card);
    hits.push(HitRegion {
        rect: card,
        target: HitTarget::PhoneCard,
    });

    let header_cy = card.y + HEADER_H * 0.5;
    dl.icon_centered(
        icons,
        card.x + PAD + 8.0,
        header_cy,
        17.0,
        IconId::Phone,
        1.0,
        clip,
    );
    dl.text_vcentered(
        atlas,
        card.x + PAD + 26.0,
        header_cy,
        rulo_core::tr("Connect phone", "Conectar teléfono"),
        FontFace::UiMedium,
        theme.text_primary,
        clip,
    );
    let close = Rect::new(card.x + card.w - 38.0, header_cy - 12.0, 24.0, 24.0);
    if close.contains(pointer.0, pointer.1) {
        dl.rounded_rect(
            close,
            6.0,
            theme.pill_hover_bg,
            Rgba::TRANSPARENT,
            0.0,
            clip,
        );
    }
    dl.icon_tinted(
        icons,
        close.x + 12.0,
        header_cy,
        14.0,
        IconId::Line(LineIcon::Close),
        theme.text_secondary,
        clip,
    );
    hits.push(HitRegion {
        rect: close,
        target: HitTarget::PhoneClose,
    });
    let body_y = card.y + HEADER_H;
    dl.rect(Rect::new(card.x, body_y, card.w, 1.0), theme.border, clip);

    let Some(checks) = &setup.checks else {
        let body = Rect::new(card.x, body_y, card.w, h - HEADER_H);
        let text = rulo_core::tr("Checking this computer…", "Comprobando este equipo…");
        dl.text_centered_in(atlas, body, text, FontFace::UiSmall, theme.text_muted, clip);
        return;
    };

    let mut button = |dl: &mut DrawList,
                      atlas: &mut GlyphAtlas,
                      right: f32,
                      cy: f32,
                      label: &str,
                      target: HitTarget| {
        let w = atlas.measure_text(FontFace::UiSmall, label) + 24.0;
        let rect = Rect::new(right - w, cy - 13.0, w, 26.0);
        let hover = rect.contains(pointer.0, pointer.1);
        let fill = theme.overlay(if hover { 0.16 } else { 0.08 });
        dl.rounded_rect(rect, 7.0, fill, Rgba::TRANSPARENT, 0.0, clip);
        dl.text_centered_in(
            atlas,
            rect,
            label,
            FontFace::UiSmall,
            theme.text_primary,
            clip,
        );
        hits.push(HitRegion { rect, target });
        rect.x
    };

    let (left, right) = (card.x + PAD, card.x + card.w - PAD);
    let mut y = body_y + 6.0;
    for (n, step) in checks.steps(mirrors).iter().enumerate() {
        let cy = y + STEP_H * 0.5;
        draw_step_mark(dl, atlas, icons, theme, left + 10.0, cy, n + 1, step, card);
        let text_right = match step.action {
            Some((label, action)) => {
                button(dl, atlas, right, cy, label, HitTarget::Phone(action)) - 12.0
            }
            None => right,
        };
        let x = left + 32.0;
        for (dy, text, face, color) in [
            (-9.0, step.title, FontFace::UiSmall, theme.text_primary),
            (
                9.0,
                step.detail.as_str(),
                FontFace::UiTiny,
                theme.text_muted,
            ),
        ] {
            dl.text_vcentered_truncated(atlas, x, cy + dy, text_right - x, text, face, color, clip);
        }
        y += STEP_H;
    }

    let command = Rect::new(left, y + 2.0, right - left, COMMAND_H);
    dl.rounded_rect(command, 8.0, theme.well(0.28), theme.border, 1.0, clip);
    let cy = command.y + COMMAND_H * 0.5;
    let label = if setup.copied {
        rulo_core::tr("Copied", "Copiado")
    } else {
        rulo_core::tr("Copy", "Copiar")
    };
    let copy = HitTarget::Phone(crate::phone_setup::PhoneAction::CopyCommand);
    let copy_x = button(dl, atlas, command.x + command.w - 5.0, cy, label, copy);
    dl.text_vcentered_truncated(
        atlas,
        command.x + 12.0,
        cy,
        copy_x - command.x - 22.0,
        &checks.command(),
        FontFace::UiSmall,
        theme.text_primary,
        clip,
    );

    let cy = card.y + card.h - FOOTER_H * 0.5;
    let again = button(
        dl,
        atlas,
        right,
        cy,
        rulo_core::tr("Check again", "Comprobar de nuevo"),
        HitTarget::PhoneRecheck,
    );
    let (note, color) = match &setup.error {
        Some(err) => (err.as_str(), theme.status_failed),
        None => (
            rulo_core::tr(
                "Notifications on the phone: rulo push setup",
                "Notificaciones en el teléfono: rulo push setup",
            ),
            theme.text_dim,
        ),
    };
    let room = again - left - 12.0;
    dl.text_vcentered_truncated(atlas, left, cy, room, note, FontFace::UiTiny, color, clip);
}

#[allow(clippy::too_many_arguments)]
fn draw_step_mark(
    dl: &mut DrawList,
    atlas: &mut GlyphAtlas,
    icons: &IconAtlas,
    theme: &Theme,
    cx: f32,
    cy: f32,
    number: usize,
    step: &Step,
    card: Rect,
) {
    let (icon, color) = match step.state {
        StepState::Limited => (LineIcon::TriangleAlert, theme.status_waiting),
        StepState::Done | StepState::Missing => {
            // A step keeps its number; the green one is done.
            let (fill, border, color) = if step.state == StepState::Done {
                let fill = theme.card_bg.mix(theme.status_done, 0.16);
                let ink = theme.status_done.readable_on(fill, theme.text_primary);
                (fill, Rgba::TRANSPARENT, ink)
            } else {
                (theme.overlay(0.08), theme.border, theme.text_secondary)
            };
            let circle = Rect::new(cx - 9.0, cy - 9.0, 18.0, 18.0);
            dl.rounded_rect(circle, 9.0, fill, border, 1.0, Some(card));
            let number = number.to_string();
            dl.text_centered_in(atlas, circle, &number, FontFace::UiTiny, color, Some(card));
            return;
        }
    };
    dl.icon_tinted(icons, cx, cy, 17.0, IconId::Line(icon), color, Some(card));
}
