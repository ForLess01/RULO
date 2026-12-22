//! Drawing of the right-click menu (state and entries live in `context_menu.rs`).

use super::*;
use crate::context_menu::{ContextEntry, ContextMenu, place};

const ITEM_H: f32 = 26.0;
const SEPARATOR_H: f32 = 9.0;
const PAD: f32 = 5.0;
const LABEL_X: f32 = 30.0;
const MIN_W: f32 = 176.0;

fn entry_height(entry: &ContextEntry) -> f32 {
    match entry {
        ContextEntry::Item { .. } => ITEM_H,
        ContextEntry::Separator => SEPARATOR_H,
    }
}

fn menu_size(atlas: &mut GlyphAtlas, entries: &[ContextEntry]) -> (f32, f32) {
    let mut w = MIN_W;
    let mut h = PAD * 2.0;
    for entry in entries {
        h += entry_height(entry);
        if let ContextEntry::Item {
            label, shortcut, ..
        } = entry
        {
            let keys = shortcut
                .as_ref()
                .map_or(0.0, |s| atlas.measure_text(FontFace::UiSmall, s) + 24.0);
            let label_w = atlas.measure_text(FontFace::UiSmall, label);
            w = w.max(PAD * 2.0 + LABEL_X + label_w + keys + 12.0);
        }
    }
    (w.ceil(), h)
}

/// Draws the open menu above everything else. Its backdrop takes every click outside of it.
pub(super) fn draw_context_menu(f: &mut Frame<'_>, menu: &ContextMenu) {
    let theme = f.inp.theme;
    let icons = f.inp.icons;
    let window = (f.inp.width, f.inp.height);
    let dl = &mut *f.inp.dl;
    let atlas = &mut *f.inp.atlas;

    let card = place(menu.at, menu_size(atlas, &menu.entries), window);
    f.hits.push(HitRegion {
        rect: Rect::new(0.0, 0.0, window.0, window.1),
        target: HitTarget::ContextMenuBackdrop,
    });
    f.hits.push(HitRegion {
        rect: card,
        target: HitTarget::ContextMenuCard,
    });
    popover_surface(dl, theme, card, SURFACE_RADIUS);

    let mut y = card.y + PAD;
    for (idx, entry) in menu.entries.iter().enumerate() {
        let row = Rect::new(card.x + PAD, y, card.w - PAD * 2.0, entry_height(entry));
        let cy = row.y + row.h * 0.5;
        y += row.h;
        let ContextEntry::Item {
            label,
            enabled,
            icon,
            shortcut,
            danger,
            ..
        } = entry
        else {
            dl.rect(
                Rect::new(row.x + 5.0, cy.round(), row.w - 10.0, 1.0),
                theme.overlay(0.09),
                Some(card),
            );
            continue;
        };
        if menu.highlighted == Some(idx) {
            let fill = if *danger {
                theme.status_failed.with_alpha(0.16)
            } else {
                theme.overlay(0.10)
            };
            dl.rounded_rect(
                row,
                SURFACE_RADIUS - PAD + 1.0,
                fill,
                Rgba::TRANSPARENT,
                0.0,
                Some(card),
            );
        }
        let ink = match (*enabled, *danger) {
            (false, _) => theme.text_dim.with_alpha(0.6),
            (true, true) => theme.status_failed,
            (true, false) => theme.text_primary,
        };
        let icon_x = row.x + 15.0;
        if *danger {
            dl.icon_tinted(icons, icon_x, cy, 14.0, *icon, ink, Some(card));
        } else {
            let alpha = if *enabled { 0.9 } else { 0.35 };
            dl.icon_centered(icons, icon_x, cy, 14.0, *icon, alpha, Some(card));
        }
        dl.text_vcentered(
            atlas,
            row.x + LABEL_X,
            cy,
            label,
            FontFace::UiSmall,
            ink,
            Some(card),
        );
        if let Some(keys) = shortcut {
            let w = atlas.measure_text(FontFace::UiSmall, keys);
            dl.text_vcentered(
                atlas,
                row.x + row.w - 9.0 - w,
                cy,
                keys,
                FontFace::UiSmall,
                theme.text_muted,
                Some(card),
            );
        }
        f.hits.push(HitRegion {
            rect: row,
            target: HitTarget::ContextMenuItem(idx),
        });
    }
}
