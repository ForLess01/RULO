use super::*;
use crate::icons::LineIcon;
use crate::panel::{
    Button, Do, Page, Panel, PanelLayout, Row, TOUR_STEPS, Tone, Tour, TourTarget, session_status,
};

const HEADING_H: f32 = 38.0;
const LINE_H: f32 = 17.0;
const PAD: f32 = 20.0;
const INDENT: f32 = 14.0;
/// Room for the mark of a row. Its text starts after it, whatever the mark is.
const MARK_W: f32 = 26.0;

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

#[derive(Default)]
struct NavAnchors {
    session_tools: Option<Rect>,
    context: Option<Rect>,
    checks_and_checkpoints: Option<Rect>,
    workspace_tools: Option<Rect>,
}

fn union_rect(acc: Option<Rect>, rect: Rect) -> Option<Rect> {
    Some(match acc {
        None => rect,
        Some(a) => {
            let x0 = a.x.min(rect.x);
            let y0 = a.y.min(rect.y);
            let x1 = (a.x + a.w).max(rect.x + rect.w);
            let y1 = (a.y + a.h).max(rect.y + rect.h);
            Rect::new(x0, y0, x1 - x0, y1 - y0)
        }
    })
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
) -> NavAnchors {
    let mut anchors = NavAnchors::default();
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
                     count: Option<usize>|
     -> (Option<Rect>, Option<Rect>) {
        let mut group_rect = None;
        if let Some(name) = group {
            let header = Rect::new(nav.x + 8.0, y, nav.w - 16.0, NAV_GROUP);
            group_rect = intersect_rect(header, nav);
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
        let Some(visible) = intersect_rect(rect, nav) else {
            return (group_rect, None);
        };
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
        (group_rect, Some(visible))
    };
    for page in Page::ALL {
        let group = match page {
            Page::Session => Some(rulo_core::tr("Session tools", "Herramientas de sesión")),
            Page::Conflicts => Some(rulo_core::tr("Workspace", "Espacio de trabajo")),
            _ => None,
        };
        let count = (page == Page::Conflicts).then_some(view.conflicts.len());
        let (group_rect, item_rect) = entry(
            page.label(),
            IconId::Line(page_icon(page)),
            page == panel.page,
            group,
            None,
            count,
        );
        if let Some(g) = group_rect {
            match page {
                Page::Session => anchors.session_tools = union_rect(anchors.session_tools, g),
                Page::Conflicts => {
                    anchors.workspace_tools = union_rect(anchors.workspace_tools, g);
                }
                _ => {}
            }
        }
        if let Some(rect) = item_rect {
            if page.is_about_a_session() {
                anchors.session_tools = union_rect(anchors.session_tools, rect);
            } else {
                anchors.workspace_tools = union_rect(anchors.workspace_tools, rect);
            }
            if page == Page::Context {
                anchors.context = Some(rect);
            }
            if matches!(page, Page::Checks | Page::Checkpoints) {
                anchors.checks_and_checkpoints = union_rect(anchors.checks_and_checkpoints, rect);
            }
            hit(rect, HitTarget::PanelPage(page));
        }
    }
    if panel.page.is_about_a_session() {
        let mut group = Some(rulo_core::tr("Open sessions", "Sesiones abiertas"));
        for (at, s) in view
            .sessions
            .iter()
            .enumerate()
            .filter(|(_, s)| !s.archived)
        {
            if let (_, Some(rect)) = entry(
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
    anchors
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
    let accent = accent(theme);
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
    let guide_label = rulo_core::tr("?  Guide", "?  Guía");
    let guide_w = atlas.measure_text(FontFace::UiTiny, guide_label) + 16.0;
    let guide = Rect::new(close.x - guide_w - 8.0, cy - 12.0, guide_w, 24.0);
    let guide_on = panel.tour.is_some();
    let guide_hover = guide.contains(mx, my);
    let guide_fill = if guide_on {
        accent.with_alpha(0.14)
    } else if guide_hover {
        theme.pill_hover_bg
    } else {
        theme.input_bg
    };
    let guide_line = if guide_on { accent } else { theme.border };
    let guide_ink = if guide_on {
        accent
    } else if guide_hover {
        theme.text_primary
    } else {
        theme.text_secondary
    };
    dl.rounded_rect(guide, 6.0, guide_fill, guide_line, 1.0, Some(bar));
    dl.text_centered_in(
        atlas,
        guide,
        guide_label,
        FontFace::UiTiny,
        guide_ink,
        Some(bar),
    );
    hit(guide, HitTarget::PanelTourOpen);
    let title = rulo_core::tr("Supervisor", "Supervisor");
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
        let bounds = Rect::new(after, bar.y, (guide.x - after - 12.0).max(0.0), bar.h);
        let used = tag(dl, atlas, theme, bounds, status, ink(theme, tone), bar);
        if bounds.w > used + 80.0 {
            dl.agent_icon(icons, after + 8.0, cy, 16.0, s.agent, 1.0, Some(bar));
            let about = format!("{}: {}", s.project, s.display_title());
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

    let nav_anchors = navigation(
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
                    x += MARK_W;
                }
                let start = x + atlas.measure_text(face, text) + 12.0;
                let mut end = rect.x + rect.w - PAD;
                if panel
                    .rows
                    .get(at + 1)
                    .and_then(|r| r.buttons().first())
                    .is_some_and(|b| matches!(b.act, Do::HandOff(_)))
                {
                    let label = rulo_core::tr("Remaining quota", "Cuota restante");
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
                alert,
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
                let mark_x = x + 9.0;
                if mark.is_some() {
                    x += MARK_W;
                }
                if let Some(Do::HandOff(agent)) = action {
                    dl.agent_icon(icons, mark_x, mid, 18.0, *agent, 1.0, Some(body));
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
                        mark_x,
                        if reminder { mid } else { first },
                        16.0,
                        IconId::Line(icon),
                        if summary { accent } else { color },
                        Some(body),
                    );
                } else if let Some(Do::KeepPoint { keep, .. }) = buttons.last().map(|b| &b.act) {
                    let (icon, tint) = if *keep {
                        (LineIcon::XCircle, theme.text_dim)
                    } else {
                        (LineIcon::CheckCircle, accent)
                    };
                    dl.icon_tinted(
                        icons,
                        mark_x,
                        first,
                        14.0,
                        IconId::Line(icon),
                        tint,
                        Some(body),
                    );
                } else if mark.is_some() {
                    dl.circle(mark_x, first, 2.0, color, Some(body));
                }
                if !side.is_empty() {
                    let bounds = Rect::new(x + 60.0, rect.y, right - x - 60.0, h);
                    let used = if *alert {
                        tag(dl, atlas, theme, bounds, side, color, body)
                    } else {
                        let w = atlas.measure_text(small, side);
                        if w <= bounds.w {
                            let ink = theme.text_secondary;
                            dl.text_vcentered(atlas, right - w, mid, side, small, ink, Some(body));
                            w
                        } else {
                            0.0
                        }
                    };
                    // The meters of a list end on the same line.
                    if handoff || quota.is_some() {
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
    let keys: Vec<(&str, &str)> = if let Some(tour) = panel.tour {
        if tour.is_last() {
            vec![
                ("← →", rulo_core::tr("Step", "Paso")),
                ("Enter", rulo_core::tr("Done", "Listo")),
                ("Esc", rulo_core::tr("Skip guide", "Omitir guía")),
            ]
        } else {
            vec![
                ("← →", rulo_core::tr("Step", "Paso")),
                ("Enter", rulo_core::tr("Next", "Siguiente")),
                ("Esc", rulo_core::tr("Skip guide", "Omitir guía")),
            ]
        }
    } else if panel.typing {
        vec![
            ("Enter", rulo_core::tr("Add", "Añadir")),
            ("Esc", rulo_core::tr("Stop editing", "Dejar de editar")),
        ]
    } else {
        vec![
            ("← →", rulo_core::tr("Page", "Página")),
            ("↑ ↓", rulo_core::tr("Action", "Acción")),
            ("Enter", rulo_core::tr("Select", "Seleccionar")),
            (
                rulo_core::tr("Space", "Espacio"),
                rulo_core::tr("Scroll", "Desplazar"),
            ),
            ("R", rulo_core::tr("Refresh", "Actualizar")),
            ("?", rulo_core::tr("Guide", "Guía")),
            ("Esc", rulo_core::tr("Close", "Cerrar")),
        ]
    };
    for &(key, label) in &keys {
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
    if let Some(tour) = panel.tour {
        draw_tour(
            dl,
            atlas,
            icons,
            f.inp.theme,
            theme,
            layout,
            guide,
            &nav_anchors,
            tour,
            (mx, my),
            &mut hit,
        );
    }
    if let Some(message) = f.inp.toast {
        overlays::draw_toast(dl, layout.card, message, theme, atlas);
    }
}

#[derive(Clone, Copy)]
enum TailSide {
    Left,
    Top,
}

fn tour_spotlight(
    target: TourTarget,
    layout: PanelLayout,
    guide: Rect,
    anchors: &NavAnchors,
) -> (Rect, TailSide) {
    let pad_nav = |r: Rect| {
        let padded = Rect::new(r.x - 3.0, r.y - 3.0, r.w + 6.0, r.h + 6.0);
        intersect_rect(padded, layout.nav).unwrap_or(r)
    };
    match target {
        TourTarget::SessionTools => (
            pad_nav(anchors.session_tools.unwrap_or(layout.nav)),
            TailSide::Left,
        ),
        TourTarget::ContextPage => (
            pad_nav(anchors.context.unwrap_or(layout.nav)),
            TailSide::Left,
        ),
        TourTarget::ChecksAndCheckpoints => (
            pad_nav(anchors.checks_and_checkpoints.unwrap_or(layout.nav)),
            TailSide::Left,
        ),
        TourTarget::WorkspaceTools => (
            pad_nav(anchors.workspace_tools.unwrap_or(layout.nav)),
            TailSide::Left,
        ),
        TourTarget::Body => {
            let h = (layout.body.h * 0.40).clamp(96.0, 204.0);
            let rect = Rect::new(
                layout.body.x + 12.0,
                layout.body.y + 8.0,
                layout.body.w - 24.0,
                h,
            );
            (rect, TailSide::Top)
        }
        TourTarget::GuideButton => (
            Rect::new(guide.x - 4.0, guide.y - 4.0, guide.w + 8.0, guide.h + 8.0),
            TailSide::Top,
        ),
    }
}

fn on_accent_ink(bg: Rgba) -> Rgba {
    let dark = Rgba::new(0.08, 0.08, 0.10, 1.0);
    let light = Rgba::new(0.98, 0.98, 0.99, 1.0);
    if light.contrast(bg) >= dark.contrast(bg) {
        light
    } else {
        dark
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_tour(
    dl: &mut DrawList,
    atlas: &mut GlyphAtlas,
    icons: &IconAtlas,
    window_theme: &Theme,
    card_theme: &Theme,
    layout: PanelLayout,
    guide: Rect,
    anchors: &NavAnchors,
    tour: Tour,
    (mx, my): (f32, f32),
    hit: &mut impl FnMut(Rect, HitTarget),
) {
    const TAIL: f32 = 8.0;
    const BALLOON_PAD: f32 = 16.0;
    const BODY_LINE_H: f32 = 18.0;

    let step = tour.current();
    let card_accent = accent(card_theme);
    let (spotlight, side) = tour_spotlight(step.target, layout, guide, anchors);

    // 4-strip dim scrim over the Supervisor card, leaving `spotlight` crisp and untouched.
    let card = layout.card;
    let scrim = card_theme.well(0.36);
    let top_h = (spotlight.y - card.y).max(0.0);
    let bot_y = spotlight.y + spotlight.h;
    let bot_h = (card.y + card.h - bot_y).max(0.0);
    let left_w = (spotlight.x - card.x).max(0.0);
    let right_x = spotlight.x + spotlight.w;
    let right_w = (card.x + card.w - right_x).max(0.0);
    for strip in [
        Rect::new(card.x, card.y, card.w, top_h),
        Rect::new(card.x, bot_y, card.w, bot_h),
        Rect::new(card.x, spotlight.y, left_w, spotlight.h),
        Rect::new(right_x, spotlight.y, right_w, spotlight.h),
    ] {
        if strip.w > 0.0 && strip.h > 0.0 {
            dl.rect(strip, scrim, Some(card));
        }
    }

    // Accent spotlight ring with a subtle outer glow.
    let halo = Rect::new(
        spotlight.x - 2.0,
        spotlight.y - 2.0,
        spotlight.w + 4.0,
        spotlight.h + 4.0,
    );
    dl.rounded_rect(
        halo,
        10.0,
        Rgba::TRANSPARENT,
        card_accent.with_alpha(0.24),
        3.0,
        Some(card),
    );
    dl.rounded_rect(
        spotlight,
        8.0,
        Rgba::TRANSPARENT,
        card_accent,
        2.0,
        Some(card),
    );

    // Measure balloon text and place it next to the spotlight without clipping.
    let max_w = match side {
        TailSide::Left => layout.body.w - 30.0,
        TailSide::Top => layout.card.w - 32.0,
    };
    let bw = 340.0_f32.min(max_w).max(240.0);
    let inner_w = bw - BALLOON_PAD * 2.0;
    let lines = attention::wrap_text(atlas, FontFace::UiSmall, step.body_text(), inner_w);
    let bh = BALLOON_PAD
        + 24.0
        + 8.0
        + 20.0
        + 6.0
        + lines.len().max(1) as f32 * BODY_LINE_H
        + 14.0
        + 28.0
        + BALLOON_PAD;

    let min_x = card.x + 14.0;
    let max_x = (card.x + card.w - bw - 14.0).max(min_x);
    let min_y = layout.body.y + 10.0;
    let max_y = (layout.footer.y - bh - 10.0).max(min_y);

    let (bx, by) = match side {
        TailSide::Left => {
            let x = (spotlight.x + spotlight.w + TAIL + 12.0).clamp(min_x, max_x);
            let y = (spotlight.y + spotlight.h * 0.5 - bh * 0.5).clamp(min_y, max_y);
            (x, y)
        }
        TailSide::Top => {
            let x = (spotlight.x + spotlight.w * 0.5 - bw * 0.5).clamp(min_x, max_x);
            let y = (spotlight.y + spotlight.h + TAIL + 8.0).clamp(min_y, max_y);
            (x, y)
        }
    };
    let balloon = Rect::new(bx, by, bw, bh);

    // Clicking outside the balloon dismisses the guide rather than triggering rows behind it.
    hit(card, HitTarget::PanelTourBackdrop);

    // Directional tail drawn on the Supervisor surface right behind the balloon edge.
    match side {
        TailSide::Left => {
            let tip_y = (spotlight.y + spotlight.h * 0.5).clamp(
                balloon.y + SURFACE_RADIUS + TAIL,
                (balloon.y + balloon.h - SURFACE_RADIUS - TAIL)
                    .max(balloon.y + SURFACE_RADIUS + TAIL),
            );
            for step_i in 0..(TAIL * 2.0) as usize {
                let dx = step_i as f32 * 0.5;
                let half = dx + 0.5;
                let at = balloon.x - TAIL + dx;
                dl.rect(
                    Rect::new(at, tip_y - half, 0.5, half * 2.0),
                    card_accent,
                    Some(card),
                );
            }
        }
        TailSide::Top => {
            let tip_x = (spotlight.x + spotlight.w * 0.5).clamp(
                balloon.x + SURFACE_RADIUS + TAIL,
                (balloon.x + balloon.w - SURFACE_RADIUS - TAIL)
                    .max(balloon.x + SURFACE_RADIUS + TAIL),
            );
            for step_i in 0..(TAIL * 2.0) as usize {
                let dy = step_i as f32 * 0.5;
                let half = dy + 0.5;
                let at = balloon.y - TAIL + dy;
                dl.rect(
                    Rect::new(tip_x - half, at, half * 2.0, 0.5),
                    card_accent,
                    Some(card),
                );
            }
        }
    }

    // Elevated balloon surface with accent outline.
    let pop = &popover_surface(dl, window_theme, balloon, SURFACE_RADIUS);
    hit(balloon, HitTarget::PanelTourCard);
    let pop_accent = accent(pop);
    dl.rounded_rect(
        balloon,
        SURFACE_RADIUS,
        Rgba::TRANSPARENT,
        pop_accent.with_alpha(0.85),
        1.5,
        None,
    );

    // Header row: step counter pill + close button.
    let left = balloon.x + BALLOON_PAD;
    let right = balloon.x + balloon.w - BALLOON_PAD;
    let mut y = balloon.y + BALLOON_PAD;
    let badge_text = if rulo_core::is_es() {
        format!("Paso {} de {}", tour.step + 1, TOUR_STEPS.len())
    } else {
        format!("Step {} of {}", tour.step + 1, TOUR_STEPS.len())
    };
    let badge_w = atlas.measure_text(FontFace::UiTiny, &badge_text) + 14.0;
    let badge = Rect::new(left, y + 2.0, badge_w, 20.0);
    let badge_bg = pop.terminal_bg.mix(pop_accent, 0.14);
    dl.rounded_rect(badge, 6.0, badge_bg, Rgba::TRANSPARENT, 0.0, Some(balloon));
    dl.text_centered_in(
        atlas,
        badge,
        &badge_text,
        FontFace::UiTiny,
        pop_accent.readable_on(badge_bg, pop.text_primary),
        Some(balloon),
    );

    let close = Rect::new(right - 22.0, y + 1.0, 22.0, 22.0);
    if close.contains(mx, my) {
        dl.rounded_rect(
            close,
            6.0,
            pop.pill_hover_bg,
            Rgba::TRANSPARENT,
            0.0,
            Some(balloon),
        );
    }
    dl.icon_tinted(
        icons,
        close.x + 11.0,
        close.y + 11.0,
        13.0,
        IconId::Line(LineIcon::Close),
        if close.contains(mx, my) {
            pop.text_primary
        } else {
            pop.text_secondary
        },
        Some(balloon),
    );
    hit(close, HitTarget::PanelTourClose);

    // Title
    y += 24.0 + 8.0;
    dl.text_vcentered_truncated(
        atlas,
        left,
        y + 10.0,
        inner_w,
        step.title_text(),
        FontFace::UiMedium,
        pop.text_primary,
        Some(balloon),
    );

    // Body copy
    y += 20.0 + 6.0;
    for line in &lines {
        dl.text_vcentered(
            atlas,
            left,
            y + BODY_LINE_H * 0.5,
            line.trim_end(),
            FontFace::UiSmall,
            pop.text_secondary,
            Some(balloon),
        );
        y += BODY_LINE_H;
    }

    // Bottom bar: clickable step dots on the left, Back/Skip + Next/Done on the right.
    let bar_y = balloon.y + balloon.h - BALLOON_PAD - 28.0;
    let bar_cy = bar_y + 14.0;

    let next_label = if tour.is_last() {
        rulo_core::tr("Done", "Listo")
    } else {
        rulo_core::tr("Next", "Siguiente")
    };
    let next_w = (atlas.measure_text(FontFace::UiSmall, next_label) + 24.0).max(60.0);
    let next_rect = Rect::new(right - next_w, bar_y + 1.0, next_w, 26.0);
    let next_hover = next_rect.contains(mx, my);
    let next_fill = if next_hover {
        pop_accent.mix(pop.text_primary, 0.14)
    } else {
        pop_accent
    };
    dl.rounded_rect(
        next_rect,
        6.0,
        next_fill,
        Rgba::TRANSPARENT,
        0.0,
        Some(balloon),
    );
    dl.text_centered_in(
        atlas,
        next_rect,
        next_label,
        FontFace::UiSmall,
        on_accent_ink(next_fill),
        Some(balloon),
    );
    hit(next_rect, HitTarget::PanelTourNext);

    let (sec_label, sec_target) = if tour.step > 0 {
        (rulo_core::tr("Back", "Atrás"), HitTarget::PanelTourBack)
    } else {
        (rulo_core::tr("Skip", "Omitir"), HitTarget::PanelTourClose)
    };
    let sec_w = (atlas.measure_text(FontFace::UiSmall, sec_label) + 18.0).max(50.0);
    let sec_rect = Rect::new(next_rect.x - 8.0 - sec_w, bar_y + 1.0, sec_w, 26.0);
    let sec_hover = sec_rect.contains(mx, my);
    dl.rounded_rect(
        sec_rect,
        6.0,
        if sec_hover {
            pop.pill_hover_bg
        } else {
            pop.input_bg
        },
        pop.border,
        1.0,
        Some(balloon),
    );
    dl.text_centered_in(
        atlas,
        sec_rect,
        sec_label,
        FontFace::UiSmall,
        if sec_hover {
            pop.text_primary
        } else {
            pop.text_secondary
        },
        Some(balloon),
    );
    hit(sec_rect, sec_target);

    // Step indicator dots on the left (clickable to jump to any balloon).
    let mut dot_x = left;
    let max_dot_x = sec_rect.x - 10.0;
    for i in 0..TOUR_STEPS.len() {
        let active = i == tour.step;
        let w = if active { 16.0 } else { 6.0 };
        if dot_x + w > max_dot_x {
            break;
        }
        let pill = Rect::new(dot_x, bar_cy - 3.0, w, 6.0);
        let hit_rect = Rect::new(dot_x - 3.0, bar_cy - 10.0, w + 6.0, 20.0);
        let hovered = hit_rect.contains(mx, my);
        let fill = if active {
            pop_accent
        } else if hovered {
            pop.text_secondary
        } else {
            pop.overlay(0.24)
        };
        dl.rounded_rect(pill, 3.0, fill, Rgba::TRANSPARENT, 0.0, Some(balloon));
        hit(hit_rect, HitTarget::PanelTourStep(i));
        dot_x += w + 6.0;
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
    if let Some(on) = button.switch {
        let rect =
            super::settings::draw_switch(dl, theme, right, row.y + row.h * 0.5, on, clip, (mx, my));
        if focused {
            let ring = Rect::new(rect.x - 2.5, rect.y - 2.5, rect.w + 5.0, rect.h + 5.0);
            dl.rounded_rect(
                ring,
                13.5,
                Rgba::TRANSPARENT,
                accent(theme),
                1.5,
                Some(clip),
            );
        }
        return rect;
    }
    let label = if armed {
        rulo_core::tr("Click Again to Confirm", "Confirmar con otro clic")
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
