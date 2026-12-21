use super::*;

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
    draw_sidebar_actions(f, &mut st);
    draw_sidebar_filters(f, &mut st);
    draw_sidebar_sessions(f, &mut st);
    draw_sidebar_footer(f, &mut st);
}

fn draw_sidebar_actions(f: &mut Frame<'_>, st: &mut ExpandedState) {
    let chrome = f.inp.chrome;
    let theme = f.inp.theme;
    let icons = f.inp.icons;
    let settings_open = f.inp.settings_open;
    let ime_preedit = f.inp.ime_preedit;
    let dl = &mut *f.inp.dl;
    let atlas = &mut *f.inp.atlas;
    let mx = f.mx;
    let my = f.my;
    let sidebar_w = f.sidebar_w;
    let mut search_ime_anchor = f.search_ime_anchor;
    let action_row_rects;
    let mut hits = std::mem::take(&mut f.hits);

    let pad = 10.0;
    let inner_w = (sidebar_w - pad * 2.0 - 1.0).max(80.0);
    let mut y = TOPBAR_H + 10.0;

    // Single-row FULL-WIDTH action bar: [New session | Search agents]
    // Always spans 100% of inner_w: 50/50 centered icons at rest, smoothly expanding to reveal
    // text on hover (or when Search is focused / has query)!
    let row_h = 32.0;
    let row_gap = 6.0;
    let min_w = 36.0;
    let half_w = ((inner_w - row_gap) * 0.5).max(min_w);
    let max_w = (inner_w - min_w - row_gap).max(half_w);

    let split = chrome.action_split.clamp(-1.0, 1.0);
    let new_t = (-split).clamp(0.0, 1.0);
    let search_t = split.clamp(0.0, 1.0);
    let new_w = if split < 0.0 {
        half_w + (max_w - half_w) * new_t
    } else {
        half_w - (half_w - min_w) * search_t
    };
    let search_w = (inner_w - row_gap - new_w).max(min_w);

    let new_btn = Rect::new(pad, y, new_w, row_h);
    let search_rect = Rect::new(pad + new_w + row_gap, y, search_w, row_h);
    action_row_rects = Some((new_btn, search_rect));

    let row_cy = y + row_h * 0.5;
    let new_hover = !settings_open && new_btn.contains(mx, my);
    dl.rounded_rect(
        new_btn,
        8.0,
        if new_hover || new_t > 0.25 {
            theme.overlay(0.11)
        } else {
            theme.overlay(0.06)
        },
        if new_hover {
            theme.overlay(0.16)
        } else {
            theme.overlay(0.08)
        },
        1.0,
        None,
    );
    // Smoothly glide icon from dead-center (resting 50%) to left-aligned (expanded with text)
    let new_icon_center = new_btn.x + new_btn.w * 0.5;
    let new_icon_left = new_btn.x + 17.0;
    let new_icon_x = new_icon_center + (new_icon_left - new_icon_center) * new_t;
    dl.icon_centered(
        icons,
        new_icon_x,
        row_cy,
        14.0,
        IconId::NewSession,
        if new_hover { 1.0 } else { 0.92 },
        Some(new_btn),
    );
    if new_t > 0.22 && new_btn.w > 90.0 {
        let text_alpha = ((new_t - 0.22) / 0.78).clamp(0.0, 1.0);
        let new_tab_kbd = if cfg!(target_os = "macos") {
            "⌘T"
        } else {
            "^⇧T"
        };
        let kbd_w = atlas.measure_text(FontFace::UiTiny, new_tab_kbd);
        let show_kbd = new_btn.w >= 132.0;
        let text_budget = if show_kbd {
            (new_btn.w - 31.0 - kbd_w - 14.0).max(20.0)
        } else {
            (new_btn.w - 38.0).max(20.0)
        };
        dl.text_vcentered_truncated(
            atlas,
            new_btn.x + 30.0,
            row_cy,
            text_budget,
            "New session",
            FontFace::UiSmall,
            theme.text_primary.with_alpha(text_alpha),
            Some(new_btn),
        );
        if show_kbd {
            dl.text_vcentered(
                atlas,
                new_btn.x + new_btn.w - kbd_w - 9.0,
                row_cy,
                new_tab_kbd,
                FontFace::UiTiny,
                theme.text_muted.with_alpha(text_alpha),
                Some(new_btn),
            );
        }
    }
    hits.push(HitRegion {
        rect: new_btn,
        target: HitTarget::NewSessionBtn,
    });

    let search_hover = !settings_open && search_rect.contains(mx, my);
    let search_border = if chrome.search_focused {
        theme.accent_orange.with_alpha(0.65)
    } else if search_hover {
        theme.overlay(0.16)
    } else {
        theme.overlay(0.08)
    };
    dl.rounded_rect(
        search_rect,
        8.0,
        if chrome.search_focused {
            theme.well(0.28)
        } else if search_hover {
            theme.overlay(0.10)
        } else {
            theme.overlay(0.06)
        },
        search_border,
        1.0,
        None,
    );
    let search_icon_center = search_rect.x + search_rect.w * 0.5;
    let search_icon_left = search_rect.x + 17.0;
    let search_icon_x = search_icon_center + (search_icon_left - search_icon_center) * search_t;
    dl.icon_centered(
        icons,
        search_icon_x,
        row_cy,
        13.5,
        IconId::Search,
        if chrome.search_focused || search_hover {
            1.0
        } else {
            0.85
        },
        Some(search_rect),
    );
    if search_t > 0.22 && search_rect.w > 90.0 {
        let text_alpha = ((search_t - 0.22) / 0.78).clamp(0.0, 1.0);
        let show_slash = search_rect.w >= 122.0;
        let right_pad = if show_slash { 28.0 } else { 8.0 };
        if chrome.search_query.is_empty() {
            let label = if chrome.search_focused {
                "Type to filter..."
            } else {
                "Search agents"
            };
            dl.text_vcentered_truncated(
                atlas,
                search_rect.x + 30.0,
                row_cy,
                (search_rect.w - 30.0 - right_pad).max(16.0),
                label,
                FontFace::UiSmall,
                theme.text_muted.with_alpha(text_alpha),
                Some(search_rect),
            );
        } else {
            let display = if chrome.search_focused {
                format!("{}|", chrome.search_query)
            } else {
                chrome.search_query.clone()
            };
            dl.text_vcentered_truncated(
                atlas,
                search_rect.x + 30.0,
                row_cy,
                (search_rect.w - 30.0 - right_pad).max(16.0),
                &display,
                FontFace::UiSmall,
                theme.text_primary.with_alpha(text_alpha),
                Some(search_rect),
            );
        }
        // IME preedit in the focused search box: underlined text at the caret.
        if chrome.search_focused {
            let text_x = search_rect.x + 30.0;
            let avail = (search_rect.w - 30.0 - right_pad).max(16.0);
            let typed_w = atlas.measure_text(FontFace::UiSmall, &chrome.search_query);
            let caret_x = (text_x + typed_w).min(text_x + avail);
            search_ime_anchor = Some((caret_x, row_cy - 8.0, 16.0));
            if let Some(pre) = ime_preedit.filter(|p| !p.is_empty()) {
                let pw = atlas
                    .measure_text(FontFace::UiSmall, pre)
                    .min((text_x + avail - caret_x).max(8.0));
                dl.rect(
                    Rect::new(caret_x, row_cy - 8.0, pw + 2.0, 16.0),
                    theme.input_bg,
                    Some(search_rect),
                );
                dl.text_vcentered_truncated(
                    atlas,
                    caret_x,
                    row_cy,
                    pw + 2.0,
                    pre,
                    FontFace::UiSmall,
                    theme.text_primary,
                    Some(search_rect),
                );
                dl.rect(
                    Rect::new(caret_x, row_cy + 7.0, pw, 1.5),
                    theme.text_primary,
                    Some(search_rect),
                );
            }
        }
        if show_slash {
            let slash_rect = Rect::new(
                search_rect.x + search_rect.w - 23.0,
                row_cy - 8.5,
                17.0,
                17.0,
            );
            dl.rounded_rect(
                slash_rect,
                4.5,
                theme.pill_bg.with_alpha(text_alpha),
                theme.border.with_alpha(text_alpha),
                1.0,
                Some(search_rect),
            );
            dl.glyph_centered_in(
                atlas,
                slash_rect,
                '/',
                FontFace::UiTiny,
                theme.text_muted.with_alpha(text_alpha),
                Some(slash_rect),
            );
        }
    }
    hits.push(HitRegion {
        rect: search_rect,
        target: HitTarget::SearchBox,
    });
    y += 40.0;

    f.search_ime_anchor = search_ime_anchor;
    f.action_row_rects = action_row_rects;
    f.hits = hits;
    st.pad = pad;
    st.inner_w = inner_w;
    st.y = y;
    st.row_h = row_h;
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

    // Apple NSSegmentedControl-style translucent track (recessed glass, zero hard borders)
    let (all_n, waiting_n, working_n, archived_n) = view.counts();
    let track_rect = Rect::new(pad, y, inner_w, 30.0);
    dl.rounded_rect(
        track_rect,
        8.5,
        theme.well(0.24),
        theme.overlay(0.06),
        1.0,
        None,
    );

    let seg_pad = 3.0;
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

    let wait_anim = waiting_n > 0 || (!settings_open && rect_wait.contains(mx, my));
    let work_anim = working_n > 0 || (!settings_open && rect_work.contains(mx, my));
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
            format!("All sessions · {all_n}"),
            "Show every active session, shells included",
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
            format!("Waiting for input · {waiting_n}"),
            "Blocked, approval, or rate-limited chats",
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
            format!("Working right now · {working_n}"),
            "Chats currently streaming or running tools",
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
            dl.rounded_rect(
                rect,
                6.5,
                bg,
                if active {
                    theme.overlay(0.12)
                } else {
                    Rgba::TRANSPARENT
                },
                if active { 1.0 } else { 0.0 },
                None,
            );
            if active {
                dl.rect(
                    Rect::new(rect.x + 6.0, rect.y + 0.5, (rect.w - 12.0).max(0.0), 1.0),
                    Rgba::new(1.0, 1.0, 1.0, 0.15),
                    Some(rect),
                );
            }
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
            let tw = (w1.max(w2) + 22.0).clamp(160.0, 240.0);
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

    let archived_h = 36.0;
    // Tall enough for the reference-sized Orbital indicators and their inset numbers.
    let toolbar_h = 58.0;
    let footer_top = (height - archived_h - toolbar_h).max(y + 40.0);

    let list_rect = Rect::new(0.0, y, sidebar_w - 1.0, (footer_top - y).max(0.0));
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
fn row_status_label<'a>(session: &'a SessionView, shown_title: &str) -> &'a str {
    let detail = session.display_status_detail();
    if session.status == AgentStatus::Idle && detail.eq_ignore_ascii_case(shown_title) {
        "Idle"
    } else {
        detail
    }
}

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
    let project_groups = view.grouped_by_project(
        chrome.filter,
        &chrome.search_query,
        chrome.archived_expanded,
    );
    let focused_pane = view.focused_pane_id().unwrap_or("");
    let mut sy = y - chrome.sidebar_scroll;

    // --- Controls row (no label): `All` tabs toggle + `+` new project ---
    if !projects.is_empty() {
        if sy + 20.0 > list_rect.y && sy < list_rect.y + list_rect.h {
            // Compact `+` button to spawn a new Space/Project (Cmd+N) without Finder popup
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
            hits.push(HitRegion {
                rect: add_btn,
                target: HitTarget::NewProjectBtn,
            });

            if projects.len() > 1 {
                let all_label = "All tabs";
                let all_w = atlas.measure_text(FontFace::UiTiny, all_label) + 14.0;
                let all_btn = Rect::new(add_btn.x - 4.0 - all_w, sy + 2.0, all_w, 16.0);
                let all_hover =
                    !settings_open && all_btn.contains(mx, my) && list_rect.contains(mx, my);
                if chrome.show_all_tabs || all_hover {
                    dl.rounded_rect(
                        all_btn,
                        5.0,
                        theme.overlay(if chrome.show_all_tabs { 0.13 } else { 0.07 }),
                        Rgba::TRANSPARENT,
                        0.0,
                        Some(list_rect),
                    );
                }
                dl.text_centered_in(
                    atlas,
                    all_btn,
                    all_label,
                    FontFace::UiTiny,
                    if chrome.show_all_tabs || all_hover {
                        theme.text_primary
                    } else {
                        theme.text_muted
                    },
                    Some(all_btn),
                );
                hits.push(HitRegion {
                    rect: all_btn,
                    target: HitTarget::SelectProject(None),
                });
            }
        }
        sy += 22.0;
        // (the rows below are the repository-grouped session list)
    }

    if project_groups.is_empty() && sy + 36.0 > list_rect.y && sy < list_rect.y + list_rect.h {
        let (empty_title, empty_sub) = if chrome.archived_expanded {
            (
                "No archived sessions".to_string(),
                "Option-click a row to archive",
            )
        } else if !chrome.search_query.trim().is_empty() {
            (
                format!(
                    "No sessions match \u{201c}{}\u{201d}",
                    chrome.search_query.trim()
                ),
                "Clear the search to see every session",
            )
        } else if view.sessions.iter().all(|s| s.archived) {
            (
                "No sessions yet".to_string(),
                if cfg!(target_os = "macos") {
                    "Press \u{2318}T, or click an agent below"
                } else {
                    "Press Ctrl+Shift+T, or click an agent below"
                },
            )
        } else {
            (
                "No sessions in this filter".to_string(),
                "Pick All to see every session",
            )
        };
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
    }

    let work_pulse = 0.52 + 0.43 * ((anim_time_secs * 3.2).sin() * 0.5 + 0.5);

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

        let mut group_has_waiting = false;
        let mut group_has_working = false;
        let mut group_rss = 0u64;
        let mut group_cpu = 0.0f32;
        for pid in &group.pane_ids {
            if let Some(s) = view.session(pid) {
                group_has_waiting |= s.status.is_waiting();
                group_has_working |= s.status.is_working();
                group_rss = group_rss.saturating_add(s.rss_bytes);
                group_cpu += s.cpu_percent;
            }
        }

        if hdr_visible {
            let count_s = if is_collapsed {
                format!("{} \u{203a}", group.pane_ids.len())
            } else {
                group.pane_ids.len().to_string()
            };
            let badge_w = (atlas.measure_text(FontFace::UiTiny, &count_s) + 10.0).max(18.0);
            let badge_rect = Rect::new(
                hdr_rect.x + hdr_rect.w - badge_w - 6.0,
                hdr_cy - 8.0,
                badge_w,
                16.0,
            );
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

            // Zero-carditis Apple Finder/Xcode section header: borderless translucent fill
            if is_selected_proj {
                dl.rounded_rect(
                    hdr_rect,
                    7.0,
                    theme.overlay(0.085),
                    Rgba::TRANSPARENT,
                    0.0,
                    Some(list_rect),
                );
            } else if hdr_hover {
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
                if is_selected_proj { 0.96 } else { 0.56 },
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
            dl.text_centered_in(
                atlas,
                badge_rect,
                &count_s,
                FontFace::UiTiny,
                if is_collapsed && group_has_waiting {
                    theme.status_waiting
                } else if is_collapsed && group_has_working {
                    theme.accent_orange
                } else if badge_hover {
                    theme.text_primary
                } else {
                    theme.text_muted
                },
                Some(badge_rect),
            );
            let mut right_edge = badge_rect.x - 6.0;
            if let Some((root, rc, icon)) = &remote {
                right_edge = icon.x - 4.0;
                let tone = remote_control::tone_of(rc.map(|v| &v.state));
                let cx = icon.x + icon.w * 0.5;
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
                dl.icon_centered(
                    icons,
                    cx,
                    hdr_cy,
                    14.0,
                    IconId::Phone,
                    if tone != remote_control::Tone::Off {
                        1.0
                    } else if remote_active {
                        0.85
                    } else {
                        0.4
                    },
                    Some(list_rect),
                );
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
            dl.text_vcentered_truncated(
                atlas,
                name_x,
                hdr_cy,
                (right_edge - name_x).max(32.0),
                &group.project,
                if is_selected_proj {
                    FontFace::UiMedium
                } else {
                    FontFace::UiSmall
                },
                if is_selected_proj {
                    theme.text_primary
                } else if hdr_hover {
                    theme.text_secondary
                } else {
                    theme.text_muted
                },
                Some(list_rect),
            );

            if badge_hover {
                let l1 = if is_collapsed {
                    format!("Expand {}", group.project)
                } else {
                    format!("Collapse {}", group.project)
                };
                let l2 = "Show or hide this project's sessions".to_string();
                let tw = (atlas
                    .measure_text(FontFace::UiSmall, &l1)
                    .max(atlas.measure_text(FontFace::UiTiny, &l2))
                    + 22.0)
                    .clamp(165.0, 255.0);
                let th = 40.0;
                let ty = (hdr_cy - th * 0.5)
                    .clamp(TOPBAR_H + 6.0, (height - th - 6.0).max(TOPBAR_H + 6.0));
                deferred_tooltip = Some((Rect::new(sidebar_w + 8.0, ty, tw, th), l1, l2));
            } else if hdr_hover && !remote_active {
                let tabs = proj.map_or(0, |p| p.tab_indices.len());
                let tab_word = if tabs == 1 { "tab" } else { "tabs" };
                let l1 = if tabs > 0 {
                    format!(
                        "{}  \u{b7}  {} {tab_word}  \u{b7}  {} sessions",
                        group.project,
                        tabs,
                        group.pane_ids.len()
                    )
                } else {
                    format!(
                        "{}  \u{b7}  {} sessions",
                        group.project,
                        group.pane_ids.len()
                    )
                };
                let l2 = format!(
                    "{NF_CPU} {}   {NF_RAM} {}",
                    format_cpu_detail(proj.map_or(group_cpu, |p| p.cpu_percent)),
                    format_mem_detail(proj.map_or(group_rss, |p| p.rss_bytes)),
                );
                let tw = (atlas
                    .measure_text(FontFace::UiSmall, &l1)
                    .max(atlas.measure_text(FontFace::UiTiny, &l2))
                    + 22.0)
                    .clamp(160.0, 285.0);
                let th = 42.0;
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
                    HitTarget::SelectProject(Some(id.clone())),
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

        let row_x = hdr_rect.x;
        let row_w = hdr_rect.w.max(96.0);
        let row_h = 38.0;
        let row_stride = 40.0;

        let valid_panes: Vec<&str> = group
            .pane_ids
            .iter()
            .map(String::as_str)
            .filter(|pid| view.session(pid).is_some())
            .collect();

        for pane_id in valid_panes {
            let Some(s) = view.session(pane_id) else {
                continue;
            };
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
                let [br, bg_c, bb] = s.agent.brand_rgb();
                let brand_col = theme.visible_mark(Rgba::new(br, bg_c, bb, 1.0));
                let is_hover =
                    !settings_open && row_rect.contains(mx, my) && list_rect.contains(mx, my);

                // Subtle accent tick on the separate vertical guide rail for active / live state
                let rail_tick_col =
                    rail_tick_color(theme, s.status, brand_col, is_selected, work_pulse);
                if let Some(tick_col) = rail_tick_col {
                    let tick_h = 20.0;
                    let tick_y = row_rect.y + (row_rect.h - tick_h) * 0.5;
                    dl.rounded_rect(
                        Rect::new(row_rect.x, tick_y, 2.0, tick_h),
                        1.0,
                        tick_col,
                        Rgba::TRANSPARENT,
                        0.0,
                        Some(list_rect),
                    );
                }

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

                let top_line_cy = row_rect.y + 12.5;
                let bot_line_cy = row_rect.y + 27.0;
                let text_left = row_rect.x + 28.0;
                dl.agent_icon(
                    icons,
                    row_rect.x + 15.0,
                    row_rect.y + 19.0,
                    13.5,
                    s.agent,
                    if is_selected || is_hover { 0.98 } else { 0.86 },
                    Some(list_rect),
                );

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
                            ("Restore session", "Move back to active sessions")
                        } else {
                            ("Archive session", "Hide from active list (reversible)")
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
                    } else {
                        let elapsed = if s.elapsed_secs < 1.0 {
                            "now".to_string()
                        } else {
                            format_duration(s.elapsed_secs)
                        };
                        let bg_suffix = if s.background_tasks > 0 {
                            let label = if s.background_detail.is_empty() {
                                format!("{} bg", s.background_tasks)
                            } else {
                                s.background_detail.clone()
                            };
                            format!("  ·  {label} running")
                        } else {
                            String::new()
                        };
                        let l1 = format!(
                            "{}  ·  {}{}",
                            s.agent.display_name(),
                            s.display_status_detail(),
                            bg_suffix
                        );
                        let l2 = format!(
                            "{NF_CPU} {}   {NF_RAM} {}   ·  {}",
                            format_cpu_detail(s.cpu_percent),
                            format_mem_detail(s.rss_bytes),
                            elapsed,
                        );
                        let tw = (atlas
                            .measure_text(FontFace::UiSmall, &l1)
                            .max(atlas.measure_text(FontFace::UiTiny, &l2))
                            + 22.0)
                            .clamp(170.0, 285.0);
                        let th = 42.0;
                        let ty = (row_rect.y + row_rect.h * 0.5 - th * 0.5)
                            .clamp(TOPBAR_H + 6.0, (height - th - 6.0).max(TOPBAR_H + 6.0));
                        deferred_tooltip = Some((Rect::new(sidebar_w + 8.0, ty, tw, th), l1, l2));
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
                    let elapsed = s.elapsed_secs;
                    let time_str = if elapsed < 1.0 {
                        "now".to_string()
                    } else {
                        format_duration(elapsed)
                    };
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
                dl.text_vcentered_truncated(
                    atlas,
                    text_left,
                    top_line_cy,
                    (row_rect.w - 28.0 - top_right_reserved - 6.0).max(24.0),
                    &display_title,
                    if is_selected {
                        FontFace::UiMedium
                    } else {
                        FontFace::UiSmall
                    },
                    if is_selected {
                        theme.text_primary
                    } else {
                        theme.text_primary.with_alpha(0.88)
                    },
                    Some(list_rect),
                );

                let status_label = row_status_label(s, &display_title);

                // Line 2: TUI Nerd Font / animated Braille spinner + semantic status on left,
                //         live background subagent/process pill when active, and quiet git branch on right
                let sub_color = status_color(theme, s.status);
                const TUI_SPINNER: [char; 10] = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];
                let has_bg_badge = s.background_tasks > 0 && s.status != AgentStatus::Working;
                let status_glyph: char = match s.status {
                    AgentStatus::Working => {
                        filter_anim_interval_ms =
                            Some(filter_anim_interval_ms.map_or(85, |cur| cur.min(85)));
                        let frame = (anim_time_secs * 11.5) as usize % TUI_SPINNER.len();
                        TUI_SPINNER[frame]
                    }
                    AgentStatus::Blocked => '\u{f071}', // Nerd Font warning/approval
                    AgentStatus::Done => '\u{f00c}',    // Nerd Font check
                    AgentStatus::Failed => '\u{f00d}',  // Nerd Font cross
                    AgentStatus::RateLimited => '\u{f017}', // Nerd Font clock/limit
                    AgentStatus::Idle => '◦',
                };
                let status_text_x = text_left + STATUS_GLYPH_W + 4.0;
                let row_right = row_rect.x + row_rect.w - 8.0;

                // Measure live background badge up front so it gets priority over the static git branch
                let bg_pill_info = if has_bg_badge {
                    filter_anim_interval_ms =
                        Some(filter_anim_interval_ms.map_or(85, |cur| cur.min(85)));
                    let frame = (anim_time_secs * 10.0) as usize % TUI_SPINNER.len();
                    let mut sp_buf = [0u8; 4];
                    let sp_str = TUI_SPINNER[frame].encode_utf8(&mut sp_buf).to_string();
                    let sp_w = atlas.measure_text(FontFace::UiTiny, &sp_str).max(7.5);
                    let short_bg = format!("{} bg", s.background_tasks);
                    let full_bg = if s.background_detail.is_empty() {
                        short_bg.as_str()
                    } else {
                        s.background_detail.as_str()
                    };
                    let status_w = atlas.measure_text(FontFace::UiTiny, status_label).min(72.0);
                    let pill_x = status_text_x + status_w + 6.0;
                    let avail = (row_right - pill_x).max(0.0);
                    let full_w =
                        (sp_w + 3.0 + atlas.measure_text(FontFace::UiTiny, full_bg) + 10.0).ceil();
                    let short_w =
                        (sp_w + 3.0 + atlas.measure_text(FontFace::UiTiny, &short_bg) + 10.0)
                            .ceil();
                    if avail >= full_w {
                        Some((pill_x, full_w, sp_str, sp_w, full_bg.to_string()))
                    } else if avail >= short_w {
                        Some((pill_x, short_w, sp_str, sp_w, short_bg))
                    } else {
                        None
                    }
                } else {
                    None
                };

                let mut bot_right_reserved = 8.0;
                if let Some(ref branch) = s.git_branch {
                    if !branch.is_empty() && row_rect.w >= 160.0 {
                        let max_branch_w = (row_rect.w * 0.36).clamp(36.0, 78.0);
                        let branch = truncated_text(atlas, FontFace::UiTiny, branch, max_branch_w);
                        let bw = atlas.measure_text(FontFace::UiTiny, &branch);
                        let branch_x = row_right - bw;
                        let fits_after_bg = bg_pill_info
                            .as_ref()
                            .is_none_or(|(px, pw, _, _, _)| branch_x >= px + pw + 6.0);
                        if fits_after_bg {
                            dl.text_vcentered_truncated(
                                atlas,
                                branch_x,
                                bot_line_cy,
                                max_branch_w,
                                &branch,
                                FontFace::UiTiny,
                                theme.text_dim,
                                Some(list_rect),
                            );
                            bot_right_reserved = bw + 16.0;
                        }
                    }
                }

                dl.glyph_centered_in(
                    atlas,
                    Rect::new(text_left, bot_line_cy - 7.0, STATUS_GLYPH_W, 14.0),
                    status_glyph,
                    FontFace::UiTiny,
                    sub_color,
                    Some(list_rect),
                );
                let status_right_limit = bg_pill_info
                    .as_ref()
                    .map(|(px, _, _, _, _)| px - 6.0)
                    .unwrap_or(row_rect.x + row_rect.w - bot_right_reserved);
                let status_max_w = (status_right_limit - status_text_x).max(20.0);
                dl.text_vcentered_truncated(
                    atlas,
                    status_text_x,
                    bot_line_cy,
                    status_max_w,
                    status_label,
                    FontFace::UiTiny,
                    sub_color,
                    Some(list_rect),
                );

                if let Some((pill_x, pill_w, sp_str, sp_w, label)) = bg_pill_info {
                    let pill_h = 14.5;
                    let pill = Rect::new(pill_x, bot_line_cy - pill_h * 0.5, pill_w, pill_h);
                    let bg_accent = theme.link_blue;
                    dl.rounded_rect(
                        pill,
                        4.5,
                        bg_accent.with_alpha(0.14),
                        bg_accent.with_alpha(0.38),
                        1.0,
                        Some(list_rect),
                    );
                    dl.text_vcentered(
                        atlas,
                        pill.x + 5.0,
                        bot_line_cy,
                        &sp_str,
                        FontFace::UiTiny,
                        bg_accent,
                        Some(list_rect),
                    );
                    dl.text_vcentered(
                        atlas,
                        pill.x + 5.0 + sp_w + 3.0,
                        bot_line_cy,
                        &label,
                        FontFace::UiTiny,
                        bg_accent.mix(theme.text_primary, 0.28),
                        Some(list_rect),
                    );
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
            sy += row_stride;
        }
        sy += 8.0;
    }

    f.filter_anim_interval_ms = filter_anim_interval_ms;
    f.hits = hits;
    f.deferred_tooltip = deferred_tooltip;
    f.deferred_remote_popover = deferred_remote_popover;
    f.session_row_rects = session_row_rects;
    st.row_h = row_h;
}

fn draw_sidebar_footer(f: &mut Frame<'_>, st: &mut ExpandedState) {
    let view = f.inp.view;
    let chrome = f.inp.chrome;
    let config = f.inp.config;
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

    // Bottom Official-SVG Quick-Launch Agent Quota Rings (vertically centered in toolbar!)
    let tb_y = footer_top;
    let tb_cy = tb_y + toolbar_h * 0.5;
    dl.rect(
        Rect::new(0.0, tb_y, sidebar_w - 1.0, 1.0),
        theme.overlay(0.07),
        None,
    );
    let quick_agents = [
        AgentKind::Claude,
        AgentKind::Codex,
        AgentKind::Agy,
        AgentKind::OpenCode,
    ];
    // Sound toggle SVG (vertically centered in toolbar) — compute first so rings never collide!
    let sound_rect = Rect::new(sidebar_w - pad - 28.0, tb_cy - 14.0, 28.0, 28.0);
    // Ring size follows the space and the real digit width, so the inset numbers keep the
    // reference proportions and never touch a neighbour (see `orbital::footer_layout`).
    let rings_x0 = 4.0;
    // Remote Control indicator sits left of the sound button; the rings give up its width.
    let remote_rect = Rect::new(sound_rect.x - 4.0 - 38.0, tb_cy - 14.0, 38.0, 28.0);
    let avail_rings_w = (remote_rect.x - 6.0 - rings_x0).max(112.0);
    let digit_w = atlas.measure_text(FontFace::UiTiny, "0").max(4.0);
    let layout = orbital::footer_layout(avail_rings_w, digit_w);
    let ring_r = layout.ring_r;
    let icon_sz = layout.logo;
    let btn_sz = (2.0 * (ring_r + 3.0)).min(layout.stride - 2.0);

    for (i, agent) in quick_agents.into_iter().enumerate() {
        let cx = rings_x0 + layout.edge + layout.stride * i as f32;
        let r = Rect::new(cx - btn_sz * 0.5, tb_cy - btn_sz * 0.5, btn_sz, btn_sz);
        let hover = !settings_open && r.contains(mx, my);

        let quota = view.quota(agent);
        let model = OrbitalModel::from_quota(&quota);
        let disp = [Side::Left, Side::Right]
            .map(|side| arc_anim.displayed(agent, side, model.value(side), anim_time_secs));
        if hover {
            deferred_quota_popover = Some((agent, r, false));
        }
        orbital::draw_orbital(
            dl,
            atlas,
            icons,
            theme,
            agent,
            cx,
            tb_cy,
            ring_r,
            icon_sz,
            &model,
            disp,
            theme.sidebar_bg,
            if hover { 1.0 } else { 0.94 },
            layout.numbers,
        );
        hits.push(HitRegion {
            rect: r,
            target: HitTarget::QuickAgent(agent),
        });
    }

    let remote_n = remote_control::active_count(&view.remote_controls) + view.mirror_clients;
    let remote_tone = remote_control::global_tone(&view.remote_controls, view.mirror_clients);
    let remote_col = remote_control::tone_color(theme, remote_tone);
    let remote_open = f.inp.remote_ui.global_open;
    let remote_hover = !settings_open && remote_rect.contains(mx, my);
    let reduce_motion = orbital::system_reduce_motion();
    if remote_n > 0 {
        dl.rounded_rect(
            remote_rect,
            8.0,
            remote_col.with_alpha(if remote_hover || remote_open {
                0.16
            } else {
                0.10
            }),
            remote_col.with_alpha(if remote_hover || remote_open {
                0.36
            } else {
                0.22
            }),
            1.0,
            None,
        );
    } else if remote_hover || remote_open {
        dl.rounded_rect(
            remote_rect,
            8.0,
            theme.overlay(0.09),
            Rgba::TRANSPARENT,
            0.0,
            None,
        );
    }
    let remote_icon_x = if remote_n > 0 {
        remote_rect.x + 13.5
    } else {
        remote_rect.x + remote_rect.w * 0.5
    };
    if remote_n > 0
        && matches!(
            remote_tone,
            remote_control::Tone::Green | remote_control::Tone::Amber
        )
    {
        if remote_control::draw_signal_waves(
            dl,
            remote_icon_x,
            tb_cy,
            7.2,
            13.2,
            remote_col,
            anim_time_secs,
            reduce_motion || remote_tone == remote_control::Tone::Green,
            Some(remote_rect),
        ) {
            f.needs_smooth_anim = true;
        }
    }
    dl.icon_centered(
        icons,
        remote_icon_x,
        tb_cy,
        14.5,
        IconId::Phone,
        if remote_n > 0 {
            1.0
        } else if remote_hover || remote_open {
            0.88
        } else {
            0.42
        },
        None,
    );
    if remote_n > 0 {
        dl.text_vcentered(
            atlas,
            remote_rect.x + 24.5,
            tb_cy,
            &remote_n.to_string(),
            FontFace::UiSmall,
            remote_col,
            None,
        );
    }
    hits.push(HitRegion {
        rect: remote_rect,
        target: HitTarget::RemoteGlobal,
    });
    f.remote_global_anchor = Some(remote_rect);

    let sound_hover = !settings_open && sound_rect.contains(mx, my);
    if sound_hover {
        dl.rounded_rect(
            sound_rect,
            7.0,
            theme.pill_hover_bg,
            Rgba::TRANSPARENT,
            0.0,
            None,
        );
    }
    dl.icon_centered(
        icons,
        sound_rect.x + sound_rect.w * 0.5,
        tb_cy,
        15.0,
        if config.sound_enabled {
            IconId::SoundOn
        } else {
            IconId::SoundOff
        },
        if sound_hover { 1.0 } else { 0.85 },
        None,
    );
    hits.push(HitRegion {
        rect: sound_rect,
        target: HitTarget::SoundToggleBtn,
    });

    // Bottom "Archived" row (optically centered icon + label + count!)
    let arch_y = tb_y + toolbar_h;
    let arch_cy = arch_y + archived_h * 0.5;
    dl.rect(
        Rect::new(0.0, arch_y, sidebar_w - 1.0, 1.0),
        theme.overlay(0.06),
        None,
    );
    let arch_rect = Rect::new(0.0, arch_y + 1.0, sidebar_w - 1.0, archived_h - 1.0);
    if chrome.archived_expanded || (!settings_open && arch_rect.contains(mx, my)) {
        dl.rect(arch_rect, theme.overlay(0.06), None);
    }
    dl.icon_centered(
        icons,
        pad + 9.0,
        arch_cy,
        14.0,
        IconId::Archive,
        if chrome.archived_expanded { 1.0 } else { 0.8 },
        Some(arch_rect),
    );
    dl.text_vcentered(
        atlas,
        pad + 23.0,
        arch_cy,
        "Archived",
        FontFace::UiSmall,
        if chrome.archived_expanded {
            theme.text_primary
        } else {
            theme.text_muted
        },
        Some(arch_rect),
    );
    let count_s = archived_n.to_string();
    let cw = atlas.measure_text(FontFace::UiSmall, &count_s);
    dl.text_vcentered(
        atlas,
        sidebar_w - pad - cw - 6.0,
        arch_cy,
        &count_s,
        FontFace::UiSmall,
        theme.text_muted,
        Some(arch_rect),
    );
    hits.push(HitRegion {
        rect: arch_rect,
        target: HitTarget::ArchivedToggle,
    });

    f.hits = hits;
    f.deferred_quota_popover = deferred_quota_popover;
}

/// Column the status glyph is centred in, so every row's status text starts at the same x.
const STATUS_GLYPH_W: f32 = 12.0;

/// Colour of a session's status text and glyph.
fn status_color(theme: &Theme, status: AgentStatus) -> Rgba {
    match status {
        AgentStatus::Done => theme.status_done,
        AgentStatus::Blocked => theme.status_waiting,
        AgentStatus::Failed | AgentStatus::RateLimited => theme.status_failed,
        AgentStatus::Working => theme.accent_orange.with_alpha(0.95),
        AgentStatus::Idle => theme.text_dim,
    }
}

/// Tick on the guide rail left of a session row: brand colour for the selected row, status
/// colour for rows that work or need attention, nothing at rest.
fn rail_tick_color(
    theme: &Theme,
    status: AgentStatus,
    brand: Rgba,
    selected: bool,
    pulse: f32,
) -> Option<Rgba> {
    if selected {
        Some(brand.with_alpha(0.85))
    } else if status.is_waiting() {
        Some(status_color(theme, status).with_alpha(0.88))
    } else if status == AgentStatus::Working {
        Some(theme.accent_orange.with_alpha(pulse))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rail_tick_matches_the_status_text() {
        let theme = Theme::default();
        let brand = theme.link_blue;
        let tick = |status, selected| rail_tick_color(&theme, status, brand, selected, 0.5);
        for status in [
            AgentStatus::Failed,
            AgentStatus::RateLimited,
            AgentStatus::Blocked,
            AgentStatus::Working,
        ] {
            let (t, text) = (
                tick(status, false).expect("tick"),
                status_color(&theme, status),
            );
            assert_eq!((t.r, t.g, t.b), (text.r, text.g, text.b), "{status:?}");
        }
        assert_eq!(tick(AgentStatus::Idle, false), None);
        assert_eq!(tick(AgentStatus::Done, false), None);
        assert!(tick(AgentStatus::Idle, true).is_some());
    }
}
