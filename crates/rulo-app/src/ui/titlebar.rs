use super::*;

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

    // 1. Base Surfaces — Left Sidebar + Right Outer Chrome Canvas + Rounded Terminal Container
    dl.rect(Rect::new(0.0, 0.0, width, height), theme.topbar_bg, None);
    dl.rect(
        Rect::new(0.0, TOPBAR_H, sidebar_w, (height - TOPBAR_H).max(0.0)),
        theme.sidebar_bg,
        None,
    );

    // Full-bleed terminal canvas flush against the sidebar seam and window edges:
    // eliminates dead outer gutters while keeping a crisp 1px top seam fused into the active tab.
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

    // 1px Hairline Chrome Dividers (sidebar header hairline + draggable right seam)
    dl.rect(
        Rect::new(0.0, TOPBAR_H - 1.0, sidebar_w, 1.0),
        theme.border,
        None,
    );
    let sidebar_border_grab = Rect::new(sidebar_w - 4.0, 0.0, 8.0, height);
    let sidebar_border_active =
        chrome.sidebar_dragging || (!settings_open && sidebar_border_grab.contains(mx, my));
    dl.rect(
        Rect::new(
            sidebar_w - if sidebar_border_active { 1.5 } else { 1.0 },
            0.0,
            if sidebar_border_active { 2.0 } else { 1.0 },
            height,
        ),
        if sidebar_border_active {
            theme.accent_orange.with_alpha(0.75)
        } else {
            theme.border
        },
        None,
    );

    // 2. Top Bar — Drag region & Sidebar Toggle (centered in compact rail when minimized!)
    let topbar_cy = (TOPBAR_H - 1.0) * 0.5;
    hits.push(HitRegion {
        rect: Rect::new(0.0, 0.0, width, TOPBAR_H),
        target: HitTarget::TitlebarDrag,
    });

    let toggle_x = if chrome.sidebar_expanded {
        10.0
    } else {
        ((sidebar_w - 1.0 - 26.0) * 0.5).round()
    };
    let toggle_rect = Rect::new(toggle_x, topbar_cy - 12.0, 26.0, 24.0);
    if !settings_open && toggle_rect.contains(mx, my) {
        dl.rounded_rect(
            toggle_rect,
            6.0,
            theme.pill_hover_bg,
            Rgba::TRANSPARENT,
            0.0,
            None,
        );
    }
    dl.icon_centered(
        icons,
        toggle_rect.x + toggle_rect.w * 0.5,
        topbar_cy,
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

    f.term_card_rect = term_card_rect;
    f.main_rect = main_rect;
    f.topbar_cy = topbar_cy;
    f.toggle_rect = toggle_rect;
    f.sidebar_border_grab = sidebar_border_grab;
    f.hits = hits;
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

    // Live RULO overall resource telemetry (CPU, RAM, GPU):
    // - When sidebar is expanded: sits in the top-left sidebar titlebar.
    // - When sidebar is minimized: moves seamlessly into the topbar just left of the right-side controls
    //   so the overall KPIs remain visible at all times without crowding the 48px compact rail.
    let base_right_controls_w = 104.0f32;
    let mut right_controls_w = base_right_controls_w;
    let (metrics_avail_right, metrics_avail_w) = if chrome.sidebar_expanded {
        let avail_left = toggle_rect.x + toggle_rect.w + 6.0;
        let avail_right = sidebar_w - 8.0;
        (avail_right, (avail_right - avail_left).max(0.0))
    } else {
        let avail_right = width - base_right_controls_w - 6.0;
        let min_tabs_reserve = term_card_rect.x + 12.0 + 140.0;
        (avail_right, (avail_right - min_tabs_reserve).max(0.0))
    };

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
        if !chrome.sidebar_expanded {
            right_controls_w = base_right_controls_w + pill_w + 12.0;
        }
        let metrics_rect = Rect::new(metrics_avail_right - pill_w, topbar_cy - 10.5, pill_w, 21.0);
        let metrics_hover = !settings_open && metrics_rect.contains(mx, my);
        if metrics_hover {
            dl.rounded_rect(
                metrics_rect,
                5.5,
                theme.pill_hover_bg,
                theme.border,
                1.0,
                None,
            );
        }

        let val_col = if metrics_hover {
            theme.text_primary
        } else {
            theme.text_secondary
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
            let l2 = format!(
                "GUI {} · Daemon {} · VRAM {} · Tabs {} ({})",
                format_mem_compact(app_metrics.gui_rss_bytes),
                format_mem_compact(view.daemon_rss_bytes),
                format_mem_compact(app_metrics.gpu_vram_bytes),
                format_mem_compact(sessions_rss),
                format_cpu_detail(sessions_cpu),
            );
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

/// First tooltip line of a tab: what runs in it, plus the git branch and the exact diff
/// counts the tab's chip shortens.
pub(super) fn tab_tooltip_title(
    agent: AgentKind,
    title: &str,
    git_branch: Option<&str>,
    git_added: u32,
    git_deleted: u32,
) -> String {
    let mut line = if agent.is_ai_agent() {
        format!("{}  ·  {title}", agent.display_name())
    } else {
        format!("{title}  ·  Shell")
    };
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
    let reduce_motion = orbital::system_reduce_motion();
    let mut needs_smooth_anim = f.needs_smooth_anim;

    // 3. Top Bar — Folder-Style Horizontal Tabs (NO 'x' button; keyboard-first Cmd+W)
    //    Z-order: inactive tabs behind -> full-bleed terminal canvas -> active tab fused on top!
    let tab_start_x = term_card_rect.x + 8.0;
    let tab_area_max_x = (width - right_controls_w).max(tab_start_x + 40.0);

    let active_space_id = view.active_space_id();
    let tab_space_filter = if chrome.show_all_tabs {
        None
    } else {
        active_space_id
    };
    let visible_tab_indices = view.visible_tab_indices(tab_space_filter);

    let tab_count = visible_tab_indices.len().max(1);
    let avail_for_tabs = (tab_area_max_x - tab_start_x - 32.0).max(80.0);
    let tab_w = (avail_for_tabs / tab_count as f32).clamp(132.0, 268.0);

    // Precompute tab layout slots so we can draw inactive -> terminal card -> active cleanly
    let mut tab_slots: Vec<(usize, Rect)> = Vec::with_capacity(visible_tab_indices.len());
    let mut cur_tab_x = tab_start_x;
    for idx in visible_tab_indices {
        if cur_tab_x + 70.0 > tab_area_max_x {
            break;
        }
        let w = tab_w.min(tab_area_max_x - cur_tab_x - 30.0).max(70.0);
        let tab_top = 7.0;
        let is_active = idx == view.active_tab;
        let tab_h = if is_active {
            TOPBAR_H - tab_top + 1.5
        } else {
            TOPBAR_H - tab_top
        };
        tab_slots.push((idx, Rect::new(cur_tab_x, tab_top, w, tab_h)));
        cur_tab_x += w + 4.0;
    }

    let tab_accent_for =
        |agent: AgentKind, status: AgentStatus, is_active: bool, is_hover: bool| -> Rgba {
            let base = match status {
                AgentStatus::Failed | AgentStatus::RateLimited => theme.status_failed,
                AgentStatus::Blocked => theme.status_waiting,
                _ if agent.is_ai_agent() => {
                    let [r, g, b] = agent.brand_rgb();
                    Rgba::new(r, g, b, 1.0)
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

    // Pass 3a: Draw INACTIVE folder tabs tucked behind the rounded terminal container border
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
        // Inactive tabs stay quiet: a neutral hairline, unless the agent needs attention.
        let border_col = if matches!(
            status,
            AgentStatus::Failed | AgentStatus::RateLimited | AgentStatus::Blocked
        ) {
            tab_accent_for(agent, status, false, is_hover)
        } else {
            theme
                .tab_neutral_border
                .with_alpha(if is_hover { 0.75 } else { 0.4 })
        };
        let bg = if is_hover {
            theme.tab_hover_bg
        } else {
            theme.tab_idle_bg
        };
        dl.folder_tab(tab_rect, 8.5, bg, border_col, 1.15, true, None);
        let pane_badges = tab_pane_badges(view, tab);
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
            git_branch.as_deref(),
            git_added,
            git_deleted,
            &pane_badges,
            bg,
            anim_time_secs,
            reduce_motion,
        ) {
            needs_smooth_anim = true;
        }
        if is_hover && dragging_tab.is_none() {
            let (tab_rss, tab_cpu) = view.tab_resource_usage(tab);
            let pane_count = tab.root.pane_ids().len();
            let l1 =
                tab_tooltip_title(agent, &title, git_branch.as_deref(), git_added, git_deleted);
            let l2 = if pane_count > 1 {
                format!(
                    "{NF_CPU} {}   {NF_RAM} {}   ·  {} panes",
                    format_cpu_detail(tab_cpu),
                    format_mem_detail(tab_rss),
                    pane_count
                )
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

    // Pass 3b: Full-bleed Terminal Surface + 1px top hairline seam (fused seamlessly into the active tab)
    let active_tab_border_col = view
        .tabs
        .get(view.active_tab)
        .map(|tab| {
            let (agent, _, status, _, _, _, _) = view.tab_display_info(tab);
            if matches!(
                status,
                AgentStatus::Failed | AgentStatus::RateLimited | AgentStatus::Blocked
            ) {
                tab_accent_for(agent, status, true, false).with_alpha(0.45)
            } else {
                theme.tab_neutral_border
            }
        })
        .unwrap_or_else(|| theme.tab_neutral_border);
    dl.rect(term_card_rect, theme.terminal_bg, None);
    dl.rect(
        Rect::new(term_card_rect.x, term_card_rect.y, term_card_rect.w, 1.0),
        active_tab_border_col,
        None,
    );

    // Pass 3c: Draw ACTIVE (and/or dragged) folder tab on top, seamlessly fused into the terminal container!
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
                base_rect.y - 1.0,
                base_rect.w,
                base_rect.h + 1.0,
            )
        } else {
            base_rect
        };
        let (agent, title, status, is_zoomed, git_branch, git_added, git_deleted) =
            view.tab_display_info(tab);
        let accent = tab_accent_for(agent, status, true, false);
        let border_col = if is_being_dragged {
            theme.accent_orange
        } else {
            theme.tab_neutral_border
        };
        dl.folder_tab(
            tab_rect,
            8.5,
            theme.terminal_bg,
            border_col,
            if is_being_dragged { 1.6 } else { 1.35 },
            true,
            None,
        );
        // Active marker: an agent-coloured bar along the top edge of the fused tab.
        dl.rounded_rect(
            Rect::new(tab_rect.x + 7.0, tab_rect.y + 0.5, tab_rect.w - 14.0, 2.5),
            1.25,
            accent,
            accent,
            0.0,
            Some(tab_rect),
        );
        if draw_folder_tab_content(
            dl,
            atlas,
            icons,
            theme,
            Rect::new(tab_rect.x, tab_rect.y, tab_rect.w, tab_rect.h - 1.5),
            true,
            agent,
            &title,
            status,
            is_zoomed,
            git_branch.as_deref(),
            git_added,
            git_deleted,
            &tab_pane_badges(view, tab),
            theme.terminal_bg,
            anim_time_secs,
            reduce_motion,
        ) {
            needs_smooth_anim = true;
        }
        if !settings_open && dragging_tab.is_none() && base_rect.contains(mx, my) {
            let (tab_rss, tab_cpu) = view.tab_resource_usage(tab);
            let pane_count = tab.root.pane_ids().len();
            let l1 =
                tab_tooltip_title(agent, &title, git_branch.as_deref(), git_added, git_deleted);
            let l2 = if pane_count > 1 {
                format!(
                    "{NF_CPU} {}   {NF_RAM} {}   ·  {} panes",
                    format_cpu_detail(tab_cpu),
                    format_mem_detail(tab_rss),
                    pane_count
                )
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
    }

    // '+' New Tab Button (dead-center optical glyph!)
    let plus_rect = Rect::new(cur_tab_x + 2.0, topbar_cy - 12.0, 24.0, 24.0);
    if plus_rect.x + plus_rect.w < width - right_controls_w {
        if !settings_open && plus_rect.contains(mx, my) {
            dl.rounded_rect(
                plus_rect,
                6.0,
                theme.pill_hover_bg,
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
            HitTarget::NotifyTestBtn,
            if config.notifications_enabled {
                1.0
            } else {
                0.4
            },
        ),
    ] {
        let hover = !settings_open && rect.contains(mx, my);
        if hover {
            dl.rounded_rect(rect, 6.0, theme.pill_hover_bg, Rgba::TRANSPARENT, 0.0, None);
        }
        dl.icon_centered(
            icons,
            rect.x + rect.w * 0.5,
            topbar_cy,
            15.0,
            icon_id,
            if hover { 1.0 } else { alpha },
            None,
        );
        hits.push(HitRegion { rect, target });
    }

    f.active_space_id = active_space_id;
    f.hits = hits;
    f.deferred_tooltip = deferred_tooltip;
    f.tab_slots = tab_slots;
    f.needs_smooth_anim = needs_smooth_anim;
}

#[cfg(test)]
mod tests {
    use super::*;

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
            tab_tooltip_title(AgentKind::Claude, "Fix bug", Some("main"), 3, 1),
            format!("Claude Code  ·  Fix bug  ·  {NF_GIT_BRANCH} main  +3 -1")
        );
    }

    #[test]
    fn tab_tooltip_omits_empty_diff_and_missing_branch() {
        assert_eq!(
            tab_tooltip_title(AgentKind::Shell, "Zsh", Some("main"), 0, 0),
            format!("Zsh  ·  Shell  ·  {NF_GIT_BRANCH} main")
        );
        assert_eq!(
            tab_tooltip_title(AgentKind::Shell, "Zsh", None, 0, 0),
            "Zsh  ·  Shell"
        );
        assert_eq!(
            tab_tooltip_title(AgentKind::OpenCode, "Chat", Some(""), 2, 0),
            "OpenCode  ·  Chat"
        );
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
}
