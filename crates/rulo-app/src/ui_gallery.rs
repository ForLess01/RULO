//! Offscreen UI gallery: renders `build_ui_frame` with fixture data through the real Metal
//! pipelines into PNG files, so visual changes can be reviewed without launching the app.
//!
//! `RULO_GALLERY_DIR=/some/dir cargo test -p rulo-app ui_gallery -- --ignored`

use crate::app::config::theme_from_config;
use crate::glyphs::GlyphAtlas;
use crate::icons::IconAtlas;
use crate::orbital::ArcAnimator;
use crate::renderer::{DrawList, offscreen::OffscreenRenderer};
use crate::ui::{
    AppResourceMetrics, PaneCellCache, RemoteUiState, SettingsTab, UiChromeState, UiFrameInput,
    UiFrameOutput, build_ui_frame,
};
use crate::warp_blocks::WarpBlockStore;
use crate::warp_prompt::WarpPromptStore;
use rulo_agents::quota::QuotaWindow;
use rulo_agents::{AgentKind, AgentStatus};
use rulo_core::config::TerminalInputMode;
use rulo_core::ipc::{
    CELL_COLOR_DEFAULT_BG, CELL_COLOR_DEFAULT_FG, QuotaView, TabView, pack_ansi_color,
};
use rulo_core::workspace::{SplitDirection, SplitNode};
use rulo_core::{AppConfig, CompactCell, CompactPaneSnapshot, Rect, SessionView, WorkspaceView};

const SCALE: f32 = 2.0;

struct Scene {
    view: WorkspaceView,
    chrome: UiChromeState,
    config: AppConfig,
    size: (f32, f32),
    mouse: (f32, f32),
    settings: Option<SettingsTab>,
    scroll: f32,
    toast: Option<&'static str>,
}

fn snapshot(lines: &[(&str, u32)], cols: usize, rows: usize) -> CompactPaneSnapshot {
    let blank = CompactCell(' ', CELL_COLOR_DEFAULT_FG, CELL_COLOR_DEFAULT_BG, 0);
    let mut cells = vec![blank; cols * rows];
    for (r, (line, fg)) in lines.iter().take(rows).enumerate() {
        for (c, ch) in line.chars().take(cols).enumerate() {
            cells[r * cols + c] = CompactCell(ch, *fg, CELL_COLOR_DEFAULT_BG, 0);
        }
    }
    CompactPaneSnapshot {
        cols,
        rows,
        cells,
        cursor_col: 2,
        cursor_row: lines.len().min(rows).saturating_sub(1),
        cursor_visible: true,
        cursor_shape: Default::default(),
        display_offset: 0,
        title: String::new(),
        term_mode: alacritty_terminal::term::TermMode::default().bits(),
        semantic_colors: true,
        hyperlinks: Vec::new(),
        blocks: Vec::new(),
    }
}

fn agent_screen() -> CompactPaneSnapshot {
    let fg = CELL_COLOR_DEFAULT_FG;
    snapshot(
        &[
            ("> Refactor the session store and run the tests", fg),
            ("", fg),
            ("● I'll start with the store module.", fg),
            ("", fg),
            ("● Read(src/session/store.rs)", pack_ansi_color(2)),
            ("  ⎿  Read 214 lines", pack_ansi_color(8)),
            ("", fg),
            ("● Bash(cargo test -p session)", pack_ansi_color(2)),
            ("  ⎿  running 42 tests", pack_ansi_color(8)),
            (
                "     test result: ok. 42 passed; 0 failed",
                pack_ansi_color(8),
            ),
            ("", fg),
            (
                "✻ Refactoring… (1m 12s · esc to interrupt)",
                pack_ansi_color(3),
            ),
            ("", fg),
            ("> ", fg),
        ],
        120,
        50,
    )
}

fn shell_screen() -> CompactPaneSnapshot {
    let fg = CELL_COLOR_DEFAULT_FG;
    snapshot(
        &[
            ("~/dev/storefront main", pack_ansi_color(4)),
            ("❯ git status --short", fg),
            (" M src/cart/total.ts", pack_ansi_color(1)),
            ("?? src/cart/total.test.ts", pack_ansi_color(1)),
            ("", fg),
            ("~/dev/storefront main", pack_ansi_color(4)),
            ("❯ ", fg),
        ],
        120,
        50,
    )
}

#[allow(clippy::too_many_arguments)]
fn session(
    id: usize,
    title: &str,
    project: &str,
    agent: AgentKind,
    status: AgentStatus,
    detail: &str,
    elapsed: f64,
    git: (&str, u32, u32),
) -> SessionView {
    SessionView {
        pane_id: format!("p{id}"),
        tab_id: format!("t{id}"),
        title: title.into(),
        project: project.into(),
        cwd: format!("/tmp/{project}").into(),
        agent,
        status,
        status_detail: detail.into(),
        elapsed_secs: elapsed,
        archived: false,
        git_branch: Some(git.0.into()),
        git_added: git.1,
        git_deleted: git.2,
        rss_bytes: 180 * 1024 * 1024 * id as u64,
        cpu_percent: 3.5 * id as f32,
        background_tasks: 0,
        background_detail: String::new(),
    }
}

fn workspace(split: bool) -> WorkspaceView {
    use AgentKind::*;
    use AgentStatus::*;
    let api = ("feat/session-store", 412, 96);
    let web = ("main", 18, 3);
    let sessions = vec![
        session(
            1,
            "Refactor session store",
            "gateway-api",
            Claude,
            Working,
            "Running cargo test",
            27.0,
            api,
        ),
        session(
            2,
            "Review retry policy",
            "gateway-api",
            Codex,
            Blocked,
            "Waiting for approval",
            190.0,
            api,
        ),
        session(3, "gateway-api", "gateway-api", Shell, Idle, "", 900.0, api),
        session(
            4,
            "Checkout total rounding bug in multi-currency carts",
            "storefront",
            OpenCode,
            Done,
            "Done",
            1260.0,
            web,
        ),
        session(
            5,
            "Migrate icons to SVG sprites",
            "storefront",
            Agy,
            Failed,
            "Tests failed",
            4000.0,
            web,
        ),
        session(6, "storefront", "storefront", Shell, Idle, "", 8000.0, web),
    ];
    let mut tabs: Vec<TabView> = sessions
        .iter()
        .map(|s| TabView {
            id: s.tab_id.clone(),
            space_id: s.project.clone(),
            root: SplitNode::Leaf(s.pane_id.clone()),
            focused_pane: s.pane_id.clone(),
            zoomed: false,
        })
        .collect();
    let mut view = WorkspaceView {
        active_tab: 0,
        daemon_rss_bytes: 49 << 20,
        daemon_cpu_percent: 0.8,
        ..Default::default()
    };
    view.visible_panes.insert("p1".into(), agent_screen());
    if split {
        tabs[0].root = SplitNode::Split {
            direction: SplitDirection::Vertical,
            ratio: 0.5,
            first: Box::new(SplitNode::Leaf("p1".into())),
            second: Box::new(SplitNode::Leaf("p3".into())),
        };
        tabs.remove(2);
        view.visible_panes.insert("p3".into(), shell_screen());
    }
    view.sessions = sessions;
    if split {
        view.sessions[2].tab_id = "t1".into();
    }
    view.tabs = tabs;
    for (agent, five, week) in [(Claude, 38.0, 61.0), (Codex, 82.0, 45.0), (Agy, 12.0, 20.0)] {
        let window = |used_percent| QuotaWindow {
            used_percent,
            resets_in: Some("1h 47m".into()),
            resets_at: None,
        };
        view.quotas.insert(
            agent,
            QuotaView {
                used_percent: Some(five),
                five_hour: Some(window(five)),
                weekly: Some(window(week)),
                age_secs: Some(30),
                ..Default::default()
            },
        );
    }
    view
}

fn scene(split: bool) -> Scene {
    Scene {
        view: workspace(split),
        chrome: UiChromeState::new(260.0),
        config: AppConfig::default(),
        size: (1280.0, 800.0),
        mouse: (-10.0, -10.0),
        settings: None,
        scroll: 0.0,
        toast: None,
    }
}

/// A working agent next to a Warp-style shell, with background tasks on a settled agent.
fn midnight_split() -> Scene {
    let mut s = scene(true);
    s.config.theme = "midnight".into();
    s.config.accent_color = "#E07A3D".into();
    s.config.input_mode = TerminalInputMode::Warp;
    s.chrome.sidebar_width = 276.0;
    s.size = (1420.0, 880.0);
    s.view.sessions[3].background_tasks = 2;
    s.view.sessions[3].background_detail = "1 sub · 1 bg".into();
    s
}

fn build(
    scene: &Scene,
    dl: &mut DrawList,
    atlas: &mut GlyphAtlas,
    icons: &IconAtlas,
    anim: f32,
) -> UiFrameOutput {
    let theme = theme_from_config(&scene.config);
    build_ui_frame(UiFrameInput {
        dl,
        view: &scene.view,
        chrome: &scene.chrome,
        config: &scene.config,
        theme: &theme,
        atlas,
        icons,
        width: scene.size.0,
        height: scene.size.1,
        mouse_pos: scene.mouse,
        window_focused: true,
        settings_open: scene.settings.is_some(),
        settings_tab: scene.settings.unwrap_or(SettingsTab::General),
        capturing_shortcut: None,
        settings_scroll: scene.scroll,
        notification_auth: rulo_notify::NotificationAuthStatus::Authorized,
        selection: None,
        hover_preview: None,
        hovered_url: None,
        toast: scene.toast,
        anim_time_secs: anim,
        arc_anim: &mut ArcAnimator::new(|| true),
        remote_ui: &mut RemoteUiState::default(),
        dragging_tab: None,
        dragging_session: None,
        app_metrics: AppResourceMetrics {
            gui_rss_bytes: 204 << 20,
            gui_cpu_percent: 4.4,
            gpu_percent: 1.0,
            gpu_vram_bytes: 73 << 20,
            temp_celsius: Some(48.0),
        },
        warp_prompts: &WarpPromptStore::new(),
        warp_blocks: &mut WarpBlockStore::default(),
        ime_preedit: None,
        pane_cell_cache: &mut PaneCellCache::default(),
    })
}

fn scenes() -> Vec<(&'static str, Scene)> {
    let mut out = vec![("main", scene(false)), ("split", scene(true))];
    let mut s = scene(false);
    s.chrome.sidebar_expanded = false;
    out.push(("compact", s));
    let mut s = scene(false);
    s.config.input_mode = TerminalInputMode::Warp;
    s.view.active_tab = 2;
    s.view.visible_panes.clear();
    s.view.visible_panes.insert("p3".into(), shell_screen());
    s.toast = Some("Copied");
    out.push(("warp", s));
    for (name, tab) in [
        ("settings-general", SettingsTab::General),
        ("settings-appearance", SettingsTab::Appearance),
        ("settings-notifications", SettingsTab::Notifications),
        ("settings-panes", SettingsTab::Panes),
        ("settings-shortcuts", SettingsTab::Shortcuts),
    ] {
        let mut s = scene(false);
        s.settings = Some(tab);
        out.push((name, s));
    }
    let mut s = scene(false);
    s.settings = Some(SettingsTab::Appearance);
    s.size = (720.0, 480.0);
    s.scroll = 1000.0;
    out.push(("settings-small-end", s));
    let mut s = scene(false);
    s.mouse = (120.0, 190.0);
    out.push(("hover-row", s));
    let mut s = scene(false);
    s.size = (820.0, 560.0);
    out.push(("narrow", s));
    let mut s = scene(false);
    s.chrome.show_all_tabs = true;
    s.view.active_tab = 3;
    s.size = (820.0, 560.0);
    out.push(("tab-overflow", s));
    let mut s = scene(false);
    s.config.theme = "midnight".into();
    s.config.accent_color = "#E07A3D".into();
    s.config.input_mode = TerminalInputMode::Warp;
    s.chrome.sidebar_width = 276.0;
    s.view.active_tab = 2;
    s.view.visible_panes.clear();
    s.view.visible_panes.insert("p3".into(), shell_screen());
    out.push(("midnight-warp", s));
    let mut s = midnight_split();
    out.push(("midnight-split", s));
    s = midnight_split();
    s.config.theme = "daylight".into();
    out.push(("light-split", s));
    s = scene(false);
    s.view = WorkspaceView::default();
    out.push(("empty", s));
    let mut s = scene(true);
    s.config.theme = "daylight".into();
    s.mouse = (120.0, 225.0);
    out.push(("light", s));
    let mut s = scene(false);
    s.config.theme = "daylight".into();
    s.settings = Some(SettingsTab::General);
    out.push(("light-settings", s));
    let mut s = scene(false);
    s.config.theme = "paper".into();
    s.config.input_mode = TerminalInputMode::Warp;
    s.view.active_tab = 2;
    s.view.visible_panes.clear();
    s.view.visible_panes.insert("p3".into(), shell_screen());
    s.mouse = (640.0, 18.0);
    s.toast = Some("Copied");
    out.push(("light-warp", s));
    out
}

#[test]
#[ignore = "writes PNG files for visual review; needs a Metal GPU"]
fn render_ui_gallery() {
    let dir = std::path::PathBuf::from(
        std::env::var("RULO_GALLERY_DIR").expect("set RULO_GALLERY_DIR to an output directory"),
    );
    std::fs::create_dir_all(&dir).expect("gallery dir");
    // The bundled Nerd Font is looked up relative to the working directory outside the .app.
    std::env::set_current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        .expect("workspace root");
    let mut icons = IconAtlas::build();
    let gpu = OffscreenRenderer::new(&icons).expect("Metal device");
    icons.release_cpu_pixels();

    let scenes = scenes();
    std::thread::scope(|scope| {
        for chunk in scenes.chunks(scenes.len().div_ceil(4)) {
            let (gpu, icons, dir) = (&gpu, &icons, &dir);
            scope.spawn(move || {
                for (name, scene) in chunk {
                    write_scene(gpu, icons, scene, &dir.join(format!("{name}.png")));
                }
            });
        }
    });
}

fn write_scene(gpu: &OffscreenRenderer, icons: &IconAtlas, scene: &Scene, path: &std::path::Path) {
    let mut atlas = GlyphAtlas::new(SCALE, &scene.config.font_family, scene.config.font_size);
    let mut dl = DrawList::new();
    build(scene, &mut dl, &mut atlas, icons, 1.0);
    let (w, h, rgba) = gpu.render(&dl, &mut atlas, scene.size, SCALE);
    let file = std::fs::File::create(path).expect("png file");
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.set_compression(png::Compression::Fast);
    enc.write_header()
        .and_then(|mut wr| wr.write_image_data(&rgba))
        .expect("png encode");
}

/// Redraw interval the UI asks for once `scene` is on screen (`None` = no animation at all).
fn ambient_interval(scene: &Scene) -> Option<u64> {
    let mut atlas = GlyphAtlas::new(SCALE, &scene.config.font_family, scene.config.font_size);
    let icons = IconAtlas::build();
    let out = build(scene, &mut DrawList::new(), &mut atlas, &icons, 1.0);
    assert!(!out.smooth_anim, "fixture must not have a running tween");
    out.filter_anim_interval_ms
}

fn set_status(scene: &mut Scene, status: AgentStatus) {
    for s in &mut scene.view.sessions {
        if s.agent.is_ai_agent() {
            s.status = status;
        }
    }
}

#[test]
fn waiting_agents_do_not_keep_the_window_redrawing_at_frame_rate() {
    let mut s = scene(true);
    set_status(&mut s, AgentStatus::Blocked);
    let interval = ambient_interval(&s).unwrap_or(u64::MAX);
    assert!(interval >= 500, "blocked agents redraw every {interval} ms");
}

#[test]
fn a_connected_remote_control_is_static() {
    let mut s = scene(false);
    set_status(&mut s, AgentStatus::Idle);
    s.view
        .remote_controls
        .push(rulo_core::ipc::RemoteControlView {
            root: "/tmp/gateway-api".into(),
            name: "gateway-api".into(),
            state: rulo_core::ipc::RemoteControlState::Connected,
            capacity: Some((1, 32)),
            url: None,
            console_tail: Vec::new(),
        });
    s.view.mirror_clients = 1;
    assert_eq!(ambient_interval(&s), None);
}

#[test]
fn working_agents_animate_at_the_ambient_rate() {
    assert_eq!(
        ambient_interval(&scene(true)),
        Some(crate::ui::AMBIENT_ANIM_MS)
    );
}

#[test]
fn an_unchanged_view_builds_an_identical_draw_list() {
    let mut s = scene(true);
    set_status(&mut s, AgentStatus::Idle);
    let icons = IconAtlas::build();
    let mut atlas = GlyphAtlas::new(SCALE, &s.config.font_family, s.config.font_size);
    let (mut a, mut b) = (DrawList::new(), DrawList::new());
    build(&s, &mut a, &mut atlas, &icons, 1.0);
    build(&s, &mut b, &mut atlas, &icons, 7.3);
    assert!(a.same_as(&b));
}

#[test]
fn a_narrow_window_keeps_the_new_tab_button_and_the_active_tab() {
    let mut s = scene(false);
    s.size = (820.0, 560.0);
    s.chrome.show_all_tabs = true;
    s.view.active_tab = 5;
    let mut atlas = GlyphAtlas::new(SCALE, &s.config.font_family, s.config.font_size);
    let out = build(
        &s,
        &mut DrawList::new(),
        &mut atlas,
        &IconAtlas::build(),
        1.0,
    );
    let plus = out
        .hit_regions
        .iter()
        .find(|h| matches!(h.target, crate::ui::HitTarget::NewTabBtn))
        .expect("new-tab button");
    assert!(plus.rect.x + plus.rect.w <= s.size.0);
    assert!(out.tab_rects.iter().any(|(idx, _)| *idx == 5));
}

fn frame(s: &Scene) -> (DrawList, UiFrameOutput, IconAtlas) {
    let mut atlas = GlyphAtlas::new(SCALE, &s.config.font_family, s.config.font_size);
    let icons = IconAtlas::build();
    let mut dl = DrawList::new();
    let out = build(s, &mut dl, &mut atlas, &icons, 1.0);
    (dl, out, icons)
}

#[test]
fn every_settings_tab_scrolls_exactly_to_its_last_control() {
    use crate::ui::HitTarget;
    let last_icon = crate::app_icon::VARIANTS.last().expect("app icons").name;
    let is_last = |tab: SettingsTab, t: &HitTarget| match tab {
        SettingsTab::Appearance => matches!(t, HitTarget::SettingsAppIcon(n) if n == last_icon),
        SettingsTab::Notifications => {
            matches!(t, HitTarget::SettingsCycleAgentSound(AgentKind::Gemini))
        }
        _ => matches!(t, HitTarget::SettingsStartRebind(a) if a == "reload_config"),
    };
    for size in [(720.0, 480.0), (1280.0, 800.0)] {
        for tab in [
            SettingsTab::Appearance,
            SettingsTab::Notifications,
            SettingsTab::Shortcuts,
        ] {
            let mut s = scene(false);
            s.size = size;
            s.settings = Some(tab);
            s.scroll = crate::ui::settings_max_scroll(
                tab,
                size.1,
                rulo_notify::NotificationAuthStatus::Authorized,
            );
            let last_rect = |s: &Scene| {
                frame(s)
                    .1
                    .hit_regions
                    .iter()
                    .find(|h| is_last(tab, &h.target))
                    .map(|h| h.rect)
            };
            let end = last_rect(&s).unwrap_or_else(|| panic!("{tab:?} at {size:?}: unreachable"));
            // Scrolling further must change nothing, so there is no dead travel on the way back.
            s.scroll += 500.0;
            assert_eq!(last_rect(&s), Some(end), "{tab:?} at {size:?}");
            if s.scroll > 500.0 {
                s.scroll -= 520.0;
                assert_ne!(last_rect(&s), Some(end), "{tab:?} at {size:?}: dead travel");
            }
        }
    }
}

#[test]
fn filter_icons_use_the_theme_status_colours() {
    let mut s = scene(false);
    s.config.theme = "midnight".into();
    let theme = theme_from_config(&s.config);
    let (dl, _, icons) = frame(&s);
    for (id, want) in [
        (
            crate::icons::IconId::hourglass_frame(1),
            theme.status_waiting,
        ),
        (crate::icons::IconId::walk_frame(6), theme.accent_orange),
        (crate::icons::IconId::Bell, theme.accent_orange),
    ] {
        let uv = icons.uv(id);
        let inst = dl
            .icons
            .iter()
            .find(|i| i.uv == [uv.u, uv.v, uv.w, uv.h])
            .unwrap_or_else(|| panic!("{id:?} not drawn"));
        assert_eq!(inst.color[..3], [want.r, want.g, want.b], "{id:?}");
    }
}

#[test]
fn a_narrow_window_shows_three_tabs_before_it_shows_telemetry() {
    let mut s = scene(false);
    s.size = (820.0, 560.0);
    assert_eq!(frame(&s).1.tab_rects.len(), 3);
    let has_metrics = |s: &Scene| {
        let out = frame(s).1;
        out.hit_regions
            .iter()
            .any(|h| matches!(h.target, crate::ui::HitTarget::AppMetrics))
    };
    assert!(!has_metrics(&s));
    s.size = (1280.0, 800.0);
    assert!(has_metrics(&s));
}

/// Hit rectangle of the sidebar row of `pane`.
fn row_of(out: &UiFrameOutput, pane: &str) -> Rect {
    out.session_row_rects
        .iter()
        .find(|(id, _, _)| id == pane)
        .map(|(_, _, r)| *r)
        .expect("sidebar row")
}

fn inside(r: Rect, q: [f32; 4]) -> bool {
    r.contains(q[0] + q[2] * 0.5, q[1] + q[3] * 0.5)
}

#[test]
fn sessions_hang_from_a_guide_line_under_their_project() {
    let (dl, out, _) = frame(&scene(false));
    let headers: Vec<Rect> = out
        .hit_regions
        .iter()
        .filter(|h| matches!(h.target, crate::ui::HitTarget::SelectProject(Some(_))))
        .map(|h| h.rect)
        .collect();
    assert_eq!(headers.len(), 2);
    for (header, panes) in headers.iter().zip([["p1", "p2", "p3"], ["p4", "p5", "p6"]]) {
        let (first, last) = (row_of(&out, panes[0]), row_of(&out, panes[2]));
        for pane in panes {
            assert!(
                row_of(&out, pane).x >= header.x + 16.0,
                "{pane} not indented"
            );
        }
        let guide = dl.quads.iter().find(|q| {
            let [x, y, w, h] = q.rect;
            w <= 1.5 && x > header.x && x < first.x && y <= first.y && y + h > last.y
        });
        assert!(guide.is_some(), "no guide line under the project");
    }
}

#[test]
fn an_idle_shell_takes_one_line() {
    let (_, out, _) = frame(&scene(false));
    assert!(row_of(&out, "p3").h < row_of(&out, "p1").h - 8.0);
}

#[test]
fn pane_headers_show_no_status() {
    for status in [
        AgentStatus::Working,
        AgentStatus::Done,
        AgentStatus::Blocked,
        AgentStatus::Failed,
    ] {
        let mut s = scene(true);
        set_status(&mut s, status);
        s.view.sessions[0].background_tasks = 1;
        let (dl, out, _) = frame(&s);
        let mut headers = 0;
        for hit in &out.hit_regions {
            if !matches!(hit.target, crate::ui::HitTarget::PaneHeader(_)) {
                continue;
            }
            headers += 1;
            let r = hit.rect;
            let right = Rect::new(r.x + r.w * 0.6, r.y, r.w * 0.4, r.h);
            assert!(
                !dl.glyphs.iter().any(|g| inside(right, g.rect)),
                "{status:?}: text in the header corner"
            );
        }
        assert_eq!(headers, 2);
    }
}

#[test]
fn a_working_pane_has_a_loading_border() {
    use crate::renderer::QUAD_MODE_LOADING_BORDER;
    for split in [false, true] {
        let mut s = scene(split);
        let borders = |s: &Scene, anim: f32| {
            let mut atlas = GlyphAtlas::new(SCALE, &s.config.font_family, s.config.font_size);
            let icons = IconAtlas::build();
            let mut dl = DrawList::new();
            let out = build(s, &mut dl, &mut atlas, &icons, anim);
            let pane = out.pane_rects.iter().find(|(id, _)| id == "p1").unwrap().1;
            let found: Vec<_> = dl
                .quads
                .iter()
                .filter(|q| q.ring_params[0] == QUAD_MODE_LOADING_BORDER)
                .copied()
                .collect();
            (found, pane)
        };
        let (a, pane) = borders(&s, 1.0);
        assert_eq!(a.len(), 1, "split {split}");
        assert!(inside(pane, a[0].rect) && a[0].rect[2] > pane.w - 10.0);
        let (b, _) = borders(&s, 2.0);
        assert_ne!(a[0].ring_params[1], b[0].ring_params[1], "it must move");
        for status in [AgentStatus::Done, AgentStatus::Blocked, AgentStatus::Idle] {
            set_status(&mut s, status);
            assert!(borders(&s, 1.0).0.is_empty(), "{status:?}");
        }
    }
}

#[test]
fn background_tasks_and_branches_are_plain_text() {
    let mut s = midnight_split();
    set_status(&mut s, AgentStatus::Done);
    let (dl, out, _) = frame(&s);
    let boxed = |r: Rect| {
        dl.quads
            .iter()
            .filter(|q| inside(r, q.rect) && q.rect[2] < r.w - 1.0)
            .filter(|q| q.params[1] > 0.0 && q.border_color[3] > 0.0 && q.rect[3] > 10.0)
            .count()
    };
    assert_eq!(boxed(row_of(&out, "p4")), 0, "sidebar row");
    for (idx, tab) in &out.tab_rects {
        assert_eq!(boxed(*tab), 0, "tab {idx}");
    }
    // A background process can live for hours, so it must not keep the window redrawing.
    assert_eq!(ambient_interval(&s), None);
}
