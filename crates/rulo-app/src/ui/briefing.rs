//! The card that tells what happened in a session while the user was away.

use super::panel::draw_button;
use super::*;
use crate::panel::{Button, Do};

const WIDTH: f32 = 330.0;
const PAD: f32 = 14.0;
const LINE: f32 = 17.0;

/// Draws it over the corner of the panes. Returns the regions it takes.
pub(super) fn draw_briefing(
    dl: &mut DrawList,
    atlas: &mut GlyphAtlas,
    icons: &IconAtlas,
    theme: &Theme,
    session: &SessionView,
    main: Rect,
    mouse: (f32, f32),
) -> Vec<HitRegion> {
    let told = session.work.as_ref().and_then(|w| w.away.as_ref());
    let Some(told) = told.filter(|_| main.w >= 220.0) else {
        return Vec::new();
    };
    let w = WIDTH.min(main.w - 24.0);
    let face = FontFace::UiSmall;
    let mut lines: Vec<(String, Rgba, f32)> = Vec::new();
    let mut block = |label: &str, texts: &[String], color: Rgba| {
        let texts: Vec<_> = texts.iter().filter(|t| !t.is_empty()).collect();
        if texts.is_empty() {
            return;
        }
        lines.push((label.to_owned(), theme.text_muted, 7.0));
        lines.extend(texts.into_iter().map(|t| (t.clone(), color, 0.0)));
    };
    let attention: Vec<String> = told
        .attention
        .iter()
        .map(|t| rulo_core::translate_status_text(t).into_owned())
        .collect();
    block(
        rulo_core::tr("Needs you", "Te necesita"),
        &attention,
        theme.status_waiting,
    );
    block(
        rulo_core::tr("Objective", "Objetivo"),
        &[told.objective.clone()],
        theme.text_primary,
    );
    block(
        rulo_core::tr("Done", "Listo"),
        &told.done,
        theme.text_primary,
    );
    block(
        rulo_core::tr("Pending", "Pendiente"),
        &told.pending,
        theme.text_secondary,
    );

    let head = 34.0;
    let foot = 38.0;
    let room = main.h - 24.0 - head - foot;
    let (mut body, mut shown) = (0.0, 0);
    for (_, _, gap) in &lines {
        if body + gap + LINE > room {
            break;
        }
        body += gap + LINE;
        shown += 1;
    }
    let h = head + body + foot;
    let card = Rect::new(main.x + main.w - w - 12.0, main.y + main.h - h - 12.0, w, h);
    let mut hits = Vec::new();
    let mut hit = |rect, target| hits.push(HitRegion { rect, target });
    let theme = &popover_surface(dl, theme, card, SURFACE_RADIUS);
    hit(card, HitTarget::BriefingCard);

    let cy = card.y + 19.0;
    let away = orbital::format_remaining(told.away_secs);
    let title = if rulo_core::is_es() {
        format!("Mientras no estabas  ·  {away}")
    } else {
        format!("While you were away  ·  {away}")
    };
    let room = w - PAD * 2.0 - 24.0;
    let (x, face_title) = (card.x + PAD, FontFace::UiMedium);
    dl.text_vcentered_truncated(
        atlas,
        x,
        cy,
        room,
        &title,
        face_title,
        theme.text_primary,
        Some(card),
    );
    let close = Rect::new(card.x + w - 32.0, cy - 11.0, 22.0, 22.0);
    let hover = close.contains(mouse.0, mouse.1);
    let tint = if hover {
        theme.text_primary
    } else {
        theme.text_muted
    };
    let icon = IconId::Line(LineIcon::Close);
    let at = close.x + 11.0;
    dl.icon_tinted(icons, at, cy, 12.0, icon, tint, Some(card));
    let pane = || session.pane_id.clone();
    hit(close, HitTarget::BriefingClose(pane()));

    let mut y = card.y + head;
    for (text, color, gap) in lines.iter().take(shown) {
        y += gap;
        let room = w - PAD * 2.0;
        let middle = y + LINE * 0.5;
        dl.text_vcentered_truncated(atlas, x, middle, room, text, face, *color, Some(card));
        y += LINE;
    }

    let row = Rect::new(card.x, card.y + h - foot + 2.0, w, foot - 4.0);
    let mut right = card.x + w - PAD;
    for (label, target) in [
        (
            rulo_core::tr("Details", "Detalles"),
            HitTarget::BriefingDetails(pane()),
        ),
        (
            rulo_core::tr("See Changes", "Ver cambios"),
            HitTarget::BriefingChanges(pane()),
        ),
    ] {
        // Only its label is used; the pointer finds the target.
        let button = Button::new(label, Do::TakeCheckpoint);
        let drawn = draw_button(
            dl, atlas, theme, &button, false, false, right, row, card, mouse,
        );
        hit(drawn, target);
        right = drawn.x - 6.0;
    }
    hits
}
