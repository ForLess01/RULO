use super::sidebar::{
    draw_remote_button, draw_sound_button, draw_supervisor_button, remote_active_count,
    side_tooltip,
};
use super::*;
use rulo_core::{is_es, tr, translate_status_text};

const RAIL_W: f32 = SIDEBAR_COMPACT_W - 1.0;
const RAIL_CX: f32 = RAIL_W * 0.5;
const TILE: f32 = 32.0;
const TILE_RADIUS: f32 = 8.0;
const TILE_STRIDE: f32 = 34.0;
const HEADER_H: f32 = 22.0;
/// Space between one project and the next, split by a hairline.
const PROJECT_GAP: f32 = 15.0;
const RING_R: f32 = 11.5;
/// One quota ring with its number underneath.
const RING_STRIDE: f32 = 43.0;
const BUTTON_STRIDE: f32 = 30.0;

pub(super) fn draw_compact_rail(f: &mut Frame<'_>) {
    let (_, _, _, archived_n) = f.inp.view.ai_chat_counts();
    let show_archived = archived_n > 0 || f.inp.chrome.archived_expanded;
    let show_remote = remote_active_count(f) > 0;
    // The Supervisor and the sound are always there.
    let buttons = 2.0
        + f32::from(show_archived)
        + f32::from(show_remote)
        + f32::from(notice(&f.inp).is_some());
    let rings = f.inp.config.sidebar_quotas.len() as f32;
    let footer_h = 8.0 + rings * RING_STRIDE + buttons * BUTTON_STRIDE + 6.0;

    let list_top = draw_rail_actions(f);
    let footer_top = (f.inp.height - footer_h).max(list_top + 44.0);
    let list = Rect::new(0.0, list_top, RAIL_W, footer_top - list_top);
    f.sidebar_list_rect = Some(list);
    draw_rail_list(f, list);
    draw_rail_footer(
        f,
        footer_top,
        show_archived.then_some(archived_n),
        show_remote,
    );
}

/// Fill of a borderless rail control under the pointer.
fn hover_fill(dl: &mut DrawList, theme: &Theme, rect: Rect, clip: Option<Rect>) {
    dl.rounded_rect(rect, 8.0, theme.pill_hover_bg, Rgba::TRANSPARENT, 0.0, clip);
}

/// The filter button. Returns where the list starts.
fn draw_rail_actions(f: &mut Frame<'_>) -> f32 {
    let mut y = TOPBAR_H + 8.0;
    draw_rail_filter(f, y);
    y += BUTTON_STRIDE;
    let line = f.inp.theme.overlay(0.07);
    f.inp
        .dl
        .rect(Rect::new(0.0, y + 2.0, RAIL_W, 1.0), line, None);
    y + 3.0
}

/// Status filter: animated icon plus count, cycling All, Waiting and Working on click.
fn draw_rail_filter(f: &mut Frame<'_>, y: f32) {
    let theme = f.inp.theme;
    let icons = f.inp.icons;
    let filter = f.inp.chrome.filter;
    let anim = f.inp.anim_time_secs;
    let rect = Rect::new(RAIL_CX - 18.0, y, 36.0, 26.0);
    let hover = !f.inp.settings_open && rect.contains(f.mx, f.my);
    let (all_n, waiting_n, working_n, _) = f.inp.view.ai_chat_counts();
    // (icon, count, colour, ms between icon frames)
    let (icon, n, color, frame_ms) = match filter {
        SessionFilter::All => (IconId::FilterAll, all_n, theme.text_secondary, None),
        SessionFilter::Waiting => {
            let moving = !f.inp.reduce_motion && (waiting_n > 0 || hover);
            let frame = if moving { (anim * 1.6) as usize } else { 0 };
            (
                IconId::hourglass_frame(frame),
                waiting_n,
                theme.status_waiting,
                moving.then_some(625),
            )
        }
        SessionFilter::Working => {
            let moving = !f.inp.reduce_motion && (working_n > 0 || hover);
            let frame = if moving { (anim * 6.5) as usize } else { 0 };
            (
                IconId::walk_frame(frame),
                working_n,
                theme.accent_orange,
                moving.then_some(155),
            )
        }
    };
    if let Some(ms) = frame_ms {
        f.filter_anim_interval_ms = Some(f.filter_anim_interval_ms.map_or(ms, |cur| cur.min(ms)));
    }
    if hover {
        hover_fill(f.inp.dl, theme, rect, None);
        let line1 = match filter {
            SessionFilter::All => {
                if is_es() {
                    format!("Todos los chats de IA · {n}")
                } else {
                    format!("All AI chats · {n}")
                }
            }
            SessionFilter::Waiting => {
                if is_es() {
                    format!("Esperando entrada · {n}")
                } else {
                    format!("Waiting for input · {n}")
                }
            }
            SessionFilter::Working => {
                if is_es() {
                    format!("Trabajando ahora · {n}")
                } else {
                    format!("Working right now · {n}")
                }
            }
        };
        side_tooltip(
            f,
            rect,
            line1,
            tr("Click to cycle filter", "Haz clic para cambiar el filtro").to_string(),
        );
    }
    let dl = &mut *f.inp.dl;
    let atlas = &mut *f.inp.atlas;
    let count = n.to_string();
    let count_w = atlas.measure_text(FontFace::UiSmall, &count);
    let x = rect.x + (rect.w - (12.0 + 4.0 + count_w)) * 0.5;
    let cy = rect.y + rect.h * 0.5;
    if filter == SessionFilter::All {
        dl.icon_centered(icons, x + 6.0, cy, 12.0, icon, 0.9, None);
    } else {
        dl.icon_tinted(icons, x + 6.0, cy, 12.0, icon, color, None);
    }
    dl.text_vcentered(atlas, x + 16.0, cy, &count, FontFace::UiSmall, color, None);
    f.hits.push(HitRegion {
        rect,
        target: HitTarget::FilterCycle,
    });
}

/// Every project's initials followed by its own sessions.
fn draw_rail_list(f: &mut Frame<'_>, list: Rect) {
    let view = f.inp.view;
    let chrome = f.inp.chrome;
    let theme = f.inp.theme;
    let projects = view.projects();
    let mut groups = view.grouped_by_project_from(
        &projects,
        chrome.filter,
        &chrome.search_query,
        chrome.archived_expanded,
    );
    let top = list.y + 6.0 - chrome.sidebar_scroll;
    let mut y = top;
    let visible = |y: f32, h: f32| y + h >= list.y && y <= list.y + list.h;

    // Projects stay listed when the filter hides their sessions: the rail also switches between
    // them. Groups left over belong to no open project.
    let mut sections: Vec<(Option<usize>, String, Vec<String>)> = Vec::new();
    for (i, p) in projects.iter().enumerate() {
        let own = groups
            .iter()
            .position(|g| g.space_id.as_deref() == Some(p.id.as_str()));
        let panes = own.map_or_else(Vec::new, |g| groups.remove(g).pane_ids);
        sections.push((Some(i), p.name.clone(), panes));
    }
    sections.extend(groups.into_iter().map(|g| (None, g.project, g.pane_ids)));

    let mut seq = 0usize;
    for (n, (project, name, panes)) in sections.iter().enumerate() {
        if n > 0 {
            if visible(y, PROJECT_GAP) {
                let line = Rect::new(RAIL_CX - 10.0, (y + 5.0).round(), 20.0, 1.0);
                f.inp.dl.rect(line, theme.overlay(0.09), Some(list));
            }
            y += PROJECT_GAP;
        }
        let header = Rect::new(RAIL_CX - TILE * 0.5, y, TILE, HEADER_H);
        if visible(y, HEADER_H) {
            draw_rail_project(f, list, header, name, project.map(|i| &projects[i]));
        }
        y += HEADER_H + 2.0;
        for (i, pane) in panes.iter().enumerate() {
            let Some(s) = view.session(pane) else {
                continue;
            };
            let tile = Rect::new(RAIL_CX - TILE * 0.5, y, TILE, TILE);
            if visible(y, TILE) {
                // Same-agent sessions of a project are told apart by their order in it.
                let same = |p: &String| view.session(p).is_some_and(|o| o.agent == s.agent);
                let ordinal = (panes.iter().filter(|p| same(p)).count() > 1)
                    .then(|| panes[..=i].iter().filter(|p| same(p)).count());
                draw_rail_session(f, list, tile, s, ordinal, seq);
            }
            seq += 1;
            y += TILE_STRIDE;
        }
    }
    f.sidebar_max_scroll = (y - top + 10.0 - list.h).max(0.0);
}

fn draw_rail_project(
    f: &mut Frame<'_>,
    list: Rect,
    rect: Rect,
    name: &str,
    project: Option<&rulo_core::ProjectSummary>,
) {
    let theme = f.inp.theme;
    let active = project.is_some_and(|p| f.active_space_id == Some(p.id.as_str()));
    let hover = !f.inp.settings_open && rect.contains(f.mx, f.my) && list.contains(f.mx, f.my);
    if hover && project.is_some() {
        hover_fill(f.inp.dl, theme, rect, Some(list));
    }
    f.inp.dl.text_centered_in(
        f.inp.atlas,
        rect,
        &project_initials(name),
        FontFace::UiSmall,
        if active {
            theme.accent_orange
        } else if hover {
            theme.text_primary
        } else {
            theme.text_muted
        },
        Some(list),
    );
    let Some(p) = project else {
        return;
    };
    if hover {
        let tabs = p.tab_indices.len();
        let mut line1 = if is_es() {
            format!(
                "{}  ·  {tabs} {}",
                p.name,
                if tabs == 1 { "pestaña" } else { "pestañas" }
            )
        } else {
            format!(
                "{}  ·  {tabs} {}",
                p.name,
                if tabs == 1 { "tab" } else { "tabs" }
            )
        };
        if p.ai_chat_count > 0 {
            if is_es() {
                line1.push_str(&format!("  ·  {} IA", p.ai_chat_count));
            } else {
                line1.push_str(&format!("  ·  {} AI", p.ai_chat_count));
            }
        }
        let line2 = format!(
            "{NF_CPU} {}   {NF_RAM} {}",
            format_cpu_detail(p.cpu_percent),
            format_mem_detail(p.rss_bytes),
        );
        side_tooltip(f, rect, line1, line2);
    }
    f.hits.push(HitRegion {
        rect,
        target: HitTarget::SelectProject(p.id.clone()),
    });
}

fn draw_rail_session(
    f: &mut Frame<'_>,
    list: Rect,
    tile: Rect,
    s: &SessionView,
    ordinal: Option<usize>,
    seq: usize,
) {
    let theme = f.inp.theme;
    let icons = f.inp.icons;
    let selected = f.inp.view.focused_pane_id() == Some(s.pane_id.as_str());
    let hover = !f.inp.settings_open && tile.contains(f.mx, f.my) && list.contains(f.mx, f.my);
    let clip = Some(list);
    let dl = &mut *f.inp.dl;
    let fill = if selected {
        theme.overlay(0.12)
    } else if hover {
        theme.overlay(0.07)
    } else {
        Rgba::TRANSPARENT
    };
    let (cx, cy) = (RAIL_CX, tile.y + tile.h * 0.5);

    if selected || hover {
        dl.rounded_rect(tile, TILE_RADIUS, fill, Rgba::TRANSPARENT, 0.0, clip);
    }
    let now = f.inp.anim_time_secs;
    let mark = f
        .inp
        .chrome
        .attention
        .mark(theme, s, now, f.inp.reduce_motion);
    if let Some(mark) = mark {
        // Still, the tile is only tinted: outlines are for what moves.
        let line = if mark.moving {
            mark.line()
        } else {
            Rgba::TRANSPARENT
        };
        dl.rounded_rect(tile, TILE_RADIUS, mark.fill(), line, 1.0, clip);
        f.needs_smooth_anim |= mark.moving;
    }
    // One mark per session: a moving outline while it works, a dot once it needs a look.
    if s.agent.is_ai_agent() && s.status == AgentStatus::Working {
        let [r, g, b] = s.agent.brand_rgb();
        let brand = theme.visible_mark(Rgba::new(r, g, b, 1.0));
        if f.inp.reduce_motion {
            let ink = brand.with_alpha(0.6);
            dl.rounded_rect(tile, TILE_RADIUS, Rgba::TRANSPARENT, ink, 1.5, clip);
        } else {
            let phase = f.inp.anim_time_secs / 2.4 + seq as f32 * 0.27;
            dl.loading_border(
                WorkingAnimation::Comet,
                tile,
                TILE_RADIUS,
                1.5,
                brand,
                phase,
                clip,
            );
            f.needs_smooth_anim = true;
        }
    }
    let alpha = if selected || hover || s.agent.is_ai_agent() {
        1.0
    } else {
        0.7
    };
    dl.agent_icon(icons, cx, cy, 16.5, s.agent, alpha, clip);

    let dot = match s.status {
        AgentStatus::Blocked => Some(theme.status_waiting),
        AgentStatus::Done => Some(theme.status_done),
        AgentStatus::Failed | AgentStatus::RateLimited => Some(theme.status_failed),
        _ => None,
    };
    if let Some(color) = dot {
        let (x, y) = (cx + 11.0, cy + 9.5);
        dl.circle(x, y, 3.0, color, clip);
    }
    if let Some(n) = ordinal {
        dl.text_centered_in(
            f.inp.atlas,
            Rect::new(cx + 7.0, tile.y + 1.0, 9.0, 11.0),
            &n.to_string(),
            FontFace::UiTiny,
            if selected {
                theme.text_primary
            } else {
                theme.text_muted
            },
            clip,
        );
    }

    let asking = f.inp.chrome.attention.balloon();
    if hover && asking.is_none_or(|b| b.pane != s.pane_id) {
        // The tile has the logo and the number; everything else is only here.
        let line1 = match s.display_title() {
            "" => s.agent.display_name().to_string(),
            title => title.to_string(),
        };
        let mut line2 = translate_status_text(s.display_status_detail()).into_owned();
        if s.elapsed_secs >= 1.0 {
            let age = expanded_sidebar::short_elapsed(s.elapsed_secs);
            line2.push_str(&format!("  ·  {age}"));
        }
        if let Some(tokens) = &s.turn_tokens {
            line2.push_str(&format!("  ·  {tokens} tokens"));
        }
        if s.background_tasks > 0 {
            let work = expanded_sidebar::background_label(s);
            line2.push_str(&format!("  ·  {work}"));
        }
        let usage = usage_label(s.cpu_percent, s.rss_bytes);
        line2.push_str(&format!("  ·  {usage}"));
        side_tooltip(f, tile, line1, line2);
    }
    f.hits.push(HitRegion {
        rect: tile,
        target: HitTarget::SessionRow(s.pane_id.clone()),
    });
}

fn draw_rail_notice(f: &mut Frame<'_>, rect: Rect) {
    let Some(notice) = notice(&f.inp) else {
        return;
    };
    let hover = !f.inp.settings_open && rect.contains(f.mx, f.my);
    f.inp.dl.rounded_rect(
        rect,
        8.0,
        notice.color.with_alpha(if hover { 0.24 } else { 0.14 }),
        Rgba::TRANSPARENT,
        0.0,
        None,
    );
    f.inp.dl.icon_tinted(
        f.inp.icons,
        rect.x + rect.w * 0.5,
        rect.y + rect.h * 0.5,
        15.0,
        IconId::Line(notice.icon),
        notice.color,
        None,
    );
    if hover {
        side_tooltip(f, rect, notice.text, notice.hint.to_string());
    }
    f.hits.push(HitRegion {
        rect,
        target: notice.target,
    });
}

/// Quota rings, then the buttons that have something to show.
fn draw_rail_footer(f: &mut Frame<'_>, top: f32, archived: Option<usize>, remote: bool) {
    let view = f.inp.view;
    let theme = f.inp.theme;
    let icons = f.inp.icons;
    let anim = f.inp.anim_time_secs;
    f.inp
        .dl
        .rect(Rect::new(0.0, top, RAIL_W, 1.0), theme.overlay(0.07), None);
    let mut y = top + 8.0;
    let config = f.inp.config;
    for agent in config.sidebar_quotas.iter().copied() {
        let rect = Rect::new(RAIL_CX - 16.0, y, 32.0, RING_STRIDE - 2.0);
        let cy = y + RING_R + 2.0;
        let control = ChromeControl::Quota(agent);
        let on_chrome = f.inp.chrome.control_focus;
        let focused = on_chrome == Some(control);
        let hover = focused || !f.inp.settings_open && rect.contains(f.mx, f.my);
        if focused {
            surface::focus_outline(f.inp.dl, theme, rect, theme.sidebar_bg);
        }
        if focused || hover && on_chrome.is_none() {
            f.deferred_quota_popover = Some((agent, rect, true));
        }
        let model = OrbitalModel::from_quota(&view.quota(agent));
        let displayed = [Side::Left, Side::Right].map(|side| {
            f.inp
                .arc_anim
                .displayed(agent, side, model.value(side), anim)
        });
        orbital::draw_orbital(
            f.inp.dl,
            icons,
            theme,
            agent,
            RAIL_CX,
            cy,
            RING_R,
            12.5,
            &model,
            displayed,
            if hover { 1.0 } else { 0.94 },
        );
        orbital::draw_ring_values(
            f.inp.dl,
            f.inp.atlas,
            theme,
            &model,
            RAIL_CX,
            cy + RING_R + 8.0,
            0.0,
        );
        f.hits.push(HitRegion {
            rect,
            target: HitTarget::QuickAgent(agent),
        });
        f.controls.push((control, HitTarget::QuickAgent(agent)));
        y += RING_STRIDE;
    }

    let mut next_button = || {
        let rect = Rect::new(RAIL_CX - TILE * 0.5, y, TILE, 28.0);
        y += BUTTON_STRIDE;
        rect
    };
    if notice(&f.inp).is_some() {
        draw_rail_notice(f, next_button());
    }
    draw_supervisor_button(f, next_button());
    if remote {
        draw_remote_button(f, next_button());
    }
    draw_sound_button(f, next_button());
    let Some(count) = archived else {
        return;
    };
    let rect = next_button();
    let open = f.inp.chrome.archived_expanded;
    let hover = !f.inp.settings_open && rect.contains(f.mx, f.my);
    if open || hover {
        hover_fill(f.inp.dl, theme, rect, None);
    }
    let cy = rect.y + rect.h * 0.5;
    f.inp
        .dl
        .icon_centered(icons, rect.x + 10.0, cy, 14.0, IconId::Archive, 1.0, None);
    f.inp.dl.text_vcentered(
        f.inp.atlas,
        rect.x + 21.0,
        cy,
        &count.to_string(),
        FontFace::UiTiny,
        if open {
            theme.text_primary
        } else {
            theme.text_muted
        },
        None,
    );
    f.hits.push(HitRegion {
        rect,
        target: HitTarget::ArchivedToggle,
    });
}
