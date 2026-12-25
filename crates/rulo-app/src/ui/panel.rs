use super::*;
use crate::icons::LineIcon;
use crate::panel::{Button, Do, Page, Panel, PanelLayout, Row, Tone, session_status};

const HEADING_H: f32 = 38.0;
const LINE_H: f32 = 17.0;
const PAD: f32 = 20.0;
const INDENT: f32 = 14.0;

fn row_height(atlas: &mut GlyphAtlas, row: &Row, width: f32) -> f32 {
    match row {
        Row::Heading(_) | Row::AgentHeading(..) => HEADING_H,
        Row::Text(text, _) => lines_of(atlas, text, width).len() as f32 * LINE_H + 8.0,
        Row::Field { .. } => 44.0,
        Row::Item { buttons, .. }
            if matches!(buttons.first().map(|b| &b.act), Some(Do::Remind)) =>
        {
            56.0
        }
        Row::Item { buttons, .. }
            if matches!(
                buttons.first().map(|b| &b.act),
                Some(Do::HandOff(_) | Do::QueueContext)
            ) =>
        {
            42.0
        }
        Row::Item { note, .. } if note.is_empty() => 34.0,
        Row::Item { .. } => 46.0,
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

fn page_icon(page: Page) -> LineIcon {
    match page {
        Page::Session => LineIcon::TerminalWindow,
        Page::Context => LineIcon::Message,
        Page::Checks => LineIcon::CheckCircle,
        Page::Checkpoints => LineIcon::Timer,
        Page::Conflicts => LineIcon::TriangleAlert,
        Page::Processes => LineIcon::Activity,
        Page::Usage => LineIcon::Gauge,
        Page::Tasks => LineIcon::Target,
        Page::Agents => LineIcon::Panes,
    }
}

fn status_icon(tone: Tone) -> LineIcon {
    match tone {
        Tone::Good => LineIcon::CheckCircle,
        Tone::Warn => LineIcon::TriangleAlert,
        Tone::Bad => LineIcon::XCircle,
        Tone::Busy => LineIcon::Activity,
        _ => LineIcon::Timer,
    }
}

/// Right aligned, with enough contrast even on a tinted daylight surface.
fn tag(
    dl: &mut DrawList,
    atlas: &mut GlyphAtlas,
    theme: &Theme,
    bounds: Rect,
    label: &str,
    color: Rgba,
    clip: Rect,
) -> f32 {
    let face = FontFace::UiTiny;
    let width = atlas.measure_text(face, label) + 14.0;
    if width > bounds.w {
        return 0.0;
    }
    let rect = Rect::new(
        bounds.x + bounds.w - width,
        bounds.y + bounds.h * 0.5 - 10.0,
        width,
        20.0,
    );
    let bg = theme.terminal_bg.mix(color, 0.12);
    dl.rounded_rect(rect, 6.0, bg, Rgba::TRANSPARENT, 0.0, Some(clip));
    dl.text_centered_in(
        atlas,
        rect,
        label,
        face,
        color.readable_on(bg, theme.text_primary),
        Some(clip),
    );
    width
}

const NAV_GROUP: f32 = 26.0;
const NAV_STEP: f32 = 32.0;

pub(crate) fn nav_extent(panel: &Panel, view: &WorkspaceView, nav: Rect) -> f32 {
    let mut height = 12.0 + NAV_GROUP * 2.0 + NAV_STEP * Page::ALL.len() as f32;
    if panel.page.is_about_a_session() {
        let n = view.sessions.iter().filter(|s| !s.archived).count();
        if n > 0 {
            height += NAV_GROUP + NAV_STEP * n as f32;
        }
    }
    (height - nav.h).max(0.0)
}

fn scrollbar(dl: &mut DrawList, theme: &Theme, area: Rect, max: f32, scroll: f32) {
    if max > 0.0 {
        let track = area.h - 12.0;
        let thumb = (track * area.h / (area.h + max)).max(24.0);
        let y = area.y + 6.0 + (track - thumb) * scroll / max;
        let bar = Rect::new(area.x + area.w - 6.0, y, 3.0, thumb);
        dl.rounded_rect(
            bar,
            1.5,
            theme.overlay(0.24),
            Rgba::TRANSPARENT,
            0.0,
            Some(area),
        );
    }
}

fn accent(theme: &Theme) -> Rgba {
    theme
        .accent_orange
        .readable_on(theme.terminal_bg, theme.text_primary)
}

#[allow(clippy::too_many_arguments)]
fn navigation(
    dl: &mut DrawList,
    atlas: &mut GlyphAtlas,
    icons: &IconAtlas,
    theme: &Theme,
    nav: Rect,
    panel: &Panel,
    view: &WorkspaceView,
    mouse: (f32, f32),
    hit: &mut impl FnMut(Rect, HitTarget),
) {
    dl.rect(nav, theme.overlay(0.025), Some(nav));
    let max = nav_extent(panel, view, nav);
    let scroll = panel.nav_scroll.clamp(0.0, max);
    let accent = accent(theme);
    let mut y = nav.y + 6.0 - scroll;
    let mut entry = |label: &str,
                     icon: IconId,
                     on: bool,
                     group: Option<&str>,
                     status: Option<Tone>,
                     count: Option<usize>| {
        if let Some(name) = group {
            dl.text_vcentered(
                atlas,
                nav.x + 18.0,
                y + 13.0,
                name,
                FontFace::UiTiny,
                theme.text_muted,
                Some(nav),
            );
            y += NAV_GROUP;
        }
        let rect = Rect::new(nav.x + 8.0, y, nav.w - 16.0, NAV_STEP - 2.0);
        y += NAV_STEP;
        let visible = intersect_rect(rect, nav)?;
        let cy = rect.y + rect.h * 0.5;
        let color = if on { accent } else { theme.text_secondary };
        if on || visible.contains(mouse.0, mouse.1) {
            let fill = if on {
                accent.with_alpha(0.14)
            } else {
                theme.pill_hover_bg
            };
            dl.rounded_rect(rect, 7.0, fill, Rgba::TRANSPARENT, 0.0, Some(nav));
        }
        if let IconId::Line(_) = icon {
            dl.icon_tinted(icons, rect.x + 16.0, cy, 16.0, icon, color, Some(nav));
        } else {
            dl.icon_centered(icons, rect.x + 16.0, cy, 16.0, icon, 1.0, Some(nav));
        }
        let mut room = rect.w - 38.0;
        if let Some(tone) = status {
            dl.icon_tinted(
                icons,
                rect.x + rect.w - 14.0,
                cy,
                13.0,
                IconId::Line(status_icon(tone)),
                ink(theme, tone),
                Some(nav),
            );
            room -= 19.0;
        } else if let Some(n) = count.filter(|n| *n > 0 && nav.w >= 165.0) {
            let end = Rect::new(rect.x, rect.y, rect.w - 6.0, rect.h);
            room -= tag(
                dl,
                atlas,
                theme,
                end,
                &n.to_string(),
                theme.status_waiting,
                nav,
            ) + 4.0;
        }
        dl.text_vcentered_truncated(
            atlas,
            rect.x + 32.0,
            cy,
            room,
            label,
            FontFace::UiSmall,
            if on { theme.text_primary } else { color },
            Some(nav),
        );
        Some(visible)
    };
    for page in Page::ALL {
        let group = match page {
            Page::Session => Some("Session tools"),
            Page::Conflicts => Some("Workspace"),
            _ => None,
        };
        let count = (page == Page::Conflicts).then_some(view.conflicts.len());
        if let Some(rect) = entry(
            page.label(),
            IconId::Line(page_icon(page)),
            page == panel.page,
            group,
            None,
            count,
        ) {
            hit(rect, HitTarget::PanelPage(page));
        }
    }
    if panel.page.is_about_a_session() {
        let mut group = Some("Open sessions");
        for (at, s) in view
            .sessions
            .iter()
            .enumerate()
            .filter(|(_, s)| !s.archived)
        {
            if let Some(rect) = entry(
                s.display_title(),
                IconId::from_agent(s.agent),
                s.pane_id == panel.pane_id,
                group.take(),
                Some(session_status(s).0),
                None,
            ) {
                hit(rect, HitTarget::PanelSession(at));
            }
        }
    }
    scrollbar(dl, theme, nav, max, scroll);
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
    let accent = accent(theme);
    dl.icon_tinted(
        icons,
        bar.x + PAD + 9.0,
        cy,
        20.0,
        IconId::Line(LineIcon::Activity),
        accent,
        Some(bar),
    );
    let x = bar.x + PAD + 26.0;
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
    let page = panel.page.label();
    dl.text_vcentered(
        atlas,
        after,
        cy,
        "/",
        FontFace::UiSmall,
        theme.text_dim,
        Some(bar),
    );
    dl.text_vcentered(
        atlas,
        after + 16.0,
        cy,
        page,
        FontFace::UiMedium,
        accent,
        Some(bar),
    );
    let after = after + 36.0 + atlas.measure_text(FontFace::UiMedium, page);
    if let Some(s) = view
        .session(&panel.pane_id)
        .filter(|_| panel.page.is_about_a_session())
    {
        let (tone, status) = session_status(s);
        let bounds = Rect::new(after, bar.y, close.x - after - 14.0, bar.h);
        let used = tag(dl, atlas, theme, bounds, status, ink(theme, tone), bar);
        if bounds.w > used + 80.0 {
            dl.agent_icon(icons, after + 8.0, cy, 16.0, s.agent, 1.0, Some(bar));
            let about = format!("{}  ·  {}", s.project, s.display_title());
            dl.text_vcentered_truncated(
                atlas,
                after + 23.0,
                cy,
                bounds.w - used - 36.0,
                &about,
                FontFace::UiSmall,
                theme.text_secondary,
                Some(bar),
            );
        }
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

    navigation(
        dl,
        atlas,
        icons,
        theme,
        layout.nav,
        panel,
        view,
        (mx, my),
        &mut hit,
    );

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
            Row::Heading(text) | Row::AgentHeading(_, text) => {
                let (cy, room) = (rect.y + h - 13.0, rect.w - PAD * 2.0);
                let (face, color) = (FontFace::UiMedium, theme.text_primary);
                let mut x = rect.x + PAD;
                if let Row::AgentHeading(agent, _) = row {
                    dl.agent_icon(icons, x + 9.0, cy, 18.0, *agent, 1.0, Some(body));
                    x += 26.0;
                }
                let start = x + atlas.measure_text(face, text) + 12.0;
                let mut end = rect.x + rect.w - PAD;
                if panel
                    .rows
                    .get(at + 1)
                    .and_then(|r| r.buttons().first())
                    .is_some_and(|b| matches!(b.act, Do::HandOff(_)))
                {
                    let label = "Remaining quota";
                    let w = atlas.measure_text(FontFace::UiTiny, label);
                    if end - start > w + 20.0 {
                        dl.text_vcentered(
                            atlas,
                            end - w,
                            cy,
                            label,
                            FontFace::UiTiny,
                            theme.text_muted,
                            Some(body),
                        );
                        end -= w + 12.0;
                    }
                }
                if start < end {
                    dl.rect(
                        Rect::new(start, cy, end - start, 1.0),
                        theme.border,
                        Some(body),
                    );
                }
                dl.text_vcentered_truncated(
                    atlas,
                    x,
                    cy,
                    room - (x - rect.x - PAD),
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
                quota,
                title,
                note,
                side,
                indent,
                buttons,
            } => {
                let action = buttons.first().map(|b| &b.act);
                let mid = rect.y + h * 0.5;
                let tone = mark.unwrap_or(Tone::Secondary);
                let color = ink(theme, tone);
                let reminder = matches!(action, Some(Do::Remind));
                let summary = matches!(action, Some(Do::QueueContext));
                let handoff = matches!(action, Some(Do::HandOff(_)));
                if reminder || summary {
                    let tint = if reminder { color } else { accent };
                    let bg = Rect::new(
                        rect.x + PAD - 8.0,
                        rect.y + 1.0,
                        rect.w - PAD * 2.0 + 16.0,
                        h - 2.0,
                    );
                    dl.rounded_rect(
                        bg,
                        9.0,
                        tint.with_alpha(0.08),
                        tint.with_alpha(0.18),
                        1.0,
                        Some(body),
                    );
                }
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
                let first = if note.is_empty() { mid } else { mid - 8.5 };
                let small = FontFace::UiTiny;
                let mut x = rect.x + PAD + f32::from(*indent) * INDENT;
                if let Some(Do::HandOff(agent)) = action {
                    dl.agent_icon(icons, x + 10.0, mid, 20.0, *agent, 1.0, Some(body));
                    x += 30.0;
                } else if reminder
                    || summary
                    || matches!(tone, Tone::Good | Tone::Warn | Tone::Busy | Tone::Bad)
                {
                    let icon = if summary {
                        LineIcon::Copy
                    } else {
                        status_icon(tone)
                    };
                    dl.icon_tinted(
                        icons,
                        x + 8.0,
                        if reminder { mid } else { first },
                        16.0,
                        IconId::Line(icon),
                        if summary { accent } else { color },
                        Some(body),
                    );
                    x += 24.0;
                } else if let Some(Do::KeepPoint { keep, .. }) = buttons.last().map(|b| &b.act) {
                    let (icon, tint) = if *keep {
                        (LineIcon::XCircle, theme.text_dim)
                    } else {
                        (LineIcon::CheckCircle, accent)
                    };
                    dl.icon_tinted(
                        icons,
                        x + 7.0,
                        first,
                        14.0,
                        IconId::Line(icon),
                        tint,
                        Some(body),
                    );
                    x += 21.0;
                } else if mark.is_some() {
                    dl.circle(x + 3.0, first, 2.0, color, Some(body));
                    x += 14.0;
                }
                if !side.is_empty() {
                    let bounds = Rect::new(x + 60.0, rect.y, right - x - 60.0, h);
                    let used = tag(dl, atlas, theme, bounds, side, color, body);
                    if handoff {
                        right -= used.max(70.0) + 14.0;
                    } else if used > 0.0 {
                        right -= used + 12.0;
                    } else {
                        let space = (right - x - 48.0).max(0.0) * 0.5;
                        dl.text_vcentered_truncated(
                            atlas,
                            right - space,
                            mid,
                            space,
                            side,
                            small,
                            theme.text_secondary,
                            Some(body),
                        );
                        right -= space + 8.0;
                    }
                }
                if let Some(left) = quota {
                    let w = (rect.w * 0.26).min(190.0).min(right - x - 150.0);
                    if w >= 54.0 {
                        let bar = Rect::new(right - w, mid - 3.0, w, 6.0);
                        dl.rounded_rect(
                            bar,
                            3.0,
                            theme.overlay(0.12),
                            Rgba::TRANSPARENT,
                            0.0,
                            Some(body),
                        );
                        if *left > 0.0 {
                            let fill = Rect {
                                w: (w * left / 100.0).clamp(2.0, w),
                                ..bar
                            };
                            dl.rounded_rect(fill, 3.0, color, Rgba::TRANSPARENT, 0.0, Some(body));
                        }
                        right -= w + 14.0;
                    }
                }
                let room = (right - x).max(0.0);
                dl.text_vcentered_truncated(
                    atlas,
                    x,
                    first,
                    room,
                    title,
                    if reminder || summary {
                        FontFace::UiMedium
                    } else {
                        FontFace::UiSmall
                    },
                    if tone == Tone::Muted {
                        theme.text_muted
                    } else {
                        theme.text_primary
                    },
                    Some(body),
                );
                if !note.is_empty() {
                    dl.text_vcentered_truncated(
                        atlas,
                        x,
                        mid + 8.5,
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
    scrollbar(dl, theme, body, max, scroll);

    let bar = layout.footer;
    let mut x = bar.x + PAD;
    let keys: &[(&str, &str)] = if panel.typing {
        &[("Enter", "Add"), ("Esc", "Stop editing")]
    } else {
        &[
            ("← →", "Page"),
            ("↑ ↓", "Action"),
            ("Enter", "Select"),
            ("Space", "Scroll"),
            ("R", "Refresh"),
            ("Esc", "Close"),
        ]
    };
    for &(key, label) in keys {
        let face = FontFace::UiTiny;
        let w = atlas.measure_text(face, key) + 14.0;
        let text = atlas.measure_text(face, label);
        if x + w + 6.0 + text > bar.x + bar.w - PAD {
            break;
        }
        tag(
            dl,
            atlas,
            theme,
            Rect::new(x, bar.y, w, bar.h),
            key,
            theme.text_secondary,
            bar,
        );
        dl.text_vcentered(
            atlas,
            x + w + 6.0,
            bar.y + bar.h * 0.5,
            label,
            face,
            theme.text_muted,
            Some(bar),
        );
        x += w + text + 24.0;
    }
    if let Some(message) = f.inp.toast {
        overlays::draw_toast(dl, layout.card, message, theme, atlas);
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
    let line = if focused { accent(theme) } else { theme.border };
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
    } else if matches!(button.act, Do::HandOff(_) | Do::CopyContext) {
        accent(theme)
    } else {
        theme.text_primary
    };
    dl.text_centered_in(atlas, rect, label, FontFace::UiSmall, color, Some(clip));
    rect
}
