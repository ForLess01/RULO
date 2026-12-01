use crate::glyphs::{FontFace, GlyphAtlas};
use crate::icons::{IconAtlas, IconId};
use crate::renderer::DrawList;
use ret_agents::{format_duration, AgentKind, AgentStatus};
use ret_core::{
    AppConfig, QuotaRingMode, QuotaView, Rect, Rgba, SessionFilter, SplitDirection, Theme,
    WorkspaceView,
};

pub const TOPBAR_H: f32 = 38.0;

#[derive(Debug, Clone)]
pub struct UiChromeState {
    pub sidebar_visible: bool,
    pub sidebar_width: f32,
    pub filter: SessionFilter,
    pub search_query: String,
    pub search_focused: bool,
    pub archived_expanded: bool,
    pub sidebar_scroll: f32,
}

impl UiChromeState {
    pub fn new(sidebar_width: f32) -> Self {
        Self {
            sidebar_visible: true,
            sidebar_width,
            filter: SessionFilter::All,
            search_query: String::new(),
            search_focused: false,
            archived_expanded: false,
            sidebar_scroll: 0.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsTab {
    General,
    Panes,
    Notifications,
    Shortcuts,
}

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
    Divider {
        path: Vec<bool>,
        direction: SplitDirection,
        container_rect: Rect,
    },
    JumpToBottom(String),
    // Settings Modal
    SettingsBackdrop,
    SettingsCard,
    SettingsClose,
    SettingsTabSelect(SettingsTab),
    SettingsCycleFont,
    SettingsFontDec,
    SettingsFontInc,
    SettingsSidebarDec,
    SettingsSidebarInc,
    SettingsQuotaRemaining,
    SettingsQuotaUsed,
    // Panes Settings
    SettingsDimDec,
    SettingsDimInc,
    SettingsToggleFocusMouse,
    SettingsToggleCopySelect,
    SettingsToggleActiveBorder,
    SettingsPaddingDec,
    SettingsPaddingInc,
    // Notifications Settings
    SettingsToggleNotify,
    SettingsToggleSound,
    SettingsVolDec,
    SettingsVolInc,
    SettingsToggleComplete,
    SettingsToggleBlocked,
    SettingsToggleFailed,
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
    pub main_rect: Rect,
    pub pane_rects: Vec<(String, Rect)>,
    pub pane_sizes: Vec<(String, usize, usize)>,
}

#[allow(clippy::too_many_arguments)]
pub fn build_ui_frame(
    view: &WorkspaceView,
    chrome: &UiChromeState,
    config: &AppConfig,
    theme: &Theme,
    atlas: &mut GlyphAtlas,
    icons: &IconAtlas,
    width: f32,
    height: f32,
    mouse_pos: (f32, f32),
    window_focused: bool,
    settings_open: bool,
    settings_tab: SettingsTab,
    selection: Option<(&str, (usize, usize), (usize, usize))>,
) -> UiFrameOutput {
    let mut dl = DrawList::new();
    let mut hits: Vec<HitRegion> = Vec::with_capacity(80);
    let (mx, my) = mouse_pos;

    let sidebar_w = if chrome.sidebar_visible {
        chrome.sidebar_width.min((width * 0.42).max(200.0))
    } else {
        0.0
    };

    // 1. Base Surfaces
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

    // 1px Hairline Chrome Dividers
    dl.rect(Rect::new(0.0, TOPBAR_H - 1.0, width, 1.0), theme.border, None);
    if sidebar_w > 0.0 {
        dl.rect(
            Rect::new(sidebar_w - 1.0, 0.0, 1.0, height),
            theme.border,
            None,
        );
    }

    // 2. Top Bar — Drag region & Sidebar Toggle
    hits.push(HitRegion {
        rect: Rect::new(0.0, 0.0, width, TOPBAR_H),
        target: HitTarget::TitlebarDrag,
    });

    let toggle_rect = Rect::new(76.0, 7.0, 26.0, 24.0);
    if !settings_open && toggle_rect.contains(mx, my) {
        dl.rounded_rect(
            toggle_rect,
            6.0,
            theme.pill_hover_bg,
            Rgba::new(0.0, 0.0, 0.0, 0.0),
            0.0,
            None,
        );
    }
    dl.icon_centered(
        icons,
        toggle_rect.x + toggle_rect.w * 0.5,
        toggle_rect.y + toggle_rect.h * 0.5,
        15.0,
        IconId::Sidebar,
        if !settings_open && toggle_rect.contains(mx, my) {
            1.0
        } else {
            0.85
        },
        None,
    );
    hits.push(HitRegion {
        rect: toggle_rect,
        target: HitTarget::SidebarToggle,
    });

    // 3. Top Bar — Tabs & Right Action Controls
    let right_controls_w = 104.0;
    let tab_area_x = if sidebar_w > 0.0 {
        sidebar_w + 8.0
    } else {
        112.0
    };
    let tab_area_max_x = (width - right_controls_w).max(tab_area_x + 40.0);
    let tab_count = view.tabs.len().max(1);
    let avail_for_tabs = (tab_area_max_x - tab_area_x - 32.0).max(80.0);
    let tab_w = (avail_for_tabs / tab_count as f32).clamp(110.0, 206.0);

    let mut cur_tab_x = tab_area_x;
    for (idx, tab) in view.tabs.iter().enumerate() {
        if cur_tab_x + 56.0 > tab_area_max_x {
            break;
        }
        let w = tab_w.min(tab_area_max_x - cur_tab_x - 30.0).max(56.0);
        let tab_rect = Rect::new(cur_tab_x, 5.0, w, TOPBAR_H - 10.0);
        let is_active = idx == view.active_tab;
        let is_hover = !settings_open && tab_rect.contains(mx, my);

        let bg = if is_active {
            theme.tab_active_bg
        } else if is_hover {
            theme.row_hover_bg
        } else {
            Rgba::new(0.0, 0.0, 0.0, 0.0)
        };
        let border = if is_active {
            Rgba::from_hex(0x282832)
        } else {
            Rgba::new(0.0, 0.0, 0.0, 0.0)
        };
        dl.rounded_rect(
            tab_rect,
            6.5,
            bg,
            border,
            if is_active { 1.0 } else { 0.0 },
            None,
        );

        let (agent, title, status, is_zoomed) = view.tab_display_info(tab);
        dl.agent_icon(
            icons,
            tab_rect.x + 15.0,
            tab_rect.y + tab_rect.h * 0.5,
            14.0,
            agent,
            if is_active { 1.0 } else { 0.85 },
            Some(tab_rect),
        );

        let zoom_badge_w = if is_zoomed { 42.0 } else { 0.0 };
        let close_w = if is_hover || is_active { 20.0 } else { 8.0 };
        dl.text_truncated(
            atlas,
            tab_rect.x + 27.0,
            tab_rect.y + 6.5,
            (tab_rect.w - 30.0 - close_w - zoom_badge_w).max(20.0),
            &title,
            if is_active {
                FontFace::UiMedium
            } else {
                FontFace::UiRegular
            },
            if is_active {
                theme.text_primary
            } else {
                theme.text_secondary
            },
            Some(tab_rect),
        );

        if is_zoomed {
            let zr = Rect::new(
                tab_rect.x + tab_rect.w - close_w - 38.0,
                tab_rect.y + 6.0,
                36.0,
                16.0,
            );
            dl.rounded_rect(
                zr,
                4.0,
                theme.accent_orange.with_alpha(0.2),
                theme.accent_orange.with_alpha(0.6),
                1.0,
                Some(tab_rect),
            );
            dl.text(
                atlas,
                zr.x + 4.0,
                zr.y + 1.5,
                "ZOOM",
                FontFace::UiTiny,
                theme.accent_orange,
                Some(zr),
            );
        }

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

        if is_hover && view.tabs.len() > 1 {
            let close_rect =
                Rect::new(tab_rect.x + tab_rect.w - 20.0, tab_rect.y + 6.0, 16.0, 16.0);
            dl.text(
                atlas,
                close_rect.x + 4.0,
                close_rect.y + 0.5,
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

        cur_tab_x += w + 5.0;
    }

    // '+' New Tab Button
    let plus_rect = Rect::new(cur_tab_x + 2.0, 7.0, 24.0, 24.0);
    if plus_rect.x + plus_rect.w < width - right_controls_w {
        if !settings_open && plus_rect.contains(mx, my) {
            dl.rounded_rect(
                plus_rect,
                6.0,
                theme.pill_hover_bg,
                Rgba::new(0.0, 0.0, 0.0, 0.0),
                0.0,
                None,
            );
        }
        dl.text(
            atlas,
            plus_rect.x + 8.0,
            plus_rect.y + 4.5,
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

    // Right Topbar SVG Controls
    let split_v_rect = Rect::new(width - 94.0, 7.0, 26.0, 24.0);
    let split_h_rect = Rect::new(width - 64.0, 7.0, 26.0, 24.0);
    let bell_rect = Rect::new(width - 34.0, 7.0, 26.0, 24.0);

    for (rect, icon_id, target, alpha) in [
        (split_v_rect, IconId::SplitVert, HitTarget::SplitVertBtn, 0.85f32),
        (split_h_rect, IconId::SplitHoriz, HitTarget::SplitHorizBtn, 0.85f32),
        (
            bell_rect,
            IconId::Bell,
            HitTarget::NotifyTestBtn,
            if config.notifications_enabled { 1.0 } else { 0.4 },
        ),
    ] {
        let hover = !settings_open && rect.contains(mx, my);
        if hover {
            dl.rounded_rect(
                rect,
                6.0,
                theme.pill_hover_bg,
                Rgba::new(0.0, 0.0, 0.0, 0.0),
                0.0,
                None,
            );
        }
        dl.icon_centered(
            icons,
            rect.x + rect.w * 0.5,
            rect.y + rect.h * 0.5,
            15.0,
            icon_id,
            if hover { 1.0 } else { alpha },
            None,
        );
        hits.push(HitRegion { rect, target });
    }

    // 4. Left Sidebar
    let mut sidebar_list_rect = None;
    if sidebar_w > 0.0 {
        let pad = 10.0;
        let inner_w = (sidebar_w - pad * 2.0 - 1.0).max(80.0);
        let mut y = TOPBAR_H + 10.0;

        // "New session" button (⌘T)
        let new_btn = Rect::new(pad, y, inner_w, 33.0);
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
            new_btn.x + 17.0,
            new_btn.y + new_btn.h * 0.5,
            14.0,
            IconId::NewSession,
            0.95,
            Some(new_btn),
        );
        dl.text(
            atlas,
            new_btn.x + 31.0,
            new_btn.y + 8.5,
            "New session",
            FontFace::UiRegular,
            theme.text_primary,
            Some(new_btn),
        );
        let kbd_w = atlas.measure_text(FontFace::UiTiny, "⌘T");
        dl.text(
            atlas,
            new_btn.x + new_btn.w - kbd_w - 10.0,
            new_btn.y + 9.5,
            "⌘T",
            FontFace::UiTiny,
            theme.text_muted,
            Some(new_btn),
        );
        hits.push(HitRegion {
            rect: new_btn,
            target: HitTarget::NewSessionBtn,
        });
        y += 41.0;

        // "Search agents" input (/)
        let search_rect = Rect::new(pad, y, inner_w, 31.0);
        let search_border = if chrome.search_focused {
            theme.accent_orange.with_alpha(0.75)
        } else {
            theme.border
        };
        dl.rounded_rect(search_rect, 7.0, theme.input_bg, search_border, 1.0, None);
        dl.icon_centered(
            icons,
            search_rect.x + 17.0,
            search_rect.y + search_rect.h * 0.5,
            13.0,
            IconId::Search,
            if chrome.search_focused { 1.0 } else { 0.8 },
            Some(search_rect),
        );
        if chrome.search_query.is_empty() {
            let label = if chrome.search_focused {
                "Type to filter..."
            } else {
                "Search agents"
            };
            dl.text(
                atlas,
                search_rect.x + 31.0,
                search_rect.y + 8.0,
                label,
                FontFace::UiSmall,
                theme.text_muted,
                Some(search_rect),
            );
        } else {
            let display = if chrome.search_focused {
                format!("{}|", chrome.search_query)
            } else {
                chrome.search_query.clone()
            };
            dl.text_truncated(
                atlas,
                search_rect.x + 31.0,
                search_rect.y + 8.0,
                search_rect.w - 54.0,
                &display,
                FontFace::UiSmall,
                theme.text_primary,
                Some(search_rect),
            );
        }
        let slash_rect = Rect::new(
            search_rect.x + search_rect.w - 23.0,
            search_rect.y + 6.5,
            17.0,
            18.0,
        );
        dl.rounded_rect(slash_rect, 4.0, theme.pill_bg, theme.border, 1.0, None);
        dl.text(
            atlas,
            slash_rect.x + 6.0,
            slash_rect.y + 2.5,
            "/",
            FontFace::UiTiny,
            theme.text_muted,
            None,
        );
        hits.push(HitRegion {
            rect: search_rect,
            target: HitTarget::SearchBox,
        });
        y += 39.0;

        // Segmented Filter Pills Track
        let (all_n, waiting_n, working_n, archived_n) = view.counts();
        let track_rect = Rect::new(pad, y, inner_w, 30.0);
        dl.rounded_rect(
            track_rect,
            8.0,
            Rgba::from_hex(0x141419),
            theme.border,
            1.0,
            None,
        );

        let seg_pad = 3.0;
        let seg_h = track_rect.h - seg_pad * 2.0;
        let seg_y = track_rect.y + seg_pad;
        let usable_w = inner_w - seg_pad * 2.0 - 4.0;
        let w_all = (usable_w * 0.28).floor();
        let w_wait = (usable_w * 0.35).floor();
        let w_work = (usable_w - w_all - w_wait).max(52.0);

        let pills = [
            (
                Rect::new(track_rect.x + seg_pad, seg_y, w_all, seg_h),
                SessionFilter::All,
                HitTarget::FilterAll,
                format!("All {all_n}"),
                None,
            ),
            (
                Rect::new(track_rect.x + seg_pad + w_all + 2.0, seg_y, w_wait, seg_h),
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
                Rect::new(
                    track_rect.x + seg_pad + w_all + w_wait + 4.0,
                    seg_y,
                    w_work,
                    seg_h,
                ),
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
            let active = !chrome.archived_expanded && chrome.filter == filter_kind;
            let hover = !settings_open && rect.contains(mx, my);
            let bg = if active {
                theme.pill_active_bg
            } else if hover {
                theme.pill_hover_bg
            } else {
                Rgba::new(0.0, 0.0, 0.0, 0.0)
            };
            if bg.a > 0.0 {
                dl.rounded_rect(
                    rect,
                    6.0,
                    bg,
                    if active {
                        Rgba::from_hex(0x32323E)
                    } else {
                        Rgba::new(0.0, 0.0, 0.0, 0.0)
                    },
                    if active { 1.0 } else { 0.0 },
                    None,
                );
            }

            let label_w = atlas.measure_text(FontFace::UiSmall, &label);
            let dot_w = if dot_color.is_some() { 9.0 } else { 0.0 };
            let content_w = (label_w + dot_w).min(rect.w - 8.0);
            let mut tx = rect.x + ((rect.w - content_w) * 0.5).max(4.0);

            if let Some(dot) = dot_color {
                dl.circle(tx + 2.5, rect.y + rect.h * 0.5, 2.5, dot, Some(rect));
                tx += 9.0;
            }
            dl.text_truncated(
                atlas,
                tx,
                rect.y + 5.0,
                (rect.x + rect.w - tx - 3.0).max(16.0),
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
        y += 40.0;

        let archived_h = 36.0;
        let toolbar_h = 44.0;
        let footer_top = (height - archived_h - toolbar_h).max(y + 40.0);

        let list_rect = Rect::new(0.0, y, sidebar_w - 1.0, (footer_top - y).max(0.0));
        sidebar_list_rect = Some(list_rect);

        // Grouped sessions list (each session row dynamically reflects live CLI agent SVG!)
        let groups =
            view.grouped_sessions(chrome.filter, &chrome.search_query, chrome.archived_expanded);
        let focused_pane = view.focused_pane_id().unwrap_or("");
        let mut sy = y - chrome.sidebar_scroll;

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
                let Some(s) = view.session(&pane_id) else {
                    continue;
                };
                let row_rect = Rect::new(pad - 2.0, sy, inner_w + 4.0, 48.0);
                if row_rect.y + row_rect.h >= list_rect.y && row_rect.y <= list_rect.y + list_rect.h
                {
                    let is_selected = s.pane_id == focused_pane;
                    let is_hover =
                        !settings_open && row_rect.contains(mx, my) && list_rect.contains(mx, my);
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
                            if is_selected {
                                Rgba::from_hex(0x272731)
                            } else {
                                Rgba::new(0.0, 0.0, 0.0, 0.0)
                            },
                            if is_selected { 1.0 } else { 0.0 },
                            Some(list_rect),
                        );
                    }

                    // Official SVG Agent Icon (updates live as soon as you run agy / claude / codex / opencode!)
                    dl.agent_icon(
                        icons,
                        row_rect.x + 17.0,
                        row_rect.y + 16.0,
                        15.0,
                        s.agent,
                        1.0,
                        Some(list_rect),
                    );

                    let elapsed = s.elapsed_secs;
                    let time_str = if elapsed < 1.0 {
                        "now".to_string()
                    } else {
                        format_duration(elapsed)
                    };
                    let time_w = atlas.measure_text(FontFace::UiTiny, &time_str);
                    dl.text(
                        atlas,
                        row_rect.x + row_rect.w - time_w - 9.0,
                        row_rect.y + 8.5,
                        &time_str,
                        FontFace::UiTiny,
                        theme.text_muted,
                        Some(list_rect),
                    );

                    dl.text_truncated(
                        atlas,
                        row_rect.x + 32.0,
                        row_rect.y + 7.0,
                        (row_rect.w - 44.0 - time_w).max(24.0),
                        &s.title,
                        FontFace::UiMedium,
                        if is_selected {
                            theme.text_primary
                        } else {
                            theme.text_primary.with_alpha(0.92)
                        },
                        Some(list_rect),
                    );

                    let sub_color = match s.status {
                        AgentStatus::Done => theme.status_done,
                        AgentStatus::Blocked => theme.status_waiting,
                        AgentStatus::Failed | AgentStatus::RateLimited => theme.status_failed,
                        AgentStatus::Working => theme.status_working,
                        AgentStatus::Idle => theme.text_muted,
                    };
                    dl.text_truncated(
                        atlas,
                        row_rect.x + 32.0,
                        row_rect.y + 25.5,
                        (row_rect.w - 42.0).max(24.0),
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
                sy += 52.0;
            }
            sy += 8.0;
        }

        // Bottom Official-SVG Quick-Launch Agent Quota Rings
        let tb_y = footer_top;
        dl.rect(Rect::new(0.0, tb_y, sidebar_w - 1.0, 1.0), theme.border, None);
        let quick_agents = [
            AgentKind::Claude,
            AgentKind::Codex,
            AgentKind::Agy,
            AgentKind::OpenCode,
        ];
        let btn_sz = 32.0;
        let ring_r = 14.5;
        let ring_stroke = 2.0;
        let mut bx = pad + 2.0;
        let mut hovered_quota: Option<(AgentKind, f32)> = None;

        for agent in quick_agents {
            let r = Rect::new(bx, tb_y + 6.0, btn_sz, btn_sz);
            let cx = r.x + r.w * 0.5;
            let cy = r.y + r.h * 0.5;
            let hover = !settings_open && r.contains(mx, my);

            let quota = view.quota(agent);
            let (progress, arc_color, track_color) =
                compute_ring_visual(agent, &quota, config.quota_ring_mode, hover);

            if hover {
                dl.circle(cx, cy, ring_r - 1.5, theme.pill_hover_bg, None);
                hovered_quota = Some((agent, cx));
            }
            dl.progress_ring(cx, cy, ring_r, ring_stroke, progress, track_color, arc_color, None);
            dl.agent_icon(
                icons,
                cx,
                cy,
                14.5,
                agent,
                if hover { 1.0 } else { 0.94 },
                None,
            );
            hits.push(HitRegion {
                rect: r,
                target: HitTarget::QuickAgent(agent),
            });
            bx += btn_sz + 8.0;
        }

        // Sound toggle SVG
        let sound_rect = Rect::new(sidebar_w - pad - 28.0, tb_y + 8.0, 28.0, 28.0);
        let sound_hover = !settings_open && sound_rect.contains(mx, my);
        if sound_hover {
            dl.rounded_rect(
                sound_rect,
                7.0,
                theme.pill_hover_bg,
                Rgba::new(0.0, 0.0, 0.0, 0.0),
                0.0,
                None,
            );
        }
        dl.icon_centered(
            icons,
            sound_rect.x + sound_rect.w * 0.5,
            sound_rect.y + sound_rect.h * 0.5,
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

        // Floating hover tooltip for hovered agent quota ring
        if let Some((agent, anchor_cx)) = hovered_quota {
            let quota = view.quota(agent);
            let line1 = match (quota.remaining_percent(), quota.effective_used_percent()) {
                (Some(rem), Some(used)) => format!(
                    "{}  ·  {:.0}% left ({:.0}% used)",
                    agent.display_name(),
                    rem,
                    used
                ),
                _ => format!("{}  ·  No live quota yet", agent.display_name()),
            };
            let line2 = match &quota.resets_in {
                Some(reset) => format!("Resets in {reset} · Click to launch"),
                None => "Click to launch · ⇧Click to split".to_string(),
            };
            let w1 = atlas.measure_text(FontFace::UiSmall, &line1);
            let w2 = atlas.measure_text(FontFace::UiTiny, &line2);
            let tip_w = (w1.max(w2) + 22.0).clamp(176.0, 250.0);
            let tip_h = 44.0;
            let tip_x = (anchor_cx - tip_w * 0.5).clamp(8.0, (width - tip_w - 8.0).max(8.0));
            let tip_y = (tb_y - tip_h - 8.0).max(TOPBAR_H + 8.0);
            let tip_rect = Rect::new(tip_x, tip_y, tip_w, tip_h);

            dl.rounded_rect(
                tip_rect,
                8.0,
                Rgba::from_hex(0x181820).with_alpha(0.98),
                Rgba::from_hex(0x323240),
                1.0,
                None,
            );
            dl.text_truncated(
                atlas,
                tip_rect.x + 10.0,
                tip_rect.y + 7.5,
                tip_rect.w - 20.0,
                &line1,
                FontFace::UiSmall,
                theme.text_primary,
                Some(tip_rect),
            );
            dl.text_truncated(
                atlas,
                tip_rect.x + 10.0,
                tip_rect.y + 24.5,
                tip_rect.w - 20.0,
                &line2,
                FontFace::UiTiny,
                theme.text_muted,
                Some(tip_rect),
            );
        }

        // Bottom "Archived" row
        let arch_y = tb_y + toolbar_h;
        dl.rect(
            Rect::new(0.0, arch_y, sidebar_w - 1.0, 1.0),
            theme.border,
            None,
        );
        let arch_rect = Rect::new(0.0, arch_y + 1.0, sidebar_w - 1.0, archived_h - 1.0);
        if chrome.archived_expanded || (!settings_open && arch_rect.contains(mx, my)) {
            dl.rect(arch_rect, theme.row_hover_bg, None);
        }
        dl.icon_centered(
            icons,
            pad + 9.0,
            arch_y + archived_h * 0.5,
            14.0,
            IconId::Archive,
            if chrome.archived_expanded { 1.0 } else { 0.8 },
            Some(arch_rect),
        );
        dl.text(
            atlas,
            pad + 23.0,
            arch_y + 10.5,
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
        dl.text(
            atlas,
            sidebar_w - pad - cw - 6.0,
            arch_y + 10.5,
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

    // 5. Main Terminal Split Panes (Ghostty / Warp style: Zoom, Dimming, Accent, Draggable Dividers, Selection)
    let mut pane_rects = Vec::new();
    let mut pane_sizes = Vec::new();
    let pad_x = config.pane_padding;
    let pad_y = (config.pane_padding * 0.85).max(6.0);

    if let Some(tab) = view.active_tab() {
        let (rects, dividers) = if tab.zoomed {
            (vec![(tab.focused_pane.clone(), main_rect)], Vec::new())
        } else {
            tab.root.layout(main_rect, 1.0)
        };
        let multi_pane = rects.len() > 1;
        pane_rects = rects.clone();

        let cell_w = atlas.term_metrics.cell_w;
        let cell_h = atlas.term_metrics.cell_h;

        for (pane_id, prect) in &rects {
            hits.push(HitRegion {
                rect: *prect,
                target: HitTarget::Pane(pane_id.clone()),
            });

            let is_focused = tab.focused_pane == *pane_id;
            let content_w = (prect.w - pad_x * 2.0).max(cell_w * 4.0);
            let content_h = (prect.h - pad_y * 2.0).max(cell_h * 2.0);
            let cols = (content_w / cell_w).floor().max(10.0) as usize;
            let rows = (content_h / cell_h).floor().max(4.0) as usize;
            pane_sizes.push((pane_id.clone(), cols, rows));

            let Some(compact) = view.visible_panes.get(pane_id) else {
                continue;
            };
            let snap = compact.to_snapshot();
            let origin_x = prect.x + pad_x;
            let origin_y = prect.y + pad_y;

            let pane_sel = selection.and_then(|(sel_pid, a, b)| {
                if sel_pid == pane_id {
                    Some(if a <= b { (a, b) } else { (b, a) })
                } else {
                    None
                }
            });

            // Cell backgrounds, selection highlights & underlines
            for r in 0..snap.rows {
                let cy = origin_y + r as f32 * cell_h;
                for c in 0..snap.cols {
                    let cell = &snap.cells[r * snap.cols + c];
                    if cell.flags.wide_spacer {
                        continue;
                    }
                    let cx = origin_x + c as f32 * cell_w;
                    let w = if cell.flags.wide {
                        cell_w * 2.0
                    } else {
                        cell_w
                    };
                    if cell.bg != theme.terminal_bg {
                        dl.rect(Rect::new(cx, cy, w, cell_h), cell.bg, Some(*prect));
                    }
                    if let Some(((r0, c0), (r1, c1))) = pane_sel {
                        let in_sel = (r > r0 && r < r1)
                            || (r == r0 && r == r1 && c >= c0 && c <= c1)
                            || (r == r0 && r < r1 && c >= c0)
                            || (r == r1 && r > r0 && c <= c1);
                        if in_sel {
                            dl.rect(Rect::new(cx, cy, w, cell_h), theme.selection_bg, Some(*prect));
                        }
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
                if is_focused && window_focused && !chrome.search_focused && !settings_open {
                    dl.rounded_rect(
                        Rect::new(cur_x, cur_y + 1.0, cell_w.max(2.0), cell_h - 2.0),
                        1.5,
                        theme.cursor_bg.with_alpha(0.88),
                        Rgba::new(0.0, 0.0, 0.0, 0.0),
                        0.0,
                        Some(*prect),
                    );
                } else {
                    dl.rounded_rect(
                        Rect::new(cur_x, cur_y + 1.0, cell_w.max(2.0), cell_h - 2.0),
                        1.5,
                        Rgba::new(0.0, 0.0, 0.0, 0.0),
                        theme.cursor_bg.with_alpha(0.55),
                        1.0,
                        Some(*prect),
                    );
                }
            }

            // Cell glyphs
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
                        && !chrome.search_focused
                        && !settings_open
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

            // Ghostty-style unfocused split dimming overlay
            if multi_pane && !is_focused && config.unfocused_split_dim > 0.005 {
                dl.rect(
                    *prect,
                    Rgba::new(0.0, 0.0, 0.0, config.unfocused_split_dim),
                    Some(*prect),
                );
            }

            // Warp-style crisp top accent bar on focused split pane
            if multi_pane && is_focused && config.active_pane_border {
                dl.rect(
                    Rect::new(prect.x, prect.y, prect.w, 2.0),
                    theme.accent_orange.with_alpha(0.8),
                    Some(*prect),
                );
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
                let hover = !settings_open && pill_rect.contains(mx, my);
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

        // Draw split dividers & register 7px grab hitboxes (on top of panes!)
        for div in dividers {
            let grab = match div.direction {
                SplitDirection::Vertical => {
                    Rect::new(div.rect.x - 3.0, div.rect.y, div.rect.w + 6.0, div.rect.h)
                }
                SplitDirection::Horizontal => {
                    Rect::new(div.rect.x, div.rect.y - 3.0, div.rect.w, div.rect.h + 6.0)
                }
            };
            let hover = !settings_open && grab.contains(mx, my);
            let col = if hover {
                theme.accent_orange.with_alpha(0.7)
            } else {
                theme.divider
            };
            let draw_r = if hover {
                match div.direction {
                    SplitDirection::Vertical => {
                        Rect::new(div.rect.x - 0.5, div.rect.y, 2.0, div.rect.h)
                    }
                    SplitDirection::Horizontal => {
                        Rect::new(div.rect.x, div.rect.y - 0.5, div.rect.w, 2.0)
                    }
                }
            } else {
                div.rect
            };
            dl.rect(draw_r, col, None);
            hits.push(HitRegion {
                rect: grab,
                target: HitTarget::Divider {
                    path: div.path,
                    direction: div.direction,
                    container_rect: div.container_rect,
                },
            });
        }
    }

    // 6. Tabbed Settings Modal Overlay
    if settings_open {
        draw_settings_modal(
            &mut dl,
            &mut hits,
            config,
            settings_tab,
            theme,
            atlas,
            width,
            height,
            mouse_pos,
        );
    }

    UiFrameOutput {
        draw_list: dl,
        hit_regions: hits,
        sidebar_list_rect,
        main_rect,
        pane_rects,
        pane_sizes,
    }
}

fn compute_ring_visual(
    agent: AgentKind,
    quota: &QuotaView,
    mode: QuotaRingMode,
    hover: bool,
) -> (f32, Rgba, Rgba) {
    let track = if hover {
        Rgba::from_hex(0x363645)
    } else {
        Rgba::from_hex(0x282834)
    };
    let [r, g, b] = agent.brand_rgb();
    let brand = Rgba::new(r, g, b, 1.0);

    let Some(used) = quota.effective_used_percent() else {
        return (0.0, brand, track);
    };
    let rem = (100.0 - used).clamp(0.0, 100.0);

    let arc_color = if quota.rate_limited || rem <= 10.0 {
        Rgba::from_hex(0xF87171)
    } else if rem <= 25.0 {
        Rgba::from_hex(0xF59E0B)
    } else {
        brand
    };

    let progress = match mode {
        QuotaRingMode::Remaining => rem / 100.0,
        QuotaRingMode::Used => used / 100.0,
    };

    (progress, arc_color, track)
}

#[allow(clippy::too_many_arguments)]
fn draw_settings_modal(
    dl: &mut DrawList,
    hits: &mut Vec<HitRegion>,
    config: &AppConfig,
    tab: SettingsTab,
    theme: &Theme,
    atlas: &mut GlyphAtlas,
    width: f32,
    height: f32,
    mouse_pos: (f32, f32),
) {
    let (mx, my) = mouse_pos;
    let full = Rect::new(0.0, 0.0, width, height);
    dl.rect(full, Rgba::new(0.0, 0.0, 0.0, 0.62), None);
    hits.push(HitRegion {
        rect: full,
        target: HitTarget::SettingsBackdrop,
    });

    let card_w = 510.0f32.min(width - 40.0);
    let card_h = 440.0f32.min(height - 48.0);
    let card_x = ((width - card_w) * 0.5).round();
    let card_y = ((height - card_h) * 0.5).round();
    let card = Rect::new(card_x, card_y, card_w, card_h);

    dl.rounded_rect(
        card,
        12.0,
        Rgba::from_hex(0x14141A),
        Rgba::from_hex(0x2B2B36),
        1.0,
        None,
    );
    hits.push(HitRegion {
        rect: card,
        target: HitTarget::SettingsCard,
    });

    // Header
    dl.text(
        atlas,
        card.x + 20.0,
        card.y + 15.0,
        "Settings",
        FontFace::UiMedium,
        theme.text_primary,
        Some(card),
    );
    let close_rect = Rect::new(card.x + card.w - 38.0, card.y + 11.0, 24.0, 24.0);
    if close_rect.contains(mx, my) {
        dl.rounded_rect(
            close_rect,
            6.0,
            theme.pill_hover_bg,
            Rgba::new(0.0, 0.0, 0.0, 0.0),
            0.0,
            None,
        );
    }
    dl.text(
        atlas,
        close_rect.x + 8.0,
        close_rect.y + 4.0,
        "×",
        FontFace::UiMedium,
        theme.text_secondary,
        Some(card),
    );
    hits.push(HitRegion {
        rect: close_rect,
        target: HitTarget::SettingsClose,
    });

    // 4-Tab Bar: General | Panes | Notifications | Shortcuts
    let left_x = card.x + 20.0;
    let right_edge = card.x + card.w - 20.0;
    let tab_bar_w = right_edge - left_x;
    let tab_bar = Rect::new(left_x, card.y + 44.0, tab_bar_w, 30.0);
    dl.rounded_rect(tab_bar, 7.0, theme.input_bg, theme.border, 1.0, None);

    let tabs = [
        (SettingsTab::General, "General"),
        (SettingsTab::Panes, "Panes"),
        (SettingsTab::Notifications, "Notifications"),
        (SettingsTab::Shortcuts, "Shortcuts"),
    ];
    let seg_w = (tab_bar.w - 6.0) / 4.0;
    for (i, (st, label)) in tabs.iter().enumerate() {
        let r = Rect::new(
            tab_bar.x + 3.0 + i as f32 * seg_w,
            tab_bar.y + 3.0,
            seg_w,
            tab_bar.h - 6.0,
        );
        let active = *st == tab;
        if active {
            dl.rounded_rect(
                r,
                5.5,
                theme.pill_active_bg,
                Rgba::from_hex(0x363646),
                1.0,
                None,
            );
        } else if r.contains(mx, my) {
            dl.rounded_rect(
                r,
                5.5,
                theme.pill_hover_bg,
                Rgba::new(0.0, 0.0, 0.0, 0.0),
                0.0,
                None,
            );
        }
        let lw = atlas.measure_text(FontFace::UiSmall, label);
        dl.text(
            atlas,
            r.x + (r.w - lw) * 0.5,
            r.y + 5.0,
            label,
            FontFace::UiSmall,
            if active {
                theme.text_primary
            } else {
                theme.text_secondary
            },
            Some(r),
        );
        hits.push(HitRegion {
            rect: r,
            target: HitTarget::SettingsTabSelect(*st),
        });
    }

    let mut y = card.y + 92.0;

    match tab {
        SettingsTab::General => {
            dl.text(
                atlas,
                left_x,
                y,
                "TERMINAL & TYPOGRAPHY",
                FontFace::UiTiny,
                theme.text_muted,
                Some(card),
            );
            y += 24.0;

            dl.text(
                atlas,
                left_x,
                y + 6.0,
                "Font Family",
                FontFace::UiRegular,
                theme.text_primary,
                Some(card),
            );
            let font_btn = Rect::new(right_edge - 166.0, y, 166.0, 26.0);
            dl.rounded_rect(
                font_btn,
                6.0,
                if font_btn.contains(mx, my) {
                    theme.pill_active_bg
                } else {
                    theme.pill_bg
                },
                theme.border,
                1.0,
                None,
            );
            dl.text_truncated(
                atlas,
                font_btn.x + 10.0,
                font_btn.y + 6.0,
                font_btn.w - 20.0,
                &config.font_family,
                FontFace::UiSmall,
                theme.text_primary,
                Some(font_btn),
            );
            hits.push(HitRegion {
                rect: font_btn,
                target: HitTarget::SettingsCycleFont,
            });
            y += 38.0;

            draw_stepper_row(
                dl,
                hits,
                theme,
                atlas,
                card,
                left_x,
                right_edge,
                y,
                "Font Size",
                &format!("{:.1} pt", config.font_size),
                HitTarget::SettingsFontDec,
                HitTarget::SettingsFontInc,
                mouse_pos,
            );
            y += 38.0;

            draw_stepper_row(
                dl,
                hits,
                theme,
                atlas,
                card,
                left_x,
                right_edge,
                y,
                "Sidebar Width",
                &format!("{:.0} px", config.sidebar_width),
                HitTarget::SettingsSidebarDec,
                HitTarget::SettingsSidebarInc,
                mouse_pos,
            );
            y += 46.0;

            dl.text(
                atlas,
                left_x,
                y,
                "AGENT QUOTA RINGS",
                FontFace::UiTiny,
                theme.text_muted,
                Some(card),
            );
            y += 24.0;

            dl.text(
                atlas,
                left_x,
                y + 6.0,
                "Ring Fill Mode",
                FontFace::UiRegular,
                theme.text_primary,
                Some(card),
            );
            let seg_w = 170.0;
            let seg = Rect::new(right_edge - seg_w, y, seg_w, 26.0);
            dl.rounded_rect(seg, 6.0, theme.input_bg, theme.border, 1.0, None);
            let rem_r = Rect::new(seg.x + 2.0, seg.y + 2.0, seg_w * 0.5 - 3.0, 22.0);
            let used_r = Rect::new(seg.x + seg_w * 0.5 + 1.0, seg.y + 2.0, seg_w * 0.5 - 3.0, 22.0);
            for (r, label, active, target) in [
                (
                    rem_r,
                    "Remaining",
                    config.quota_ring_mode == QuotaRingMode::Remaining,
                    HitTarget::SettingsQuotaRemaining,
                ),
                (
                    used_r,
                    "Used",
                    config.quota_ring_mode == QuotaRingMode::Used,
                    HitTarget::SettingsQuotaUsed,
                ),
            ] {
                if active {
                    dl.rounded_rect(
                        r,
                        5.0,
                        theme.pill_active_bg,
                        Rgba::from_hex(0x363646),
                        1.0,
                        None,
                    );
                }
                let lw = atlas.measure_text(FontFace::UiSmall, label);
                dl.text(
                    atlas,
                    r.x + (r.w - lw) * 0.5,
                    r.y + 4.0,
                    label,
                    FontFace::UiSmall,
                    if active {
                        theme.text_primary
                    } else {
                        theme.text_secondary
                    },
                    Some(r),
                );
                hits.push(HitRegion { rect: r, target });
            }
        }
        SettingsTab::Panes => {
            dl.text(
                atlas,
                left_x,
                y,
                "SPLIT PANES (GHOSTTY / WARP STYLE)",
                FontFace::UiTiny,
                theme.text_muted,
                Some(card),
            );
            y += 26.0;

            draw_stepper_row(
                dl,
                hits,
                theme,
                atlas,
                card,
                left_x,
                right_edge,
                y,
                "Unfocused Pane Dimming",
                &format!("{:.0}%", config.unfocused_split_dim * 100.0),
                HitTarget::SettingsDimDec,
                HitTarget::SettingsDimInc,
                mouse_pos,
            );
            y += 38.0;

            draw_toggle_row(
                dl,
                hits,
                theme,
                atlas,
                card,
                left_x,
                right_edge,
                y,
                "Focus Follows Mouse Hover",
                config.focus_follows_mouse,
                HitTarget::SettingsToggleFocusMouse,
                mouse_pos,
            );
            y += 38.0;

            draw_toggle_row(
                dl,
                hits,
                theme,
                atlas,
                card,
                left_x,
                right_edge,
                y,
                "Copy Selection to Clipboard",
                config.copy_on_select,
                HitTarget::SettingsToggleCopySelect,
                mouse_pos,
            );
            y += 38.0;

            draw_toggle_row(
                dl,
                hits,
                theme,
                atlas,
                card,
                left_x,
                right_edge,
                y,
                "Active Split Accent Indicator",
                config.active_pane_border,
                HitTarget::SettingsToggleActiveBorder,
                mouse_pos,
            );
            y += 38.0;

            draw_stepper_row(
                dl,
                hits,
                theme,
                atlas,
                card,
                left_x,
                right_edge,
                y,
                "Pane Inner Padding",
                &format!("{:.0} px", config.pane_padding),
                HitTarget::SettingsPaddingDec,
                HitTarget::SettingsPaddingInc,
                mouse_pos,
            );
            y += 40.0;

            dl.text(
                atlas,
                left_x,
                y,
                "Tip: Drag split dividers to resize, or double-click a divider to equalize.",
                FontFace::UiTiny,
                theme.text_muted,
                Some(card),
            );
        }
        SettingsTab::Notifications => {
            dl.text(
                atlas,
                left_x,
                y,
                "NATIVE MACOS NOTIFICATIONS & SOUNDS",
                FontFace::UiTiny,
                theme.text_muted,
                Some(card),
            );
            y += 26.0;

            draw_toggle_row(
                dl,
                hits,
                theme,
                atlas,
                card,
                left_x,
                right_edge,
                y,
                "Interactive macOS Banners",
                config.notifications_enabled,
                HitTarget::SettingsToggleNotify,
                mouse_pos,
            );
            y += 38.0;

            draw_toggle_row(
                dl,
                hits,
                theme,
                atlas,
                card,
                left_x,
                right_edge,
                y,
                "Per-Agent Custom Sounds",
                config.sound_enabled,
                HitTarget::SettingsToggleSound,
                mouse_pos,
            );
            y += 38.0;

            draw_stepper_row(
                dl,
                hits,
                theme,
                atlas,
                card,
                left_x,
                right_edge,
                y,
                "Sound Volume",
                &format!("{:.0}%", config.sound_volume * 100.0),
                HitTarget::SettingsVolDec,
                HitTarget::SettingsVolInc,
                mouse_pos,
            );
            y += 42.0;

            dl.text(
                atlas,
                left_x,
                y + 6.0,
                "Notify On",
                FontFace::UiRegular,
                theme.text_primary,
                Some(card),
            );
            let mut px = right_edge - 252.0;
            for (label, enabled, target) in [
                ("Done", config.notify_on_complete, HitTarget::SettingsToggleComplete),
                ("Approval", config.notify_on_blocked, HitTarget::SettingsToggleBlocked),
                ("Error/Limit", config.notify_on_failed, HitTarget::SettingsToggleFailed),
            ] {
                let pw = 80.0;
                let pr = Rect::new(px, y, pw, 26.0);
                dl.rounded_rect(
                    pr,
                    6.0,
                    if enabled {
                        theme.accent_orange.with_alpha(0.22)
                    } else {
                        theme.pill_bg
                    },
                    if enabled {
                        theme.accent_orange.with_alpha(0.75)
                    } else {
                        theme.border
                    },
                    1.0,
                    None,
                );
                let lw = atlas.measure_text(FontFace::UiTiny, label);
                dl.text(
                    atlas,
                    pr.x + (pr.w - lw) * 0.5,
                    pr.y + 6.5,
                    label,
                    FontFace::UiTiny,
                    if enabled {
                        theme.text_primary
                    } else {
                        theme.text_muted
                    },
                    Some(pr),
                );
                hits.push(HitRegion { rect: pr, target });
                px += pw + 6.0;
            }
        }
        SettingsTab::Shortcuts => {
            let shortcuts = [
                ("New Session / Close Pane", "⌘T  /  ⌘W"),
                ("Close Entire Tab", "⇧⌘W"),
                ("Split Right / Split Down", "⌘D  /  ⇧⌘D"),
                ("Focus Split Direction", "⌘⌥ ← ↑ ↓ →"),
                ("Cycle Prev / Next Split", "⌘[  /  ⌘]"),
                ("Resize Split Divider", "⌃⌘ ← ↑ ↓ →"),
                ("Zoom / Equalize Splits", "⇧⌘↩  /  ⇧⌘="),
                ("Prev / Next Tab / Jump 1-9", "⇧⌘[  /  ⇧⌘]  /  ⌘1..9"),
                ("Next / Prev AI Agent", "⌘⌥J  /  ⌘⌥K"),
                ("Jump to Waiting Agent", "⇧⌘A"),
                ("Sidebar / Search / Clear", "⌘B  /  ⌘F  /  ⌘K"),
                ("Fullscreen / Settings", "⌘↩  /  ⌘,"),
            ];
            for (desc, keys) in shortcuts {
                dl.text(
                    atlas,
                    left_x,
                    y,
                    desc,
                    FontFace::UiSmall,
                    theme.text_secondary,
                    Some(card),
                );
                let kw = atlas.measure_text(FontFace::UiTiny, keys);
                dl.text(
                    atlas,
                    right_edge - kw,
                    y + 1.0,
                    keys,
                    FontFace::UiTiny,
                    theme.text_primary,
                    Some(card),
                );
                y += 23.0;
            }
        }
    }

    // Footer bar
    let footer_y = card.y + card.h - 48.0;
    dl.rect(Rect::new(card.x, footer_y, card.w, 1.0), theme.border, None);

    let test_btn = Rect::new(left_x, footer_y + 10.0, 146.0, 28.0);
    dl.rounded_rect(
        test_btn,
        6.5,
        if test_btn.contains(mx, my) {
            theme.pill_active_bg
        } else {
            theme.pill_bg
        },
        theme.border,
        1.0,
        None,
    );
    let tw = atlas.measure_text(FontFace::UiSmall, "Test Notification");
    dl.text(
        atlas,
        test_btn.x + (test_btn.w - tw) * 0.5,
        test_btn.y + 7.0,
        "Test Notification",
        FontFace::UiSmall,
        theme.text_primary,
        Some(test_btn),
    );
    hits.push(HitRegion {
        rect: test_btn,
        target: HitTarget::NotifyTestBtn,
    });

    dl.text(
        atlas,
        left_x + 158.0,
        footer_y + 18.0,
        "~/.config/ret/config.json",
        FontFace::UiTiny,
        theme.text_dim,
        Some(card),
    );

    let done_btn = Rect::new(right_edge - 76.0, footer_y + 10.0, 76.0, 28.0);
    dl.rounded_rect(
        done_btn,
        6.5,
        if done_btn.contains(mx, my) {
            theme.accent_orange
        } else {
            theme.accent_orange.with_alpha(0.85)
        },
        Rgba::new(0.0, 0.0, 0.0, 0.0),
        0.0,
        None,
    );
    let dw = atlas.measure_text(FontFace::UiMedium, "Done");
    dl.text(
        atlas,
        done_btn.x + (done_btn.w - dw) * 0.5,
        done_btn.y + 6.5,
        "Done",
        FontFace::UiMedium,
        Rgba::from_hex(0x0B0B0E),
        Some(done_btn),
    );
    hits.push(HitRegion {
        rect: done_btn,
        target: HitTarget::SettingsClose,
    });
}

#[allow(clippy::too_many_arguments)]
fn draw_stepper_row(
    dl: &mut DrawList,
    hits: &mut Vec<HitRegion>,
    theme: &Theme,
    atlas: &mut GlyphAtlas,
    card: Rect,
    left_x: f32,
    right_edge: f32,
    y: f32,
    label: &str,
    value: &str,
    dec_target: HitTarget,
    inc_target: HitTarget,
    mouse_pos: (f32, f32),
) {
    let (mx, my) = mouse_pos;
    dl.text(
        atlas,
        left_x,
        y + 6.0,
        label,
        FontFace::UiRegular,
        theme.text_primary,
        Some(card),
    );
    let dec = Rect::new(right_edge - 122.0, y, 28.0, 26.0);
    let val_r = Rect::new(right_edge - 92.0, y, 62.0, 26.0);
    let inc = Rect::new(right_edge - 28.0, y, 28.0, 26.0);

    for (r, sym, target) in [(dec, "−", dec_target), (inc, "+", inc_target)] {
        dl.rounded_rect(
            r,
            6.0,
            if r.contains(mx, my) {
                theme.pill_active_bg
            } else {
                theme.pill_bg
            },
            theme.border,
            1.0,
            None,
        );
        let sw = atlas.measure_text(FontFace::UiMedium, sym);
        dl.text(
            atlas,
            r.x + (r.w - sw) * 0.5,
            r.y + 5.0,
            sym,
            FontFace::UiMedium,
            theme.text_primary,
            Some(r),
        );
        hits.push(HitRegion { rect: r, target });
    }
    let vw = atlas.measure_text(FontFace::UiSmall, value);
    dl.text(
        atlas,
        val_r.x + (val_r.w - vw) * 0.5,
        val_r.y + 6.0,
        value,
        FontFace::UiSmall,
        theme.text_secondary,
        Some(val_r),
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_toggle_row(
    dl: &mut DrawList,
    hits: &mut Vec<HitRegion>,
    theme: &Theme,
    atlas: &mut GlyphAtlas,
    card: Rect,
    left_x: f32,
    right_edge: f32,
    y: f32,
    label: &str,
    enabled: bool,
    target: HitTarget,
    mouse_pos: (f32, f32),
) {
    let (mx, my) = mouse_pos;
    dl.text(
        atlas,
        left_x,
        y + 5.0,
        label,
        FontFace::UiRegular,
        theme.text_primary,
        Some(card),
    );
    let pill = Rect::new(right_edge - 44.0, y + 2.0, 44.0, 22.0);
    let bg = if enabled {
        theme.accent_orange
    } else if pill.contains(mx, my) {
        theme.pill_active_bg
    } else {
        Rgba::from_hex(0x23232D)
    };
    dl.rounded_rect(
        pill,
        11.0,
        bg,
        theme.border,
        if enabled { 0.0 } else { 1.0 },
        None,
    );
    let knob_x = if enabled {
        pill.x + pill.w - 11.0
    } else {
        pill.x + 11.0
    };
    dl.circle(
        knob_x,
        pill.y + pill.h * 0.5,
        8.0,
        Rgba::from_hex(0xF4F4F6),
        None,
    );
    hits.push(HitRegion { rect: pill, target });
}
