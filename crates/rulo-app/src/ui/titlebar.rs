use super::*;
use rulo_core::{is_es, tr};

/// Top y of the vertical seam between sidebar and terminal canvas. On macOS a collapsed rail
/// sits inside the traffic-light zone (0..82 pt), so the seam begins below the topbar.
pub(super) fn sidebar_seam_top(macos: bool, sidebar_w: f32) -> f32 {
    if macos && sidebar_w < 82.0 {
        TOPBAR_H
    } else {
        0.0
    }
}

pub(super) fn draw_base_surfaces(f: &mut Frame<'_>) {
    let chrome = f.inp.chrome;
    let theme = f.inp.theme;
    let icons = f.inp.icons;
    let width = f.inp.width;
    let height = f.inp.height;
    let settings_open = f.inp.settings_open;
    let dl = &mut *f.inp.dl;
    let mx = f.mx;
    let my = f.my;
    let sidebar_w = f.sidebar_w;
    let mut hits = std::mem::take(&mut f.hits);

    // 1. Base Surfaces — Vibrant macOS Translucent Sidebar & Unified Toolbar + Deep Terminal Canvas
    let glass = f.inp.config.glass;
    let opacity = if glass.enabled && super::settings::glass_available() {
        // AppKit exposes two materials. Control strength with the theme veil,
        // retaining more of it when the user deliberately mixes light and dark.
        let mixed = glass.light.is_some_and(|light| light != theme.is_light());
        match (mixed, glass.level) {
            (true, 1) => 0.90,
            (true, 2) => 0.82,
            (true, _) => 0.74,
            (false, 1) => 0.70,
            (false, 2) => 0.46,
            (false, _) => 0.24,
        }
    } else {
        1.0
    };
    let topbar_tint = if cfg!(target_os = "macos") {
        theme.topbar_bg.with_alpha(opacity)
    } else {
        theme.topbar_bg
    };
    let sidebar_tint = if cfg!(target_os = "macos") {
        theme.sidebar_bg.with_alpha(opacity)
    } else {
        theme.sidebar_bg
    };
    dl.rect(Rect::new(0.0, 0.0, width, TOPBAR_H), topbar_tint, None);
    dl.rect(
        Rect::new(0.0, TOPBAR_H, sidebar_w, (height - TOPBAR_H).max(0.0)),
        sidebar_tint,
        None,
    );

    // Full-bleed terminal canvas flush against the sidebar seam and window edges.
    let term_card_rect = Rect::new(
        sidebar_w,
        TOPBAR_H,
        (width - sidebar_w).max(1.0),
        (height - TOPBAR_H).max(1.0),
    );
    let main_rect = Rect::new(
        term_card_rect.x,
        term_card_rect.y + 1.0,
        term_card_rect.w,
        (term_card_rect.h - 1.0).max(1.0),
    );

    // Subtle translucent Apple hairline separating the sidebar from the terminal canvas
    let seam_top = sidebar_seam_top(cfg!(target_os = "macos"), sidebar_w);
    let seam_h = (height - seam_top).max(0.0);
    let sidebar_border_grab = Rect::new(sidebar_w - 4.0, seam_top, 8.0, seam_h);
    let sidebar_border_active =
        chrome.sidebar_dragging || (!settings_open && sidebar_border_grab.contains(mx, my));
    let seam_col = if cfg!(target_os = "macos") {
        theme.overlay(0.08)
    } else {
        theme.border
    };
    dl.rect(
        Rect::new(
            sidebar_w - if sidebar_border_active { 1.5 } else { 1.0 },
            seam_top,
            if sidebar_border_active { 2.0 } else { 1.0 },
            seam_h,
        ),
        if sidebar_border_active {
            theme.accent_orange.with_alpha(0.75)
        } else {
            seam_col
        },
        None,
    );

    // 2. Top Bar — Drag region & Sidebar Toggle (aligned beside native macOS traffic lights)
    let topbar_cy = TOPBAR_H * 0.5;
    let drag_start_x = if cfg!(target_os = "macos") { 72.0 } else { 0.0 };
    hits.push(HitRegion {
        rect: Rect::new(drag_start_x, 0.0, (width - drag_start_x).max(0.0), TOPBAR_H),
        target: HitTarget::TitlebarDrag,
    });

    let toggle_x = if cfg!(target_os = "macos") {
        if chrome.sidebar_expanded {
            // Top-right of the sidebar header (Arc / Linear / Cursor style): leaves the
            // top-left corner pure frosted glass for hover-revealed macOS traffic lights.
            (sidebar_w - 36.0).max(80.0)
        } else {
            // Collapsed compact rail: sits just clear of the 0..76 traffic-light reveal zone.
            78.0
        }
    } else if chrome.sidebar_expanded {
        10.0
    } else {
        ((sidebar_w - 1.0 - 26.0) * 0.5).round()
    };
    let toggle_rect = Rect::new(toggle_x, topbar_cy - 12.0, 26.0, 24.0);
    if !settings_open && toggle_rect.contains(mx, my) {
        dl.rounded_rect(
            toggle_rect,
            6.5,
            theme.overlay(0.09),
            Rgba::TRANSPARENT,
            0.0,
            None,
        );
    }
    dl.icon_centered(
        icons,
        toggle_rect.x + toggle_rect.w * 0.5,
        topbar_cy,
        14.5,
        IconId::Sidebar,
        if !settings_open && toggle_rect.contains(mx, my) {
            1.0
        } else {
            0.78
        },
        None,
    );
    hits.push(HitRegion {
        rect: toggle_rect,
        target: HitTarget::SidebarToggle,
    });

    f.term_card_rect = term_card_rect;
    f.main_rect = main_rect;
    f.topbar_cy = topbar_cy;
    f.toggle_rect = toggle_rect;
    f.sidebar_border_grab = sidebar_border_grab;
    f.hits = hits;
}

/// Room for the button that leaves Focus; the bar has no other view switches.
fn restore_width(chrome: &UiChromeState) -> f32 {
    if chrome.focus.is_some() && !chrome.activity_open() {
        if is_es() { 82.0 } else { 68.0 }
    } else {
        0.0
    }
}

pub(super) fn draw_resource_telemetry(f: &mut Frame<'_>) {
    let view = f.inp.view;
    let chrome = f.inp.chrome;
    let theme = f.inp.theme;
    let width = f.inp.width;
    let settings_open = f.inp.settings_open;
    let app_metrics = f.inp.app_metrics;
    let dl = &mut *f.inp.dl;
    let atlas = &mut *f.inp.atlas;
    let mx = f.mx;
    let my = f.my;
    let sidebar_w = f.sidebar_w;
    let term_card_rect = f.term_card_rect;
    let topbar_cy = f.topbar_cy;
    let toggle_rect = f.toggle_rect;
    let mut hits = std::mem::take(&mut f.hits);
    let mut deferred_tooltip = std::mem::take(&mut f.deferred_tooltip);

    if chrome.sidebar_expanded {
        let (left, right) = if cfg!(target_os = "macos") {
            (84.0, toggle_rect.x - 8.0)
        } else {
            (toggle_rect.x + 34.0, sidebar_w - 12.0)
        };
        let project = if chrome.activity_open() {
            tr("Activity", "Actividad")
        } else {
            view.focused_session()
                .map_or(tr("Workspace", "Espacio de trabajo"), |s| {
                    s.project.as_str()
                })
        };
        if right - left >= 48.0 {
            dl.text_vcentered_truncated(
                atlas,
                left,
                topbar_cy,
                right - left,
                project,
                FontFace::UiMedium,
                theme.text_primary,
                None,
            );
        }
    }
    let base_right_controls_w = 104.0 + restore_width(chrome);
    let mut right_controls_w = base_right_controls_w;
    let avail_right = width - base_right_controls_w - 8.0;
    let tab_count = strip_tab_indices(view).len();
    let min_tabs_reserve = term_card_rect.x.max(108.0) + 14.0 + tabs_reserve(tab_count);
    let (metrics_avail_right, metrics_avail_w) =
        (avail_right, (avail_right - min_tabs_reserve).max(0.0));

    if metrics_avail_w >= 82.0 {
        let rulo_cpu = app_metrics.gui_cpu_percent + view.daemon_cpu_percent;
        let rulo_rss = app_metrics
            .gui_rss_bytes
            .saturating_add(view.daemon_rss_bytes);
        let gpu_pct = app_metrics.gpu_percent;
        let sessions_rss: u64 = view
            .sessions
            .iter()
            .filter(|s| !s.archived)
            .map(|s| s.rss_bytes)
            .fold(0u64, |acc, v| acc.saturating_add(v));
        let sessions_cpu: f32 = view
            .sessions
            .iter()
            .filter(|s| !s.archived)
            .map(|s| s.cpu_percent)
            .sum();

        let cpu_val = format_cpu_compact(rulo_cpu);
        let ram_val = format_mem_compact(rulo_rss);
        let gpu_val = format_cpu_compact(gpu_pct);
        let temp_opt = app_metrics.temp_celsius;
        let temp_val = temp_opt
            .map(|t| format!("{:.0}°", t.round()))
            .unwrap_or_default();

        let cpu_gw = atlas.get_or_rasterize(FontFace::UiTiny, NF_CPU).advance;
        let ram_gw = atlas.get_or_rasterize(FontFace::UiTiny, NF_RAM).advance;
        let gpu_gw = atlas.get_or_rasterize(FontFace::UiTiny, NF_GPU).advance;
        let temp_gw = atlas.get_or_rasterize(FontFace::UiTiny, NF_TEMP).advance;
        let cpu_vw = atlas.measure_text(FontFace::UiTiny, &cpu_val);
        let ram_vw = atlas.measure_text(FontFace::UiTiny, &ram_val);
        let gpu_vw = atlas.measure_text(FontFace::UiTiny, &gpu_val);
        let temp_vw = if temp_opt.is_some() {
            atlas.measure_text(FontFace::UiTiny, &temp_val)
        } else {
            0.0
        };

        let icon_gap = 3.0f32;
        let item_gap = 9.0f32;
        let tight_gap = 6.0f32;
        let seg_cpu_w = cpu_gw + icon_gap + cpu_vw;
        let seg_ram_w = ram_gw + icon_gap + ram_vw;
        let seg_gpu_w = gpu_gw + icon_gap + gpu_vw;
        let seg_temp_w = if temp_opt.is_some() {
            temp_gw + icon_gap + temp_vw
        } else {
            0.0
        };

        let all4_w =
            seg_cpu_w + item_gap + seg_ram_w + item_gap + seg_gpu_w + item_gap + seg_temp_w;
        let all4_tight_w =
            seg_cpu_w + tight_gap + seg_ram_w + tight_gap + seg_gpu_w + tight_gap + seg_temp_w;
        let all3_w = seg_cpu_w + item_gap + seg_ram_w + item_gap + seg_gpu_w;
        let all3_tight_w = seg_cpu_w + tight_gap + seg_ram_w + tight_gap + seg_gpu_w;
        let two_w = seg_cpu_w + item_gap + seg_ram_w;

        let (show_gpu, show_temp, gap, content_w) =
            if temp_opt.is_some() && all4_w + 12.0 <= metrics_avail_w {
                (true, true, item_gap, all4_w)
            } else if temp_opt.is_some() && all4_tight_w + 10.0 <= metrics_avail_w {
                (true, true, tight_gap, all4_tight_w)
            } else if all3_w + 12.0 <= metrics_avail_w {
                (true, false, item_gap, all3_w)
            } else if all3_tight_w + 10.0 <= metrics_avail_w {
                (true, false, tight_gap, all3_tight_w)
            } else {
                (false, false, item_gap, two_w)
            };

        let pad_x = 6.0f32;
        let pill_w = (content_w + pad_x * 2.0).min(metrics_avail_w);
        right_controls_w = base_right_controls_w + pill_w + 14.0;
        let metrics_rect = Rect::new(metrics_avail_right - pill_w, topbar_cy - 10.5, pill_w, 21.0);
        let metrics_hover = !settings_open && metrics_rect.contains(mx, my);
        if metrics_hover {
            dl.rounded_rect(
                metrics_rect,
                6.5,
                theme.overlay(0.08),
                theme.overlay(0.10),
                1.0,
                None,
            );
        }

        let val_col = if metrics_hover {
            theme.text_primary
        } else {
            theme.text_dim
        };
        let cpu_icon_col = if rulo_cpu >= 50.0 {
            theme.status_waiting
        } else if metrics_hover {
            theme.accent_orange
        } else {
            theme.text_dim
        };
        let ram_icon_col = if metrics_hover {
            theme.accent_orange
        } else {
            theme.text_dim
        };
        let gpu_icon_col = if gpu_pct >= 40.0 {
            theme.status_waiting
        } else if metrics_hover {
            theme.accent_orange
        } else {
            theme.text_dim
        };
        let temp_icon_col = match temp_opt {
            Some(t) if t >= 88.0 => theme.status_failed,
            Some(t) if t >= 72.0 => theme.status_waiting,
            _ if metrics_hover => theme.accent_orange,
            _ => theme.text_dim,
        };

        let mut cx = metrics_rect.x + pad_x;
        let items: [(char, f32, &str, f32, Rgba, bool); 4] = [
            (NF_CPU, cpu_gw, &cpu_val, cpu_vw, cpu_icon_col, true),
            (NF_RAM, ram_gw, &ram_val, ram_vw, ram_icon_col, true),
            (NF_GPU, gpu_gw, &gpu_val, gpu_vw, gpu_icon_col, show_gpu),
            (
                NF_TEMP,
                temp_gw,
                &temp_val,
                temp_vw,
                temp_icon_col,
                show_temp,
            ),
        ];
        for (icon_ch, gw, val_s, vw, icol, visible) in items {
            if !visible {
                continue;
            }
            let icon_box = Rect::new(cx, topbar_cy - 7.0, gw, 14.0);
            dl.glyph_centered_in(
                atlas,
                icon_box,
                icon_ch,
                FontFace::UiTiny,
                icol,
                Some(metrics_rect),
            );
            dl.text_vcentered(
                atlas,
                cx + gw + icon_gap,
                topbar_cy,
                val_s,
                FontFace::UiTiny,
                val_col,
                Some(metrics_rect),
            );
            cx += gw + icon_gap + vw + gap;
        }

        if metrics_hover {
            let l1 = if let Some(t) = temp_opt {
                format!(
                    "RULO   {NF_CPU} {}   {NF_RAM} {}   {NF_GPU} {}   {NF_TEMP} {:.1}°C",
                    format_cpu_detail(rulo_cpu),
                    format_mem_detail(rulo_rss),
                    format_cpu_detail(gpu_pct),
                    t,
                )
            } else {
                format!(
                    "RULO   {NF_CPU} {}   {NF_RAM} {}   {NF_GPU} {}",
                    format_cpu_detail(rulo_cpu),
                    format_mem_detail(rulo_rss),
                    format_cpu_detail(gpu_pct),
                )
            };
            let l2 = if is_es() {
                format!(
                    "GUI {} · Servicio {} · VRAM {} · Pestañas {} ({})",
                    format_mem_compact(app_metrics.gui_rss_bytes),
                    format_mem_compact(view.daemon_rss_bytes),
                    format_mem_compact(app_metrics.gpu_vram_bytes),
                    format_mem_compact(sessions_rss),
                    format_cpu_detail(sessions_cpu),
                )
            } else {
                format!(
                    "GUI {} · Daemon {} · VRAM {} · Tabs {} ({})",
                    format_mem_compact(app_metrics.gui_rss_bytes),
                    format_mem_compact(view.daemon_rss_bytes),
                    format_mem_compact(app_metrics.gpu_vram_bytes),
                    format_mem_compact(sessions_rss),
                    format_cpu_detail(sessions_cpu),
                )
            };
            let w1 = atlas.measure_text(FontFace::UiSmall, &l1);
            let w2 = atlas.measure_text(FontFace::UiTiny, &l2);
            let tw = (w1.max(w2) + 22.0).clamp(240.0, 380.0);
            let tip_x = (metrics_rect.x + metrics_rect.w * 0.5 - tw * 0.5)
                .clamp(8.0, (width - tw - 8.0).max(8.0));
            deferred_tooltip = Some((Rect::new(tip_x, TOPBAR_H + 6.0, tw, 44.0), l1, l2));
        }
        hits.push(HitRegion {
            rect: metrics_rect,
            target: HitTarget::AppMetrics,
        });
    }

    f.right_controls_w = right_controls_w;
    f.hits = hits;
    f.deferred_tooltip = deferred_tooltip;
}

/// Tabs the strip can show: the active project's.
fn strip_tab_indices(view: &WorkspaceView) -> Vec<usize> {
    view.visible_tab_indices(view.active_space_id())
}

/// Width the tab strip keeps before telemetry may use the bar: up to three readable tabs
/// with their overflow counts and the new-tab button.
fn tabs_reserve(count: usize) -> f32 {
    let tabs = count.min(3) as f32 * (TAB_MIN_W + TAB_GAP);
    let overflow = if count > 3 {
        2.0 * (TAB_OVERFLOW_W + TAB_GAP)
    } else {
        0.0
    };
    (tabs + overflow + TAB_PLUS_W).max(172.0)
}

/// Most pane avatars a split tab shows before collapsing the rest into a `+N` count.
pub(super) const TAB_AVATAR_MAX: usize = 3;

/// How many pane avatars a tab with `pane_count` panes shows, and how many more it
/// summarises as `+N`. Single-pane tabs show no stack: their agent icon says it all.
pub(super) fn pane_avatar_stack(pane_count: usize) -> (usize, usize) {
    if pane_count < 2 {
        return (0, 0);
    }
    let shown = pane_count.min(TAB_AVATAR_MAX);
    (shown, pane_count - shown)
}

/// Line counts shortened for the tab's git chip: `999`, `2.5k`, `12k`, `1.2M`. The
/// tooltip keeps the exact numbers.
pub(super) fn compact_count(n: u32) -> String {
    fn with_tenths(tenths: u32, unit: char) -> String {
        if tenths % 10 == 0 {
            format!("{}{unit}", tenths / 10)
        } else {
            format!("{}.{}{unit}", tenths / 10, tenths % 10)
        }
    }
    match n {
        0..=999 => n.to_string(),
        1_000..=9_999 => with_tenths(n / 100, 'k'),
        10_000..=999_999 => format!("{}k", n / 1_000),
        _ => with_tenths(n / 100_000, 'M'),
    }
}

/// How much of the git chip a tab can show without squeezing its title.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum GitChipFit {
    /// Branch name and diff.
    Full,
    /// Branch glyph and diff only: the branch name is the first thing to go.
    DiffOnly,
    Hidden,
}

/// Picks the widest git chip variant whose width fits in `avail`. Pass
/// `f32::INFINITY` as `diff_only_w` when there is no diff to fall back to.
pub(super) fn fit_git_chip(avail: f32, full_w: f32, diff_only_w: f32) -> GitChipFit {
    if full_w <= avail {
        GitChipFit::Full
    } else if diff_only_w <= avail {
        GitChipFit::DiffOnly
    } else {
        GitChipFit::Hidden
    }
}

/// Width of a tab's branch name: what the title leaves free (`room`), but never so little that
/// the branch cannot be told apart, nor more than its natural width.
pub(super) fn branch_name_width(room: f32, natural_w: f32) -> f32 {
    const MIN_W: f32 = 44.0;
    room.max(MIN_W).min(natural_w)
}

/// First tooltip line of a tab: what runs in it, plus the git branch and the exact diff
/// counts the tab's chip shortens.
pub(super) fn tab_tooltip_title(
    title: &str,
    git_branch: Option<&str>,
    git_added: u32,
    git_deleted: u32,
) -> String {
    let mut line = title.to_owned();
    if let Some(branch) = git_branch.filter(|b| !b.is_empty()) {
        line.push_str(&format!("  ·  {NF_GIT_BRANCH} {branch}"));
        if git_added > 0 || git_deleted > 0 {
            line.push_str(&format!("  +{git_added} -{git_deleted}"));
        }
    }
    line
}

/// Agent and status of every pane in `tab`, in layout order, for the tab's avatar stack.
fn tab_pane_badges(
    view: &WorkspaceView,
    tab: &rulo_core::ipc::TabView,
) -> Vec<(AgentKind, AgentStatus)> {
    tab.root
        .pane_ids()
        .iter()
        .map(|pid| {
            view.session(pid)
                .map(|s| (s.agent, s.status))
                .unwrap_or((AgentKind::Shell, AgentStatus::Idle))
        })
        .collect()
}

pub(super) fn draw_tabs(f: &mut Frame<'_>) {
    let view = f.inp.view;
    let chrome = f.inp.chrome;
    let config = f.inp.config;
    let notification_auth = f.inp.notification_auth;
    let theme = f.inp.theme;
    let icons = f.inp.icons;
    let width = f.inp.width;
    let settings_open = f.inp.settings_open;
    let dragging_tab = f.inp.dragging_tab;
    let dl = &mut *f.inp.dl;
    let atlas = &mut *f.inp.atlas;
    let mx = f.mx;
    let my = f.my;
    let sidebar_w = f.sidebar_w;
    let term_card_rect = f.term_card_rect;
    let topbar_cy = f.topbar_cy;
    let right_controls_w = f.right_controls_w;
    let mut hits = std::mem::take(&mut f.hits);
    let mut deferred_tooltip = std::mem::take(&mut f.deferred_tooltip);

    let anim_time_secs = f.inp.anim_time_secs;
    let reduce_motion = f.inp.reduce_motion;
    let mut needs_smooth_anim = f.needs_smooth_anim;
    let (anim, still) = (f.inp.anim_time_secs, f.inp.reduce_motion);
    let mark_of =
        |tab: &rulo_core::ipc::TabView| attention::tab_mark(view, chrome, theme, tab, anim, still);

    // 3. Top Bar — Apple Unified Toolbar with Floating Glass Pill Tabs (Safari / Xcode style)
    let tab_start_x = if cfg!(target_os = "macos") {
        term_card_rect.x.max(108.0) + 8.0
    } else {
        term_card_rect.x + 8.0
    };
    let tab_area_max_x = (width - right_controls_w).max(tab_start_x + 40.0);

    let visible_tab_indices = strip_tab_indices(view);

    let active_pos = visible_tab_indices
        .iter()
        .position(|&idx| idx == view.active_tab)
        .unwrap_or(0);
    let strip = tab_strip(
        visible_tab_indices.len(),
        active_pos,
        tab_area_max_x - tab_start_x,
    );
    let hidden_after = visible_tab_indices.len() - strip.first - strip.shown;

    // Centered floating pill slots inside the 38px unified toolbar
    let mut cur_tab_x = tab_start_x;
    let mut overflow_btns: Vec<(ChromeControl, Rect, String, usize)> = Vec::new();
    if strip.first > 0 {
        overflow_btns.push((
            ChromeControl::TabsBefore,
            Rect::new(cur_tab_x, 6.0, TAB_OVERFLOW_W, 26.0),
            format!("\u{2039}{}", strip.first),
            visible_tab_indices[strip.first - 1],
        ));
        cur_tab_x += TAB_OVERFLOW_W + TAB_GAP;
    }
    let mut tab_slots: Vec<(usize, Rect)> = Vec::with_capacity(strip.shown);
    for &idx in &visible_tab_indices[strip.first..strip.first + strip.shown] {
        tab_slots.push((idx, Rect::new(cur_tab_x, 6.0, strip.tab_w, 26.0)));
        cur_tab_x += strip.tab_w + TAB_GAP;
    }
    if hidden_after > 0 {
        overflow_btns.push((
            ChromeControl::TabsAfter,
            Rect::new(cur_tab_x, 6.0, TAB_OVERFLOW_W, 26.0),
            format!("{hidden_after}\u{203a}"),
            visible_tab_indices[strip.first + strip.shown],
        ));
        cur_tab_x += TAB_OVERFLOW_W + TAB_GAP;
    }

    let tab_accent_for =
        |agent: AgentKind, status: AgentStatus, is_active: bool, is_hover: bool| -> Rgba {
            let base = match status {
                AgentStatus::Failed | AgentStatus::RateLimited => theme.status_failed,
                AgentStatus::Blocked => theme.status_waiting,
                _ if agent.is_ai_agent() => {
                    let [r, g, b] = agent.brand_rgb();
                    theme.visible_mark(Rgba::new(r, g, b, 1.0))
                }
                _ => theme.tab_shell_accent,
            };
            if is_active {
                base.with_alpha(0.92)
            } else if is_hover {
                base.with_alpha(0.72)
            } else {
                base.with_alpha(0.42)
            }
        };

    // Pass 3a: Terminal Canvas — single pane fills edge-to-edge; multi-pane split tabs reveal
    // a recessed channel behind individual pane viewports.
    let active_is_split = view
        .active_tab()
        .is_some_and(|t| chrome.focus.is_none() && !t.zoomed && t.root.pane_ids().len() > 1);
    let term_fill = if active_is_split {
        theme.window_bg
    } else {
        theme.terminal_bg
    };
    let top_hairline = if cfg!(target_os = "macos") {
        theme.overlay(0.07)
    } else {
        theme.tab_neutral_border
    };
    dl.rect(term_card_rect, term_fill, None);
    dl.rect(
        Rect::new(term_card_rect.x, term_card_rect.y, term_card_rect.w, 1.0),
        top_hairline,
        None,
    );

    // Pass 3b: Draw INACTIVE tabs (borderless & clean at rest; soft translucent pill on hover)
    let dragged_idx = dragging_tab.map(|(i, _)| i);
    for &(idx, tab_rect) in &tab_slots {
        if idx == view.active_tab || dragged_idx == Some(idx) {
            continue;
        }
        let Some(tab) = view.tabs.get(idx) else {
            continue;
        };
        let (agent, title, status, is_zoomed, git_branch, git_added, git_deleted) =
            view.tab_display_info(tab);
        let is_hover = !settings_open && tab_rect.contains(mx, my);
        let needs_attention = matches!(
            status,
            AgentStatus::Failed | AgentStatus::RateLimited | AgentStatus::Blocked
        );
        let (bg, border_col, border_w) = if needs_attention {
            let alert = tab_accent_for(agent, status, false, is_hover);
            (
                alert.with_alpha(if is_hover { 0.18 } else { 0.11 }),
                alert.with_alpha(0.35),
                1.0,
            )
        } else if is_hover {
            (theme.overlay(0.06), Rgba::TRANSPARENT, 0.0)
        } else {
            (Rgba::TRANSPARENT, Rgba::TRANSPARENT, 0.0)
        };
        if bg.a > 0.0 || border_w > 0.0 {
            dl.rounded_rect(tab_rect, 7.5, bg, border_col, border_w, None);
        }
        // The alert of the pane in front already tints the tab; any other one is added here.
        if let Some(mark) = mark_of(tab).filter(|m| m.moving || !needs_attention) {
            needs_smooth_anim |= mark.moving;
            dl.rounded_rect(tab_rect, 7.5, mark.fill(), mark.line(), 1.0, None);
        }
        let pane_badges = tab_pane_badges(view, tab);
        let shared_git = view.focused_session().is_some_and(|active| {
            view.session(&tab.focused_pane).is_some_and(|s| {
                active.project == s.project
                    && active.git_branch == s.git_branch
                    && active.git_added == s.git_added
                    && active.git_deleted == s.git_deleted
            })
        });
        if draw_folder_tab_content(
            dl,
            atlas,
            icons,
            theme,
            tab_rect,
            false,
            agent,
            &title,
            status,
            is_zoomed,
            git_branch.as_deref().filter(|_| !shared_git),
            if shared_git { 0 } else { git_added },
            if shared_git { 0 } else { git_deleted },
            &pane_badges,
            theme.topbar_bg,
            anim_time_secs,
            reduce_motion,
            &mut None,
        ) {
            needs_smooth_anim = true;
        }
        if is_hover && dragging_tab.is_none() {
            let (tab_rss, tab_cpu) = view.tab_resource_usage(tab);
            let pane_count = tab.root.pane_ids().len();
            let l1 = tab_tooltip_title(&title, git_branch.as_deref(), git_added, git_deleted);
            let l2 = if pane_count > 1 {
                if is_es() {
                    format!(
                        "{NF_CPU} {}   {NF_RAM} {}   ·  {} paneles",
                        format_cpu_detail(tab_cpu),
                        format_mem_detail(tab_rss),
                        pane_count
                    )
                } else {
                    format!(
                        "{NF_CPU} {}   {NF_RAM} {}   ·  {} panes",
                        format_cpu_detail(tab_cpu),
                        format_mem_detail(tab_rss),
                        pane_count
                    )
                }
            } else {
                format!(
                    "{NF_CPU} {}   {NF_RAM} {}",
                    format_cpu_detail(tab_cpu),
                    format_mem_detail(tab_rss)
                )
            };
            let w1 = atlas.measure_text(FontFace::UiSmall, &l1);
            let w2 = atlas.measure_text(FontFace::UiTiny, &l2);
            let tw = (w1.max(w2) + 22.0).clamp(150.0, 340.0);
            let tip_x = (tab_rect.x + tab_rect.w * 0.5 - tw * 0.5)
                .clamp(sidebar_w + 8.0, (width - tw - 8.0).max(sidebar_w + 8.0));
            deferred_tooltip = Some((Rect::new(tip_x, TOPBAR_H + 6.0, tw, 42.0), l1, l2));
        }
        hits.push(HitRegion {
            rect: tab_rect,
            target: HitTarget::Tab(idx),
        });
    }

    // Pass 3c: Draw ACTIVE (and/or dragged) floating Apple Glass Pill tab with top specular rim
    for &(idx, base_rect) in &tab_slots {
        if idx != view.active_tab && dragged_idx != Some(idx) {
            continue;
        }
        let Some(tab) = view.tabs.get(idx) else {
            continue;
        };
        let is_being_dragged = dragged_idx == Some(idx);
        let tab_rect = if let Some((_, dx)) = dragging_tab.filter(|(i, _)| *i == idx) {
            let min_x = tab_start_x;
            let max_x = (tab_area_max_x - base_rect.w - 28.0).max(min_x);
            Rect::new(
                (base_rect.x + dx).clamp(min_x, max_x),
                base_rect.y - 0.5,
                base_rect.w,
                base_rect.h,
            )
        } else {
            base_rect
        };
        let (agent, title, status, is_zoomed, git_branch, git_added, git_deleted) =
            view.tab_display_info(tab);
        let pill_bg = if cfg!(target_os = "macos") {
            theme.overlay(if is_being_dragged { 0.15 } else { 0.11 })
        } else {
            theme.tab_hover_bg
        };
        let border_col = if is_being_dragged {
            theme.accent_orange.with_alpha(0.8)
        } else if matches!(
            status,
            AgentStatus::Failed | AgentStatus::RateLimited | AgentStatus::Blocked
        ) {
            tab_accent_for(agent, status, true, false).with_alpha(0.45)
        } else {
            theme.overlay(0.13)
        };
        dl.rounded_rect(tab_rect, 7.5, pill_bg, border_col, 1.0, None);
        if let Some(mark) = mark_of(tab).filter(|m| m.moving) {
            needs_smooth_anim = true;
            dl.rounded_rect(tab_rect, 7.5, mark.fill(), mark.line(), 1.0, None);
        }
        // Subtle 1px machined-glass top specular edge highlight (Apple Liquid Glass cue)
        dl.rect(
            Rect::new(tab_rect.x + 8.0, tab_rect.y + 0.5, tab_rect.w - 16.0, 1.0),
            Rgba::new(1.0, 1.0, 1.0, 0.16),
            Some(tab_rect),
        );
        let mut changes_rect = None;
        if draw_folder_tab_content(
            dl,
            atlas,
            icons,
            theme,
            tab_rect,
            true,
            agent,
            &title,
            status,
            is_zoomed,
            git_branch.as_deref(),
            git_added,
            git_deleted,
            &tab_pane_badges(view, tab),
            theme.tab_hover_bg,
            anim_time_secs,
            reduce_motion,
            &mut changes_rect,
        ) {
            needs_smooth_anim = true;
        }
        let changes_rect = changes_rect.filter(|_| dragging_tab.is_none());
        let over_changes = !settings_open && changes_rect.is_some_and(|r| r.contains(mx, my));
        if let Some(rect) = changes_rect.filter(|_| over_changes) {
            dl.rounded_rect(rect, 5.0, theme.overlay(0.12), Rgba::TRANSPARENT, 0.0, None);
        }
        if !settings_open && dragging_tab.is_none() && base_rect.contains(mx, my) {
            let (tab_rss, tab_cpu) = view.tab_resource_usage(tab);
            let pane_count = tab.root.pane_ids().len();
            let l1 = tab_tooltip_title(&title, git_branch.as_deref(), git_added, git_deleted);
            let l2 = if pane_count > 1 {
                if is_es() {
                    format!(
                        "{NF_CPU} {}   {NF_RAM} {}   ·  {} paneles",
                        format_cpu_detail(tab_cpu),
                        format_mem_detail(tab_rss),
                        pane_count
                    )
                } else {
                    format!(
                        "{NF_CPU} {}   {NF_RAM} {}   ·  {} panes",
                        format_cpu_detail(tab_cpu),
                        format_mem_detail(tab_rss),
                        pane_count
                    )
                }
            } else {
                format!(
                    "{NF_CPU} {}   {NF_RAM} {}",
                    format_cpu_detail(tab_cpu),
                    format_mem_detail(tab_rss)
                )
            };
            let w1 = atlas.measure_text(FontFace::UiSmall, &l1);
            let w2 = atlas.measure_text(FontFace::UiTiny, &l2);
            let tw = (w1.max(w2) + 22.0).clamp(150.0, 340.0);
            let tip_x = (base_rect.x + base_rect.w * 0.5 - tw * 0.5)
                .clamp(sidebar_w + 8.0, (width - tw - 8.0).max(sidebar_w + 8.0));
            deferred_tooltip = Some((Rect::new(tip_x, TOPBAR_H + 6.0, tw, 42.0), l1, l2));
        }
        hits.push(HitRegion {
            rect: base_rect,
            target: HitTarget::Tab(idx),
        });
        if let Some(rect) = changes_rect {
            hits.push(HitRegion {
                rect,
                target: HitTarget::TabChanges(idx),
            });
        }
    }

    // Counts of the tabs that do not fit; clicking one activates the nearest hidden tab.
    for (control, rect, label, target) in overflow_btns {
        let focused = chrome.control_focus == Some(control);
        let hover = focused || !settings_open && rect.contains(mx, my);
        let hidden = if control == ChromeControl::TabsBefore {
            &visible_tab_indices[..strip.first]
        } else {
            &visible_tab_indices[strip.first + strip.shown..]
        };
        let mark = hidden
            .iter()
            .filter_map(|&i| view.tabs.get(i))
            .filter_map(mark_of)
            .reduce(attention::Mark::stronger);
        if let Some(mark) = mark {
            needs_smooth_anim |= mark.moving;
            let pill = Rect::new(rect.x + 1.0, rect.y + 1.0, rect.w - 2.0, rect.h - 2.0);
            dl.rounded_rect(pill, 6.0, mark.fill(), mark.line(), 1.0, None);
        }
        if hover {
            let (line, line_w) = if focused {
                (Rgba::TRANSPARENT, 0.0)
            } else {
                (theme.control_active_border, 1.0)
            };
            dl.rounded_rect(rect, 6.5, theme.overlay(0.09), line, line_w, None);
            if focused {
                surface::focus_outline(dl, theme, rect, theme.topbar_bg);
            }
            // The control the keyboard is on keeps the only label.
            if (focused || chrome.control_focus.is_none())
                && let Some(tab) = view.tabs.get(target)
            {
                let (_, name, ..) = view.tab_display_info(tab);
                let n = if control == ChromeControl::TabsBefore {
                    strip.first
                } else {
                    hidden_after
                };
                let hint = if focused {
                    tr("Enter to switch", "Enter para cambiar")
                } else {
                    tr("Switch tab", "Cambiar de pestaña")
                };
                let sub = if is_es() {
                    if n == 1 {
                        format!("1 oculta · {hint}")
                    } else {
                        format!("{n} ocultas · {hint}")
                    }
                } else {
                    format!("{n} hidden · {hint}")
                };
                let tw = (atlas
                    .measure_text(FontFace::UiSmall, &name)
                    .max(atlas.measure_text(FontFace::UiTiny, &sub))
                    + 22.0)
                    .clamp(232.0, 320.0);
                deferred_tooltip = Some((
                    Rect::new(
                        rect.x.min((width - tw - 8.0).max(8.0)),
                        TOPBAR_H + 6.0,
                        tw,
                        44.0,
                    ),
                    name,
                    sub,
                ));
            }
        }
        dl.text_centered_in(
            atlas,
            rect,
            &label,
            FontFace::UiSmall,
            if hover {
                theme.text_primary
            } else {
                theme.text_muted
            },
            None,
        );
        hits.push(HitRegion {
            rect,
            target: HitTarget::Tab(target),
        });
        f.controls.push((control, HitTarget::Tab(target)));
    }

    // '+' New Tab Button (dead-center optical glyph!)
    let plus_rect = Rect::new(cur_tab_x, topbar_cy - 12.0, TAB_PLUS_W, 24.0);
    {
        if !settings_open && plus_rect.contains(mx, my) {
            dl.rounded_rect(
                plus_rect,
                6.5,
                theme.overlay(0.09),
                Rgba::TRANSPARENT,
                0.0,
                None,
            );
        }
        dl.glyph_centered_in(
            atlas,
            plus_rect,
            '+',
            FontFace::UiMedium,
            theme.text_secondary,
            None,
        );
        hits.push(HitRegion {
            rect: plus_rect,
            target: HitTarget::NewTabBtn,
        });
    }

    let restore_w = restore_width(chrome);
    if restore_w > 0.0 {
        let rect = Rect::new(width - 100.0 - restore_w, 7.0, restore_w - 6.0, 24.0);
        let hover = !settings_open && rect.contains(mx, my);
        let border = theme.control_active_border;
        dl.rounded_rect(rect, 6.0, theme.pill_active_bg, border, 1.0, None);
        dl.text_centered_in(
            atlas,
            rect,
            tr("Restore", "Restaurar"),
            FontFace::UiSmall,
            theme.text_primary,
            Some(rect),
        );
        if hover {
            let line = tr(
                "Leave Focus and show every pane",
                "Salir de Enfoque y mostrar todos los paneles",
            )
            .to_string();
            let (w, h) = tooltip_size(atlas, &line, "");
            let x = (rect.x + (rect.w - w) * 0.5).min(width - w - 8.0).max(8.0);
            deferred_tooltip = Some((Rect::new(x, TOPBAR_H + 6.0, w, h), line, String::new()));
        }
        hits.push(HitRegion {
            rect,
            target: HitTarget::ToggleFocus,
        });
    }

    // Right Topbar SVG Controls
    let split_v_rect = Rect::new(width - 94.0, topbar_cy - 12.0, 26.0, 24.0);
    let split_h_rect = Rect::new(width - 64.0, topbar_cy - 12.0, 26.0, 24.0);
    let bell_rect = Rect::new(width - 34.0, topbar_cy - 12.0, 26.0, 24.0);

    for (rect, icon_id, target, alpha) in [
        (
            split_v_rect,
            IconId::SplitVert,
            HitTarget::SplitVertBtn,
            0.85f32,
        ),
        (
            split_h_rect,
            IconId::SplitHoriz,
            HitTarget::SplitHorizBtn,
            0.85f32,
        ),
        (
            bell_rect,
            IconId::Bell,
            HitTarget::NotifyToggleBtn,
            if config.notifications_enabled {
                1.0
            } else {
                0.4
            },
        ),
    ] {
        let hover = !settings_open && rect.contains(mx, my);
        if hover {
            dl.rounded_rect(rect, 6.5, theme.overlay(0.09), Rgba::TRANSPARENT, 0.0, None);
        }
        let icon_x = rect.x + rect.w * 0.5;
        let icon_alpha = if hover { 1.0 } else { alpha * 0.85 };
        if icon_id == IconId::Bell {
            let tint = if config.notifications_enabled {
                theme.accent_orange
            } else {
                theme.text_secondary
            };
            let tint = tint.with_alpha(icon_alpha);
            dl.icon_tinted(icons, icon_x, topbar_cy, 14.5, icon_id, tint, None);
        } else {
            dl.icon_centered(icons, icon_x, topbar_cy, 14.5, icon_id, icon_alpha, None);
        }
        if matches!(target, HitTarget::NotifyToggleBtn)
            && config.notifications_enabled
            && notification_auth.needs_system_settings()
        {
            let dx = rect.x + rect.w - 5.5;
            let dy = rect.y + 5.5;
            dl.circle(dx, dy, 4.0, theme.topbar_bg, None);
            dl.circle(dx, dy, 2.7, theme.status_waiting, None);
            if hover {
                let l1 = match notification_auth {
                    rulo_notify::NotificationAuthStatus::BannersDisabled => tr(
                        "macOS banner style is set to None",
                        "El estilo de avisos de macOS está en Ninguno",
                    ),
                    _ => tr(
                        "macOS is blocking RULO notifications",
                        "macOS está bloqueando las notificaciones de RULO",
                    ),
                };
                let l2 = tr(
                    "Open Settings → Notifications to allow banners",
                    "Abre Configuración → Notificaciones para permitir avisos",
                );
                let tw = atlas
                    .measure_text(FontFace::UiSmall, l1)
                    .max(atlas.measure_text(FontFace::UiTiny, l2))
                    + 22.0;
                let tx = (rect.x + rect.w - tw).max(8.0);
                deferred_tooltip = Some((
                    Rect::new(tx, TOPBAR_H + 6.0, tw, 44.0),
                    l1.to_string(),
                    l2.to_string(),
                ));
            }
        }
        hits.push(HitRegion { rect, target });
    }

    f.active_space_id = view.active_space_id();
    f.hits = hits;
    f.deferred_tooltip = deferred_tooltip;
    f.tab_slots = tab_slots;
    f.needs_smooth_anim = needs_smooth_anim;
}

const TAB_GAP: f32 = 4.0;
const TAB_PLUS_W: f32 = 24.0;
const TAB_OVERFLOW_W: f32 = 28.0;
const TAB_MIN_W: f32 = 112.0;
const TAB_MAX_W: f32 = 268.0;

/// Which tabs the top bar shows, and how wide each one is.
#[derive(Debug, PartialEq)]
struct TabStrip {
    first: usize,
    shown: usize,
    tab_w: f32,
}

/// Fits `count` tabs plus the new-tab button into `avail` points. Tabs shrink down to
/// `TAB_MIN_W`; past that only a run containing the active tab is shown, leaving room for the
/// overflow counts at both ends.
fn tab_strip(count: usize, active: usize, avail: f32) -> TabStrip {
    let room = avail - TAB_PLUS_W;
    let width_for = |n: usize, room: f32| room / n.max(1) as f32 - TAB_GAP;
    // Keep up to three direct destinations ahead of overflow. Narrow tabs
    // already suppress secondary Git metadata and truncate their title.
    let min_w = if count <= 3 { 94.0 } else { TAB_MIN_W };
    if count == 0 || width_for(count, room) >= min_w {
        return TabStrip {
            first: 0,
            shown: count,
            tab_w: width_for(count, room).min(TAB_MAX_W),
        };
    }
    let room = room - 2.0 * (TAB_OVERFLOW_W + TAB_GAP);
    let shown = ((room / (TAB_MIN_W + TAB_GAP)) as usize).clamp(1, count);
    TabStrip {
        first: (active + 1).saturating_sub(shown).min(count - shown),
        shown,
        tab_w: width_for(shown, room).clamp(40.0, TAB_MAX_W),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_branch_name_takes_only_what_the_title_leaves() {
        assert_eq!(branch_name_width(200.0, 130.0), 130.0);
        assert_eq!(branch_name_width(90.0, 130.0), 90.0);
        assert_eq!(branch_name_width(-20.0, 130.0), 44.0);
        assert_eq!(branch_name_width(-20.0, 26.0), 26.0);
    }

    /// Right edge of the new-tab button, with an overflow count at each end that needs one.
    fn strip_end(s: &TabStrip, count: usize) -> f32 {
        let ends = usize::from(s.first > 0) + usize::from(s.first + s.shown < count);
        s.shown as f32 * (s.tab_w + TAB_GAP) + ends as f32 * (TAB_OVERFLOW_W + TAB_GAP) + TAB_PLUS_W
    }

    #[test]
    fn tab_strip_always_leaves_room_for_the_new_tab_button_and_shows_the_active_tab() {
        for avail in [180.0, 240.0, 456.0, 700.0, 1500.0] {
            for count in 1..=14 {
                for active in 0..count {
                    let s = tab_strip(count, active, avail);
                    let at = format!("{count} tabs, active {active}, {avail} pt: {s:?}");
                    assert!(strip_end(&s, count) <= avail + 0.01, "{at}");
                    assert!((s.first..s.first + s.shown).contains(&active), "{at}");
                    assert!(s.first + s.shown <= count, "{at}");
                }
            }
        }
    }

    #[test]
    fn tabs_that_fit_are_all_shown_and_never_wider_than_the_maximum() {
        let s = tab_strip(2, 0, 1500.0);
        assert_eq!((s.first, s.shown, s.tab_w), (0, 2, TAB_MAX_W));
        assert_eq!(tab_strip(3, 2, 456.0).shown, 3);
    }

    #[test]
    fn an_empty_space_has_no_tabs() {
        assert_eq!(tab_strip(0, 0, 400.0).shown, 0);
        assert_eq!(tab_strip(0, 0, 40.0).shown, 0);
    }

    #[test]
    fn avatar_stack_shows_every_pane_up_to_the_cap() {
        assert_eq!(pane_avatar_stack(2), (2, 0));
        assert_eq!(pane_avatar_stack(TAB_AVATAR_MAX), (TAB_AVATAR_MAX, 0));
    }

    #[test]
    fn avatar_stack_collapses_extra_panes_into_an_overflow_count() {
        assert_eq!(pane_avatar_stack(TAB_AVATAR_MAX + 2), (TAB_AVATAR_MAX, 2));
    }

    #[test]
    fn tab_tooltip_carries_exact_branch_and_diff() {
        assert_eq!(
            tab_tooltip_title("Fix bug", Some("main"), 3, 1),
            format!("Fix bug  ·  {NF_GIT_BRANCH} main  +3 -1")
        );
    }

    #[test]
    fn tab_tooltip_omits_empty_diff_and_missing_branch() {
        assert_eq!(
            tab_tooltip_title("Zsh", Some("main"), 0, 0),
            format!("Zsh  ·  {NF_GIT_BRANCH} main")
        );
        assert_eq!(tab_tooltip_title("Zsh", None, 0, 0), "Zsh");
        assert_eq!(tab_tooltip_title("Chat", Some(""), 2, 0), "Chat");
    }

    #[test]
    fn compact_count_keeps_small_numbers_exact() {
        assert_eq!(compact_count(0), "0");
        assert_eq!(compact_count(999), "999");
    }

    #[test]
    fn compact_count_shortens_thousands_and_millions() {
        assert_eq!(compact_count(1_000), "1k");
        assert_eq!(compact_count(2_543), "2.5k");
        assert_eq!(compact_count(12_400), "12k");
        assert_eq!(compact_count(1_250_000), "1.2M");
    }

    #[test]
    fn git_chip_shows_branch_and_diff_when_both_fit() {
        assert_eq!(fit_git_chip(200.0, 120.0, 60.0), GitChipFit::Full);
        assert_eq!(fit_git_chip(120.0, 120.0, 60.0), GitChipFit::Full);
    }

    #[test]
    fn git_chip_drops_branch_name_before_the_diff_when_tight() {
        assert_eq!(fit_git_chip(80.0, 120.0, 60.0), GitChipFit::DiffOnly);
    }

    #[test]
    fn git_chip_hides_when_even_the_diff_does_not_fit() {
        assert_eq!(fit_git_chip(40.0, 120.0, 60.0), GitChipFit::Hidden);
    }

    #[test]
    fn avatar_stack_is_hidden_for_single_pane_tabs() {
        assert_eq!(pane_avatar_stack(1), (0, 0));
        assert_eq!(pane_avatar_stack(0), (0, 0));
    }

    #[test]
    fn compact_rail_seam_stays_below_macos_traffic_lights() {
        assert_eq!(sidebar_seam_top(true, SIDEBAR_COMPACT_W), TOPBAR_H);
        assert_eq!(sidebar_seam_top(true, 260.0), 0.0);
        assert_eq!(sidebar_seam_top(false, SIDEBAR_COMPACT_W), 0.0);
    }
}
