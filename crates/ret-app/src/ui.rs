use crate::glyphs::{FontFace, GlyphAtlas};
use crate::renderer::DrawList;
use ret_agents::{format_duration, AgentKind, AgentStatus};
use ret_core::{Rect, Rgba, SessionFilter, Theme, Workspace};
use std::time::Instant;

pub const TOPBAR_H: f32 = 38.0;
pub const PANE_PAD_X: f32 = 12.0;
pub const PANE_PAD_Y: f32 = 10.0;

#[derive(Debug, Clone, PartialEq)]
pub enum HitTarget {
    TitlebarDrag,
    SidebarToggle,
    NewSessionBtn,
    SearchBox,
    FilterAll,
    FilterWaiting,
    FilterWorking,
    SessionRow(String),
    ArchivedToggle,
    Tab(usize),
    TabClose(usize),
    NewTabBtn,
    SplitVertBtn,
    SplitHorizBtn,
    QuickAgent(AgentKind),
    SoundToggleBtn,
    NotifyTestBtn,
    Pane(String),
    JumpToBottom(String),
}

#[derive(Debug, Clone)]
pub struct HitRegion {
    pub rect: Rect,
    pub target: HitTarget,
}

pub struct UiFrameOutput {
    pub draw_list: DrawList,
    pub hit_regions: Vec<HitRegion>,
    pub sidebar_list_rect: Option<Rect>,
}

pub fn build_ui_frame(
    workspace: &Workspace,
    theme: &Theme,
    atlas: &mut GlyphAtlas,
    width: f32,
    height: f32,
    mouse_pos: (f32, f32),
    window_focused: bool,
) -> UiFrameOutput {
    let mut dl = DrawList::new();
    let mut hits: Vec<HitRegion> = Vec::with_capacity(64);
    let now = Instant::now();
    let (mx, my) = mouse_pos;

    let sidebar_w = if workspace.sidebar_visible {
        workspace.sidebar_width.min((width * 0.42).max(200.0))
    } else {
        0.0
    };

    // 1. Base Backgrounds
    dl.rect(Rect::new(0.0, 0.0, width, TOPBAR_H), theme.topbar_bg, None);
    if sidebar_w > 0.0 {
        dl.rect(
            Rect::new(0.0, TOPBAR_H, sidebar_w, (height - TOPBAR_H).max(0.0)),
            theme.sidebar_bg,
            None,
        );
    }
    let main_rect = Rect::new(
        sidebar_w,
        TOPBAR_H,
        (width - sidebar_w).max(1.0),
        (height - TOPBAR_H).max(1.0),
    );
    dl.rect(main_rect, theme.terminal_bg, None);

    // Hairline chrome dividers
    dl.rect(Rect::new(0.0, TOPBAR_H - 1.0, width, 1.0), theme.border, None);
    if sidebar_w > 0.0 {
        dl.rect(
            Rect::new(sidebar_w - 1.0, 0.0, 1.0, height),
            theme.border,
            None,
        );
    }

    // 2. Top Bar — Left Traffic-Light Safe Zone + Sidebar Toggle
    hits.push(HitRegion {
        rect: Rect::new(0.0, 0.0, width, TOPBAR_H),
        target: HitTarget::TitlebarDrag,
    });

    let toggle_rect = Rect::new(76.0, 8.0, 24.0, 22.0);
    let toggle_hover = toggle_rect.contains(mx, my);
    if toggle_hover {
        dl.rounded_rect(
            toggle_rect,
            5.0,
            theme.pill_hover_bg,
            Rgba::new(0.0, 0.0, 0.0, 0.0),
            0.0,
            None,
        );
    }
    // Crisp sidebar icon ([|])
    dl.rounded_rect(
        Rect::new(toggle_rect.x + 5.0, toggle_rect.y + 5.0, 14.0, 12.0),
        2.5,
        Rgba::new(0.0, 0.0, 0.0, 0.0),
        theme.text_secondary,
        1.2,
        None,
    );
    dl.rect(
        Rect::new(toggle_rect.x + 9.5, toggle_rect.y + 5.5, 1.2, 11.0),
        theme.text_secondary,
        None,
    );
    hits.push(HitRegion {
        rect: toggle_rect,
        target: HitTarget::SidebarToggle,
    });

    // 3. Top Bar — Tabs & Right Action Buttons
    let right_controls_w = 96.0;
    let tab_area_x = if sidebar_w > 0.0 {
        sidebar_w + 4.0
    } else {
        112.0
    };
    let tab_area_max_x = (width - right_controls_w).max(tab_area_x + 40.0);
    let tab_count = workspace.tabs.len().max(1);
    let avail_for_tabs = (tab_area_max_x - tab_area_x - 32.0).max(80.0);
    let tab_w = (avail_for_tabs / tab_count as f32).clamp(96.0, 196.0);

    let mut cur_tab_x = tab_area_x;
    for (idx, tab) in workspace.tabs.iter().enumerate() {
        if cur_tab_x + 50.0 > tab_area_max_x {
            break;
        }
        let w = tab_w.min(tab_area_max_x - cur_tab_x - 28.0).max(50.0);
        let tab_rect = Rect::new(cur_tab_x, 5.0, w, TOPBAR_H - 6.0);
        let is_active = idx == workspace.active_tab;
        let is_hover = tab_rect.contains(mx, my);

        let bg = if is_active {
            theme.tab_active_bg
        } else if is_hover {
            theme.row_hover_bg
        } else {
            Rgba::new(0.0, 0.0, 0.0, 0.0)
        };
        let border = if is_active {
            theme.border
        } else {
            Rgba::new(0.0, 0.0, 0.0, 0.0)
        };
        dl.rounded_rect(tab_rect, 6.0, bg, border, if is_active { 1.0 } else { 0.0 }, None);

        let (agent, title, status) = workspace.tab_display_info(tab);
        dl.agent_icon(
            atlas,
            tab_rect.x + 15.0,
            tab_rect.y + tab_rect.h * 0.5,
            agent,
            Some(tab_rect),
        );

        let text_color = if is_active {
            theme.text_primary
        } else {
            theme.text_secondary
        };
        let close_w = if is_hover || is_active { 18.0 } else { 6.0 };
        dl.text_truncated(
            atlas,
            tab_rect.x + 26.0,
            tab_rect.y + 8.0,
            (tab_rect.w - 30.0 - close_w).max(20.0),
            &title,
            FontFace::UiRegular,
            text_color,
            Some(tab_rect),
        );

        // Waiting dot indicator on inactive tabs
        if !is_active && status.is_waiting() {
            dl.circle(
                tab_rect.x + tab_rect.w - 10.0,
                tab_rect.y + tab_rect.h * 0.5,
                3.0,
                theme.status_waiting,
                Some(tab_rect),
            );
        }

        hits.push(HitRegion {
            rect: tab_rect,
            target: HitTarget::Tab(idx),
        });

        if is_hover && workspace.tabs.len() > 1 {
            let close_rect = Rect::new(tab_rect.x + tab_rect.w - 20.0, tab_rect.y + 7.0, 16.0, 16.0);
            dl.text(
                atlas,
                close_rect.x + 4.0,
                close_rect.y + 1.0,
                "×",
                FontFace::UiRegular,
                theme.text_muted,
                Some(tab_rect),
            );
            hits.push(HitRegion {
                rect: close_rect,
                target: HitTarget::TabClose(idx),
            });
        }

        cur_tab_x += w + 4.0;
    }

    // '+' New Tab Button
    let plus_rect = Rect::new(cur_tab_x + 2.0, 8.0, 24.0, 22.0);
    if plus_rect.x + plus_rect.w < width - right_controls_w {
        if plus_rect.contains(mx, my) {
            dl.rounded_rect(plus_rect, 5.0, theme.pill_hover_bg, Rgba::new(0.0, 0.0, 0.0, 0.0), 0.0, None);
        }
        dl.text(
            atlas,
            plus_rect.x + 7.5,
            plus_rect.y + 3.0,
            "+",
            FontFace::UiMedium,
            theme.text_secondary,
            None,
        );
        hits.push(HitRegion {
            rect: plus_rect,
            target: HitTarget::NewTabBtn,
        });
    }

    // Right Topbar Buttons: Split Vertical, Split Horizontal, Notification Test
    let split_v_rect = Rect::new(width - 88.0, 8.0, 24.0, 22.0);
    let split_h_rect = Rect::new(width - 60.0, 8.0, 24.0, 22.0);
    let bell_rect = Rect::new(width - 32.0, 8.0, 24.0, 22.0);

    for (rect, target) in [
        (split_v_rect, HitTarget::SplitVertBtn),
        (split_h_rect, HitTarget::SplitHorizBtn),
        (bell_rect, HitTarget::NotifyTestBtn),
    ] {
        if rect.contains(mx, my) {
            dl.rounded_rect(rect, 5.0, theme.pill_hover_bg, Rgba::new(0.0, 0.0, 0.0, 0.0), 0.0, None);
        }
        hits.push(HitRegion { rect, target });
    }
    // Draw vertical split icon
    dl.rounded_rect(
        Rect::new(split_v_rect.x + 5.0, split_v_rect.y + 5.0, 14.0, 12.0),
        2.0,
        Rgba::new(0.0, 0.0, 0.0, 0.0),
        theme.text_secondary,
        1.1,
        None,
    );
    dl.rect(
        Rect::new(split_v_rect.x + 11.5, split_v_rect.y + 5.5, 1.1, 11.0),
        theme.text_secondary,
        None,
    );
    // Draw horizontal split icon
    dl.rounded_rect(
        Rect::new(split_h_rect.x + 5.0, split_h_rect.y + 5.0, 14.0, 12.0),
        2.0,
        Rgba::new(0.0, 0.0, 0.0, 0.0),
        theme.text_secondary,
        1.1,
        None,
    );
    dl.rect(
        Rect::new(split_h_rect.x + 5.5, split_h_rect.y + 10.5, 13.0, 1.1),
        theme.text_secondary,
        None,
    );
    // Draw notification test icon
    dl.text(
        atlas,
        bell_rect.x + 6.0,
        bell_rect.y + 3.0,
        "◉",
        FontFace::UiSmall,
        if workspace.notifications_enabled {
            theme.accent_orange
        } else {
            theme.text_dim
        },
        None,
    );

    // 4. Left Sidebar
    let mut sidebar_list_rect = None;
    if sidebar_w > 0.0 {
        let pad = 10.0;
        let inner_w = (sidebar_w - pad * 2.0 - 1.0).max(80.0);
        let mut y = TOPBAR_H + 10.0;

        // "New session" button (⌘T)
        let new_btn = Rect::new(pad, y, inner_w, 32.0);
        let new_hover = new_btn.contains(mx, my);
        dl.rounded_rect(
            new_btn,
            7.0,
            if new_hover { theme.pill_hover_bg } else { theme.pill_bg },
            theme.border,
            1.0,
            None,
        );
        dl.text(
            atlas,
            new_btn.x + 10.0,
            new_btn.y + 8.0,
            "✎  New session",
            FontFace::UiRegular,
            theme.text_primary,
            Some(new_btn),
        );
        let kbd_w = atlas.measure_text(FontFace::UiTiny, "⌘T");
        dl.text(
            atlas,
            new_btn.x + new_btn.w - kbd_w - 10.0,
            new_btn.y + 9.0,
            "⌘T",
            FontFace::UiTiny,
            theme.text_muted,
            Some(new_btn),
        );
        hits.push(HitRegion {
            rect: new_btn,
            target: HitTarget::NewSessionBtn,
        });
        y += 40.0;

        // "Search agents" input (/)
        let search_rect = Rect::new(pad, y, inner_w, 30.0);
        let search_border = if workspace.search_focused {
            theme.accent_orange.with_alpha(0.75)
        } else {
            theme.border
        };
        dl.rounded_rect(search_rect, 7.0, theme.input_bg, search_border, 1.0, None);
        if workspace.search_query.is_empty() {
            let label = if workspace.search_focused {
                "Type to filter..."
            } else {
                "⌕  Search agents"
            };
            dl.text(
                atlas,
                search_rect.x + 10.0,
                search_rect.y + 7.5,
                label,
                FontFace::UiSmall,
                theme.text_muted,
                Some(search_rect),
            );
        } else {
            let display = if workspace.search_focused {
                format!("{}|", workspace.search_query)
            } else {
                workspace.search_query.clone()
            };
            dl.text_truncated(
                atlas,
                search_rect.x + 10.0,
                search_rect.y + 7.5,
                search_rect.w - 32.0,
                &display,
                FontFace::UiSmall,
                theme.text_primary,
                Some(search_rect),
            );
        }
        let slash_rect = Rect::new(search_rect.x + search_rect.w - 22.0, search_rect.y + 6.0, 16.0, 18.0);
        dl.rounded_rect(slash_rect, 4.0, theme.pill_bg, theme.border, 1.0, None);
        dl.text(
            atlas,
            slash_rect.x + 5.5,
            slash_rect.y + 2.0,
            "/",
            FontFace::UiTiny,
            theme.text_muted,
            None,
        );
        hits.push(HitRegion {
            rect: search_rect,
            target: HitTarget::SearchBox,
        });
        y += 38.0;

        // Filter pills: All N | Waiting | Working N
        let (all_n, waiting_n, working_n, archived_n) = workspace.counts();
        let pill_gap = 5.0;
        let pill_h = 26.0;
        let w_all = (inner_w * 0.28).floor();
        let w_wait = (inner_w * 0.34).floor();
        let w_work = (inner_w - w_all - w_wait - pill_gap * 2.0).max(50.0);

        let pills = [
            (
                Rect::new(pad, y, w_all, pill_h),
                SessionFilter::All,
                HitTarget::FilterAll,
                format!("All {all_n}"),
                None,
            ),
            (
                Rect::new(pad + w_all + pill_gap, y, w_wait, pill_h),
                SessionFilter::Waiting,
                HitTarget::FilterWaiting,
                if waiting_n > 0 {
                    format!("Waiting {waiting_n}")
                } else {
                    "Waiting".to_string()
                },
                Some(if waiting_n > 0 {
                    theme.status_waiting
                } else {
                    theme.text_dim
                }),
            ),
            (
                Rect::new(pad + w_all + w_wait + pill_gap * 2.0, y, w_work, pill_h),
                SessionFilter::Working,
                HitTarget::FilterWorking,
                if working_n > 0 {
                    format!("Working {working_n}")
                } else {
                    "Working".to_string()
                },
                Some(if working_n > 0 {
                    theme.accent_orange
                } else {
                    theme.text_dim
                }),
            ),
        ];

        for (rect, filter_kind, hit, label, dot_color) in pills {
            let active = !workspace.archived_expanded && workspace.filter == filter_kind;
            let hover = rect.contains(mx, my);
            let bg = if active {
                theme.pill_active_bg
            } else if hover {
                theme.pill_hover_bg
            } else {
                Rgba::new(0.0, 0.0, 0.0, 0.0)
            };
            dl.rounded_rect(
                rect,
                6.0,
                bg,
                if active { theme.border } else { Rgba::new(0.0, 0.0, 0.0, 0.0) },
                if active { 1.0 } else { 0.0 },
                None,
            );
            let mut tx = rect.x + 8.0;
            if let Some(dot) = dot_color {
                dl.circle(tx + 2.5, rect.y + rect.h * 0.5, 2.5, dot, Some(rect));
                tx += 9.0;
            }
            dl.text_truncated(
                atlas,
                tx,
                rect.y + 6.0,
                (rect.x + rect.w - tx - 4.0).max(16.0),
                &label,
                FontFace::UiSmall,
                if active {
                    theme.text_primary
                } else {
                    theme.text_secondary
                },
                Some(rect),
            );
            hits.push(HitRegion { rect, target: hit });
        }
        y += 36.0;

        // Bottom Toolbar + Archived Drawer heights
        let archived_h = 34.0;
        let toolbar_h = 38.0;
        let footer_top = (height - archived_h - toolbar_h).max(y + 40.0);

        let list_rect = Rect::new(0.0, y, sidebar_w - 1.0, (footer_top - y).max(0.0));
        sidebar_list_rect = Some(list_rect);

        // Grouped sessions list
        let groups = workspace.grouped_sessions();
        let focused_pane = workspace.focused_pane_id().unwrap_or("");
        let mut sy = y - workspace.sidebar_scroll;

        for group in groups {
            if sy + 22.0 > list_rect.y && sy < list_rect.y + list_rect.h {
                dl.text_truncated(
                    atlas,
                    pad + 2.0,
                    sy + 4.0,
                    inner_w - 4.0,
                    &group.project,
                    FontFace::UiTiny,
                    theme.text_muted,
                    Some(list_rect),
                );
            }
            sy += 22.0;

            for pane_id in group.pane_ids {
                let Some(s) = workspace.session(&pane_id) else {
                    continue;
                };
                let row_rect = Rect::new(pad - 2.0, sy, inner_w + 4.0, 46.0);
                if row_rect.y + row_rect.h >= list_rect.y && row_rect.y <= list_rect.y + list_rect.h
                {
                    let is_selected = s.pane_id == focused_pane;
                    let is_hover = row_rect.contains(mx, my) && list_rect.contains(mx, my);
                    let row_bg = if is_selected {
                        theme.row_selected_bg
                    } else if is_hover {
                        theme.row_hover_bg
                    } else {
                        Rgba::new(0.0, 0.0, 0.0, 0.0)
                    };
                    if row_bg.a > 0.0 {
                        dl.rounded_rect(
                            row_rect,
                            7.0,
                            row_bg,
                            Rgba::new(0.0, 0.0, 0.0, 0.0),
                            0.0,
                            Some(list_rect),
                        );
                    }

                    // Agent icon
                    dl.agent_icon(
                        atlas,
                        row_rect.x + 15.0,
                        row_rect.y + 15.0,
                        s.agent,
                        Some(list_rect),
                    );

                    // Elapsed time on right
                    let elapsed = now.saturating_duration_since(s.last_activity).as_secs_f64();
                    let time_str = if elapsed < 1.0 {
                        "now".to_string()
                    } else {
                        format_duration(elapsed)
                    };
                    let time_w = atlas.measure_text(FontFace::UiTiny, &time_str);
                    dl.text(
                        atlas,
                        row_rect.x + row_rect.w - time_w - 8.0,
                        row_rect.y + 8.0,
                        &time_str,
                        FontFace::UiTiny,
                        theme.text_muted,
                        Some(list_rect),
                    );

                    // Session title
                    dl.text_truncated(
                        atlas,
                        row_rect.x + 28.0,
                        row_rect.y + 6.5,
                        (row_rect.w - 38.0 - time_w).max(24.0),
                        &s.title,
                        FontFace::UiMedium,
                        if is_selected {
                            theme.text_primary
                        } else {
                            theme.text_primary.with_alpha(0.9)
                        },
                        Some(list_rect),
                    );

                    // Live status subtitle (green Done, amber Waiting, red Failed, muted Working detail)
                    let sub_color = match s.status {
                        AgentStatus::Done => theme.status_done,
                        AgentStatus::Blocked => theme.status_waiting,
                        AgentStatus::Failed | AgentStatus::RateLimited => theme.status_failed,
                        AgentStatus::Working => theme.status_working,
                        AgentStatus::Idle => theme.text_muted,
                    };
                    dl.text_truncated(
                        atlas,
                        row_rect.x + 28.0,
                        row_rect.y + 24.5,
                        (row_rect.w - 36.0).max(24.0),
                        &s.status_detail,
                        FontFace::UiSmall,
                        sub_color,
                        Some(list_rect),
                    );

                    hits.push(HitRegion {
                        rect: row_rect,
                        target: HitTarget::SessionRow(s.pane_id.clone()),
                    });
                }
                sy += 50.0;
            }
            sy += 8.0;
        }

        // Bottom Quick-Launch Agent Toolbar
        let tb_y = footer_top;
        dl.rect(Rect::new(0.0, tb_y, sidebar_w - 1.0, 1.0), theme.border, None);
        let quick_agents = [
            AgentKind::Claude,
            AgentKind::Codex,
            AgentKind::Agy,
            AgentKind::Gemini,
            AgentKind::OpenCode,
        ];
        let btn_sz = 26.0;
        let mut bx = pad;
        for agent in quick_agents {
            let r = Rect::new(bx, tb_y + 6.0, btn_sz, btn_sz);
            if r.contains(mx, my) {
                dl.rounded_rect(r, 6.0, theme.pill_hover_bg, Rgba::new(0.0, 0.0, 0.0, 0.0), 0.0, None);
            }
            dl.agent_icon(atlas, r.x + r.w * 0.5, r.y + r.h * 0.5, agent, None);
            hits.push(HitRegion {
                rect: r,
                target: HitTarget::QuickAgent(agent),
            });
            bx += btn_sz + 4.0;
        }

        // Sound toggle icon on right of bottom toolbar
        let sound_rect = Rect::new(sidebar_w - pad - btn_sz - 2.0, tb_y + 6.0, btn_sz, btn_sz);
        if sound_rect.contains(mx, my) {
            dl.rounded_rect(sound_rect, 6.0, theme.pill_hover_bg, Rgba::new(0.0, 0.0, 0.0, 0.0), 0.0, None);
        }
        dl.text(
            atlas,
            sound_rect.x + 7.0,
            sound_rect.y + 5.0,
            if workspace.sound_enabled { "♪" } else { "✕" },
            FontFace::UiMedium,
            if workspace.sound_enabled {
                theme.text_secondary
            } else {
                theme.text_dim
            },
            None,
        );
        hits.push(HitRegion {
            rect: sound_rect,
            target: HitTarget::SoundToggleBtn,
        });

        // Bottom "Archived" row
        let arch_y = tb_y + toolbar_h;
        dl.rect(Rect::new(0.0, arch_y, sidebar_w - 1.0, 1.0), theme.border, None);
        let arch_rect = Rect::new(0.0, arch_y + 1.0, sidebar_w - 1.0, archived_h - 1.0);
        if workspace.archived_expanded || arch_rect.contains(mx, my) {
            dl.rect(arch_rect, theme.row_hover_bg, None);
        }
        dl.text(
            atlas,
            pad + 2.0,
            arch_y + 9.0,
            "◫  Archived",
            FontFace::UiSmall,
            if workspace.archived_expanded {
                theme.text_primary
            } else {
                theme.text_muted
            },
            Some(arch_rect),
        );
        let count_s = archived_n.to_string();
        let cw = atlas.measure_text(FontFace::UiSmall, &count_s);
        dl.text(
            atlas,
            sidebar_w - pad - cw - 4.0,
            arch_y + 9.0,
            &count_s,
            FontFace::UiSmall,
            theme.text_muted,
            Some(arch_rect),
        );
        hits.push(HitRegion {
            rect: arch_rect,
            target: HitTarget::ArchivedToggle,
        });
    }

    // 5. Main Terminal Split Panes
    if let Some(tab) = workspace.active_tab() {
        let (rects, dividers) = tab.root.layout(main_rect, 1.0);

        for div in dividers {
            dl.rect(div.rect, theme.divider, None);
        }

        let cell_w = atlas.term_metrics.cell_w;
        let cell_h = atlas.term_metrics.cell_h;

        for (pane_id, prect) in &rects {
            hits.push(HitRegion {
                rect: *prect,
                target: HitTarget::Pane(pane_id.clone()),
            });

            let Some(session) = workspace.session(pane_id) else {
                continue;
            };
            let is_focused = tab.focused_pane == *pane_id;
            let content_w = (prect.w - PANE_PAD_X * 2.0).max(cell_w * 4.0);
            let content_h = (prect.h - PANE_PAD_Y * 2.0).max(cell_h * 2.0);
            let cols = (content_w / cell_w).floor().max(10.0) as usize;
            let rows = (content_h / cell_h).floor().max(4.0) as usize;
            session.pane.resize(cols, rows);

            let snap = session.pane.snapshot(theme);
            let origin_x = prect.x + PANE_PAD_X;
            let origin_y = prect.y + PANE_PAD_Y;

            // Cell backgrounds & underlines
            for r in 0..snap.rows {
                let cy = origin_y + r as f32 * cell_h;
                for c in 0..snap.cols {
                    let cell = &snap.cells[r * snap.cols + c];
                    if cell.flags.wide_spacer {
                        continue;
                    }
                    let cx = origin_x + c as f32 * cell_w;
                    let w = if cell.flags.wide { cell_w * 2.0 } else { cell_w };
                    if cell.bg != theme.terminal_bg {
                        dl.rect(Rect::new(cx, cy, w, cell_h), cell.bg, Some(*prect));
                    }
                    if cell.flags.underline {
                        dl.rect(
                            Rect::new(cx, cy + cell_h - 1.5, w, 1.0),
                            cell.fg,
                            Some(*prect),
                        );
                    }
                }
            }

            // Cursor
            if snap.cursor_visible && snap.cursor_row < snap.rows && snap.cursor_col < snap.cols {
                let cur_x = origin_x + snap.cursor_col as f32 * cell_w;
                let cur_y = origin_y + snap.cursor_row as f32 * cell_h;
                if is_focused && window_focused && !workspace.search_focused {
                    dl.rounded_rect(
                        Rect::new(cur_x, cur_y + 1.0, cell_w.max(2.0), cell_h - 2.0),
                        1.5,
                        theme.cursor_bg.with_alpha(0.85),
                        Rgba::new(0.0, 0.0, 0.0, 0.0),
                        0.0,
                        Some(*prect),
                    );
                } else {
                    dl.rounded_rect(
                        Rect::new(cur_x, cur_y + 1.0, cell_w.max(2.0), cell_h - 2.0),
                        1.5,
                        Rgba::new(0.0, 0.0, 0.0, 0.0),
                        theme.cursor_bg.with_alpha(0.5),
                        1.0,
                        Some(*prect),
                    );
                }
            }

            // Cell glyphs (batched after quads for minimal Metal pipeline switches!)
            for r in 0..snap.rows {
                let cy = origin_y + r as f32 * cell_h;
                for c in 0..snap.cols {
                    let cell = &snap.cells[r * snap.cols + c];
                    if cell.flags.wide_spacer || cell.ch == ' ' {
                        continue;
                    }
                    let cx = origin_x + c as f32 * cell_w;
                    let face = if cell.flags.bold {
                        FontFace::TermBold
                    } else if cell.flags.italic {
                        FontFace::TermItalic
                    } else {
                        FontFace::TermRegular
                    };
                    let fg = if snap.cursor_visible
                        && is_focused
                        && window_focused
                        && !workspace.search_focused
                        && r == snap.cursor_row
                        && c == snap.cursor_col
                    {
                        theme.cursor_fg
                    } else {
                        cell.fg
                    };
                    dl.cell_char(atlas, cx, cy, cell.ch, face, fg, *prect);
                }
            }

            // Floating "Jump to bottom (click) ↓" pill when scrolled up
            if snap.display_offset > 0 {
                let label = "Jump to bottom (click) ↓";
                let lw = atlas.measure_text(FontFace::UiSmall, label);
                let pw = lw + 22.0;
                let ph = 26.0;
                let pill_rect = Rect::new(
                    prect.x + (prect.w - pw) * 0.5,
                    prect.y + prect.h - ph - 16.0,
                    pw,
                    ph,
                );
                let hover = pill_rect.contains(mx, my);
                dl.rounded_rect(
                    pill_rect,
                    13.0,
                    if hover {
                        theme.pill_active_bg
                    } else {
                        theme.pill_bg.with_alpha(0.95)
                    },
                    theme.border,
                    1.0,
                    Some(*prect),
                );
                dl.text(
                    atlas,
                    pill_rect.x + 11.0,
                    pill_rect.y + 6.0,
                    label,
                    FontFace::UiSmall,
                    theme.text_primary,
                    Some(pill_rect),
                );
                hits.push(HitRegion {
                    rect: pill_rect,
                    target: HitTarget::JumpToBottom(pane_id.clone()),
                });
            }
        }
    }

    UiFrameOutput {
        draw_list: dl,
        hit_regions: hits,
        sidebar_list_rect,
    }
}
