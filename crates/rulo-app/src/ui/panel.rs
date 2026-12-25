use super::*;
use crate::icons::LineIcon;
use crate::panel::{Button, Page, Panel, PanelLayout, Row, Tone};

const NAV_ROW_H: f32 = 30.0;
const HEADING_H: f32 = 34.0;
const LINE_H: f32 = 17.0;
const PAD: f32 = 20.0;
const INDENT: f32 = 14.0;

fn row_height(atlas: &mut GlyphAtlas, row: &Row, width: f32) -> f32 {
    match row {
        Row::Heading(_) => HEADING_H,
        Row::Text(text, _) => lines_of(atlas, text, width).len() as f32 * LINE_H + 8.0,
        Row::Field { .. } => 44.0,
        Row::Item { note, .. } if note.is_empty() => 30.0,
        Row::Item { .. } => 44.0,
    }
}

fn lines_of(atlas: &mut GlyphAtlas, text: &str, width: f32) -> Vec<String> {
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .flat_map(|l| attention::wrap_text(atlas, FontFace::UiSmall, l, width - PAD * 2.0))
        .collect()
}

/// Top and height of every row, from the top of the page.
fn places(atlas: &mut GlyphAtlas, rows: &[Row], width: f32) -> Vec<(f32, f32)> {
    let mut y = 8.0;
    rows.iter()
        .map(|row| {
            let h = row_height(atlas, row, width);
            let place = (y, h);
            y += h;
            place
        })
        .collect()
}

/// How far the page scrolls, and where the button under the keyboard is.
pub(crate) fn panel_extent(
    atlas: &mut GlyphAtlas,
    panel: &Panel,
    body: Rect,
) -> (f32, Option<(f32, f32)>) {
    let places = places(atlas, &panel.rows, body.w);
    let end = places.last().map_or(0.0, |(y, h)| y + h) + 12.0;
    let focus = panel.focus.and_then(|(row, _)| places.get(row).copied());
    ((end - body.h).max(0.0), focus)
}

fn ink(theme: &Theme, tone: Tone) -> Rgba {
    match tone {
        Tone::Primary => theme.text_primary,
        Tone::Secondary => theme.text_secondary,
        Tone::Muted => theme.text_muted,
        Tone::Busy => theme.accent_orange,
        Tone::Good => theme.status_done,
        Tone::Warn => theme.status_waiting,
        Tone::Bad => theme.status_failed,
    }
}

pub(super) fn draw_panel(f: &mut Frame<'_>, (mx, my): (f32, f32)) {
    let Some(panel) = &f.inp.chrome.panel else {
        return;
    };
    let view = f.inp.view;
    let icons = f.inp.icons;
    let dl = &mut *f.inp.dl;
    let atlas = &mut *f.inp.atlas;
    let hits = &mut f.hits;
    let layout = PanelLayout::new(f.inp.width, f.inp.height);
    let full = Rect::new(0.0, 0.0, f.inp.width, f.inp.height);

    dl.end_panel();
    dl.rect(full, f.inp.theme.modal_scrim, None);
    let mut hit = |rect, target| hits.push(HitRegion { rect, target });
    hit(full, HitTarget::PanelClose);
    let theme = &popover_surface(dl, f.inp.theme, layout.card, SHEET_RADIUS);
    hit(layout.card, HitTarget::PanelCard);

    // Header
    let bar = layout.header;
    let cy = bar.y + bar.h * 0.5;
    let close = Rect::new(bar.x + bar.w - 38.0, cy - 12.0, 24.0, 24.0);
    if close.contains(mx, my) {
        dl.rounded_rect(
            close,
            6.0,
            theme.pill_hover_bg,
            Rgba::TRANSPARENT,
            0.0,
            None,
        );
    }
    let icon = IconId::Line(LineIcon::Close);
    dl.icon_tinted(
        icons,
        close.x + 12.0,
        cy,
        14.0,
        icon,
        theme.text_secondary,
        Some(bar),
    );
    hit(close, HitTarget::PanelClose);
    let title = "Supervisor";
    let x = bar.x + PAD;
    dl.text_vcentered(
        atlas,
        x,
        cy,
        title,
        FontFace::UiMedium,
        theme.text_primary,
        Some(bar),
    );
    let after = x + atlas.measure_text(FontFace::UiMedium, title) + 12.0;
    if let Some(s) = view
        .session(&panel.pane_id)
        .filter(|_| panel.page.is_about_a_session())
    {
        let about = format!("{}  ·  {}", s.project, s.display_title());
        let (room, face) = (close.x - after - 12.0, FontFace::UiSmall);
        let color = theme.text_muted;
        dl.text_vcentered_truncated(atlas, after, cy, room, &about, face, color, Some(bar));
    }
    for y in [layout.nav.y, layout.footer.y] {
        dl.rect(
            Rect::new(layout.card.x, y, layout.card.w, 1.0),
            theme.border,
            None,
        );
    }
    let edge = Rect::new(layout.body.x - 1.0, layout.nav.y, 1.0, layout.nav.h);
    dl.rect(edge, theme.border, None);

    // Pages, then the sessions they can be about
    let nav = layout.nav;
    let mut y = nav.y + 8.0;
    let entry = |dl: &mut DrawList,
                 atlas: &mut GlyphAtlas,
                 y: f32,
                 label: &str,
                 on: bool,
                 dot: Option<Rgba>| {
        let rect = Rect::new(nav.x + 8.0, y, nav.w - 16.0, NAV_ROW_H - 2.0);
        if on {
            let line = theme.control_active_border;
            dl.rounded_rect(rect, 6.0, theme.pill_active_bg, line, 1.0, Some(nav));
        } else if rect.contains(mx, my) {
            dl.rounded_rect(
                rect,
                6.0,
                theme.pill_hover_bg,
                Rgba::TRANSPARENT,
                0.0,
                Some(nav),
            );
        }
        let cy = rect.y + rect.h * 0.5;
        let mut x = rect.x + 10.0;
        if let Some(color) = dot {
            dl.circle(x + 2.0, cy, 3.0, color, Some(nav));
            x += 13.0;
        }
        let color = if on {
            theme.text_primary
        } else {
            theme.text_secondary
        };
        let room = rect.x + rect.w - x - 6.0;
        dl.text_vcentered_truncated(
            atlas,
            x,
            cy,
            room,
            label,
            FontFace::UiSmall,
            color,
            Some(nav),
        );
        rect
    };
    for page in Page::ALL {
        let rect = entry(dl, atlas, y, page.label(), page == panel.page, None);
        hit(rect, HitTarget::PanelPage(page));
        y += NAV_ROW_H;
    }
    if panel.page.is_about_a_session() {
        y += 10.0;
        for (at, s) in view
            .sessions
            .iter()
            .enumerate()
            .filter(|(_, s)| !s.archived)
        {
            if y + NAV_ROW_H > nav.y + nav.h {
                break;
            }
            let color = status_dot(theme, s);
            let on = s.pane_id == panel.pane_id;
            let rect = entry(dl, atlas, y, s.display_title(), on, Some(color));
            hit(rect, HitTarget::PanelSession(at));
            y += NAV_ROW_H;
        }
    }

    // Page
    let body = Rect::new(
        layout.body.x,
        layout.body.y + 1.0,
        layout.body.w,
        layout.body.h - 1.0,
    );
    let (max, _) = panel_extent(atlas, panel, layout.body);
    let scroll = panel.scroll.clamp(0.0, max);
    for (at, (row, (top, h))) in panel
        .rows
        .iter()
        .zip(places(atlas, &panel.rows, body.w))
        .enumerate()
    {
        let rect = Rect::new(body.x, body.y + top - scroll, body.w, h);
        if rect.y + rect.h < body.y || rect.y > body.y + body.h {
            continue;
        }
        match row {
            Row::Heading(text) => {
                let (cy, room) = (rect.y + h - 13.0, rect.w - PAD * 2.0);
                let (face, color) = (FontFace::UiMedium, theme.text_primary);
                dl.text_vcentered_truncated(
                    atlas,
                    rect.x + PAD,
                    cy,
                    room,
                    text,
                    face,
                    color,
                    Some(body),
                );
            }
            Row::Text(text, tone) => {
                let mut cy = rect.y + 4.0 + LINE_H * 0.5;
                for line in lines_of(atlas, text, body.w) {
                    let color = ink(theme, *tone);
                    dl.text_vcentered(
                        atlas,
                        rect.x + PAD,
                        cy,
                        line.trim_end(),
                        FontFace::UiSmall,
                        color,
                        Some(body),
                    );
                    cy += LINE_H;
                }
            }
            Row::Field {
                value,
                placeholder,
                typing,
            } => {
                let field = Rect::new(rect.x + PAD, rect.y + 8.0, rect.w - PAD * 2.0, 28.0);
                let line = if *typing {
                    theme.control_active_border
                } else {
                    theme.border
                };
                dl.rounded_rect(field, 6.0, theme.input_bg, line, 1.0, Some(body));
                let (cy, face) = (field.y + field.h * 0.5, FontFace::UiSmall);
                let clip = intersect_rect(field, body);
                if value.is_empty() && !typing {
                    let hint = format!("{placeholder}  ( / )");
                    dl.text_vcentered(
                        atlas,
                        field.x + 10.0,
                        cy,
                        &hint,
                        face,
                        theme.text_muted,
                        clip,
                    );
                } else {
                    // The end stays in sight, because that is where one writes.
                    let w = atlas.measure_text(face, value);
                    let x = field.x + 10.0 - (w - field.w + 24.0).max(0.0);
                    dl.text_vcentered(atlas, x, cy, value, face, theme.text_primary, clip);
                    if *typing {
                        let caret = Rect::new(x + w + 1.0, cy - 8.0, 1.5, 16.0);
                        dl.rect(caret, theme.text_primary, clip);
                    }
                }
                if let Some(shown) = clip {
                    hit(shown, HitTarget::PanelField);
                }
            }
            Row::Item {
                mark,
                title,
                note,
                side,
                indent,
                buttons,
            } => {
                let mut right = rect.x + rect.w - PAD;
                for (place, button) in buttons.iter().enumerate().rev() {
                    let armed = panel.is_armed((at, place));
                    let focused = panel.focus == Some((at, place));
                    let drawn = draw_button(
                        dl,
                        atlas,
                        theme,
                        button,
                        armed,
                        focused,
                        right,
                        rect,
                        body,
                        (mx, my),
                    );
                    if let Some(shown) = intersect_rect(drawn, body) {
                        hit(shown, HitTarget::PanelButton(at, place));
                    }
                    right = drawn.x - 6.0;
                }
                if !buttons.is_empty() {
                    right -= 6.0;
                }
                let first = if note.is_empty() {
                    rect.y + h * 0.5
                } else {
                    rect.y + 14.0
                };
                let small = FontFace::UiTiny;
                if !side.is_empty() {
                    let w = atlas.measure_text(small, side);
                    let y = if note.is_empty() {
                        first
                    } else {
                        rect.y + h * 0.5
                    };
                    dl.text_vcentered(
                        atlas,
                        right - w,
                        y,
                        side,
                        small,
                        theme.text_muted,
                        Some(body),
                    );
                    right -= w + 12.0;
                }
                let mut x = rect.x + PAD + f32::from(*indent) * INDENT;
                if let Some(tone) = mark {
                    dl.circle(x + 3.0, first, 3.0, ink(theme, *tone), Some(body));
                    x += 14.0;
                }
                let room = (right - x).max(24.0);
                dl.text_vcentered_truncated(
                    atlas,
                    x,
                    first,
                    room,
                    title,
                    FontFace::UiSmall,
                    theme.text_primary,
                    Some(body),
                );
                if !note.is_empty() {
                    dl.text_vcentered_truncated(
                        atlas,
                        x,
                        rect.y + 31.0,
                        room,
                        note,
                        small,
                        theme.text_muted,
                        Some(body),
                    );
                }
            }
        }
    }
    if max > 0.0 {
        let track = body.h - 12.0;
        let thumb = (track * body.h / (body.h + max)).max(24.0);
        let y = body.y + 6.0 + (track - thumb) * scroll / max;
        let bar = Rect::new(body.x + body.w - 7.0, y, 3.0, thumb);
        dl.rounded_rect(
            bar,
            1.5,
            theme.overlay(0.2),
            Rgba::TRANSPARENT,
            0.0,
            Some(body),
        );
    }

    let bar = layout.footer;
    let keys = "← → page   ·   ↑ ↓ button   ·   Enter press   ·   Space scroll   ·   R refresh   ·   Esc close";
    let (x, cy, room) = (bar.x + PAD, bar.y + bar.h * 0.5, bar.w - PAD * 2.0);
    dl.text_vcentered_truncated(
        atlas,
        x,
        cy,
        room,
        keys,
        FontFace::UiTiny,
        theme.text_muted,
        Some(bar),
    );
    if let Some(message) = f.inp.toast {
        overlays::draw_toast(dl, layout.card, message, theme, atlas);
    }
}

fn status_dot(theme: &Theme, s: &SessionView) -> Rgba {
    match s.status {
        _ if s.is_quiet() => theme.status_waiting,
        AgentStatus::Working => theme.accent_orange,
        AgentStatus::Blocked | AgentStatus::RateLimited => theme.status_waiting,
        AgentStatus::Failed => theme.status_failed,
        AgentStatus::Done => theme.status_done,
        AgentStatus::Idle => theme.text_dim,
    }
}

/// Draws a button that ends at `right` and returns where it is.
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_button(
    dl: &mut DrawList,
    atlas: &mut GlyphAtlas,
    theme: &Theme,
    button: &Button,
    armed: bool,
    focused: bool,
    right: f32,
    row: Rect,
    clip: Rect,
    (mx, my): (f32, f32),
) -> Rect {
    let label = if armed {
        "Click Again to Confirm"
    } else {
        &button.label
    };
    let w = atlas.measure_text(FontFace::UiSmall, label) + 20.0;
    let rect = Rect::new(right - w, row.y + row.h * 0.5 - 11.0, w, 22.0);
    let hover = rect.contains(mx, my) && clip.contains(mx, my);
    let fill = match (armed, hover) {
        (true, _) => theme.status_failed.with_alpha(0.25),
        (_, true) => theme.pill_hover_bg,
        _ => theme.input_bg,
    };
    let line = if focused {
        theme.control_active_border
    } else {
        theme.border
    };
    dl.rounded_rect(
        rect,
        6.0,
        fill,
        line,
        if focused { 1.5 } else { 1.0 },
        Some(clip),
    );
    let color = if button.danger {
        theme.status_failed
    } else {
        theme.text_primary
    };
    dl.text_centered_in(atlas, rect, label, FontFace::UiSmall, color, Some(clip));
    rect
}
