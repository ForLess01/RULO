use super::sidebar::{
    draw_remote_button, draw_sound_button, draw_supervisor_button, remote_button_width,
    supervisor_button_width,
};
use super::*;
use rulo_core::checks::Level;
use rulo_core::{is_es, tr, translate_status_text};
use std::borrow::Cow;

struct ExpandedState {
    list_rect: Rect,
    pad: f32,
    inner_w: f32,
    y: f32,
    row_h: f32,
    archived_n: usize,
    archived_h: f32,
    toolbar_h: f32,
    footer_top: f32,
}

impl ExpandedState {
    fn new() -> Self {
        Self {
            list_rect: Rect::new(0.0, 0.0, 0.0, 0.0),
            pad: 0.0,
            inner_w: 0.0,
            y: 0.0,
            row_h: 0.0,
            archived_n: 0,
            archived_h: 0.0,
            toolbar_h: 0.0,
            footer_top: 0.0,
        }
    }
}

pub(super) fn draw_expanded_sidebar(f: &mut Frame<'_>) {
    let mut st = ExpandedState::new();
    draw_sidebar_search(f, &mut st);
    draw_sidebar_filters(f, &mut st);
    draw_sidebar_sessions(f, &mut st);
    draw_notice_row(f, st.footer_top);
    draw_sidebar_footer(f, &mut st);
}

/// The search field, only while it is in use: the shortcut and the menu open it.
fn draw_sidebar_search(f: &mut Frame<'_>, st: &mut ExpandedState) {
    let chrome = f.inp.chrome;
    let theme = f.inp.theme;
    st.pad = 10.0;
    st.inner_w = (f.sidebar_w - st.pad * 2.0 - 1.0).max(80.0);
    st.row_h = 32.0;
    st.y = TOPBAR_H + 10.0;
    if !chrome.search_focused && chrome.search_query.is_empty() {
        return;
    }
    let dl = &mut *f.inp.dl;
    let atlas = &mut *f.inp.atlas;
    let rect = Rect::new(st.pad, st.y, st.inner_w, st.row_h);
    let cy = rect.y + rect.h * 0.5;
    let hover = !f.inp.settings_open && rect.contains(f.mx, f.my);
    let (fill, border) = if chrome.search_focused {
        (theme.well(0.28), theme.accent_orange.with_alpha(0.65))
    } else {
        let fill = theme.overlay(if hover { 0.10 } else { 0.06 });
        (fill, Rgba::TRANSPARENT)
    };
    dl.rounded_rect(rect, 8.0, fill, border, 1.0, None);
    let icon_x = rect.x + 17.0;
    dl.icon_centered(
        f.inp.icons,
        icon_x,
        cy,
        13.5,
        IconId::Search,
        1.0,
        Some(rect),
    );

    let text_x = rect.x + 30.0;
    let avail = (rect.w - 38.0).max(16.0);
    let (text, color) = if !chrome.search_query.is_empty() {
        let caret = if chrome.search_focused { "|" } else { "" };
        (
            format!("{}{caret}", chrome.search_query),
            theme.text_primary,
        )
    } else {
        (
            tr("Type to filter...", "Escribe para filtrar...").to_string(),
            theme.text_muted,
        )
    };
    dl.text_vcentered_truncated(
        atlas,
        text_x,
        cy,
        avail,
        &text,
        FontFace::UiSmall,
        color,
        Some(rect),
    );
    // IME preedit: underlined text at the caret.
    if chrome.search_focused {
        let typed_w = atlas.measure_text(FontFace::UiSmall, &chrome.search_query);
        let caret_x = (text_x + typed_w).min(text_x + avail);
        f.search_ime_anchor = Some((caret_x, cy - 8.0, 16.0));
        if let Some(pre) = f.inp.ime_preedit.filter(|p| !p.is_empty()) {
            let pw = atlas
                .measure_text(FontFace::UiSmall, pre)
                .min((text_x + avail - caret_x).max(8.0));
            dl.rect(
                Rect::new(caret_x, cy - 8.0, pw + 2.0, 16.0),
                theme.input_bg,
                Some(rect),
            );
            dl.text_vcentered_truncated(
                atlas,
                caret_x,
                cy,
                pw + 2.0,
                pre,
                FontFace::UiSmall,
                theme.text_primary,
                Some(rect),
            );
            dl.rect(
                Rect::new(caret_x, cy + 7.0, pw, 1.5),
                theme.text_primary,
                Some(rect),
            );
        }
    }
    f.hits.push(HitRegion {
        rect,
        target: HitTarget::SearchBox,
    });
    st.y += 40.0;
}

fn draw_sidebar_filters(f: &mut Frame<'_>, st: &mut ExpandedState) {
    let view = f.inp.view;
    let chrome = f.inp.chrome;
    let theme = f.inp.theme;
    let icons = f.inp.icons;
    let width = f.inp.width;
    let height = f.inp.height;
    let settings_open = f.inp.settings_open;
    let anim_time_secs = f.inp.anim_time_secs;
    let dl = &mut *f.inp.dl;
    let atlas = &mut *f.inp.atlas;
    let mx = f.mx;
    let my = f.my;
    let sidebar_w = f.sidebar_w;
    let sidebar_list_rect;
    let mut filter_anim_interval_ms = f.filter_anim_interval_ms;
    let mut hits = std::mem::take(&mut f.hits);
    let mut deferred_tooltip = std::mem::take(&mut f.deferred_tooltip);
    let pad = st.pad;
    let inner_w = st.inner_w;
    let mut y = st.y;

    // Three plain filters; only the active one carries a fill.
    let (all_n, waiting_n, working_n, archived_n) = view.counts();
    let track_rect = Rect::new(pad, y, inner_w, 28.0);

    let seg_pad = 1.0;
    let seg_h = track_rect.h - seg_pad * 2.0;
    let seg_y = track_rect.y + seg_pad;
    let seg_cy = seg_y + seg_h * 0.5;
    let usable_w = inner_w - seg_pad * 2.0 - 4.0;
    let seg_w = (usable_w / 3.0).floor();
    let seg_w_last = (usable_w - seg_w * 2.0).max(seg_w);

    let rect_all = Rect::new(track_rect.x + seg_pad, seg_y, seg_w, seg_h);
    let rect_wait = Rect::new(track_rect.x + seg_pad + seg_w + 2.0, seg_y, seg_w, seg_h);
    let rect_work = Rect::new(
        track_rect.x + seg_pad + seg_w * 2.0 + 4.0,
        seg_y,
        seg_w_last,
        seg_h,
    );

    let moving = !f.inp.reduce_motion;
    let wait_anim = moving && (waiting_n > 0 || (!settings_open && rect_wait.contains(mx, my)));
    let work_anim = moving && (working_n > 0 || (!settings_open && rect_work.contains(mx, my)));
    if work_anim {
        filter_anim_interval_ms = Some(155);
    } else if wait_anim {
        filter_anim_interval_ms = Some(625);
    }
    let hourglass_icon = IconId::hourglass_frame(if wait_anim {
        (anim_time_secs * 1.6) as usize
    } else {
        0
    });
    let walk_icon = IconId::walk_frame(if work_anim {
        (anim_time_secs * 6.5) as usize
    } else {
        0
    });

    let pills = [
        (
            rect_all,
            SessionFilter::All,
            HitTarget::FilterAll,
            IconId::FilterAll,
            all_n,
            theme.text_primary,
            if is_es() {
                format!("Todas las sesiones: {all_n}")
            } else {
                format!("All sessions: {all_n}")
            },
            tr(
                "Show every active session, shells included",
                "Todas las sesiones activas y terminales",
            ),
        ),
        (
            rect_wait,
            SessionFilter::Waiting,
            HitTarget::FilterWaiting,
            hourglass_icon,
            waiting_n,
            if waiting_n > 0 {
                theme.status_waiting
            } else {
                theme.text_secondary
            },
            if is_es() {
                format!("Esperando entrada: {waiting_n}")
            } else {
                format!("Waiting for input: {waiting_n}")
            },
            tr(
                "Blocked, failed or rate limited",
                "Bloqueadas, fallidas o en límite",
            ),
        ),
        (
            rect_work,
            SessionFilter::Working,
            HitTarget::FilterWorking,
            walk_icon,
            working_n,
            if working_n > 0 {
                theme.accent_orange
            } else {
                theme.text_secondary
            },
            if is_es() {
                format!("Trabajando ahora: {working_n}")
            } else {
                format!("Working right now: {working_n}")
            },
            tr(
                "Chats currently streaming or running tools",
                "Chats respondiendo o usando herramientas",
            ),
        ),
    ];

    for (rect, filter_kind, hit, icon_id, count, num_color, tip_l1, tip_l2) in pills {
        let active = !chrome.archived_expanded && chrome.filter == filter_kind;
        let hover = !settings_open && rect.contains(mx, my);
        let bg = if active {
            theme.overlay(0.13)
        } else if hover {
            theme.overlay(0.06)
        } else {
            Rgba::TRANSPARENT
        };
        if bg.a > 0.0 {
            dl.rounded_rect(rect, 6.5, bg, Rgba::TRANSPARENT, 0.0, None);
        }

        // Animated icon + text label as in the reference ("All 12", "Waiting 2"). When the
        // segment is too narrow the word is dropped (it stays in the tooltip), never the icon.
        let full_label = format!("{} {count}", filter_label(filter_kind));
        let count_label = count.to_string();
        let icon_sz = PILL_ICON_SIZE;
        let gap = PILL_ICON_GAP;
        let (show_icon, text_kind) = filter_pill_content(
            rect.w,
            atlas.measure_text(FontFace::UiSmall, &full_label),
            atlas.measure_text(FontFace::UiSmall, &count_label),
        );
        let label = match text_kind {
            PillText::LabelAndCount => full_label,
            PillText::CountOnly => count_label,
        };
        let label_w = atlas.measure_text(FontFace::UiSmall, &label);
        let content_w = if show_icon {
            icon_sz + gap + label_w
        } else {
            label_w
        };
        let start_x = rect.x + ((rect.w - content_w) * 0.5).max(4.0);
        let icon_alpha = if active || count > 0 || hover {
            0.96
        } else {
            0.52
        };
        let mut text_x = start_x;
        if show_icon {
            let icon_x = start_x + icon_sz * 0.5;
            let tint = match filter_kind {
                SessionFilter::All => None,
                SessionFilter::Waiting => Some(theme.status_waiting),
                SessionFilter::Working => Some(theme.accent_orange),
            };
            match tint {
                Some(c) => dl.icon_tinted(
                    icons,
                    icon_x,
                    seg_cy,
                    icon_sz,
                    icon_id,
                    c.with_alpha(icon_alpha),
                    Some(rect),
                ),
                None => dl.icon_centered(
                    icons,
                    icon_x,
                    seg_cy,
                    icon_sz,
                    icon_id,
                    icon_alpha,
                    Some(rect),
                ),
            }
            text_x += icon_sz + gap;
        }
        dl.text_vcentered_truncated(
            atlas,
            text_x,
            seg_cy,
            (rect.x + rect.w - 4.0 - text_x).max(12.0),
            &label,
            FontFace::UiSmall,
            if active {
                theme.text_primary
            } else if count > 0 {
                num_color
            } else {
                theme.text_muted
            },
            Some(rect),
        );

        if hover {
            let w1 = atlas.measure_text(FontFace::UiSmall, &tip_l1);
            let w2 = atlas.measure_text(FontFace::UiTiny, tip_l2);
            let tw = (w1.max(w2) + 22.0).clamp(160.0, 280.0);
            let tip_x = (rect.x + rect.w * 0.5 - tw * 0.5).clamp(8.0, (width - tw - 8.0).max(8.0));
            deferred_tooltip = Some((
                Rect::new(tip_x, track_rect.y + track_rect.h + 6.0, tw, 42.0),
                tip_l1,
                tip_l2.to_string(),
            ));
        }

        hits.push(HitRegion { rect, target: hit });
    }
    y += 38.0;

    // Archived drawer on the left; Supervisor, Remote Control and sound on the right.
    let archived_h = 34.0;
    // Quota rings with their numbers underneath.
    let toolbar_h = if f.inp.config.sidebar_quotas.is_empty() {
        6.0
    } else {
        58.0
    };
    let footer_top = (height - archived_h - toolbar_h).max(y + 40.0);

    let notice_h = if notice(&f.inp).is_some() {
        UPDATE_ROW_H
    } else {
        0.0
    };

    let list_h = (footer_top - notice_h - y).max(0.0);
    let list_rect = Rect::new(0.0, y, sidebar_w - 1.0, list_h);
    sidebar_list_rect = Some(list_rect);

    f.sidebar_list_rect = sidebar_list_rect;
    f.filter_anim_interval_ms = filter_anim_interval_ms;
    f.hits = hits;
    f.deferred_tooltip = deferred_tooltip;
    st.list_rect = list_rect;
    st.y = y;
    st.archived_n = archived_n;
    st.archived_h = archived_h;
    st.toolbar_h = toolbar_h;
    st.footer_top = footer_top;
}

/// Status text of a session row. An idle shell reports its own name as the status, which only
/// repeats the row's title, so it reads "Idle" instead.
fn row_status_label<'a>(session: &'a SessionView, shown_title: &str) -> Cow<'a, str> {
    if session.status.is_waiting() {
        return Cow::Borrowed(review_reason(session));
    }
    let detail = session.display_status_detail();
    if session.status == AgentStatus::Idle && detail.eq_ignore_ascii_case(shown_title) {
        Cow::Borrowed(tr("Idle", "Inactivo"))
    } else {
        translate_status_text(detail)
    }
}

/// What a session's row could not show.
#[derive(Debug, Default)]
struct HiddenDetails<'a> {
    title: Option<&'a str>,
    status: Option<Cow<'a, str>>,
    checks: Option<&'static str>,
    background: bool,
    branch: Option<&'a str>,
}

/// The two lines of a session's hover card: only what its row leaves out, then its usage. The
/// second line is empty when one is enough.
fn session_details(s: &SessionView, hidden: &HiddenDetails<'_>) -> (String, String) {
    let mut facts: Vec<String> = Vec::new();
    facts.extend(hidden.checks.map(str::to_owned));
    facts.extend(hidden.status.as_deref().map(str::to_owned));
    if hidden.background {
        facts.push(background_label(s));
    }
    facts.extend(hidden.branch.map(|b| format!("{NF_GIT_BRANCH} {b}")));
    let mut usage = usage_label(s.cpu_percent, s.rss_bytes);
    // The archive button takes the place of the elapsed time while the pointer is on the row.
    if s.elapsed_secs >= 1.0 {
        usage.push_str(&format!("   {}", short_elapsed(s.elapsed_secs)));
    }
    match (hidden.title, facts.is_empty()) {
        (Some(title), true) => (title.to_owned(), usage),
        (Some(title), false) => (title.to_owned(), format!("{}   {usage}", facts.join(", "))),
        (None, true) => (usage, String::new()),
        (None, false) => (facts.join(", "), usage),
    }
}

/// Background work in whole words: the daemon sends `1 sub · 2 bg` to fit the row.
pub(super) fn background_label(s: &SessionView) -> String {
    if s.background_detail.is_empty() {
        let n: usize = s.background_tasks.into();
        return if is_es() {
            if n == 1 {
                "1 tarea en segundo plano".to_owned()
            } else {
                format!("{n} tareas en segundo plano")
            }
        } else {
            counted(n, "background task")
        };
    }
    let whole = |part: &str| {
        let (n_str, noun) = part.split_once(' ')?;
        let n: usize = n_str.parse().ok()?;
        if is_es() {
            let label = match noun.trim_end_matches('s') {
                "sub" | "subagent" => {
                    if n == 1 {
                        "1 subagente".to_owned()
                    } else {
                        format!("{n} subagentes")
                    }
                }
                "bg" | "bg task" => {
                    if n == 1 {
                        "1 tarea en segundo plano".to_owned()
                    } else {
                        format!("{n} tareas en segundo plano")
                    }
                }
                "bg proc" => {
                    if n == 1 {
                        "1 proceso en segundo plano".to_owned()
                    } else {
                        format!("{n} procesos en segundo plano")
                    }
                }
                "bg shell" => {
                    if n == 1 {
                        "1 terminal en segundo plano".to_owned()
                    } else {
                        format!("{n} terminales en segundo plano")
                    }
                }
                other => {
                    let rest = other.strip_prefix("bg ")?;
                    format!("{n} {rest} en segundo plano")
                }
            };
            return Some(label);
        }
        let noun = match noun.trim_end_matches('s') {
            "sub" | "subagent" => "subagent".to_owned(),
            "bg" => "background task".to_owned(),
            "bg proc" => "background process".to_owned(),
            noun => format!("background {}", noun.strip_prefix("bg ")?),
        };
        Some(counted(n, &noun))
    };
    s.background_detail
        .split(" · ")
        .map(|part| whole(part.trim()).unwrap_or_else(|| part.to_owned()))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Whether the agent's own words say more than the row's label: `Waiting for approval` only
/// rewords `Approval needed`, a question does not.
fn adds_to_reason(detail: &str, shown: &str) -> bool {
    !detail.eq_ignore_ascii_case(shown) && !detail.to_ascii_lowercase().starts_with("waiting for")
}

/// A line down from (`x`, `top`) that turns into the row at `end_y` with a round corner.
fn draw_guide(
    dl: &mut DrawList,
    theme: &Theme,
    x: f32,
    top: f32,
    end_x: f32,
    end_y: f32,
    clip: Rect,
) {
    // The left and bottom edges of one rounded outline; the clip hides the other two.
    let radius = (end_x - x).max(1.0);
    let outline = Rect::new(
        x,
        top - radius * 2.0,
        radius * 2.0 + 1.0,
        end_y - top + radius * 2.0,
    );
    let shown = Rect::new(x - 1.0, top, radius + 1.0, end_y - top + 1.0);
    if let Some(shown) = intersect_rect(shown, clip) {
        let ink = theme.overlay(0.22);
        dl.rounded_rect(outline, radius, Rgba::TRANSPARENT, ink, 1.0, Some(shown));
    }
}

/// How far sessions sit to the right of their project's header.
const ROW_INDENT: f32 = 20.0;
const ROW_GAP: f32 = 2.0;

fn draw_sidebar_sessions(f: &mut Frame<'_>, st: &mut ExpandedState) {
    let view = f.inp.view;
    let chrome = f.inp.chrome;
    let theme = f.inp.theme;
    let icons = f.inp.icons;
    let height = f.inp.height;
    let settings_open = f.inp.settings_open;
    let anim_time_secs = f.inp.anim_time_secs;
    let dragging_session = f.inp.dragging_session;
    let dl = &mut *f.inp.dl;
    let atlas = &mut *f.inp.atlas;
    let mx = f.mx;
    let my = f.my;
    let sidebar_w = f.sidebar_w;
    let active_space_id = f.active_space_id;
    let mut filter_anim_interval_ms = f.filter_anim_interval_ms;
    let mut hits = std::mem::take(&mut f.hits);
    let mut deferred_tooltip = std::mem::take(&mut f.deferred_tooltip);
    let mut deferred_remote_popover = None;
    let remote_prev = f.inp.remote_ui.popover.clone();
    let mut session_row_rects = std::mem::take(&mut f.session_row_rects);
    let list_rect = st.list_rect;
    let pad = st.pad;
    let inner_w = st.inner_w;
    let y = st.y;
    let row_h = st.row_h;

    // Scrollable Sidebar Body: one repository-grouped session list (AI agents and shells).
    // A project header selects its Space (tabs in the top bar); rows focus/archive/drag sessions.
    let projects = view.projects();
    let project_groups = view.grouped_by_project_from(
        &projects,
        chrome.filter,
        &chrome.search_query,
        chrome.archived_expanded,
    );
    let focused_pane = view.focused_pane_id().unwrap_or("");
    let mut sy = y - chrome.sidebar_scroll;
    let mut marks_move = false;
    let reduce_motion = f.inp.reduce_motion;
    let mark_of = |s: &SessionView| {
        chrome
            .attention
            .mark(theme, s, anim_time_secs, reduce_motion)
    };
    let asking = chrome.attention.balloon().map(|b| b.pane.as_str());

    // Project actions remain above the grouped session list.
    if !projects.is_empty() {
        if sy + 20.0 > list_rect.y && sy < list_rect.y + list_rect.h {
            // Compact `+` button to spawn a new Space/Project (Cmd+N) without Finder popup
            dl.text_vcentered(
                atlas,
                pad + 4.0,
                sy + 10.0,
                tr("Projects", "Proyectos"),
                FontFace::UiSmall,
                theme.text_secondary,
                Some(list_rect),
            );
            let add_btn = Rect::new(sidebar_w - pad - 18.0, sy + 1.0, 18.0, 18.0);
            let add_hover =
                !settings_open && add_btn.contains(mx, my) && list_rect.contains(mx, my);
            if add_hover {
                dl.rounded_rect(
                    add_btn,
                    5.0,
                    theme.overlay(0.10),
                    Rgba::TRANSPARENT,
                    0.0,
                    Some(list_rect),
                );
            }
            dl.glyph_centered_in(
                atlas,
                add_btn,
                '+',
                FontFace::UiSmall,
                if add_hover {
                    theme.text_primary
                } else {
                    theme.text_muted
                },
                Some(add_btn),
            );
            push_hit_clipped(&mut hits, add_btn, list_rect, HitTarget::NewProjectBtn);
        }
        sy += 22.0;
        // (the rows below are the repository-grouped session list)
    }

    if project_groups.is_empty() && sy + 36.0 > list_rect.y && sy < list_rect.y + list_rect.h {
        let (empty_title, empty_sub) = if chrome.archived_expanded {
            (
                tr("No archived sessions", "No hay sesiones archivadas").to_string(),
                tr(
                    "Option-click a row to archive",
                    "Opción+clic en una fila para archivar",
                ),
            )
        } else if !chrome.search_query.trim().is_empty() {
            (
                if is_es() {
                    format!(
                        "Ninguna sesión coincide con \u{201c}{}\u{201d}",
                        chrome.search_query.trim()
                    )
                } else {
                    format!(
                        "No sessions match \u{201c}{}\u{201d}",
                        chrome.search_query.trim()
                    )
                },
                tr(
                    "Clear the search to see every session",
                    "Borra la búsqueda para ver todas las sesiones",
                ),
            )
        } else if view.sessions.iter().all(|s| s.archived) {
            (
                tr("No sessions yet", "Aún no hay sesiones").to_string(),
                if cfg!(target_os = "macos") {
                    tr(
                        "Press \u{2318}T, or click an agent below",
                        "Pulsa \u{2318}T o haz clic en un agente abajo",
                    )
                } else {
                    tr(
                        "Press Ctrl+Shift+T, or click an agent below",
                        "Pulsa Ctrl+Shift+T o haz clic en un agente abajo",
                    )
                },
            )
        } else {
            (
                tr(
                    "No sessions in this filter",
                    "No hay sesiones con este filtro",
                )
                .to_string(),
                tr(
                    "Pick All to see every session",
                    "Elige Todas para ver todas las sesiones",
                ),
            )
        };
        let filtered = !chrome.search_query.is_empty()
            || chrome.filter != SessionFilter::All
            || chrome.archived_expanded;
        if filtered {
            let clear = Rect::new(pad, sy + 34.0, inner_w, 26.0);
            dl.rounded_rect(
                clear,
                6.0,
                if clear.contains(mx, my) {
                    theme.row_selected_bg
                } else {
                    theme.pill_active_bg
                },
                theme.border,
                1.0,
                Some(list_rect),
            );
            dl.text_centered_in(
                atlas,
                clear,
                tr("Clear filter", "Limpiar filtro"),
                FontFace::UiSmall,
                theme.text_primary,
                Some(list_rect),
            );
            push_hit_clipped(&mut hits, clear, list_rect, HitTarget::ClearFilter);
        }
        dl.text_vcentered_truncated(
            atlas,
            pad + 2.0,
            sy + 10.0,
            inner_w - 4.0,
            &empty_title,
            FontFace::UiSmall,
            theme.text_muted,
            Some(list_rect),
        );
        dl.text_vcentered_truncated(
            atlas,
            pad + 2.0,
            sy + 26.0,
            inner_w - 4.0,
            empty_sub,
            FontFace::UiTiny,
            theme.text_dim,
            Some(list_rect),
        );
        sy += if filtered { 64.0 } else { 36.0 };
    }

    for group in &project_groups {
        let proj = group
            .space_id
            .as_deref()
            .and_then(|id| projects.iter().find(|p| p.id == id));
        let group_key = group
            .space_id
            .clone()
            .unwrap_or_else(|| group.project.clone());
        let is_collapsed = chrome.collapsed_projects.contains(&group_key);
        let is_selected_proj =
            group.space_id.is_some() && active_space_id == group.space_id.as_deref();

        // Muted project header (git root / cwd basename). Click selects the Space and its tabs.
        let hdr_rect = Rect::new(pad - 2.0, sy, inner_w + 4.0, 26.0);
        let hdr_cy = hdr_rect.y + hdr_rect.h * 0.5;
        let hdr_visible =
            hdr_rect.y + hdr_rect.h >= list_rect.y && hdr_rect.y <= list_rect.y + list_rect.h;
        let hdr_hover = !settings_open
            && hdr_visible
            && hdr_rect.contains(mx, my)
            && list_rect.contains(mx, my);

        let mut group_mark: Option<attention::Mark> = None;
        let mut group_has_waiting = false;
        let mut group_has_working = false;
        let mut group_rss = 0u64;
        let mut group_cpu = 0.0f32;
        for pid in &group.pane_ids {
            if let Some(s) = view.session(pid) {
                let mark = mark_of(s);
                group_mark = match (group_mark, mark) {
                    (Some(a), Some(b)) => Some(a.stronger(b)),
                    (a, b) => a.or(b),
                };
                group_has_waiting |= s.status.is_waiting();
                group_has_working |= s.status.is_working();
                group_rss = group_rss.saturating_add(s.rss_bytes);
                group_cpu += s.cpu_percent;
            }
        }

        if hdr_visible {
            let badge_rect = Rect::new(hdr_rect.x + hdr_rect.w - 26.0, hdr_cy - 9.0, 20.0, 18.0);
            let badge_hover =
                !settings_open && badge_rect.contains(mx, my) && list_rect.contains(mx, my);

            // Remote Control toggle: the header root is cached per cwd across frames.
            let remote = proj.map(|p| {
                let (root, rc) = remote_control::lookup(
                    &view.remote_controls,
                    &mut f.inp.remote_ui.roots,
                    &p.cwd,
                );
                let icon = Rect::new(badge_rect.x - 24.0, hdr_cy - 10.0, 20.0, 20.0);
                (root, rc, icon)
            });
            let remote_hover = remote.as_ref().is_some_and(|(_, _, icon)| {
                !settings_open && icon.contains(mx, my) && list_rect.contains(mx, my)
            });
            let remote_active = !settings_open
                && remote.as_ref().is_some_and(|(root, _, icon)| {
                    remote_hover
                        || remote_prev.as_ref().is_some_and(|(r, pop)| {
                            r == root && remote_control::keeps_open((mx, my), *icon, *pop)
                        })
                });

            if let Some(mark) = group_mark.filter(|_| is_collapsed) {
                marks_move |= mark.moving;
                dl.rounded_rect(
                    hdr_rect,
                    7.0,
                    mark.fill(),
                    mark.line(),
                    1.0,
                    Some(list_rect),
                );
            }
            // The header is a label, not a card: weight and colour set it above its sessions.
            if hdr_hover {
                dl.rounded_rect(
                    hdr_rect,
                    7.0,
                    theme.overlay(0.05),
                    Rgba::TRANSPARENT,
                    0.0,
                    Some(list_rect),
                );
            }
            dl.icon_centered(
                icons,
                hdr_rect.x + 15.0,
                hdr_cy,
                13.0,
                IconId::Folder,
                if is_selected_proj { 0.98 } else { 0.74 },
                Some(list_rect),
            );

            let collapsed_dot = is_collapsed && (group_has_waiting || group_has_working);
            if badge_hover {
                dl.rounded_rect(
                    badge_rect,
                    5.0,
                    theme.overlay(0.10),
                    Rgba::TRANSPARENT,
                    0.0,
                    Some(list_rect),
                );
            }
            dl.icon_centered(
                icons,
                badge_rect.x + badge_rect.w * 0.5,
                hdr_cy,
                13.0,
                if is_collapsed {
                    IconId::ChevronDown
                } else {
                    IconId::ChevronUp
                },
                if badge_hover || hdr_hover { 1.0 } else { 0.7 },
                Some(list_rect),
            );
            let mut right_edge = badge_rect.x - 6.0;
            if let Some((root, rc, icon)) = &remote {
                let tone = remote_control::tone_of(rc.map(|v| &v.state));
                let cx = icon.x + icon.w * 0.5;
                // Off is the usual state, so the toggle only shows while the pointer is here.
                let phone_alpha = if tone != remote_control::Tone::Off {
                    1.0
                } else if remote_active {
                    0.85
                } else if hdr_hover {
                    0.5
                } else {
                    0.0
                };
                if phone_alpha > 0.0 {
                    right_edge = icon.x - 4.0;
                    dl.icon_centered(
                        icons,
                        cx,
                        hdr_cy,
                        14.0,
                        IconId::Phone,
                        phone_alpha,
                        Some(list_rect),
                    );
                }
                if remote_hover {
                    dl.rounded_rect(
                        *icon,
                        5.0,
                        theme.pill_hover_bg,
                        Rgba::TRANSPARENT,
                        0.0,
                        Some(list_rect),
                    );
                }
                if tone != remote_control::Tone::Off {
                    dl.circle(
                        cx + 5.5,
                        hdr_cy + 5.0,
                        2.8,
                        remote_control::tone_color(theme, tone),
                        Some(list_rect),
                    );
                }
                if remote_active {
                    deferred_remote_popover = Some((root.clone(), group.project.clone(), *icon));
                }
            }
            if collapsed_dot {
                let dc = if group_has_waiting {
                    theme.status_waiting
                } else {
                    theme.accent_orange
                };
                dl.circle(right_edge - 3.0, hdr_cy, 2.8, dc, Some(list_rect));
                right_edge -= 11.0;
            }
            let name_x = hdr_rect.x + 28.0;
            let name_cut = atlas.measure_text(FontFace::UiMedium, &group.project)
                > (right_edge - name_x).max(32.0);
            dl.text_vcentered_truncated(
                atlas,
                name_x,
                hdr_cy,
                (right_edge - name_x).max(32.0),
                &group.project,
                FontFace::UiMedium,
                if is_selected_proj || hdr_hover {
                    theme.text_primary
                } else {
                    theme.text_secondary
                },
                Some(list_rect),
            );

            if badge_hover {
                let verb = if is_collapsed {
                    tr("Expand", "Expandir")
                } else {
                    tr("Collapse", "Contraer")
                };
                let l1 = format!("{verb} {}", group.project);
                let l2 = String::new();
                let (tw, th) = tooltip_size(atlas, &l1, &l2);
                let ty = (hdr_cy - th * 0.5)
                    .clamp(TOPBAR_H + 6.0, (height - th - 6.0).max(TOPBAR_H + 6.0));
                deferred_tooltip = Some((Rect::new(sidebar_w + 8.0, ty, tw, th), l1, l2));
            } else if hdr_hover && !remote_active {
                let tabs = proj.map_or(0, |p| p.tab_indices.len());
                let usage = usage_label(
                    proj.map_or(group_cpu, |p| p.cpu_percent),
                    proj.map_or(group_rss, |p| p.rss_bytes),
                );
                let sessions = group.pane_ids.len();
                let sessions_label = if is_es() {
                    if sessions == 1 {
                        "1 sesión".to_owned()
                    } else {
                        format!("{sessions} sesiones")
                    }
                } else {
                    counted(sessions, "session")
                };
                let mut holds = sessions_label;
                // Splits make the tabs differ from the sessions.
                if tabs > 0 && tabs != sessions {
                    let tabs_label = if is_es() {
                        if tabs == 1 {
                            "1 pestaña".to_owned()
                        } else {
                            format!("{tabs} pestañas")
                        }
                    } else {
                        counted(tabs, "tab")
                    };
                    holds.push_str(&format!(", {tabs_label}"));
                }
                let usage = format!("{holds}   {usage}");
                let (l1, l2) = if name_cut {
                    (group.project.clone(), usage)
                } else {
                    (usage, String::new())
                };
                let (tw, th) = tooltip_size(atlas, &l1, &l2);
                let ty = (hdr_cy - th * 0.5)
                    .clamp(TOPBAR_H + 6.0, (height - th - 6.0).max(TOPBAR_H + 6.0));
                deferred_tooltip = Some((Rect::new(sidebar_w + 8.0, ty, tw, th), l1, l2));
            }

            // Header selects the project/space (as the old PROJECTS entry); the count badge
            // is pushed last so it wins the hit-test and toggles collapse.
            if let Some(id) = &group.space_id {
                push_hit_clipped(
                    &mut hits,
                    hdr_rect,
                    list_rect,
                    HitTarget::SelectProject(id.clone()),
                );
            }
            push_hit_clipped(
                &mut hits,
                badge_rect,
                list_rect,
                HitTarget::ToggleProjectGroup(group_key.clone()),
            );
            if let Some((root, _, icon)) = &remote {
                push_hit_clipped(
                    &mut hits,
                    *icon,
                    list_rect,
                    HitTarget::RemoteToggle(root.clone()),
                );
            }
        }

        sy += 28.0;

        if is_collapsed {
            sy += 4.0;
            continue;
        }

        let row_x = hdr_rect.x + ROW_INDENT;
        let row_w = (hdr_rect.w - ROW_INDENT).max(96.0);

        let valid_panes: Vec<&str> = group
            .pane_ids
            .iter()
            .map(String::as_str)
            .filter(|pid| view.session(pid).is_some())
            .collect();

        // Guide line from the project's folder, turning into its last session.
        let mut last_mid = None;
        let mut row_top = sy;
        for h in valid_panes
            .iter()
            .filter_map(|id| view.session(id))
            .map(row_height)
        {
            last_mid = Some(row_top + h * 0.5);
            row_top += h + ROW_GAP;
        }
        if let Some(end) = last_mid {
            draw_guide(
                dl,
                theme,
                hdr_rect.x + 9.0,
                sy - 4.0,
                row_x - 2.0,
                end,
                list_rect,
            );
        }

        for pane_id in valid_panes {
            let Some(s) = view.session(pane_id) else {
                continue;
            };
            let row_h = row_height(s);
            let one_line = is_plain_shell(s);
            let base_row = Rect::new(row_x, sy, row_w, row_h);
            let is_dragged_row = dragging_session
                .map(|(id, _)| id == s.pane_id)
                .unwrap_or(false);
            let row_rect =
                if let Some((_, dy)) = dragging_session.filter(|(id, _)| *id == s.pane_id) {
                    Rect::new(
                        base_row.x,
                        base_row.y + dy.clamp(-32.0, 32.0),
                        base_row.w,
                        base_row.h,
                    )
                } else {
                    base_row
                };
            // Rows reorder within their project group (the key is the group name).
            session_row_rects.push((s.pane_id.clone(), group.project.clone(), base_row));

            if row_rect.y + row_rect.h >= list_rect.y && row_rect.y <= list_rect.y + list_rect.h {
                let is_selected = s.pane_id == focused_pane;
                let is_hover =
                    !settings_open && row_rect.contains(mx, my) && list_rect.contains(mx, my);

                // Authentic Apple macOS sidebar list selection: frosted translucent pill, zero harsh borders
                let row_bg = if is_dragged_row {
                    theme.overlay(0.15)
                } else if is_selected {
                    theme.overlay(0.11)
                } else if is_hover {
                    theme.overlay(0.055)
                } else {
                    Rgba::TRANSPARENT
                };
                if row_bg.a > 0.0 {
                    let (border_col, border_w) = if is_dragged_row {
                        (theme.accent_orange.with_alpha(0.75), 1.0)
                    } else {
                        (Rgba::TRANSPARENT, 0.0)
                    };
                    dl.rounded_rect(row_rect, 7.5, row_bg, border_col, border_w, Some(list_rect));
                    if is_selected && !is_dragged_row {
                        dl.rect(
                            Rect::new(
                                row_rect.x + 7.0,
                                row_rect.y + 0.5,
                                (row_rect.w - 14.0).max(0.0),
                                1.0,
                            ),
                            Rgba::new(1.0, 1.0, 1.0, 0.10),
                            Some(list_rect),
                        );
                    }
                }

                let mark = mark_of(s).filter(|_| !is_dragged_row);
                if let Some(mark) = mark {
                    marks_move |= mark.moving;
                    let (fill, line) = (mark.fill(), mark.line());
                    dl.rounded_rect(row_rect, 7.5, fill, line, 1.0, Some(list_rect));
                }
                let news = mark.is_some_and(|m| m.pending);

                let row_mid = row_rect.y + row_rect.h * 0.5;
                let top_line_cy = if one_line { row_mid } else { row_rect.y + 12.5 };
                let bot_line_cy = row_rect.y + 27.0;
                let text_left = row_rect.x + 26.0;
                dl.agent_icon(
                    icons,
                    row_rect.x + 13.0,
                    row_mid,
                    13.5,
                    s.agent,
                    if is_selected || is_hover { 0.98 } else { 0.86 },
                    Some(list_rect),
                );

                if let Some(color) = status_dot(theme, s) {
                    let (x, y) = (row_rect.x + 18.5, row_mid + 6.0);
                    dl.circle(x, y, 3.0, color, Some(list_rect));
                }

                // Line 1 right: hover reveals quick Archive/Restore icon; rest shows quiet elapsed time
                let archive_btn = Rect::new(
                    row_rect.x + row_rect.w - 24.0,
                    top_line_cy - 9.0,
                    18.0,
                    18.0,
                );
                let show_archive_btn = is_hover && !is_dragged_row;
                let archive_hover = show_archive_btn && archive_btn.contains(mx, my);

                let top_right_reserved = if show_archive_btn {
                    if archive_hover {
                        dl.rounded_rect(
                            archive_btn,
                            5.0,
                            theme.overlay(0.12),
                            Rgba::TRANSPARENT,
                            0.0,
                            Some(list_rect),
                        );
                        let (l1, l2) = if chrome.archived_expanded {
                            (
                                tr("Restore session", "Restaurar sesión"),
                                tr("Move back to active sessions", "Volver a sesiones activas"),
                            )
                        } else {
                            (
                                tr("Archive session", "Archivar sesión"),
                                tr(
                                    "Hide from active list (reversible)",
                                    "Ocultar de activas (reversible)",
                                ),
                            )
                        };
                        let tw = (atlas
                            .measure_text(FontFace::UiSmall, l1)
                            .max(atlas.measure_text(FontFace::UiTiny, l2))
                            + 22.0)
                            .clamp(165.0, 235.0);
                        let th = 40.0;
                        let ty = (row_rect.y + row_rect.h * 0.5 - th * 0.5)
                            .clamp(TOPBAR_H + 6.0, (height - th - 6.0).max(TOPBAR_H + 6.0));
                        deferred_tooltip = Some((
                            Rect::new(sidebar_w + 8.0, ty, tw, th),
                            l1.to_string(),
                            l2.to_string(),
                        ));
                    }
                    dl.icon_centered(
                        icons,
                        archive_btn.x + archive_btn.w * 0.5,
                        archive_btn.y + archive_btn.h * 0.5,
                        11.5,
                        IconId::Archive,
                        if archive_hover { 0.96 } else { 0.58 },
                        Some(list_rect),
                    );
                    28.0
                } else {
                    let time_str = short_elapsed(s.elapsed_secs);
                    let time_w = atlas.measure_text(FontFace::UiTiny, &time_str);
                    dl.text_vcentered(
                        atlas,
                        row_rect.x + row_rect.w - time_w - 8.0,
                        top_line_cy,
                        &time_str,
                        FontFace::UiTiny,
                        theme.text_dim,
                        Some(list_rect),
                    );
                    time_w + 14.0
                };

                // Line 1 left: brand icon + clean primary title
                let clean_title = s.display_title();
                let display_title = if clean_title == s.project || clean_title.is_empty() {
                    s.agent.display_name().to_string()
                } else {
                    clean_title.to_string()
                };
                let title_face = if is_selected || news {
                    FontFace::UiMedium
                } else {
                    FontFace::UiSmall
                };
                let title_max_w =
                    (row_rect.x + row_rect.w - top_right_reserved - 6.0 - text_left).max(24.0);
                let mut hidden = HiddenDetails {
                    title: (atlas.measure_text(title_face, &display_title) > title_max_w)
                        .then_some(display_title.as_str()),
                    background: s.background_tasks > 0,
                    ..Default::default()
                };
                dl.text_vcentered_truncated(
                    atlas,
                    text_left,
                    top_line_cy,
                    title_max_w,
                    &display_title,
                    title_face,
                    if is_selected {
                        theme.text_primary
                    } else {
                        theme.text_primary.with_alpha(0.88)
                    },
                    Some(list_rect),
                );

                let branch = s.git_branch.as_deref().filter(|b| {
                    !b.is_empty()
                        && !view.focused_session().is_some_and(|active| {
                            active.project == s.project && active.git_branch == s.git_branch
                        })
                });
                if one_line {
                    // An idle shell has no status worth a line; its branch follows the name.
                    if let Some(branch) = branch {
                        let used = atlas.measure_text(title_face, &display_title) + 8.0;
                        if title_max_w - used >= 40.0 {
                            dl.text_vcentered_truncated(
                                atlas,
                                text_left + used,
                                top_line_cy,
                                title_max_w - used,
                                branch,
                                FontFace::UiTiny,
                                theme.text_dim,
                                Some(list_rect),
                            );
                        }
                    }
                } else {
                    // Line 2: one status in words. Its numbers and names are at the right.
                    let face = FontFace::UiTiny;
                    let mut row_right = row_rect.x + row_rect.w - 8.0;
                    let mut x = text_left;
                    // Only what moves gets a mark; the words say the rest.
                    if s.status == AgentStatus::Working {
                        const SPINNER: [char; 10] =
                            ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];
                        let glyph = if f.inp.reduce_motion {
                            '⠿'
                        } else {
                            filter_anim_interval_ms =
                                Some(filter_anim_interval_ms.map_or(85, |cur| cur.min(85)));
                            SPINNER[(anim_time_secs * 11.5) as usize % SPINNER.len()]
                        };
                        dl.glyph_centered_in(
                            atlas,
                            Rect::new(x - 1.0, bot_line_cy - 7.0, SPINNER_W, 14.0),
                            glyph,
                            face,
                            status_color(theme, s.status),
                            Some(list_rect),
                        );
                        x += SPINNER_W + 3.0;
                    }

                    // The turn's tokens sit under the elapsed time, apart from the status.
                    if let Some(tokens) = &s.turn_tokens {
                        let w = atlas.measure_text(face, tokens);
                        dl.text_vcentered(
                            atlas,
                            row_right - w,
                            bot_line_cy,
                            tokens,
                            face,
                            theme.text_dim,
                            Some(list_rect),
                        );
                        row_right -= w + 8.0;
                    }

                    let (status_label, status_ink) = row_status(theme, s, &display_title, news);
                    let status_full_w = atlas.measure_text(face, &status_label);
                    let status_w = status_full_w.min((row_right - x).max(20.0));
                    // The row names the reason; the question itself is only in the details.
                    let detail = s.display_status_detail();
                    let translated_detail = translate_status_text(detail);
                    hidden.checks = checks_note(s);
                    // `Ready` says nothing that the dot and the label do not.
                    let ready = s.status == AgentStatus::Done && detail == "Ready";
                    if !ready
                        && adds_to_reason(detail, &status_label)
                        && !translated_detail.eq_ignore_ascii_case(&status_label)
                    {
                        hidden.status = Some(translated_detail);
                    } else if status_w < status_full_w {
                        hidden.status = Some(status_label.clone());
                    }
                    dl.text_vcentered_truncated(
                        atlas,
                        x,
                        bot_line_cy,
                        status_w + 0.5,
                        &status_label,
                        face,
                        status_ink,
                        Some(list_rect),
                    );
                    x += status_w + 10.0;

                    let mut background = None;
                    if s.background_tasks > 0 && s.status != AgentStatus::Working {
                        let short = if is_es() {
                            let n = s.background_tasks;
                            format!("{n} {}", if n == 1 { "tarea" } else { "tareas" })
                        } else {
                            format!("{} bg", s.background_tasks)
                        };
                        let full = if s.background_detail.is_empty() {
                            short.clone()
                        } else if is_es() {
                            background_label(s)
                        } else {
                            s.background_detail.replace(" · ", ", ")
                        };
                        let room = row_right - x;
                        let fits = atlas.measure_text(face, &full) <= room;
                        let label = if fits { full } else { short };
                        let w = atlas.measure_text(face, &label);
                        if w <= room {
                            hidden.background = !fits || s.background_detail.is_empty();
                            background = Some((label, w));
                        }
                    }

                    if let Some(branch) = branch {
                        let taken = background.as_ref().map_or(0.0, |(_, w)| w + 12.0);
                        let room = row_right - x - taken;
                        if room >= 44.0 {
                            let full = branch;
                            let branch = truncated_text(atlas, face, branch, room.min(84.0));
                            hidden.branch = (branch != full).then_some(full);
                            let bw = atlas.measure_text(face, &branch);
                            dl.text_vcentered(
                                atlas,
                                row_right - bw,
                                bot_line_cy,
                                &branch,
                                face,
                                theme.text_dim,
                                Some(list_rect),
                            );
                            row_right -= bw + 12.0;
                        }
                    }
                    if let Some((label, w)) = background {
                        dl.text_vcentered(
                            atlas,
                            row_right - w,
                            bot_line_cy,
                            &label,
                            face,
                            theme.text_muted,
                            Some(list_rect),
                        );
                    }
                }

                // The balloon already tells what this session wants.
                if show_archive_btn && !archive_hover && asking != Some(pane_id) {
                    let (l1, l2) = session_details(s, &hidden);
                    let (tw, th) = tooltip_size(atlas, &l1, &l2);
                    let ty = (row_mid - th * 0.5)
                        .clamp(TOPBAR_H + 6.0, (height - th - 6.0).max(TOPBAR_H + 6.0));
                    deferred_tooltip = Some((Rect::new(sidebar_w + 8.0, ty, tw, th), l1, l2));
                }

                push_hit_clipped(
                    &mut hits,
                    row_rect,
                    list_rect,
                    HitTarget::SessionRow(s.pane_id.clone()),
                );
                if show_archive_btn {
                    push_hit_clipped(
                        &mut hits,
                        archive_btn,
                        list_rect,
                        HitTarget::ArchiveSession(s.pane_id.clone()),
                    );
                }
            }
            sy += row_h + ROW_GAP;
        }
        sy += 10.0;
    }

    f.sidebar_max_scroll = (sy - 10.0 + chrome.sidebar_scroll - list_rect.y - list_rect.h).max(0.0);
    f.filter_anim_interval_ms = filter_anim_interval_ms;
    f.needs_smooth_anim |= marks_move;
    f.hits = hits;
    f.deferred_tooltip = deferred_tooltip;
    f.deferred_remote_popover = deferred_remote_popover;
    f.session_row_rects = session_row_rects;
    st.row_h = row_h;
}

fn draw_sidebar_footer(f: &mut Frame<'_>, st: &mut ExpandedState) {
    let view = f.inp.view;
    let chrome = f.inp.chrome;
    let theme = f.inp.theme;
    let icons = f.inp.icons;
    let settings_open = f.inp.settings_open;
    let anim_time_secs = f.inp.anim_time_secs;
    let dl = &mut *f.inp.dl;
    let atlas = &mut *f.inp.atlas;
    let arc_anim = &mut *f.inp.arc_anim;
    let mx = f.mx;
    let my = f.my;
    let sidebar_w = f.sidebar_w;
    let mut hits = std::mem::take(&mut f.hits);
    let mut deferred_quota_popover = std::mem::take(&mut f.deferred_quota_popover);
    let pad = st.pad;
    let archived_n = st.archived_n;
    let archived_h = st.archived_h;
    let toolbar_h = st.toolbar_h;
    let footer_top = st.footer_top;

    // Quota rings: each one also launches its agent.
    let tb_y = footer_top;
    dl.rect(
        Rect::new(0.0, tb_y, sidebar_w - 1.0, 1.0),
        theme.overlay(0.07),
        None,
    );
    let shown = &f.inp.config.sidebar_quotas;
    let (first, stride) = orbital::footer_layout(sidebar_w - 1.0 - pad * 2.0, shown.len());
    let ring_cy = tb_y + 9.0 + orbital::FOOTER_RING_R;
    for (i, agent) in shown.iter().copied().enumerate() {
        let cx = pad + first + stride * i as f32;
        let r = Rect::new(cx - 18.0, tb_y + 5.0, 36.0, 51.0);
        let control = ChromeControl::Quota(agent);
        let focused = chrome.control_focus == Some(control);
        let hover = focused || !settings_open && r.contains(mx, my);
        if focused {
            surface::focus_outline(dl, theme, r, theme.sidebar_bg);
        }
        let quota = view.quota(agent);
        let model = OrbitalModel::from_quota(&quota);
        let disp = [Side::Left, Side::Right]
            .map(|side| arc_anim.displayed(agent, side, model.value(side), anim_time_secs));
        if focused || hover && chrome.control_focus.is_none() {
            deferred_quota_popover = Some((agent, r, false));
        }
        orbital::draw_orbital(
            dl,
            icons,
            theme,
            agent,
            cx,
            ring_cy,
            orbital::FOOTER_RING_R,
            16.0,
            &model,
            disp,
            if hover { 1.0 } else { 0.94 },
        );
        orbital::draw_ring_values(
            dl,
            atlas,
            theme,
            &model,
            cx,
            ring_cy + orbital::FOOTER_RING_R + 10.0,
            stride - 6.0,
        );
        hits.push(HitRegion {
            rect: r,
            target: HitTarget::QuickAgent(agent),
        });
        f.controls.push((control, HitTarget::QuickAgent(agent)));
    }

    let bar = Rect::new(0.0, tb_y + toolbar_h, sidebar_w - 1.0, archived_h);
    let bar_cy = bar.y + bar.h * 0.5 - 2.0;
    let sound_rect = Rect::new(bar.w - pad - 26.0, bar_cy - 13.0, 26.0, 26.0);
    f.hits = hits;
    f.deferred_quota_popover = deferred_quota_popover;
    draw_sound_button(f, sound_rect);
    let remote_w = remote_button_width(f);
    let remote_rect = Rect::new(sound_rect.x - 2.0 - remote_w, bar_cy - 13.0, remote_w, 26.0);
    draw_remote_button(f, remote_rect);
    let supervisor_w = supervisor_button_width(f);
    let supervisor_rect = Rect::new(
        remote_rect.x - 2.0 - supervisor_w,
        bar_cy - 13.0,
        supervisor_w,
        26.0,
    );
    draw_supervisor_button(f, supervisor_rect);

    // An empty drawer is nothing to open: the row shows up with the first archived session.
    if archived_n == 0 && !chrome.archived_expanded {
        return;
    }
    let dl = &mut *f.inp.dl;
    let atlas = &mut *f.inp.atlas;
    let arch_rect = Rect::new(
        pad - 4.0,
        bar_cy - 13.0,
        (supervisor_rect.x - 4.0 - (pad - 4.0)).max(0.0),
        26.0,
    );
    let arch_hover = !settings_open && arch_rect.contains(mx, my);
    if chrome.archived_expanded || arch_hover {
        dl.rounded_rect(
            arch_rect,
            7.0,
            theme.overlay(if chrome.archived_expanded { 0.10 } else { 0.06 }),
            Rgba::TRANSPARENT,
            0.0,
            None,
        );
    }
    let ink = if chrome.archived_expanded || arch_hover {
        theme.text_primary
    } else {
        theme.text_muted
    };
    dl.icon_centered(
        icons,
        pad + 8.0,
        bar_cy,
        14.0,
        IconId::Archive,
        1.0,
        Some(arch_rect),
    );
    dl.text_vcentered_truncated(
        atlas,
        pad + 22.0,
        bar_cy,
        (arch_rect.x + arch_rect.w - pad - 28.0).max(0.0),
        &format!("{}  {archived_n}", tr("Archived", "Archivadas")),
        FontFace::UiSmall,
        ink,
        Some(arch_rect),
    );
    f.hits.push(HitRegion {
        rect: arch_rect,
        target: HitTarget::ArchivedToggle,
    });
}

const UPDATE_ROW_H: f32 = 40.0;

/// Row above the footer with the most pressing notice. It stays until the user deals with it.
fn draw_notice_row(f: &mut Frame<'_>, footer_top: f32) {
    let Some(notice) = notice(&f.inp) else {
        return;
    };
    let theme = f.inp.theme;
    let dl = &mut *f.inp.dl;
    let row = Rect::new(
        8.0,
        footer_top - UPDATE_ROW_H + 3.0,
        f.sidebar_w - 17.0,
        UPDATE_ROW_H - 8.0,
    );
    let hover = !f.inp.settings_open && row.contains(f.mx, f.my);
    dl.rounded_rect(
        row,
        8.0,
        notice.color.with_alpha(if hover { 0.20 } else { 0.12 }),
        notice.color.with_alpha(0.35),
        1.0,
        None,
    );
    let cy = row.y + row.h * 0.5;
    dl.icon_tinted(
        f.inp.icons,
        row.x + 16.0,
        cy,
        14.0,
        IconId::Line(notice.icon),
        notice.color,
        Some(row),
    );
    dl.text_vcentered_truncated(
        f.inp.atlas,
        row.x + 30.0,
        cy,
        row.w - 40.0,
        &notice.text,
        FontFace::UiSmall,
        theme.text_primary,
        Some(row),
    );
    f.hits.push(HitRegion {
        rect: row,
        target: notice.target,
    });
}

/// Room of the spinner before the words of a session that works.
const SPINNER_W: f32 = 12.0;

/// The one status a row tells, and its colour. A failed check is how the work ended; checks that
/// nobody ran are not, so they are only in the details (`checks_note`).
fn row_status<'a>(
    theme: &Theme,
    s: &'a SessionView,
    shown_title: &str,
    news: bool,
) -> (Cow<'a, str>, Rgba) {
    let settled = matches!(s.status, AgentStatus::Done | AgentStatus::Idle);
    if settled && s.work.as_ref().is_some_and(|w| w.checking.is_some()) {
        (
            Cow::Borrowed(tr("Checking…", "Verificando…")),
            theme.accent_orange,
        )
    } else if checks_failed(s) {
        (
            Cow::Borrowed(tr("Checks failed", "Pruebas fallidas")),
            theme.status_failed,
        )
    } else if news && s.status == AgentStatus::Done {
        (
            Cow::Borrowed(tr("Finished", "Finalizado")),
            theme.status_done,
        )
    } else if s.is_quiet() {
        (row_status_label(s, shown_title), theme.status_waiting)
    } else {
        (
            row_status_label(s, shown_title),
            status_text_color(theme, s.status),
        )
    }
}

/// The level of the settled work of a session; nothing while its agent works.
fn verified(s: &SessionView) -> Option<Level> {
    let settled = matches!(s.status, AgentStatus::Done | AgentStatus::Idle);
    s.work.as_ref().filter(|_| settled)?.verified
}

fn checks_failed(s: &SessionView) -> bool {
    verified(s) == Some(Level::Failed)
}

/// What the checks of the project tell of finished work, unless the row says it.
fn checks_note(s: &SessionView) -> Option<&'static str> {
    Some(match verified(s)? {
        Level::Verified => tr("All checks passed", "Todas las verificaciones pasaron"),
        Level::Unverified => tr("Some checks have not run", "Faltan verificaciones"),
        Level::Outdated => tr(
            "Files changed after the checks",
            "Hubo cambios después de las verificaciones",
        ),
        Level::ReviewNeeded => tr(
            "No check can tell if it works",
            "Ninguna verificación puede confirmarlo",
        ),
        Level::Failed | Level::Unknown => return None,
    })
}

/// The dot on the logo of a session that ended or waits, the same in both sidebars.
pub(super) fn status_dot(theme: &Theme, s: &SessionView) -> Option<Rgba> {
    match s.status {
        _ if checks_failed(s) => Some(theme.status_failed),
        AgentStatus::Working | AgentStatus::Idle => None,
        status => Some(status_color(theme, status)),
    }
}

/// Colour of a session's status.
fn status_color(theme: &Theme, status: AgentStatus) -> Rgba {
    match status {
        AgentStatus::Done => theme.status_done,
        AgentStatus::Blocked => theme.status_waiting,
        AgentStatus::Failed | AgentStatus::RateLimited => theme.status_failed,
        AgentStatus::Working => theme.accent_orange.with_alpha(0.95),
        AgentStatus::Idle => theme.text_dim,
    }
}

/// Colour of a session's status words. A settled session stays quiet, so the coloured text left
/// in the list is what works or needs the user.
pub(super) fn status_text_color(theme: &Theme, status: AgentStatus) -> Rgba {
    match status {
        AgentStatus::Done => theme.text_dim,
        _ => status_color(theme, status),
    }
}

/// Time since a session's last change, in its largest unit: the daemon reports it once per
/// minute after the first one, so finer units would be stale.
pub(super) fn short_elapsed(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    match s {
        0 => tr("now", "ahora").to_string(),
        1..60 => format!("{s}s"),
        60..3600 => format!("{}m", s / 60),
        3600..86_400 => format!("{}h", s / 3600),
        _ => format!("{}d", s / 86_400),
    }
}

/// A shell at its prompt, with nothing to report beyond its name.
fn is_plain_shell(s: &SessionView) -> bool {
    const SHELLS: [&str; 6] = ["zsh", "bash", "fish", "sh", "shell", "nu"];
    let detail = s.display_status_detail();
    !s.agent.is_ai_agent()
        && s.status == AgentStatus::Idle
        && s.background_tasks == 0
        && (detail.eq_ignore_ascii_case(s.display_title())
            || SHELLS.iter().any(|name| detail.eq_ignore_ascii_case(name)))
}

fn row_height(s: &SessionView) -> f32 {
    if is_plain_shell(s) { 26.0 } else { 38.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn working_session() -> SessionView {
        SessionView {
            pane_id: "p1".into(),
            tab_id: "t1".into(),
            title: "Fork RawDoor".into(),
            project: "DevProjects".into(),
            cwd: "/tmp".into(),
            agent: AgentKind::Claude,
            status: AgentStatus::Working,
            status_detail: "Running command".into(),
            turn_tokens: None,
            elapsed_secs: 0.2,
            archived: false,
            git_branch: None,
            git_added: 0,
            git_deleted: 0,
            rss_bytes: 207 << 20,
            cpu_percent: 0.8,
            background_tasks: 0,
            background_detail: String::new(),
            prompt: None,
            continues_after_limit: None,
            health: None,
            work: None,
        }
    }

    #[test]
    fn session_details_only_add_what_the_row_leaves_out() {
        let mut s = working_session();
        let usage = usage_label(s.cpu_percent, s.rss_bytes);
        assert_eq!(
            session_details(&s, &HiddenDetails::default()),
            (usage.clone(), String::new())
        );

        s.background_tasks = 2;
        s.background_detail = "1 sub · 1 bg".into();
        s.elapsed_secs = 75.0;
        let mut hidden = HiddenDetails {
            background: true,
            ..Default::default()
        };
        let work = "1 subagent, 1 background task";
        let timed = format!("{usage}   1m");
        assert_eq!(session_details(&s, &hidden), (work.into(), timed.clone()));
        hidden.title = Some("Fork RawDoor and port its settings");
        let (first, second) = session_details(&s, &hidden);
        assert_eq!(first, "Fork RawDoor and port its settings");
        assert_eq!(second, format!("{work}   {timed}"));
        for repeated in ["Claude", "Running command"] {
            assert!(!first.contains(repeated) && !second.contains(repeated));
        }
    }

    #[test]
    fn a_row_tells_how_the_work_ended() {
        let theme = crate::app::config::theme_from_config(&rulo_core::AppConfig::default());
        let mut s = working_session();
        s.status_detail = "Ready".into();
        let shown = |s: &SessionView, news| {
            let (label, ink) = row_status(&theme, s, "Fork RawDoor", news);
            (label.into_owned(), ink)
        };
        // The dot tells an agent that ended its turn from one that was never asked anything. The
        // word stays `Ready`: a turn also ends when the agent has a question.
        s.status = AgentStatus::Idle;
        assert_eq!(shown(&s, false), ("Ready".into(), theme.text_dim));
        assert_eq!(status_dot(&theme, &s), None);
        s.status = AgentStatus::Done;
        assert_eq!(shown(&s, false), ("Ready".into(), theme.text_dim));
        assert_eq!(shown(&s, true), ("Finished".into(), theme.status_done));
        assert_eq!(status_dot(&theme, &s), Some(theme.status_done));

        let judged = |s: &mut SessionView, level| {
            s.work = Some(rulo_core::supervise::WorkBrief {
                verified: Some(level),
                ..Default::default()
            });
        };
        // Checks that nobody ran are not a way to end: they are only in the details.
        for (level, note) in [
            (Level::Verified, "All checks passed"),
            (Level::Unverified, "Some checks have not run"),
            (Level::Outdated, "Files changed after the checks"),
            (Level::ReviewNeeded, "No check can tell if it works"),
        ] {
            judged(&mut s, level);
            assert_eq!(shown(&s, false), ("Ready".into(), theme.text_dim));
            assert_eq!(status_dot(&theme, &s), Some(theme.status_done));
            assert_eq!(checks_note(&s), Some(note));
        }
        // One that failed is.
        judged(&mut s, Level::Failed);
        assert_eq!(
            shown(&s, true),
            ("Checks failed".into(), theme.status_failed)
        );
        assert_eq!(status_dot(&theme, &s), Some(theme.status_failed));
        assert_eq!(checks_note(&s), None, "the row says it");

        // While the agent works, what was checked before says nothing.
        s.status = AgentStatus::Working;
        s.status_detail = "Running command".into();
        assert_eq!(shown(&s, false).0, "Running command");
        assert_eq!((status_dot(&theme, &s), checks_note(&s)), (None, None));
    }

    #[test]
    fn a_reworded_reason_is_not_repeated() {
        let shown = "Approval needed";
        assert!(!adds_to_reason("Waiting for approval", shown));
        assert!(!adds_to_reason("approval needed", shown));
        assert!(adds_to_reason("Do you want to run cargo clean?", shown));
    }

    #[test]
    fn background_work_reads_in_whole_words() {
        let mut s = working_session();
        for (detail, want) in [
            ("", "3 background tasks"),
            ("2 subagents", "2 subagents"),
            ("1 bg shell", "1 background shell"),
            ("2 bg tasks", "2 background tasks"),
            ("1 bg proc", "1 background process"),
            ("2 bg procs", "2 background processes"),
            ("something else", "something else"),
        ] {
            s.background_tasks = 3;
            s.background_detail = detail.into();
            assert_eq!(background_label(&s), want);
        }
    }

    #[test]
    fn elapsed_time_shows_its_largest_unit() {
        for (secs, want) in [
            (0.4, "now"),
            (59.0, "59s"),
            (157.0, "2m"),
            (4380.0, "1h"),
            (200_000.0, "2d"),
        ] {
            assert_eq!(short_elapsed(secs), want);
        }
    }
}
