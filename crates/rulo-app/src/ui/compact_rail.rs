use super::*;

struct RailState {
    rail_w: f32,
    rail_cx: f32,
    y: f32,
    list_rect: Rect,
    archived_n: usize,
    archived_h: f32,
    sound_h: f32,
    rings_h: f32,
    footer_top: f32,
}

impl RailState {
    fn new() -> Self {
        Self {
            rail_w: 0.0,
            rail_cx: 0.0,
            y: 0.0,
            list_rect: Rect::new(0.0, 0.0, 0.0, 0.0),
            archived_n: 0,
            archived_h: 0.0,
            sound_h: 0.0,
            rings_h: 0.0,
            footer_top: 0.0,
        }
    }
}

pub(super) fn draw_compact_rail(f: &mut Frame<'_>) {
    let mut st = RailState::new();
    draw_rail_actions(f, &mut st);
    draw_rail_list(f, &mut st);
    draw_rail_footer(f, &mut st);
}

fn draw_rail_actions(f: &mut Frame<'_>, st: &mut RailState) {
    let view = f.inp.view;
    let chrome = f.inp.chrome;
    let theme = f.inp.theme;
    let icons = f.inp.icons;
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

    // --- MINIMIZED COMPACT RAIL (~48px) ---
    let rail_w = sidebar_w - 1.0;
    let rail_cx = rail_w * 0.5;
    let mut y = TOPBAR_H + 10.0;

    // Compact "New session" icon button
    let new_btn = Rect::new(rail_cx - 16.0, y, 32.0, 32.0);
    let new_hover = !settings_open && new_btn.contains(mx, my);
    dl.rounded_rect(
        new_btn,
        7.0,
        if new_hover {
            theme.pill_hover_bg
        } else {
            theme.pill_bg
        },
        theme.border,
        1.0,
        None,
    );
    dl.icon_centered(
        icons,
        rail_cx,
        new_btn.y + 16.0,
        14.5,
        IconId::NewSession,
        0.95,
        Some(new_btn),
    );
    hits.push(HitRegion {
        rect: new_btn,
        target: HitTarget::NewSessionBtn,
    });
    y += 38.0;

    // Compact "Search" icon button (expands & focuses search on click)
    let search_rect = Rect::new(rail_cx - 16.0, y, 32.0, 30.0);
    let search_hover = !settings_open && search_rect.contains(mx, my);
    dl.rounded_rect(
        search_rect,
        7.0,
        if search_hover {
            theme.pill_hover_bg
        } else {
            theme.input_bg
        },
        theme.border,
        1.0,
        None,
    );
    dl.icon_centered(
        icons,
        rail_cx,
        search_rect.y + 15.0,
        13.5,
        IconId::Search,
        0.88,
        Some(search_rect),
    );
    hits.push(HitRegion {
        rect: search_rect,
        target: HitTarget::SearchBox,
    });
    y += 36.0;

    // Compact filter status pill (animated icon + count, cycles All -> Waiting -> Working)
    let (all_n, waiting_n, working_n, archived_n) = view.ai_chat_counts();
    let filter_pill = Rect::new(rail_cx - 16.0, y, 32.0, 24.0);
    let filter_hover = !settings_open && filter_pill.contains(mx, my);
    let (f_icon, f_count, f_color, f_tip_l1) = match chrome.filter {
        SessionFilter::All => (
            IconId::FilterAll,
            all_n,
            theme.text_primary,
            format!("All AI chats · {all_n}"),
        ),
        SessionFilter::Waiting => {
            let anim = waiting_n > 0 || filter_hover;
            if anim {
                filter_anim_interval_ms = Some(625);
            }
            let frame = if anim {
                (anim_time_secs * 1.6) as usize
            } else {
                0
            };
            (
                IconId::hourglass_frame(frame),
                waiting_n,
                theme.status_waiting,
                format!("Waiting for input · {waiting_n}"),
            )
        }
        SessionFilter::Working => {
            let anim = working_n > 0 || filter_hover;
            if anim {
                filter_anim_interval_ms = Some(155);
            }
            let frame = if anim {
                (anim_time_secs * 6.5) as usize
            } else {
                0
            };
            (
                IconId::walk_frame(frame),
                working_n,
                theme.accent_orange,
                format!("Working right now · {working_n}"),
            )
        }
    };
    dl.rounded_rect(
        filter_pill,
        6.5,
        if filter_hover {
            theme.pill_active_bg
        } else {
            theme.pill_bg
        },
        theme.border,
        1.0,
        None,
    );
    let f_cy = filter_pill.y + filter_pill.h * 0.5;
    let count_s = f_count.to_string();
    let cw = atlas.measure_text(FontFace::UiTiny, &count_s);
    let total_w = 11.0 + 3.0 + cw;
    let sx = filter_pill.x + (filter_pill.w - total_w) * 0.5;
    if chrome.filter == SessionFilter::All {
        dl.icon_centered(icons, sx + 5.5, f_cy, 11.0, f_icon, 0.95, Some(filter_pill));
    } else {
        let tint = f_color.with_alpha(0.95);
        dl.icon_tinted(icons, sx + 5.5, f_cy, 11.0, f_icon, tint, Some(filter_pill));
    }
    dl.text_vcentered(
        atlas,
        sx + 14.0,
        f_cy,
        &count_s,
        FontFace::UiTiny,
        f_color,
        Some(filter_pill),
    );
    if filter_hover {
        let l2 = "Click to cycle filter".to_string();
        let w1 = atlas.measure_text(FontFace::UiSmall, &f_tip_l1);
        let w2 = atlas.measure_text(FontFace::UiTiny, &l2);
        let tw = (w1.max(w2) + 22.0).clamp(150.0, 230.0);
        deferred_tooltip = Some((
            Rect::new(sidebar_w + 8.0, filter_pill.y - 6.0, tw, 42.0),
            f_tip_l1,
            l2,
        ));
    }
    hits.push(HitRegion {
        rect: filter_pill,
        target: HitTarget::FilterCycle,
    });
    y += 32.0;

    // Bottom stacked quota rings + sound + archived heights
    let archived_h = 36.0;
    let sound_h = 34.0;
    let rings_h = 4.0 * 30.0 + 3.0 * 6.0 + 16.0; // 4 stacked 30px rings + gaps + padding
    let footer_top = (height - archived_h - sound_h - rings_h).max(y + 44.0);

    let list_rect = Rect::new(0.0, y, rail_w, (footer_top - y).max(0.0));
    sidebar_list_rect = Some(list_rect);

    f.sidebar_list_rect = sidebar_list_rect;
    f.filter_anim_interval_ms = filter_anim_interval_ms;
    f.hits = hits;
    f.deferred_tooltip = deferred_tooltip;
    st.rail_w = rail_w;
    st.rail_cx = rail_cx;
    st.y = y;
    st.list_rect = list_rect;
    st.archived_n = archived_n;
    st.archived_h = archived_h;
    st.sound_h = sound_h;
    st.rings_h = rings_h;
    st.footer_top = footer_top;
}

fn draw_rail_list(f: &mut Frame<'_>, st: &mut RailState) {
    let view = f.inp.view;
    let chrome = f.inp.chrome;
    let theme = f.inp.theme;
    let icons = f.inp.icons;
    let height = f.inp.height;
    let settings_open = f.inp.settings_open;
    let anim_time_secs = f.inp.anim_time_secs;
    let dl = &mut *f.inp.dl;
    let atlas = &mut *f.inp.atlas;
    let mx = f.mx;
    let my = f.my;
    let sidebar_w = f.sidebar_w;
    let active_space_id = f.active_space_id;
    let mut filter_anim_interval_ms = f.filter_anim_interval_ms;
    let mut hits = std::mem::take(&mut f.hits);
    let mut deferred_tooltip = std::mem::take(&mut f.deferred_tooltip);
    let rail_w = st.rail_w;
    let rail_cx = st.rail_cx;
    let y = st.y;
    let list_rect = st.list_rect;

    // Scrollable compact rail: Projects badges first, then active AI CLI chat tiles
    let projects = view.projects();
    let groups = view.grouped_by_project(
        chrome.filter,
        &chrome.search_query,
        chrome.archived_expanded,
    );
    let focused_pane = view.focused_pane_id().unwrap_or("");
    let mut sy = y + 4.0 - chrome.sidebar_scroll;

    for proj in &projects {
        let tile = Rect::new(rail_cx - 16.0, sy, 32.0, 32.0);
        if tile.y + tile.h >= list_rect.y && tile.y <= list_rect.y + list_rect.h {
            let is_active_proj = active_space_id == Some(proj.id.as_str());
            let is_hover = !settings_open && tile.contains(mx, my) && list_rect.contains(mx, my);
            dl.squircle(
                tile,
                if is_active_proj {
                    theme.accent_orange.with_alpha(0.18)
                } else if is_hover {
                    theme.pill_hover_bg
                } else {
                    theme.pill_bg
                },
                if is_active_proj {
                    theme.accent_orange.with_alpha(0.75)
                } else {
                    theme.border
                },
                if is_active_proj { 1.35 } else { 1.0 },
                Some(list_rect),
            );
            let initials = project_initials(&proj.name);
            dl.text_centered_in(
                atlas,
                tile,
                &initials,
                FontFace::UiTiny,
                if is_active_proj {
                    theme.accent_orange
                } else {
                    theme.text_primary
                },
                Some(tile),
            );
            if is_hover {
                let tab_word = if proj.tab_indices.len() == 1 {
                    "tab"
                } else {
                    "tabs"
                };
                let l1 = if proj.ai_chat_count > 0 {
                    format!(
                        "{}  ·  {} {tab_word}  ·  {} AI",
                        proj.name,
                        proj.tab_indices.len(),
                        proj.ai_chat_count
                    )
                } else {
                    format!("{}  ·  {} {tab_word}", proj.name, proj.tab_indices.len())
                };
                let l2 = format!(
                    "{NF_CPU} {}   {NF_RAM} {}",
                    format_cpu_detail(proj.cpu_percent),
                    format_mem_detail(proj.rss_bytes),
                );
                let w1 = atlas.measure_text(FontFace::UiSmall, &l1);
                let w2 = atlas.measure_text(FontFace::UiTiny, &l2);
                let tw = (w1.max(w2) + 22.0).clamp(160.0, 265.0);
                let th = 42.0;
                let ty = (tile.y + tile.h * 0.5 - th * 0.5)
                    .clamp(TOPBAR_H + 6.0, (height - th - 6.0).max(TOPBAR_H + 6.0));
                deferred_tooltip = Some((Rect::new(sidebar_w + 8.0, ty, tw, th), l1, l2));
            }
            hits.push(HitRegion {
                rect: tile,
                target: HitTarget::SelectProject(Some(proj.id.clone())),
            });
        }
        sy += 38.0;
    }

    if !projects.is_empty() && !groups.is_empty() {
        if sy >= list_rect.y && sy <= list_rect.y + list_rect.h {
            dl.rect(
                Rect::new(10.0, sy + 2.0, rail_w - 20.0, 1.0),
                theme.border,
                Some(list_rect),
            );
        }
        sy += 10.0;
    }

    let load_phase = (anim_time_secs / 1.45).rem_euclid(1.0);
    let mut tile_seq = 0usize;
    for (group_idx, group) in groups.into_iter().enumerate() {
        if group_idx > 0 && !group.pane_ids.is_empty() {
            if sy >= list_rect.y && sy <= list_rect.y + list_rect.h {
                dl.rect(
                    Rect::new(rail_cx - 7.0, sy + 1.0, 14.0, 1.0),
                    theme.border.with_alpha(0.65),
                    Some(list_rect),
                );
            }
            sy += 7.0;
        }

        // Compute per-chat discriminator badges when multiple chats exist under the same agent
        // (project initials if distinct, otherwise compact 1-based ordinal so each chat is unmistakable).
        let raw_tags: Vec<String> = group
            .pane_ids
            .iter()
            .map(|pid| {
                view.session(pid)
                    .map(|s| {
                        let src = if !s.project.is_empty() {
                            s.project.as_str()
                        } else {
                            s.display_title()
                        };
                        project_initials(src)
                    })
                    .unwrap_or_default()
            })
            .collect();
        let unique_tags: HashSet<&str> = raw_tags.iter().map(String::as_str).collect();
        let use_project_tags = group.pane_ids.len() > 1 && unique_tags.len() == raw_tags.len();
        let show_badge = group.pane_ids.len() > 1;

        for (idx_in_group, pane_id) in group.pane_ids.into_iter().enumerate() {
            let Some(s) = view.session(&pane_id) else {
                continue;
            };
            let tile = Rect::new(rail_cx - 17.0, sy, 34.0, 34.0);
            if tile.y + tile.h >= list_rect.y && tile.y <= list_rect.y + list_rect.h {
                let is_selected = s.pane_id == focused_pane;
                let is_hover =
                    !settings_open && tile.contains(mx, my) && list_rect.contains(mx, my);
                let [br, bg, bb] = s.agent.brand_rgb();
                let brand = theme.visible_mark(Rgba::new(br, bg, bb, 1.0));
                let base_fill = if is_selected {
                    Rgba::new(
                        theme.row_selected_bg.r * 0.88 + br * 0.12,
                        theme.row_selected_bg.g * 0.88 + bg * 0.12,
                        theme.row_selected_bg.b * 0.88 + bb * 0.12,
                        1.0,
                    )
                } else if is_hover {
                    theme.row_hover_bg
                } else {
                    theme.rail_tile_bg
                };

                if s.status == AgentStatus::Working || s.background_tasks > 0 {
                    // Drive smooth ~30fps GPU comet sweep while minimized AI chat is working,
                    // or a cool sky-blue orbital sweep when Ready with background subagents/tasks.
                    filter_anim_interval_ms =
                        Some(filter_anim_interval_ms.map_or(33, |cur| cur.min(33)));
                    let staggered_phase = (load_phase + tile_seq as f32 * 0.27).rem_euclid(1.0);
                    let sweep_col = if s.status == AgentStatus::Working {
                        brand
                    } else {
                        theme.link_blue
                    };
                    dl.squircle_loading(
                        tile,
                        base_fill,
                        sweep_col,
                        if is_selected { 2.0 } else { 1.65 },
                        staggered_phase,
                        Some(list_rect),
                    );
                } else {
                    let (border_col, border_w) = match s.status {
                        AgentStatus::Done => (theme.status_done.with_alpha(0.65), 1.35),
                        AgentStatus::Blocked => (theme.status_waiting.with_alpha(0.80), 1.5),
                        AgentStatus::Failed | AgentStatus::RateLimited => {
                            (theme.status_failed.with_alpha(0.80), 1.5)
                        }
                        _ if is_selected => (brand.with_alpha(0.70), 1.35),
                        _ if is_hover => (theme.border, 1.0),
                        _ => (theme.rail_tile_border, 1.0),
                    };
                    dl.squircle(tile, base_fill, border_col, border_w, Some(list_rect));
                }

                // Active focused left accent pill on rail edge
                if is_selected {
                    dl.rounded_rect(
                        Rect::new(1.5, tile.y + 8.0, 2.5, 18.0),
                        1.25,
                        brand.with_alpha(0.95),
                        Rgba::TRANSPARENT,
                        0.0,
                        Some(list_rect),
                    );
                }

                let icon_offset = if show_badge { -1.0 } else { 0.0 };
                dl.agent_icon(
                    icons,
                    rail_cx + icon_offset,
                    tile.y + tile.h * 0.5 + icon_offset,
                    if show_badge { 15.5 } else { 16.5 },
                    s.agent,
                    1.0,
                    Some(list_rect),
                );

                // Top-right micro status dot for non-working alert/completion states
                let dot_color = match s.status {
                    AgentStatus::Blocked => Some(theme.status_waiting),
                    AgentStatus::Done => Some(theme.status_done),
                    AgentStatus::Failed | AgentStatus::RateLimited => Some(theme.status_failed),
                    _ => None,
                };
                if let Some(dc) = dot_color {
                    let dx = tile.x + tile.w - 4.0;
                    let dy = tile.y + 4.5;
                    dl.circle(dx, dy, 4.0, theme.sidebar_bg, Some(list_rect));
                    dl.circle(dx, dy, 2.6, dc, Some(list_rect));
                }

                // Bottom-right discriminator micro-badge to distinguish multiple AI chats of the same agent
                if show_badge {
                    let badge_label = if use_project_tags {
                        raw_tags[idx_in_group].clone()
                    } else {
                        (idx_in_group + 1).to_string()
                    };
                    let bw = (atlas.measure_text(FontFace::UiTiny, &badge_label) + 6.0)
                        .clamp(13.0, 20.0);
                    let bh = 12.0;
                    let badge_rect = Rect::new(
                        tile.x + tile.w - bw + 1.5,
                        tile.y + tile.h - bh + 1.5,
                        bw,
                        bh,
                    );
                    dl.rounded_rect(
                        badge_rect,
                        4.0,
                        theme.rail_badge_bg.with_alpha(0.96),
                        if is_selected {
                            brand.with_alpha(0.80)
                        } else {
                            theme.border
                        },
                        1.0,
                        Some(list_rect),
                    );
                    dl.text_centered_in(
                        atlas,
                        badge_rect,
                        &badge_label,
                        FontFace::UiTiny,
                        if is_selected {
                            theme.text_primary
                        } else {
                            theme.text_secondary
                        },
                        Some(badge_rect),
                    );
                }

                if is_hover {
                    let l1 = if show_badge {
                        format!(
                            "{} #{}  ·  {}",
                            s.agent.display_name(),
                            idx_in_group + 1,
                            s.display_title()
                        )
                    } else {
                        format!("{}  ·  {}", s.agent.display_name(), s.display_title())
                    };
                    let status_part = if s.background_tasks > 0 {
                        let bg = if s.background_detail.is_empty() {
                            format!("{} bg", s.background_tasks)
                        } else {
                            s.background_detail.clone()
                        };
                        format!("{} ({bg})", s.display_status_detail())
                    } else {
                        s.display_status_detail().to_string()
                    };
                    let l2 = format!(
                        "{NF_CPU} {}   {NF_RAM} {}   ·  {}",
                        format_cpu_detail(s.cpu_percent),
                        format_mem_detail(s.rss_bytes),
                        status_part,
                    );
                    let w1 = atlas.measure_text(FontFace::UiSmall, &l1);
                    let w2 = atlas.measure_text(FontFace::UiTiny, &l2);
                    let tw = (w1.max(w2) + 22.0).clamp(165.0, 275.0);
                    let th = 42.0;
                    let ty = (tile.y + tile.h * 0.5 - th * 0.5)
                        .clamp(TOPBAR_H + 6.0, (height - th - 6.0).max(TOPBAR_H + 6.0));
                    deferred_tooltip = Some((Rect::new(sidebar_w + 8.0, ty, tw, th), l1, l2));
                }

                hits.push(HitRegion {
                    rect: tile,
                    target: HitTarget::SessionRow(s.pane_id.clone()),
                });
            }
            tile_seq += 1;
            sy += 40.0;
        }
    }

    f.filter_anim_interval_ms = filter_anim_interval_ms;
    f.hits = hits;
    f.deferred_tooltip = deferred_tooltip;
}

fn draw_rail_footer(f: &mut Frame<'_>, st: &mut RailState) {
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
    let mut hits = std::mem::take(&mut f.hits);
    let mut deferred_quota_popover = std::mem::take(&mut f.deferred_quota_popover);
    let rail_w = st.rail_w;
    let rail_cx = st.rail_cx;
    let archived_n = st.archived_n;
    let archived_h = st.archived_h;
    let sound_h = st.sound_h;
    let rings_h = st.rings_h;
    let footer_top = st.footer_top;

    // Stacked bottom quota rings
    let rings_top = footer_top;
    dl.rect(Rect::new(0.0, rings_top, rail_w, 1.0), theme.border, None);
    let quick_agents = [
        AgentKind::Claude,
        AgentKind::Codex,
        AgentKind::Agy,
        AgentKind::OpenCode,
    ];
    let mut ry = rings_top + 9.0;
    for agent in quick_agents {
        let r = Rect::new(rail_cx - 15.0, ry, 30.0, 30.0);
        let cy = r.y + r.h * 0.5;
        let hover = !settings_open && r.contains(mx, my);
        let quota = view.quota(agent);
        let model = OrbitalModel::from_quota(&quota);
        let disp = [Side::Left, Side::Right]
            .map(|side| arc_anim.displayed(agent, side, model.value(side), anim_time_secs));
        if hover {
            deferred_quota_popover = Some((agent, r, true));
        }
        orbital::draw_orbital(
            dl,
            atlas,
            icons,
            theme,
            agent,
            rail_cx,
            cy,
            14.0,
            13.0,
            &model,
            disp,
            theme.sidebar_bg,
            if hover { 1.0 } else { 0.94 },
            true,
        );
        hits.push(HitRegion {
            rect: r,
            target: HitTarget::QuickAgent(agent),
        });
        ry += 36.0;
    }

    // Compact sound toggle
    let sound_top = rings_top + rings_h;
    let sound_rect = Rect::new(rail_cx - 14.0, sound_top + 3.0, 28.0, 28.0);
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
        rail_cx,
        sound_rect.y + 14.0,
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

    // Compact archived button
    let arch_y = sound_top + sound_h;
    let arch_cy = arch_y + archived_h * 0.5;
    dl.rect(Rect::new(0.0, arch_y, rail_w, 1.0), theme.border, None);
    let arch_rect = Rect::new(0.0, arch_y + 1.0, rail_w, archived_h - 1.0);
    if chrome.archived_expanded || (!settings_open && arch_rect.contains(mx, my)) {
        dl.rect(arch_rect, theme.row_hover_bg, None);
    }
    dl.icon_centered(
        icons,
        rail_cx,
        arch_cy,
        14.5,
        IconId::Archive,
        if chrome.archived_expanded { 1.0 } else { 0.8 },
        Some(arch_rect),
    );
    if archived_n > 0 {
        let badge = Rect::new(rail_cx + 6.0, arch_cy - 10.0, 14.0, 12.0);
        dl.rounded_rect(
            badge,
            6.0,
            theme.pill_active_bg,
            theme.border,
            1.0,
            Some(arch_rect),
        );
        dl.text_centered_in(
            atlas,
            badge,
            &archived_n.to_string(),
            FontFace::UiTiny,
            theme.text_primary,
            Some(badge),
        );
    }
    hits.push(HitRegion {
        rect: arch_rect,
        target: HitTarget::ArchivedToggle,
    });

    f.hits = hits;
    f.deferred_quota_popover = deferred_quota_popover;
}
