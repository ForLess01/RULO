//! Offscreen UI gallery: renders `build_ui_frame` with fixture data through the real Metal
//! pipelines into PNG files, so visual changes can be reviewed without launching the app.
//!
//! `RULO_GALLERY_DIR=/some/dir cargo test -p rulo-app ui_gallery -- --ignored`
//!
//! The README screenshots are the `readme-*.png` files, rendered with `USER=dev` and copied to
//! `docs/screenshots` without the prefix.

use crate::app::config::theme_from_config;
use crate::context_menu::{self, ContextMenu};
use crate::glyphs::{FontFace, GlyphAtlas};
use crate::icons::{IconAtlas, IconId, LineIcon};
use crate::input::KeybindTable;
use crate::orbital::ArcAnimator;
use crate::panel::{Page, Panel};
use crate::phone_setup::{PhoneAction, PhoneSetup};
use crate::renderer::{DrawList, offscreen::OffscreenRenderer};
use crate::review::{ReviewContent, ReviewState};
use crate::test_workspace::{sample_view, session};
use crate::ui::{
    AppResourceMetrics, ChromeControl, HitTarget, PaneCellCache, RemoteUiState, SettingsTab,
    UiChromeState, UiFrameInput, UiFrameOutput, build_ui_frame,
};
use crate::warp_blocks::WarpBlockStore;
use crate::warp_prompt::{
    CompletionItem, CompletionKind, CompletionPalette, DockPalette, WarpPromptStore,
};
use rulo_agents::quota::QuotaWindow;
use rulo_agents::{AgentKind, AgentStatus};
use rulo_core::checks::Level;
use rulo_core::config::TerminalInputMode;
use rulo_core::ipc::MirrorView;
use rulo_core::ipc::{CELL_COLOR_DEFAULT_BG, CELL_COLOR_DEFAULT_FG, TabView, pack_ansi_color};
use rulo_core::review::{ChangeKind, DiffLine, FileChange, LineKind, Review};
use rulo_core::supervise::WorkBrief;
use rulo_core::workspace::{SplitDirection, SplitNode};
use rulo_core::{
    AppConfig, CompactCell, CompactCommandBlock, CompactPaneSnapshot, Rect, WorkspaceView,
};
use rulo_core::{Rgba, WorkingAnimation};
use std::time::{SystemTime, UNIX_EPOCH};

mod readme;

const SCALE: f32 = 2.0;

struct Scene {
    history_query: Option<&'static str>,
    /// The command bar of `p3` offers two completions.
    completing: bool,
    /// Text in the command bar of `p3`.
    typed: &'static str,
    view: WorkspaceView,
    chrome: UiChromeState,
    config: AppConfig,
    size: (f32, f32),
    mouse: (f32, f32),
    settings: Option<SettingsTab>,
    scroll: f32,
    toast: Option<&'static str>,
    menu: Option<ContextMenu>,
    /// The footer list of connected devices and services is open.
    remote_list: bool,
    reduce_motion: bool,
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
        spare_rows: Vec::new(),
        filled_rows: 0,
        top_line: None,
        spare_skip: 0,
    }
}

/// Three finished commands: one that went well, one that failed and one without a time.
fn blocks_screen() -> CompactPaneSnapshot {
    let fg = CELL_COLOR_DEFAULT_FG;
    let mut snap = snapshot(
        &[
            ("❯ cargo build", fg),
            ("Finished `dev` profile in 2.41s", pack_ansi_color(2)),
            ("", fg),
            ("❯ cargo test -p session", fg),
            (
                "test result: FAILED. 41 passed; 1 failed",
                pack_ansi_color(1),
            ),
            ("", fg),
            ("❯ git status --short", fg),
            (" M src/session/store.rs", pack_ansi_color(1)),
            ("", fg),
            ("❯ ", fg),
        ],
        120,
        50,
    );
    let ended = [
        ("cargo build", 0, Some(2_410)),
        ("cargo test -p session", 101, Some(12_300)),
        ("git status --short", 0, None),
    ];
    for (i, (command, code, duration_ms)) in ended.into_iter().enumerate() {
        snap.blocks.push(CompactCommandBlock {
            id: i as u64 + 1,
            row_start: i * 3,
            row_end: i * 3 + 1,
            output_row_start: Some(i * 3 + 1),
            top_clipped: false,
            bottom_clipped: false,
            command: command.into(),
            cwd: "/Users/dev/gateway-api".into(),
            exit_code: Some(code),
            running: false,
            duration_ms,
        });
    }
    snap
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
            ("~/dev/gateway-api feat/session-store", pack_ansi_color(4)),
            ("❯ git status --short", fg),
            (" M src/session/store.rs", pack_ansi_color(1)),
            ("?? tests/session_store.rs", pack_ansi_color(1)),
            ("", fg),
            ("~/dev/gateway-api feat/session-store", pack_ansi_color(4)),
            ("❯ ", fg),
        ],
        120,
        50,
    )
}

fn workspace(split: bool) -> WorkspaceView {
    let mut view = sample_view();
    let mut tabs: Vec<TabView> = view
        .sessions
        .iter()
        .map(|s| TabView {
            id: s.tab_id.clone(),
            space_id: s.project.clone(),
            root: SplitNode::Leaf(s.pane_id.clone()),
            focused_pane: s.pane_id.clone(),
            zoomed: false,
        })
        .collect();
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
    if split {
        view.sessions[2].tab_id = "t1".into();
    }
    view.tabs = tabs;
    view
}

fn supervising(page: Page) -> Scene {
    let mut s = scene(false);
    s.view.supervision = 1;
    s.view.conflicts = crate::panel::tests::conflicts();
    let mut panel = Panel::new(page, "p1".into());
    panel.known = crate::panel::tests::known();
    panel.rebuild(&s.view, 5000);
    s.chrome.panel = Some(panel);
    s
}

fn scene(split: bool) -> Scene {
    Scene {
        history_query: None,
        completing: false,
        typed: "",
        view: workspace(split),
        chrome: UiChromeState::new(260.0),
        config: AppConfig::default(),
        size: (1280.0, 800.0),
        mouse: (-10.0, -10.0),
        settings: None,
        scroll: 0.0,
        toast: None,
        menu: None,
        remote_list: false,
        reduce_motion: false,
    }
}

/// A phone that connected a while ago and is in use, and a laptop.
fn mirrors() -> Vec<MirrorView> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let mirror = |id, name: &str, minutes: u64| MirrorView {
        id,
        name: name.into(),
        since: now.as_secs() - minutes * 60,
        sizes_panes: id == 7,
    };
    vec![
        mirror(7, "Moshi (100.64.0.3)", 12),
        mirror(9, "iTerm2 (192.168.1.20)", 185),
    ]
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
    build_cached(scene, dl, atlas, icons, anim, &mut PaneCellCache::default())
}

fn build_cached(
    scene: &Scene,
    dl: &mut DrawList,
    atlas: &mut GlyphAtlas,
    icons: &IconAtlas,
    anim: f32,
    cache: &mut PaneCellCache,
) -> UiFrameOutput {
    let theme = theme_from_config(&scene.config);
    let mut prompts = WarpPromptStore::new();
    prompts.history = Default::default();
    prompts.get_mut("p3").insert_str(scene.typed);
    if let Some(query) = scene.history_query {
        if !query.is_empty() {
            prompts.history.push("git status");
        }
        prompts.get_mut("p3").insert_str(query);
        prompts.toggle_history_search("p3");
    }
    if scene.completing {
        let item = |name: &str| CompletionItem {
            insert_text: name.into(),
            display: name.into(),
            kind: CompletionKind::Subcommand,
            detail: None,
            replace_whole_line: false,
        };
        prompts.get_mut("p3").palette = Some(DockPalette::Completions(CompletionPalette {
            token_start: 0,
            token_end: 0,
            original_text: String::new(),
            original_cursor: 0,
            selected: 0,
            scroll: 0,
            items: vec![item("stash"), item("status")],
        }));
    }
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
        reduce_motion: scene.reduce_motion,
        arc_anim: &mut ArcAnimator::new(|| true),
        remote_ui: &mut RemoteUiState {
            global_open: scene.remote_list,
            ..Default::default()
        },
        dragging_tab: None,
        dragging_session: None,
        app_metrics: AppResourceMetrics {
            gui_rss_bytes: 204 << 20,
            gui_cpu_percent: 4.4,
            gpu_percent: 1.0,
            gpu_vram_bytes: 73 << 20,
            temp_celsius: Some(48.0),
        },
        warp_prompts: &prompts,
        warp_blocks: &mut WarpBlockStore::default(),
        ime_preedit: None,
        pane_cell_cache: cache,
        context_menu: scene.menu.as_ref(),
    })
}

/// `entries` opened at `at`, with the default key bindings and the item `lit` highlighted.
fn open_menu(entries: Vec<context_menu::ContextEntry>, at: (f32, f32), lit: usize) -> ContextMenu {
    let keybinds = KeybindTable::from_config(&AppConfig::default().keybinds);
    let mut menu = ContextMenu::new(entries, at, None, &keybinds, std::time::Instant::now());
    menu.hover(Some(lit));
    menu
}

fn command_prompt() -> rulo_agents::PendingPrompt {
    let line = |text: &str, code| rulo_agents::PromptLine {
        text: text.into(),
        code,
    };
    let option = |n: usize, label: &str, detail: &str| rulo_agents::PromptOption {
        id: format!("opt_{n}"),
        label: label.into(),
        detail: detail.into(),
    };
    rulo_agents::PendingPrompt {
        menu: 7,
        lines: vec![
            line("Bash command", false),
            line("Run shell command", false),
            line("cd ~/dev/gateway-api; S=/tmp/scratch", true),
            line(
                "grep -A6 'retry.*recorded' $S/build.log | head; sed -n 262,350p tests/retry_policy.rs",
                true,
            ),
            line(
                "A variable in this command can't be checked before it runs",
                false,
            ),
            line("Do you want to proceed?", false),
        ],
        clipped: false,
        options: vec![
            option(1, "Yes", ""),
            option(
                2,
                "Yes, and switch to auto mode",
                "auto mode handles these prompts for you",
            ),
            option(3, "No", ""),
        ],
    }
}

/// An agent in another tab asks to run a command, and another one has just finished.
fn asking() -> Scene {
    let mut s = scene(false);
    s.view.sessions[1].prompt = Some(command_prompt());
    s.chrome.attention.sync(&s.view, true, Some(12.0), 0.0);
    s.chrome.attention.alert("p2", 0.4, false);
    s.chrome.attention.alert("p4", 0.4, false);
    s
}

fn scenes() -> Vec<(&'static str, Scene)> {
    let mut out = vec![("main", scene(false)), ("split", scene(true))];
    let mut s = asking();
    for i in 1..=12 {
        s.chrome.attention.tick(i as f32 * 0.6, false);
    }
    out.push(("asking", s));
    let mut s = scene(false);
    s.chrome.update = Some("0.3.0".into());
    out.push(("update", s));
    let mut s = scene(false);
    s.chrome.update = Some("0.3.0".into());
    s.chrome.sidebar_expanded = false;
    s.config.theme = "daylight".into();
    s.menu = Some(open_menu(
        context_menu::update_menu_entries("0.3.0", true),
        (30.0, 640.0),
        1,
    ));
    out.push(("update-light-compact", s));
    let mut s = scene(false);
    s.settings = Some(SettingsTab::General);
    s.size = (720.0, 480.0);
    out.push(("settings-general-small", s));
    let mut s = asking();
    s.config.theme = "daylight".into();
    s.chrome.control_focus = Some(ChromeControl::Answer(0));
    out.push(("asking-light", s));
    let mut s = asking();
    s.chrome.sidebar_expanded = false;
    s.size = (820.0, 420.0);
    out.push(("asking-compact", s));
    let mut s = scene(true);
    s.chrome.toggle_focus(&s.view);
    out.push(("focus", s));
    let mut s = scene(true);
    s.config.theme = "daylight".into();
    s.chrome.toggle_activity(&s.view);
    out.push(("activity", s));
    let mut s = scene(false);
    s.chrome.sidebar_expanded = false;
    out.push(("compact", s));

    // Nothing urgent: only the button at the bottom of the sidebar tells.
    for (name, expanded, mouse) in [
        ("supervisor-button", true, (166.0, 781.0)),
        ("supervisor-button-compact", false, (24.0, 744.0)),
    ] {
        let mut s = scene(false);
        s.chrome.sidebar_expanded = expanded;
        s.view.conflicts = crate::panel::tests::conflicts();
        s.view.conflicts.retain(|c| !c.what.is_urgent());
        s.mouse = mouse;
        out.push((name, s));
    }
    let mut s = scene(false);
    s.config.input_mode = TerminalInputMode::Warp;
    s.view.active_tab = 2;
    s.view.visible_panes.clear();
    s.view.visible_panes.insert("p3".into(), shell_screen());
    s.toast = Some("Copied");
    out.push(("warp", s));
    for (name, light) in [("blocks", false), ("light-blocks", true)] {
        let mut s = scene(false);
        s.config.input_mode = TerminalInputMode::Warp;
        if light {
            s.config.theme = "daylight".into();
        }
        s.view.active_tab = 2;
        s.view.visible_panes.clear();
        s.view.visible_panes.insert("p3".into(), blocks_screen());
        out.push((name, s));
    }
    for (name, query) in [
        ("history-empty", ""),
        ("history-found", "git"),
        ("completions", ""),
        (
            "history-long",
            "a very long history search with spaces and wide characters: 東京 🐚",
        ),
    ] {
        let mut s = scene(false);
        s.config.input_mode = TerminalInputMode::Warp;
        s.view.active_tab = 2;
        s.view.visible_panes.clear();
        s.view.visible_panes.insert("p3".into(), shell_screen());
        s.completing = name == "completions";
        s.history_query = Some(query).filter(|_| !s.completing);
        s.size = (720.0, 480.0);
        out.push((name, s));
    }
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
    s.config.theme = "daylight".into();
    s.settings = Some(SettingsTab::Notifications);
    s.config.sound_enabled = false;
    s.config.notify_on_rate_limit = false;
    s.config.set_sound_for_agent("claude", "RULO-Sonar");
    out.push(("light-settings-notifications", s));
    let mut s = scene(false);
    s.settings = Some(SettingsTab::Notifications);
    s.menu = Some(open_menu(
        context_menu::sound_menu_entries(AgentKind::Claude, "RULO-Sonar"),
        (850.0, 474.0),
        5,
    ));
    out.push(("settings-sound-menu", s));
    let mut s = scene(false);
    s.settings = Some(SettingsTab::Appearance);
    s.size = (720.0, 480.0);
    s.scroll = 1000.0;
    out.push(("settings-small-end", s));
    let mut s = scene(false);
    s.mouse = (120.0, 150.0);
    out.push(("hover-row", s));
    let mut s = scene(true);
    s.chrome.toggle_focus(&s.view);
    out.push(("focus-restore", s));
    let mut s = scene(false);
    s.chrome.search_focused = true;
    s.chrome.search_query = "re".into();
    s.chrome.collapsed_projects.insert("storefront".into());
    out.push(("search-open", s));
    for (name, expanded) in [("hover-details", true), ("hover-details-rail", false)] {
        let mut s = scene(false);
        s.view.sessions[0].title = "Refactor the session store and drop the old cache".into();
        s.view.sessions[0].background_tasks = 2;
        s.view.sessions[0].background_detail = "1 sub · 1 bg".into();
        s.chrome.sidebar_expanded = expanded;
        s.mouse = if expanded {
            (120.0, 154.0)
        } else {
            (24.0, 124.0)
        };
        out.push((name, s));
    }
    let mut s = scene(false);
    s.size = (820.0, 560.0);
    out.push(("narrow", s));
    let mut s = scene(false);
    one_project(&mut s);
    s.view.active_tab = 3;
    s.size = (820.0, 560.0);
    out.push(("tab-overflow", s));
    for (name, control, expanded) in [
        ("keyboard-tabs", ChromeControl::TabsAfter, true),
        (
            "keyboard-quota",
            ChromeControl::Quota(AgentKind::Codex),
            true,
        ),
        (
            "keyboard-rail",
            ChromeControl::Quota(AgentKind::Codex),
            false,
        ),
    ] {
        let mut s = scene(false);
        one_project(&mut s);
        s.view.active_tab = 3;
        s.size = (820.0, 560.0);
        s.chrome.sidebar_expanded = expanded;
        s.chrome.control_focus = Some(control);
        out.push((name, s));
    }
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
    s.mouse = (120.0, 185.0);
    out.push(("light", s));
    let mut s = midnight_split();
    s.menu = Some(open_menu(
        context_menu::pane_menu_entries(None, true),
        (640.0, 260.0),
        1,
    ));
    out.push(("menu-pane", s));
    let mut s = scene(false);
    s.config.theme = "daylight".into();
    s.menu = Some(open_menu(
        context_menu::project_menu_entries(
            "gateway-api",
            Some(context_menu::RepoPlace {
                pane_id: "p1",
                worktree: Some("/work/gateway-api.worktrees/gateway-api-1".into()),
            }),
        ),
        (120.0, 190.0),
        3,
    ));
    out.push(("light-menu-project", s));
    let mut s = midnight_split();
    s.menu = Some(open_menu(
        context_menu::remove_worktree_entries(std::path::Path::new(
            "/work/gateway-api.worktrees/gateway-api-1",
        )),
        (120.0, 190.0),
        0,
    ));
    out.push(("menu-remove-worktree", s));
    let mut s = midnight_split();
    s.chrome.sidebar_expanded = false;
    s.view.sessions[4].archived = true;
    s.view.mirror_clients = 1;
    out.push(("midnight-compact", s));
    let mut s = midnight_split();
    s.view.mirror_clients = 2;
    s.view.mirrors = mirrors();
    s.remote_list = true;
    out.push(("mirrors-connected", s));
    let mut s = midnight_split();
    s.remote_list = true;
    out.push(("mirrors-none", s));
    let mut s = midnight_split();
    let mut checks = crate::phone_setup::tests::ready();
    checks.link = false;
    checks.tailscale = None;
    s.chrome.phone = Some(PhoneSetup {
        checks: Some(checks),
        ..Default::default()
    });
    out.push(("connect-phone", s));
    let mut s = scene(false);
    s.config.theme = "daylight".into();
    s.view.mirrors = mirrors();
    s.chrome.phone = Some(PhoneSetup {
        checks: Some(crate::phone_setup::tests::ready()),
        copied: true,
        ..Default::default()
    });
    out.push(("connect-phone-light", s));
    let mut s = scene(false);
    s.view.mirror_clients = 1;
    s.view.mirrors = mirrors()[..1].to_vec();
    out.push(("mirror-size", s));
    let mut s = compact();
    s.config.theme = "daylight".into();
    s.mouse = (24.0, 170.0);
    out.push(("light-compact", s));
    let mut s = midnight_split();
    s.view.sessions[4].archived = true;
    s.view.mirror_clients = 1;
    s.mouse = (40.0, 820.0);
    out.push(("midnight-quota", s));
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
    out.push(("review", reviewing()));
    let mut s = reviewing();
    s.config.theme = "daylight".into();
    s.size = (720.0, 480.0);
    out.push(("light-review-small", s));
    let mut s = reviewing();
    let review = s.chrome.review.as_mut().expect("panel");
    review.content = ReviewContent::Ready(Review::default());
    out.push(("review-empty", s));
    for page in Page::ALL {
        let name = page.label();
        out.push((name, supervising(page)));
    }
    out.push(("while-away", away()));
    let mut s = supervising(Page::Checks);
    s.chrome.panel = None;
    for (at, level) in [(3, Level::Unverified), (4, Level::Failed)] {
        s.view.sessions[at].status = AgentStatus::Done;
        s.view.sessions[at].status_detail = "Ready".into();
        s.view.sessions[at].work = Some(WorkBrief {
            verified: Some(level),
            ..WorkBrief::default()
        });
    }
    // One that was never asked anything, next to those that finished.
    s.view.sessions[0].status = AgentStatus::Idle;
    s.view.sessions[0].status_detail = "Ready".into();
    s.view.sessions[0].turn_tokens = None;
    s.mouse = (120.0, 302.0);
    out.push(("verified-sidebar", s));
    let mut s = supervising(Page::Session);
    s.config.theme = "daylight".into();
    s.size = (720.0, 480.0);
    out.push(("light-supervisor-small", s));
    for (name, step, light, size) in [
        ("supervisor-tour-step1", 0, false, (1280.0, 800.0)),
        ("supervisor-tour-step2", 1, false, (1280.0, 800.0)),
        ("supervisor-tour-step5-light", 4, true, (1280.0, 800.0)),
        ("supervisor-tour-step6-small", 5, false, (720.0, 480.0)),
    ] {
        let mut s = supervising(Page::Conflicts);
        if light {
            s.config.theme = "daylight".into();
        }
        s.size = size;
        let panel = s.chrome.panel.as_mut().expect("panel");
        panel.start_tour();
        panel.set_tour_step(step);
        panel.rebuild(&s.view, 5000);
        out.push((name, s));
    }
    out.extend(readme::scenes());
    out
}

/// The changes panel over a session, with one file of each kind.
fn reviewing() -> Scene {
    let line = |kind, old, new, text: &str| DiffLine {
        kind,
        old,
        new,
        text: text.into(),
    };
    let file = |path: &str, kind, note, lines: Vec<DiffLine>| FileChange {
        path: path.into(),
        was: (kind == ChangeKind::Renamed).then(|| "src/token.rs".into()),
        kind,
        added: lines.iter().filter(|l| l.kind == LineKind::Added).count() as u32,
        removed: lines.iter().filter(|l| l.kind == LineKind::Removed).count() as u32,
        lines,
        note,
    };
    let mut lines = vec![
        line(LineKind::Hunk, None, Some(118), "impl Session {"),
        line(
            LineKind::Context,
            Some(118),
            Some(118),
            "    pub fn refresh(&mut self) -> Result<(), Error> {",
        ),
        line(
            LineKind::Removed,
            Some(119),
            None,
            "        let token = self.token.clone().unwrap();",
        ),
        line(
            LineKind::Added,
            None,
            Some(119),
            "        // A session without a token has nothing to refresh.",
        ),
        line(
            LineKind::Added,
            None,
            Some(120),
            "        let Some(token) = self.token.as_deref() else {",
        ),
        line(
            LineKind::Added,
            None,
            Some(121),
            "            return Err(Error::new(\"missing token\", 401));",
        ),
        line(LineKind::Added, None, Some(122), "        };"),
    ];
    for n in 0..60 {
        let (old, new) = (Some(120 + n), Some(123 + n));
        lines.push(line(
            LineKind::Context,
            old,
            new,
            "        self.store(token)?;",
        ));
    }
    let mut s = scene(true);
    let mut review = ReviewState::new(
        "p1".into(),
        "Refresh expired sessions".into(),
        "/work/api".into(),
        AgentKind::Claude,
        (4, 1),
    );
    review.show(Ok(Review {
        root: "/work/api".into(),
        branch: Some("feat/session-refresh".into()),
        files: vec![
            file("src/auth/session.rs", ChangeKind::Modified, None, lines),
            file(
                "src/auth/tokens.rs",
                ChangeKind::Renamed,
                Some("Only its name changed"),
                Vec::new(),
            ),
            file(
                "docs/screenshots/login.png",
                ChangeKind::Added,
                Some("Binary file"),
                Vec::new(),
            ),
        ],
        truncated: false,
    }));
    s.chrome.review = Some(review);
    s
}

#[test]
fn the_changes_panel_covers_the_workspace_and_offers_every_file() {
    let mut s = reviewing();
    for size in [(1280.0, 800.0), (720.0, 480.0)] {
        s.size = size;
        let (dl, out, _) = frame(&s);
        let top = |r: Rect| {
            let (x, y) = (r.x + r.w * 0.5, r.y + r.h * 0.5);
            let hit = out.hit_regions.iter().rev().find(|h| h.rect.contains(x, y));
            hit.expect("hit").target.clone()
        };
        for tab in hits_of(&out, |t| {
            matches!(t, HitTarget::Tab(_) | HitTarget::SessionRow(_))
        }) {
            assert!(
                matches!(
                    top(tab),
                    HitTarget::ReviewBackdrop
                        | HitTarget::ReviewCard
                        | HitTarget::ReviewFile(_)
                        | HitTarget::ReviewClose
                        | HitTarget::ReviewRefresh
                        | HitTarget::ReviewMention
                ),
                "{size:?}"
            );
        }
        let files = hits_of(&out, |t| matches!(t, HitTarget::ReviewFile(_)));
        assert_eq!(files.len(), 3, "{size:?}");
        assert_eq!(top(files[2]), HitTarget::ReviewFile(2));
        assert!(
            dl.glyphs
                .iter()
                .filter(|g| inside(files[0], g.rect))
                .count()
                > 8
        );
        let mention = hits_of(&out, |t| *t == HitTarget::ReviewMention);
        assert_eq!(mention.len(), 1);
    }
    // A shell takes no mentions.
    s.chrome.review.as_mut().unwrap().agent = AgentKind::Shell;
    let out = frame(&s).1;
    assert!(hits_of(&out, |t| *t == HitTarget::ReviewMention).is_empty());
}

#[test]
fn supervisor_navigation_can_reach_the_last_session_in_a_short_window() {
    let mut s = supervising(Page::Context);
    s.size = (720.0, 480.0);
    s.view.sessions[1].archived = true;
    let last = s.view.sessions.len() - 1;
    let target = |t: &HitTarget| *t == HitTarget::PanelSession(last);
    let before = frame(&s).1;
    assert!(hits_of(&before, target).is_empty());
    let panel = s.chrome.panel.as_mut().unwrap();
    panel.nav_scroll = f32::MAX;
    let after = frame(&s).1;
    assert_eq!(hits_of(&after, target).len(), 1);
    assert!(hits_of(&after, |t| *t == HitTarget::PanelSession(1)).is_empty());
    let controls = |t: &HitTarget| matches!(t, HitTarget::PanelButton(..));
    assert_eq!(hits_of(&after, controls), hits_of(&before, controls));
}

#[test]
fn the_supervisor_shows_every_page_and_its_buttons_can_be_reached() {
    for size in [(1280.0, 800.0), (720.0, 480.0)] {
        for page in Page::ALL {
            let mut s = supervising(page);
            s.size = size;
            let (dl, out, _) = frame(&s);
            let pages = hits_of(&out, |t| matches!(t, HitTarget::PanelPage(_)));
            assert_eq!(pages.len(), Page::ALL.len());
            let card = hits_of(&out, |t| *t == HitTarget::PanelCard)[0];
            assert!(dl.glyphs.iter().filter(|g| inside(card, g.rect)).count() > 100);
            // Everything under it is out of reach.
            let tab = hits_of(&out, |t| matches!(t, HitTarget::Tab(_)))[0];
            let (x, y) = (tab.x + tab.w * 0.5, tab.y + tab.h * 0.5);
            let top = out.hit_regions.iter().rev().find(|h| h.rect.contains(x, y));
            assert!(
                matches!(
                    top.unwrap().target,
                    HitTarget::PanelClose | HitTarget::PanelCard
                ),
                "{page:?} {size:?}"
            );
            for button in hits_of(&out, |t| matches!(t, HitTarget::PanelButton(..))) {
                assert!(
                    inside(card, [button.x, button.y, button.w, button.h]),
                    "{page:?}"
                );
            }
        }
    }
}

#[test]
fn the_supervisor_tour_balloons_fit_and_stay_interactive_at_every_step() {
    for size in [(1280.0, 800.0), (720.0, 480.0)] {
        for step in 0..crate::panel::TOUR_STEPS.len() {
            let mut s = supervising(Page::Conflicts);
            s.size = size;
            let panel = s.chrome.panel.as_mut().expect("panel");
            panel.start_tour();
            panel.set_tour_step(step);
            panel.rebuild(&s.view, 5000);

            let (dl, out, _) = frame(&s);
            let card = hits_of(&out, |t| *t == HitTarget::PanelCard)[0];
            let guide = hits_of(&out, |t| *t == HitTarget::PanelTourOpen);
            assert_eq!(guide.len(), 1, "step {step} {size:?}");
            assert!(inside(
                card,
                [guide[0].x, guide[0].y, guide[0].w, guide[0].h]
            ));

            let balloons = hits_of(&out, |t| *t == HitTarget::PanelTourCard);
            assert_eq!(balloons.len(), 1, "step {step} {size:?}");
            let balloon = balloons[0];
            assert!(
                inside(card, [balloon.x, balloon.y, balloon.w, balloon.h]),
                "balloon {balloon:?} outside card {card:?} at step {step} {size:?}"
            );
            assert!(
                dl.glyphs.iter().filter(|g| inside(balloon, g.rect)).count() > 25,
                "balloon text missing at step {step} {size:?}"
            );

            let next = hits_of(&out, |t| *t == HitTarget::PanelTourNext);
            assert_eq!(next.len(), 1, "Next/Done button at step {step} {size:?}");
            assert!(inside(
                balloon,
                [next[0].x, next[0].y, next[0].w, next[0].h]
            ));

            let close = hits_of(&out, |t| *t == HitTarget::PanelTourClose);
            let expected_close = if step == 0 { 2 } else { 1 };
            assert_eq!(close.len(), expected_close, "step {step} {size:?}");

            let back = hits_of(&out, |t| *t == HitTarget::PanelTourBack);
            assert_eq!(back.len(), usize::from(step > 0), "step {step} {size:?}");

            let dots = hits_of(&out, |t| matches!(t, HitTarget::PanelTourStep(_)));
            assert_eq!(
                dots.len(),
                crate::panel::TOUR_STEPS.len(),
                "step {step} {size:?}"
            );
            for dot in dots {
                assert!(inside(balloon, [dot.x, dot.y, dot.w, dot.h]));
            }
        }
    }
}

#[test]
fn only_the_counts_of_the_active_tab_open_the_changes() {
    let mut s = scene(false);
    s.view.sessions[0].git_branch = Some("main".into());
    s.view.sessions[0].git_added = 412;
    s.view.sessions[0].git_deleted = 96;
    let out = frame(&s).1;
    let chips = hits_of(&out, |t| matches!(t, HitTarget::TabChanges(_)));
    assert_eq!(chips.len(), 1);
    let tab = hits_of(&out, |t| *t == HitTarget::Tab(s.view.active_tab))[0];
    assert!(tab.contains(chips[0].x, chips[0].y + 2.0));
    assert!(chips[0].w < tab.w * 0.5, "the rest still selects the tab");
    s.view.sessions[0].git_added = 0;
    s.view.sessions[0].git_deleted = 0;
    let out = frame(&s).1;
    assert!(hits_of(&out, |t| matches!(t, HitTarget::TabChanges(_))).is_empty());
}

#[test]
fn connected_devices_can_be_disconnected_one_by_one() {
    let mut s = midnight_split();
    s.view.mirror_clients = 2;
    s.view.mirrors = mirrors();
    s.remote_list = true;
    let out = frame(&s).1;
    for id in [7, 9] {
        assert_eq!(
            hits_of(&out, |t| *t == HitTarget::MirrorDisconnect(id)).len(),
            1
        );
    }
}

#[test]
fn the_phone_sheet_offers_what_is_missing() {
    let mut s = midnight_split();
    s.remote_list = true;
    assert_eq!(
        hits_of(&frame(&s).1, |t| *t == HitTarget::PhoneOpen).len(),
        1
    );

    let mut checks = crate::phone_setup::tests::ready();
    checks.link = false;
    s.chrome.phone = Some(PhoneSetup {
        checks: Some(checks),
        ..Default::default()
    });
    let out = frame(&s).1;
    let offers = |action| hits_of(&out, |t| *t == HitTarget::Phone(action)).len();
    assert_eq!(offers(PhoneAction::CreateLink), 1);
    assert_eq!(offers(PhoneAction::CopyCommand), 1);
    assert_eq!(offers(PhoneAction::GetTailscale), 0);
}

#[test]
fn a_pane_sized_by_a_mirror_offers_this_windows_size() {
    let offered = |s: &Scene| hits_of(&frame(s).1, |t| *t == HitTarget::UseMySize).len();
    let mut s = scene(false);
    assert_eq!(offered(&s), 0, "nobody else is connected");
    s.view.mirrors = mirrors();
    assert_eq!(offered(&s), 1);
    // The mirror is attached, but this window was used last.
    s.view.mirrors[0].sizes_panes = false;
    assert_eq!(offered(&s), 0);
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

    let gallery_lang = std::env::var("RULO_GALLERY_LANG")
        .ok()
        .and_then(|lang| rulo_core::Language::parse(&lang));
    if let Some(parsed) = gallery_lang {
        rulo_core::i18n::set_lang(parsed);
    }
    let mut scenes = scenes();
    // Only these, as `Context,while-away`, when there is no need to look at all of them.
    if let Ok(only) = std::env::var("RULO_GALLERY_ONLY") {
        scenes.retain(|(name, _)| only.split(',').any(|o| o == *name));
    }
    if let Some(parsed) = gallery_lang {
        for (_, scene) in &mut scenes {
            scene.config.language = parsed;
        }
    }
    std::thread::scope(|scope| {
        for chunk in scenes.chunks(scenes.len().div_ceil(4).max(1)) {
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
fn an_agent_that_closed_a_menu_keeps_its_text_up_to_the_top_of_the_pane() {
    let mut s = scene(true);
    let pid = s.view.focused_pane_id().unwrap().to_string();
    let icons = IconAtlas::build();
    let mut atlas = GlyphAtlas::new(SCALE, &s.config.font_family, s.config.font_size);
    let mut draw = |s: &Scene| {
        let mut dl = DrawList::new();
        build(s, &mut dl, &mut atlas, &icons, 1.0);
        dl
    };
    let text: Vec<String> = (0..20).map(|n| format!("line {n}")).collect();
    let fg = CELL_COLOR_DEFAULT_FG;
    let lines: Vec<(&str, u32)> = text.iter().map(|l| (l.as_str(), fg)).collect();
    // The last 12 lines are on the screen, the 8 before them went to the scrollback.
    let mut sent = snapshot(&lines[8..], 60, 20);
    sent.spare_rows = snapshot(&lines[..8], 60, 8).cells;
    let whole = snapshot(&lines, 60, 20);
    let mut screen = |mode, snap: &CompactPaneSnapshot, filled: usize| {
        s.config.input_mode = mode;
        s.view.visible_panes.insert(pid.clone(), snap.clone());
        let changed = crate::ui::fill_agent_panes(&mut s.view, mode);
        assert_eq!(changed.len(), usize::from(filled > 0));
        assert_eq!(s.view.visible_panes[&pid].filled_rows, filled);
        draw(&s)
    };
    let warp = TerminalInputMode::Warp;
    assert!(screen(warp, &sent, 8).same_as(&screen(warp, &whole, 0)));
    // Without the command bar the screen starts at the top, like in any terminal.
    let classic = TerminalInputMode::Classic;
    let mut plain = sent.clone();
    plain.spare_rows.clear();
    assert!(screen(classic, &sent, 0).same_as(&screen(classic, &plain, 0)));
}

/// Replaces the focused pane's screen the way a daemon update does.
fn update_screen(
    s: &mut Scene,
    cache: &mut PaneCellCache,
    change: impl FnOnce(&mut CompactPaneSnapshot),
) {
    let pid = s.view.focused_pane_id().unwrap().to_string();
    let mut next = s.view.visible_panes[&pid].clone();
    change(&mut next);
    let old = s.view.visible_panes.insert(pid.clone(), next);
    cache.mark_pane_dirty(&pid, old.map(|o| o.cells));
}

#[test]
fn a_changed_row_leaves_the_other_rows_alone() {
    let mut s = scene(false);
    let icons = IconAtlas::build();
    let mut atlas = GlyphAtlas::new(SCALE, &s.config.font_family, s.config.font_size);
    let mut cache = PaneCellCache::default();
    let mut dl = DrawList::new();
    let mut check = |s: &Scene, cache: &mut PaneCellCache, at_most: usize, what: &str| {
        cache.rows_built = 0;
        build_cached(s, &mut dl, &mut atlas, &icons, 1.0, cache);
        let built = cache.rows_built;
        assert!(built <= at_most, "{what}: {built} rows built");
        let mut fresh = DrawList::new();
        build(s, &mut fresh, &mut atlas, &icons, 1.0);
        assert!(dl.same_as(&fresh), "{what}: differs from a full build");
    };
    check(&s, &mut cache, usize::MAX, "first frame");
    let cols = 120;
    update_screen(&mut s, &mut cache, |p| {
        p.cells[11 * cols + 2] = CompactCell('x', pack_ansi_color(2), pack_ansi_color(4), 1 << 2);
    });
    check(&s, &mut cache, 1, "one cell");
    update_screen(&mut s, &mut cache, |p| {
        p.cells[3 * cols] = CompactCell('🚀', CELL_COLOR_DEFAULT_FG, CELL_COLOR_DEFAULT_BG, 1 << 4);
        p.cells[3 * cols + 1] =
            CompactCell(' ', CELL_COLOR_DEFAULT_FG, CELL_COLOR_DEFAULT_BG, 1 << 5);
    });
    check(&s, &mut cache, 1, "an emoji");
    update_screen(&mut s, &mut cache, |p| p.cursor_row = 5);
    check(&s, &mut cache, 2, "the cursor moved");
    // Two updates between frames: the cache must compare against what it drew.
    update_screen(&mut s, &mut cache, |p| p.cells[7 * cols].0 = 'q');
    update_screen(&mut s, &mut cache, |p| p.cells[9 * cols].0 = 'q');
    check(&s, &mut cache, 2, "two updates");
    update_screen(&mut s, &mut cache, |p| p.cells.rotate_left(cols));
    check(&s, &mut cache, usize::MAX, "scrolled");
    cache.retain_panes(
        &s.view.sessions.iter().map(|x| x.pane_id.as_str()).collect(),
        |_| false,
    );
    check(&s, &mut cache, usize::MAX, "back on screen");
    s.config.theme = "midnight".into();
    update_screen(&mut s, &mut cache, |p| p.cells[0].0 = 'z');
    check(&s, &mut cache, usize::MAX, "another theme");
}

#[test]
fn a_narrow_window_keeps_the_new_tab_button_and_the_active_tab() {
    let mut s = scene(false);
    s.size = (820.0, 560.0);
    one_project(&mut s);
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
fn the_sound_menu_fits_the_smallest_window() {
    let mut s = scene(false);
    s.size = (720.0, 480.0);
    s.settings = Some(SettingsTab::Notifications);
    s.menu = Some(open_menu(
        context_menu::sound_menu_entries(AgentKind::Claude, "default"),
        (600.0, 400.0),
        0,
    ));
    let out = frame(&s).1;
    let items = hits_of(&out, |t| matches!(t, HitTarget::ContextMenuItem(_)));
    assert_eq!(items.len(), rulo_notify::AVAILABLE_SOUND_PRESETS.len());
    for (i, r) in items.iter().enumerate() {
        assert!(r.x >= 0.0 && r.x + r.w <= 720.0, "{r:?}");
        assert!(r.y >= 0.0 && r.y + r.h <= 480.0, "{r:?}");
        let overlaps =
            |o: &Rect| r.x < o.x + o.w && o.x < r.x + r.w && r.y < o.y + o.h && o.y < r.y + r.h;
        assert!(!items[i + 1..].iter().any(overlaps), "{r:?}");
    }
}

#[test]
fn every_notification_event_has_its_own_switch() {
    let mut s = scene(false);
    s.settings = Some(SettingsTab::Notifications);
    let out = frame(&s).1;
    for want in [
        HitTarget::SettingsToggleComplete,
        HitTarget::SettingsToggleBlocked,
        HitTarget::SettingsToggleFocusedApprovals,
        HitTarget::SettingsToggleBalloons,
        HitTarget::SettingsBalloonDec,
        HitTarget::SettingsBalloonInc,
        HitTarget::SettingsToggleFailed,
        HitTarget::SettingsToggleRateLimit,
        HitTarget::SettingsToggleStalled,
    ] {
        let found = hits_of(&out, |t| *t == want);
        assert_eq!(found.len(), 1, "{want:?}");
    }
}

#[test]
fn every_settings_tab_scrolls_exactly_to_its_last_control() {
    use crate::ui::HitTarget;
    let last_icon = crate::app_icon::VARIANTS.last().expect("app icons").name;
    let is_last = |tab: SettingsTab, t: &HitTarget| match tab {
        SettingsTab::Appearance => matches!(t, HitTarget::SettingsAppIcon(n) if n == last_icon),
        SettingsTab::Notifications => {
            matches!(t, HitTarget::SettingsPickAgentSound(AgentKind::Gemini))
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
fn the_top_bar_only_offers_to_leave_focus() {
    let mut s = scene(true);
    let switches = |s: &Scene| {
        hits_of(&frame(s).1, |t| {
            matches!(t, HitTarget::ToggleActivity | HitTarget::ToggleFocus)
        })
        .len()
    };
    assert_eq!(switches(&s), 0);
    s.chrome.toggle_focus(&s.view);
    assert_eq!(switches(&s), 1, "Focus needs a visible way out");
    s.chrome.toggle_focus(&s.view);
    s.chrome.toggle_activity(&s.view);
    assert_eq!(
        switches(&s),
        1,
        "Activity has its own button in the sidebar"
    );
}

#[test]
fn expanded_filters_keep_their_moving_icons_and_no_quick_actions() {
    let mut s = scene(false);
    s.config.theme = "midnight".into();
    let theme = theme_from_config(&s.config);
    let (dl, out, icons) = frame(&s);
    let filters = hits_of(&out, |t| {
        matches!(
            t,
            HitTarget::FilterAll | HitTarget::FilterWaiting | HitTarget::FilterWorking
        )
    });
    assert_eq!(filters.len(), 3);
    for r in filters {
        assert_eq!(dl.icons.iter().filter(|i| inside(r, i.rect)).count(), 1);
    }
    assert_eq!(ambient_interval(&s).map(|ms| ms <= 155), Some(true));
    for expanded in [true, false] {
        s.chrome.sidebar_expanded = expanded;
        let out = frame(&s).1;
        let quick = |t: &HitTarget| matches!(t, HitTarget::NewSessionBtn | HitTarget::SearchBox);
        assert!(hits_of(&out, quick).is_empty(), "expanded: {expanded}");
    }
    // The shortcut opens the field, and it stays while it filters the list.
    s.chrome.sidebar_expanded = true;
    let list_top = |s: &Scene| frame(s).1.sidebar_list_rect.expect("list").y;
    let closed = list_top(&s);
    s.chrome.search_focused = true;
    assert_eq!(list_top(&s), closed + 40.0);
    s.chrome.search_focused = false;
    s.chrome.search_query = "retry".into();
    assert_eq!(
        hits_of(&frame(&s).1, |t| *t == HitTarget::SearchBox).len(),
        1
    );
    let uv = icons.uv(crate::icons::IconId::Bell);
    let bell = dl
        .icons
        .iter()
        .find(|i| i.uv == [uv.u, uv.v, uv.w, uv.h])
        .unwrap();
    let want = theme.accent_orange;
    assert_eq!(bell.color[..3], [want.r, want.g, want.b]);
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
        .filter(|h| matches!(h.target, crate::ui::HitTarget::SelectProject(_)))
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
            let end = last.y + last.h * 0.5;
            q.params[0] > 4.0
                && w > 4.0
                && x > header.x
                && x < first.x
                && y <= first.y
                && (y + h - end).abs() < 0.5
        });
        let clip = guide.expect("no guide line under the project").clip_rect;
        assert!(clip[0] + clip[2] <= last.x, "the guide runs into the row");
    }
}

#[test]
fn project_scroll_returns_after_switching_spaces() {
    let mut s = scene(false);
    let mut other = workspace(false);
    other.active_tab = 4;
    s.chrome.sidebar_scroll = 88.0;
    s.chrome.project_changed(&s.view, &other);
    s.chrome.sidebar_scroll = 320.0;
    s.chrome.project_changed(&other, &s.view);
    assert_eq!(s.chrome.sidebar_scroll, 88.0);
}

#[test]
fn appearance_has_both_presets_and_gates_material_controls() {
    let mut s = scene(false);
    s.settings = Some(SettingsTab::Appearance);
    let out = frame(&s).1;
    for preset in ["daylight", "rulo-dark"] {
        assert!(
            out.hit_regions
                .iter()
                .any(|h| matches!(&h.target,HitTarget::SettingsTheme(name) if name==preset))
        );
    }
    let buttons =
        |out: &UiFrameOutput| hits_of(out, |t| matches!(t, HitTarget::SettingsGlass(_))).len();
    let supported = buttons(&out) > 0;
    // One switch turns the material on, and only then its eight choices can be used.
    assert_eq!(buttons(&out), if supported { 1 } else { 0 });
    s.config.glass.enabled = true;
    let out = frame(&s).1;
    assert_eq!(buttons(&out), if supported { 9 } else { 0 });
    let turns_off = |t: &HitTarget| matches!(t, HitTarget::SettingsGlass(g) if !g.enabled);
    assert_eq!(
        hits_of(&out, turns_off).len(),
        if supported { 1 } else { 0 }
    );
}

#[test]
fn activity_orders_review_before_done_and_restores_the_original_workspace() {
    let mut s = scene(true);
    s.chrome.sidebar_scroll = 72.0;
    s.chrome.sidebar_expanded = false;
    s.chrome.toggle_activity(&s.view);
    assert!(s.chrome.sidebar_expanded);
    assert_eq!(s.chrome.sidebar_scroll, 0.0);
    let (_, out, _) = frame(&s);
    let ids: Vec<_> = out
        .hit_regions
        .iter()
        .filter_map(|hit| match &hit.target {
            HitTarget::ActivityRow(id) => Some(id.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(ids, ["p2", "p5", "p4"]);
    s.view.active_tab = 2;
    assert_eq!(s.chrome.toggle_activity(&s.view).as_deref(), Some("p1"));
    assert_eq!(s.chrome.sidebar_scroll, 72.0);
    assert!(!s.chrome.sidebar_expanded);
}

#[test]
fn focus_is_reversible_without_mutating_the_split() {
    let mut s = scene(true);
    s.chrome.toggle_focus(&s.view);
    assert!(!s.chrome.sidebar_expanded);
    assert_eq!(frame(&s).1.pane_rects.len(), 1);
    assert_eq!(s.chrome.toggle_focus(&s.view).as_deref(), Some("p1"));
    assert!(s.chrome.sidebar_expanded);
    assert_eq!(frame(&s).1.pane_rects.len(), 2);
}

#[test]
fn an_idle_shell_takes_one_line() {
    let (_, out, _) = frame(&scene(false));
    assert!(row_of(&out, "p3").h < row_of(&out, "p1").h - 8.0);
}

#[test]
fn pane_headers_show_right_aligned_status_and_shell() {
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
                dl.glyphs.iter().any(|g| inside(right, g.rect)),
                "{status:?}: missing split header detail"
            );
        }
        assert_eq!(headers, 2);
    }
}

#[test]
fn a_working_pane_has_a_loading_border() {
    use crate::renderer::loading_border_mode;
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
                .filter(|q| {
                    q.ring_params[0] == loading_border_mode(s.config.working_animation_style)
                })
                .copied()
                .collect();
            (found, pane)
        };
        let (a, pane) = borders(&s, 1.0);
        assert_eq!(a.len(), 1, "split {split}");
        assert_eq!(a[0].params[0], 0.0, "square loading border");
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
fn the_working_animation_can_be_chosen_or_turned_off() {
    use crate::renderer::loading_border_mode;
    // The mark in the sidebar is not a loading border.
    let modes = |s: &Scene| -> Vec<f32> {
        let (dl, _, _) = frame(s);
        let all = dl.quads.iter().map(|q| q.ring_params[0]);
        all.filter(|m| *m > 6.5).collect()
    };
    let mut s = scene(false);
    for style in WorkingAnimation::ALL {
        s.config.working_animation_style = style;
        assert_eq!(modes(&s), [loading_border_mode(style)]);
    }
    s.config.working_animation = false;
    assert!(modes(&s).is_empty());

    // The settings show every one, moving only while they are on.
    s.settings = Some(SettingsTab::Panes);
    for on in [true, false] {
        s.config.working_animation = on;
        let (_, out, _) = frame(&s);
        assert_eq!(out.settings_move, on);
        for style in WorkingAnimation::ALL {
            let shown = hits_of(&out, |t| *t == HitTarget::SettingsWorkingStyle(style));
            assert_eq!(shown.len(), 1, "{style:?}");
        }
        let switch = hits_of(&out, |t| *t == HitTarget::SettingsToggleWorking);
        assert_eq!(switch.len(), 1);
    }
    s.config.working_animation = true;
    s.reduce_motion = true;
    assert!(!frame(&s).1.settings_move);
}

/// Several moments of each working animation, one row for each.
#[test]
#[ignore = "writes a PNG file for visual review; needs a Metal GPU"]
fn render_working_animations() {
    let dir = std::path::PathBuf::from(std::env::var("RULO_GALLERY_DIR").expect("a directory"));
    let icons = IconAtlas::build();
    let gpu = OffscreenRenderer::new(&icons).expect("Metal device");
    let light = std::env::var("RULO_GALLERY_LIGHT").is_ok();
    let theme = rulo_core::themes::theme_by_name(if light { "daylight" } else { "midnight" });
    let (w, h, gap) = (400.0, 220.0, 16.0);
    let mut dl = DrawList::new();
    let rows = WorkingAnimation::ALL.len() as f32;
    let size = (4.0 * (w + gap) + gap, rows * (h + gap) + gap);
    dl.rect(Rect::new(0.0, 0.0, size.0, size.1), theme.terminal_bg, None);
    let [r, g, b] = AgentKind::Claude.brand_rgb();
    for (row, style) in WorkingAnimation::ALL.into_iter().enumerate() {
        for (col, phase) in [0.1, 0.35, 0.6, 0.85].into_iter().enumerate() {
            let (x, y) = (col as f32 * (w + gap) + gap, row as f32 * (h + gap) + gap);
            let ink = theme.visible_mark(Rgba::new(r, g, b, 1.0));
            dl.loading_border(style, Rect::new(x, y, w, h), 0.0, 1.75, ink, phase, None);
        }
    }
    let mut atlas = GlyphAtlas::new(SCALE, "Menlo", 13.0);
    let (w, h, rgba) = gpu.render(&dl, &mut atlas, size, SCALE);
    let file = std::fs::File::create(dir.join("working.png")).expect("png file");
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let written = enc.write_header();
    written
        .and_then(|mut to| to.write_image_data(&rgba))
        .expect("png encode");
}

#[test]
fn reduced_motion_keeps_working_agents_still() {
    use crate::renderer::loading_border_mode;
    let mut s = compact();
    s.reduce_motion = true;
    let (dl, _, _) = frame(&s);
    assert!(
        dl.quads
            .iter()
            .all(|q| q.ring_params[0] < loading_border_mode(WorkingAnimation::Comet))
    );
    assert_eq!(ambient_interval(&s), None);
}

/// Every scene, in both languages, with the atlas its text was drawn from.
fn each_scene(mut look: impl FnMut(&str, &Scene, &DrawList, &mut GlyphAtlas, &IconAtlas)) {
    let icons = IconAtlas::build();
    for lang in [rulo_core::Language::Es, rulo_core::Language::En] {
        rulo_core::i18n::set_lang(lang);
        for (name, mut s) in scenes() {
            s.config.language = lang;
            let mut atlas = GlyphAtlas::new(SCALE, &s.config.font_family, s.config.font_size);
            let mut dl = DrawList::new();
            build(&s, &mut dl, &mut atlas, &icons, 1.0);
            look(&format!("{name} ({lang:?})"), &s, &dl, &mut atlas, &icons);
        }
    }
}

#[test]
fn no_screen_marks_its_text_with_checks_crosses_or_dots() {
    let mut found = std::collections::BTreeMap::<String, Vec<String>>::new();
    each_scene(|name, _, dl, atlas, _| {
        for (what, ch) in [
            ("separator", '·'),
            ("check", '\u{f00c}'),
            ("cross", '\u{f00d}'),
            ("warning", '\u{f071}'),
            ("clock", '\u{f017}'),
        ] {
            // The terminal has faces of its own: what an agent prints is not ours.
            let drawn = [FontFace::UiTiny, FontFace::UiSmall, FontFace::UiMedium]
                .map(|face| atlas.get_or_rasterize(face, ch))
                .iter()
                .map(|g| [g.uv_x, g.uv_y, g.uv_w, g.uv_h])
                .any(|uv| dl.glyphs.iter().any(|d| d.uv == uv));
            if drawn {
                found.entry(what.into()).or_default().push(name.into());
            }
        }
    });
    assert!(found.is_empty(), "{found:#?}");
}

#[test]
fn a_status_is_never_a_check_or_a_cross() {
    let mut found = Vec::new();
    each_scene(|name, s, dl, _, icons| {
        let accent = theme_from_config(&s.config).accent_orange;
        for icon in [LineIcon::CheckCircle, LineIcon::XCircle] {
            let uv = icons.uv(IconId::Line(icon));
            let uv = [uv.u, uv.v, uv.w, uv.h];
            // As the picture of a page, a setting or a menu entry it keeps the ink of its text,
            // and the accent on the page that is open.
            let colored = |c: [f32; 4]| {
                let most = c[0].max(c[1]).max(c[2]);
                most - c[0].min(c[1]).min(c[2]) > 0.25 && c[..3] != [accent.r, accent.g, accent.b]
            };
            if dl.icons.iter().any(|i| i.uv == uv && colored(i.color)) {
                found.push(format!("{icon:?} in {name}"));
            }
        }
    });
    assert!(found.is_empty(), "{found:#?}");
}

#[test]
fn a_settled_status_starts_under_its_title() {
    let s = scene(false);
    let (dl, out, _) = frame(&s);
    let left = |pane: &str, line: usize| {
        let row = row_of(&out, pane);
        let half = Rect::new(
            row.x + 24.0,
            row.y + row.h * 0.5 * line as f32,
            row.w - 24.0,
            row.h * 0.5,
        );
        let xs = dl.glyphs.iter().map(|g| g.rect);
        xs.filter(|r| half.contains(r[0], r[1] + r[3] * 0.5))
            .map(|r| r[0])
            .fold(f32::MAX, f32::min)
    };
    for pane in ["p2", "p4", "p5"] {
        let (title, status) = (left(pane, 0), left(pane, 1));
        assert!((title - status).abs() < 2.5, "{pane}: {title} and {status}");
    }
}

/// The page of the Supervisor, right of its navigation and between its header and footer.
fn supervisor_body(out: &UiFrameOutput) -> Rect {
    let card = hits_of(out, |t| *t == HitTarget::PanelCard)[0];
    let nav = hits_of(out, |t| matches!(t, HitTarget::PanelPage(_)))[0];
    let x = nav.x + nav.w + 8.0;
    Rect::new(x, card.y + 50.0, card.x + card.w - x, card.h - 86.0)
}

#[test]
fn only_a_status_that_needs_action_gets_a_pill() {
    for (page, pills) in [
        (Page::Session, 0),
        (Page::Checks, 0),
        (Page::Processes, 0),
        (Page::Conflicts, 0),
        // High risk of running out.
        (Page::Usage, 1),
        // Partly.
        (Page::Agents, 1),
    ] {
        let mut s = supervising(page);
        s.size = (1280.0, 1400.0);
        let (dl, out, _) = frame(&s);
        let body = supervisor_body(&out);
        let drawn = dl
            .quads
            .iter()
            .filter(|q| inside(body, q.rect) && q.rect[3] == 20.0 && q.params[0] == 6.0)
            .count();
        assert_eq!(drawn, pills, "{page:?}");
    }
}

#[test]
fn every_mark_of_the_supervisor_sits_on_one_column() {
    for page in [Page::Session, Page::Checks, Page::Agents, Page::Conflicts] {
        let mut s = supervising(page);
        s.size = (1280.0, 1400.0);
        let (dl, out, _) = frame(&s);
        let body = supervisor_body(&out);
        let left = |r: [f32; 4]| inside(body, r) && r[0] < body.x + 60.0;
        let dots = dl.quads.iter().map(|q| q.rect);
        let dots = dots.filter(|r| left(*r) && r[2] == 4.0 && r[3] == 4.0);
        let icons = dl.icons.iter().map(|i| i.rect);
        let icons = icons.filter(|r| left(*r) && r[2] == 16.0);
        let centers = |all: Vec<[f32; 4]>| -> Vec<f32> {
            all.iter().map(|r| (r[0] + r[2] * 0.5).round()).collect()
        };
        let (dots, icons) = (centers(dots.collect()), centers(icons.collect()));
        assert!(!dots.is_empty() && !icons.is_empty(), "{page:?}");
        assert!(
            dots.iter().chain(&icons).all(|x| *x == dots[0]),
            "{page:?}: dots {dots:?}, icons {icons:?}"
        );
    }
}

#[test]
fn a_yes_or_no_of_a_task_is_a_switch() {
    let mut s = supervising(Page::Tasks);
    s.size = (1280.0, 1400.0);
    let (_, out, _) = frame(&s);
    let switches = hits_of(&out, |t| matches!(t, HitTarget::PanelButton(..)))
        .iter()
        .filter(|r| r.w == 44.0 && r.h == 22.0)
        .count();
    // Whether it may start by itself, and the four tasks it can wait for.
    assert_eq!(switches, 5);
}

#[test]
fn command_blocks_and_palettes_have_no_side_stripe() {
    for name in ["warp", "history-found", "completions"] {
        let (_, s) = scenes().into_iter().find(|(n, _)| *n == name).unwrap();
        let (dl, _, _) = frame(&s);
        if name != "warp" {
            // The fill of the selected row is what tells which one it is.
            let accent = theme_from_config(&s.config).accent_orange.with_alpha(0.15);
            assert!(
                dl.quads
                    .iter()
                    .any(|q| q.params[0] == 7.0 && q.color == accent.to_array()),
                "{name}: no row is selected"
            );
        }
        let stripes = dl
            .quads
            .iter()
            .filter(|q| q.rect[2] == 2.5 && q.params[0] == 1.25)
            .filter(|q| q.rect[0] + 20.0 < s.size.0 && q.rect[3] > 12.0)
            .count();
        assert_eq!(stripes, 0, "{name}");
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

fn compact() -> Scene {
    let mut s = scene(false);
    s.chrome.sidebar_expanded = false;
    s
}

/// Hit rectangles whose target satisfies `want`, in the order they were registered.
fn hits_of(out: &UiFrameOutput, want: impl Fn(&HitTarget) -> bool) -> Vec<Rect> {
    out.hit_regions
        .iter()
        .filter(|h| want(&h.target))
        .map(|h| h.rect)
        .collect()
}

#[test]
fn the_rail_lists_each_session_under_its_project() {
    let (_, out, _) = frame(&compact());
    let mut rows: Vec<(f32, String)> = out
        .hit_regions
        .iter()
        .filter_map(|h| match &h.target {
            HitTarget::SelectProject(id) => Some((h.rect.y, id.clone())),
            HitTarget::SessionRow(id) => Some((h.rect.y, id.clone())),
            _ => None,
        })
        .collect();
    rows.sort_by(|a, b| a.0.total_cmp(&b.0));
    let order: Vec<&str> = rows.iter().map(|(_, id)| id.as_str()).collect();
    assert_eq!(
        order,
        [
            "gateway-api",
            "p1",
            "p2",
            "p3",
            "storefront",
            "p4",
            "p5",
            "p6"
        ]
    );
}

#[test]
fn the_rail_draws_no_boxes_at_rest() {
    let mut s = compact();
    for status in [
        AgentStatus::Idle,
        AgentStatus::Done,
        AgentStatus::Blocked,
        AgentStatus::Failed,
    ] {
        set_status(&mut s, status);
        let (dl, out, _) = frame(&s);
        let rings_top = hits_of(&out, |t| matches!(t, HitTarget::QuickAgent(_)))[0].y;
        let boxes = dl
            .quads
            .iter()
            .filter(|q| q.rect[0] + q.rect[2] < 48.0 && q.rect[2] < 47.0)
            .filter(|q| q.rect[1] > 40.0 && q.rect[1] + q.rect[3] < rings_top)
            .filter(|q| q.params[1] > 0.0 && q.border_color[3] > 0.0)
            .count();
        assert_eq!(boxes, 0, "{status:?}");
    }
}

#[test]
fn the_rail_animates_only_while_an_agent_works() {
    let mut s = compact();
    assert_eq!(ambient_interval(&s), Some(crate::ui::AMBIENT_ANIM_MS));
    set_status(&mut s, AgentStatus::Done);
    s.view.sessions[0].background_tasks = 2;
    assert_eq!(ambient_interval(&s), None);
}

#[test]
fn sidebar_scrolling_stops_at_the_last_session() {
    for expanded in [false, true] {
        let mut s = scene(false);
        s.chrome.sidebar_expanded = expanded;
        assert_eq!(frame(&s).1.sidebar_max_scroll, 0.0, "expanded {expanded}");
        s.size = (820.0, 480.0);
        let max = frame(&s).1.sidebar_max_scroll;
        assert!(max > 0.0, "expanded {expanded}");
        s.chrome.sidebar_scroll = max;
        let (_, out, _) = frame(&s);
        let last = *hits_of(&out, |t| *t == HitTarget::SessionRow("p6".into()))
            .first()
            .expect("last session on screen");
        let list = out.sidebar_list_rect.unwrap();
        assert!(last.y + last.h <= list.y + list.h, "expanded {expanded}");
    }
}

#[test]
fn footer_rings_keep_their_numbers_and_the_sidebar_margin() {
    let widths = [190.0, 230.0, 260.0, 276.0, 440.0];
    for (width, count) in widths.into_iter().flat_map(|w| [(w, 4), (w, 5)]) {
        let mut s = scene(false);
        s.config.sidebar_quotas = rulo_core::config::QUOTA_AGENTS[..count].to_vec();
        s.chrome.sidebar_width = width;
        let (dl, out, _) = frame(&s);
        let rings = hits_of(&out, |t| matches!(t, HitTarget::QuickAgent(_)));
        assert_eq!(rings.len(), count);
        assert!(rings[0].x >= 8.0, "width {width}: {:?}", rings[0]);
        let last = rings[count - 1];
        assert!(
            last.x + last.w <= width - 8.0,
            "width {width}, {count} rings"
        );
        let r = rings[0];
        let around = Rect::new(0.0, r.y, r.x + r.w, r.h + 12.0);
        let numbers = dl.glyphs.iter().filter(|g| inside(around, g.rect)).count();
        // Five rings in the narrowest sidebar only have room for the tighter window's number.
        let digits = if count == 5 && width < 200.0 { 2 } else { 4 };
        assert!(
            numbers >= digits,
            "width {width}, {count} rings: {numbers} digits"
        );
    }
}

/// Puts every tab in the last project, so the strip has to hide some.
fn one_project(s: &mut Scene) {
    for tab in &mut s.view.tabs {
        tab.space_id = "storefront".into();
    }
}

/// Six tabs in a small window, with hidden ones on both sides of the active tab.
fn hidden_tabs() -> Scene {
    let mut s = scene(false);
    s.size = (820.0, 560.0);
    one_project(&mut s);
    s.view.active_tab = 3;
    s.config.sidebar_quotas = vec![AgentKind::Claude];
    s
}

#[test]
fn the_keyboard_visits_hidden_tabs_and_quota_rings_in_order() {
    let mut s = hidden_tabs();
    assert_eq!(s.view.tabs.len(), 6);
    let (_, out, _) = frame(&s);
    let order: Vec<_> = out.controls.iter().map(|(c, _)| *c).collect();
    assert_eq!(
        order,
        [
            ChromeControl::TabsBefore,
            ChromeControl::TabsAfter,
            ChromeControl::Quota(AgentKind::Claude)
        ]
    );
    for (control, want) in out.controls.iter().zip([true, true, false]) {
        assert_eq!(matches!(control.1, HitTarget::Tab(_)), want);
        assert!(out.hit_regions.iter().any(|h| h.target == control.1));
    }
    // The tab Enter opens is the nearest hidden one on each side.
    let shown: Vec<usize> = out.tab_rects.iter().map(|(idx, _)| *idx).collect();
    assert_eq!(out.controls[0].1, HitTarget::Tab(shown[0] - 1));
    assert_eq!(
        out.controls[1].1,
        HitTarget::Tab(shown[shown.len() - 1] + 1)
    );

    for want in [order[0], order[1], order[2], order[0]] {
        s.chrome.step_control_focus(&out.controls, true);
        assert_eq!(s.chrome.control_focus, Some(want));
    }
    s.chrome.step_control_focus(&out.controls, false);
    assert_eq!(s.chrome.control_focus, Some(order[2]));
    s.chrome.step_control_focus(&[], true);
    assert_eq!(s.chrome.control_focus, None);
}

#[test]
fn a_focused_control_shows_an_outline_and_its_details() {
    for expanded in [true, false] {
        let mut s = hidden_tabs();
        s.chrome.sidebar_expanded = expanded;
        let (rest, out, _) = frame(&s);
        assert!(!out.controls.is_empty());
        for (control, target) in out.controls.clone() {
            s.chrome.control_focus = Some(control);
            let (dl, focused, _) = frame(&s);
            assert!(
                dl.glyphs.len() > rest.glyphs.len() + 10,
                "{control:?}: no details"
            );
            let at = hits_of(&focused, |t| *t == target)[0];
            let outlined = |dl: &DrawList| {
                dl.quads
                    .iter()
                    .filter(|q| q.rect == [at.x, at.y, at.w, at.h] && q.border_color[3] > 0.0)
                    .count()
            };
            assert_eq!(outlined(&rest), 0, "{control:?}");
            assert_eq!(outlined(&dl), 1, "{control:?}, expanded {expanded}");
            assert_eq!(focused.controls, out.controls, "focus changes nothing else");
        }
    }
}

#[test]
fn a_missing_quota_does_not_read_as_zero() {
    for count in [1, 5] {
        let digits = |s: &Scene| {
            let (dl, out, _) = frame(s);
            let rings = hits_of(&out, |t| matches!(t, HitTarget::QuickAgent(_)));
            assert_eq!(rings.len(), count);
            let r = rings[0];
            let numbers = Rect::new(r.x - 8.0, r.y + 36.0, r.w + 16.0, 20.0);
            dl.glyphs.iter().filter(|g| inside(numbers, g.rect)).count()
        };
        let mut s = scene(false);
        let agents = &rulo_core::config::QUOTA_AGENTS[..count];
        s.config.sidebar_quotas = agents.to_vec();
        let used_up = QuotaWindow {
            used_percent: 100.0,
            resets_in: None,
            resets_at: None,
        };
        let quota = s.view.quotas.entry(agents[0]).or_default();
        quota.five_hour = Some(used_up.clone());
        quota.weekly = Some(used_up);
        assert!(digits(&s) >= 1, "{count} rings: a used-up quota reads 0");
        s.view.quotas.clear();
        assert_eq!(digits(&s), 0, "{count} rings: no reading, no number");
    }
}

#[test]
fn a_new_version_shows_above_the_footer_until_it_is_dealt_with() {
    for expanded in [true, false] {
        let mut s = scene(false);
        s.chrome.sidebar_expanded = expanded;
        let notice = |s: &Scene| hits_of(&frame(s).1, |t| *t == HitTarget::UpdateNotice);
        assert!(notice(&s).is_empty(), "expanded {expanded}");
        s.chrome.update = Some("9.9.9".into());
        let out = frame(&s).1;
        let list = out.sidebar_list_rect.expect("session list");
        let [row] = notice(&s)[..] else {
            panic!("expanded {expanded}: one notice");
        };
        assert!(
            row.y >= list.y + list.h,
            "expanded {expanded}: over the list"
        );
        for ring in hits_of(&out, |t| matches!(t, HitTarget::QuickAgent(_))) {
            assert!(
                row.y + row.h <= ring.y || ring.y + ring.h <= row.y,
                "expanded {expanded}: over a quota ring"
            );
        }
    }
}

/// The sample session, back after a while.
fn away() -> Scene {
    let mut s = scene(false);
    s.view.supervision = 1;
    s.view.sessions[0].status = AgentStatus::Done;
    s.view.sessions[0].status_detail = "Done".into();
    s.view.sessions[0].work = Some(WorkBrief {
        away: Some(rulo_core::briefing::Briefing {
            away_secs: 42 * 60,
            objective: "Refactor the session store so that it survives a restart".into(),
            done: vec![
                "Move the store behind a trait".into(),
                "Edited 7 files, the last one src/session/store.rs".into(),
                "Passed: cargo test, cargo clippy".into(),
            ],
            pending: vec!["Migrate the old sessions".into()],
            attention: Some("Allow running the migration?".into()),
        }),
        ..WorkBrief::default()
    });
    s
}

#[test]
fn coming_back_shows_a_card_that_fits_and_goes_away() {
    let mut s = away();
    let pane = s.view.sessions[0].pane_id.clone();
    for size in [(1280.0, 800.0), (720.0, 480.0)] {
        s.size = size;
        let out = frame(&s).1;
        let card = hits_of(&out, |t| *t == HitTarget::BriefingCard)[0];
        assert!(card.x >= 0.0 && card.x + card.w <= size.0, "{card:?}");
        assert!(card.y >= 0.0 && card.y + card.h <= size.1, "{card:?}");
        for target in [
            HitTarget::BriefingClose(pane.clone()),
            HitTarget::BriefingChanges(pane.clone()),
            HitTarget::BriefingDetails(pane.clone()),
        ] {
            assert_eq!(hits_of(&out, |t| *t == target).len(), 1, "{target:?}");
        }
    }
    s.view.sessions[0].work = None;
    assert!(hits_of(&frame(&s).1, |t| *t == HitTarget::BriefingCard).is_empty());
}

#[test]
fn a_limit_and_a_compaction_offer_the_context() {
    let context = |s: &Scene, at: usize| {
        let pane = Some(s.view.sessions[at].pane_id.clone());
        let wanted = HitTarget::SupervisorNotice(Page::Context, pane);
        !hits_of(&frame(s).1, |t| *t == wanted).is_empty()
    };
    let mut s = scene(false);
    s.view.supervision = 1;
    s.view.sessions[1].work = Some(WorkBrief {
        at_risk: Some(3),
        ..WorkBrief::default()
    });
    assert!(context(&s, 1) && !context(&s, 0));
    s.view.sessions[0].status = AgentStatus::RateLimited;
    assert!(
        context(&s, 0) && !context(&s, 1),
        "a stopped task goes first"
    );
    // Without anywhere to go there is nothing to offer.
    s.view.quotas.clear();
    assert!(!context(&s, 0));
}

#[test]
fn unusual_use_is_told_after_the_conflicts() {
    let told = |s: &Scene, page: Page| {
        !hits_of(&frame(s).1, |t| {
            *t == HitTarget::SupervisorNotice(page, None)
        })
        .is_empty()
    };
    let mut s = scene(false);
    assert!(!told(&s, Page::Usage));
    let quota = s.view.quotas.get_mut(&AgentKind::Claude).unwrap();
    quota.pace = Some(rulo_core::usage::Pace {
        sudden: Some((18, 12)),
        ..Default::default()
    });
    assert!(told(&s, Page::Usage));
    s.view.conflicts = crate::panel::tests::conflicts();
    assert!(told(&s, Page::Conflicts) && !told(&s, Page::Usage));
}

#[test]
fn a_dot_tells_which_sessions_finished() {
    let dots = |s: &Scene, color: rulo_core::Rgba| {
        let (dl, out, _) = frame(s);
        let row = hits_of(&out, |t| *t == HitTarget::SessionRow("p4".into()))[0];
        let dots = dl.quads.iter().filter(|q| q.rect[2] < 7.0);
        dots.filter(|q| inside(row, q.rect) && q.color == color.to_array())
            .count()
    };
    for expanded in [true, false] {
        let mut s = scene(false);
        s.chrome.sidebar_expanded = expanded;
        let theme = theme_from_config(&s.config);
        let at = s.view.sessions.iter().position(|s| s.pane_id == "p4");
        let at = at.unwrap();
        assert_eq!(dots(&s, theme.status_done), 1, "expanded {expanded}");
        let brief = |verified| {
            Some(WorkBrief {
                verified,
                ..WorkBrief::default()
            })
        };
        s.view.sessions[at].work = brief(Some(Level::Unverified));
        assert_eq!(dots(&s, theme.status_done), 1, "it finished all the same");
        s.view.sessions[at].work = brief(Some(Level::Failed));
        assert_eq!(dots(&s, theme.status_done), 0);
        assert_eq!(dots(&s, theme.status_failed), 1);
        s.view.sessions[at].work = None;
        s.view.sessions[at].status = AgentStatus::Idle;
        assert_eq!(dots(&s, theme.status_done), 0, "nothing was asked of it");
    }
}

#[test]
fn how_far_work_was_verified_is_in_its_details() {
    let mut s = scene(false);
    let row = row_of(&frame(&s).1, "p4");
    s.mouse = (row.x + 60.0, row.y + 10.0);
    let glyphs = |s: &Scene| frame(s).0.glyphs.len();
    let at = s.view.sessions.iter().position(|s| s.pane_id == "p4");
    let at = at.unwrap();
    let silent = glyphs(&s);
    let brief = |verified| {
        Some(WorkBrief {
            verified,
            ..WorkBrief::default()
        })
    };
    s.view.sessions[at].work = brief(None);
    assert_eq!(glyphs(&s), silent, "it changed nothing");
    s.view.sessions[at].work = brief(Some(Level::Unverified));
    assert!(glyphs(&s) > silent);
    s.mouse = (-1.0, -1.0);
    let judged = glyphs(&s);
    s.view.sessions[at].work = brief(None);
    assert_eq!(glyphs(&s), judged, "the row itself says nothing of it");
}

#[test]
fn a_conflict_goes_before_other_notices_and_leads_to_its_page() {
    for expanded in [true, false] {
        let mut s = scene(false);
        s.chrome.sidebar_expanded = expanded;
        s.chrome.update = Some("9.9.9".into());
        s.view.conflicts = crate::panel::tests::conflicts();
        let to_page = HitTarget::SupervisorNotice(Page::Conflicts, None);
        let notices = |s: &Scene, t: &HitTarget| hits_of(&frame(s).1, |x| x == t).len();
        assert_eq!(notices(&s, &to_page), 1, "expanded {expanded}");
        assert_eq!(notices(&s, &HitTarget::UpdateNotice), 0);
        // Nothing to hurry about.
        s.view.conflicts.remove(0);
        assert_eq!(notices(&s, &to_page), 0);
        assert_eq!(notices(&s, &HitTarget::UpdateNotice), 1);
    }
}

#[test]
fn the_supervisor_is_one_click_away_without_any_conflict() {
    for expanded in [true, false] {
        for size in [(1280.0, 800.0), (720.0, 480.0)] {
            let mut s = scene(false);
            s.chrome.sidebar_expanded = expanded;
            s.size = size;
            let button = |s: &Scene| {
                let out = frame(s).1;
                let found = hits_of(&out, |t| *t == HitTarget::SupervisorOpen);
                assert_eq!(found.len(), 1, "expanded {expanded} {size:?}");
                let rect = found[0];
                assert!(
                    rect.x >= 0.0 && rect.y + rect.h <= size.1,
                    "{rect:?} {size:?}"
                );
                for other in [HitTarget::SoundToggleBtn, HitTarget::RemoteGlobal] {
                    for r in hits_of(&out, |t| *t == other) {
                        let apart = r.x + r.w <= rect.x
                            || rect.x + rect.w <= r.x
                            || r.y + r.h <= rect.y
                            || rect.y + rect.h <= r.y;
                        assert!(apart, "{other:?} {r:?} over {rect:?}");
                    }
                }
                rect
            };
            button(&s);
            // Not urgent, so no notice tells about it: the button does.
            let silent = frame(&s).0.glyphs.len();
            s.view.conflicts = crate::panel::tests::conflicts();
            s.view.conflicts.retain(|c| !c.what.is_urgent());
            assert!(!s.view.conflicts.is_empty());
            button(&s);
            assert!(frame(&s).0.glyphs.len() > silent, "it says how many");
        }
    }
}

#[test]
fn general_settings_fit_the_smallest_window() {
    let mut s = scene(false);
    s.settings = Some(SettingsTab::General);
    s.size = (720.0, 480.0);
    let top = frame(&s).1;
    assert_eq!(
        hits_of(&top, |t| *t
            == HitTarget::SettingsLanguage(rulo_core::Language::En))
        .len(),
        1
    );
    assert_eq!(
        hits_of(&top, |t| *t
            == HitTarget::SettingsLanguage(rulo_core::Language::Es))
        .len(),
        1
    );
    let auth = rulo_notify::NotificationAuthStatus::default();
    s.scroll = crate::ui::settings_max_scroll(SettingsTab::General, 480.0, auth);
    let out = frame(&s).1;
    let footer = hits_of(&out, |t| *t == HitTarget::SettingsCheckUpdates)[0];
    assert_eq!(
        hits_of(&out, |t| *t == HitTarget::SettingsToggleUpdates).len(),
        1
    );
    for chip in hits_of(&out, |t| matches!(t, HitTarget::SettingsToggleQuota(_))) {
        // The hint line goes between the chips and the footer.
        assert!(chip.y + chip.h + 22.0 <= footer.y, "{chip:?} {footer:?}");
    }
}

#[test]
fn spanish_ui_builds_every_settings_tab_and_main_surfaces() {
    for tab in [
        SettingsTab::General,
        SettingsTab::Appearance,
        SettingsTab::Panes,
        SettingsTab::Notifications,
        SettingsTab::Shortcuts,
    ] {
        let mut s = scene(false);
        s.config.language = rulo_core::Language::Es;
        s.settings = Some(tab);
        let (dl, out, _) = frame(&s);
        assert!(!dl.glyphs.is_empty(), "empty Spanish glyphs for {tab:?}");
        assert!(
            hits_of(&out, |t| *t == HitTarget::SettingsClose).len() == 2,
            "close + done buttons missing for {tab:?}"
        );
    }
    let mut s = scene(false);
    s.config.language = rulo_core::Language::Es;
    s.settings = Some(SettingsTab::General);
    let out = frame(&s).1;
    assert_eq!(
        hits_of(&out, |t| *t
            == HitTarget::SettingsLanguage(rulo_core::Language::En))
        .len(),
        1
    );
    assert_eq!(
        hits_of(&out, |t| *t
            == HitTarget::SettingsLanguage(rulo_core::Language::Es))
        .len(),
        1
    );
    // Restore English on this thread in case any helper reads thread-local directly.
    rulo_core::i18n::set_lang(rulo_core::Language::En);
}

#[test]
fn every_pane_setting_can_be_reached_in_the_smallest_window() {
    let mut s = scene(false);
    s.settings = Some(SettingsTab::Panes);
    s.size = (720.0, 480.0);
    let auth = rulo_notify::NotificationAuthStatus::default();
    s.scroll = crate::ui::settings_max_scroll(SettingsTab::Panes, 480.0, auth);
    let out = frame(&s).1;
    let done = hits_of(&out, |t| *t == HitTarget::SettingsClose);
    let footer = done.iter().map(|r| r.y).fold(0.0, f32::max);
    let last = hits_of(&out, |t| *t == HitTarget::SettingsToggleBriefing)[0];
    // The tip goes between the last row and the footer.
    assert!(last.y + last.h + 16.0 <= footer, "{last:?} {footer}");
}

#[test]
fn archived_only_takes_room_when_something_is_archived() {
    let archived = |s: &Scene| hits_of(&frame(s).1, |t| *t == HitTarget::ArchivedToggle).len();
    for expanded in [true, false] {
        let mut s = scene(false);
        s.chrome.sidebar_expanded = expanded;
        assert_eq!(archived(&s), 0, "expanded {expanded}");
        s.chrome.archived_expanded = true;
        assert_eq!(archived(&s), 1, "the open drawer needs its way back");
        s.chrome.archived_expanded = false;
        s.view.sessions[3].archived = true;
        assert_eq!(archived(&s), 1, "expanded {expanded}");
    }
}

#[test]
fn popovers_follow_a_light_theme() {
    let mut s = scene(false);
    s.config.theme = "daylight".into();
    let ring = hits_of(&frame(&s).1, |t| matches!(t, HitTarget::QuickAgent(_)))[0];
    s.mouse = (ring.x + ring.w * 0.5, ring.y + ring.h * 0.5);
    let (dl, _, _) = frame(&s);
    let card = dl
        .quads
        .iter()
        .rev()
        .find(|q| q.rect[2] == crate::orbital::popover_width() && q.rect[3] > 60.0)
        .expect("quota popover");
    assert!(card.color[..3].iter().all(|c| *c > 0.6), "{:?}", card.color);
}

#[test]
fn an_open_menu_covers_everything_under_it() {
    let mut s = scene(false);
    s.mouse = (120.0, 190.0);
    s.menu = Some(open_menu(
        context_menu::pane_menu_entries(None, false),
        (120.0, 190.0),
        1,
    ));
    let (dl, out, _) = frame(&s);
    let top = |x: f32, y: f32| {
        let hit = out.hit_regions.iter().rev().find(|h| h.rect.contains(x, y));
        hit.expect("hit").target.clone()
    };
    assert_eq!(top(1000.0, 400.0), HitTarget::ContextMenuBackdrop);
    let items = hits_of(&out, |t| matches!(t, HitTarget::ContextMenuItem(_)));
    assert_eq!(items.len(), 7);
    let paste = items[1];
    assert_eq!(
        top(paste.x + 5.0, paste.y + 5.0),
        HitTarget::ContextMenuItem(1)
    );
    let text = |r: Rect| dl.glyphs.iter().filter(|g| inside(r, g.rect)).count();
    assert!(text(paste) >= 7, "label and shortcut");

    // The session row under the pointer no longer looks hovered.
    s.menu = None;
    let hovered = frame(&s).1;
    s.mouse = (-10.0, -10.0);
    let archive =
        |out: &UiFrameOutput| hits_of(out, |t| matches!(t, HitTarget::ArchiveSession(_))).len();
    assert_eq!(archive(&out), archive(&frame(&s).1));
    assert!(archive(&hovered) >= archive(&out));
}

#[test]
fn popovers_match_the_main_window_background() {
    let mut s = midnight_split();
    s.config.terminal_bg_tint = 0.08;
    let theme = crate::app::config::theme_from_config(&s.config);
    let expected = theme.terminal_bg.to_array();

    let ring = hits_of(&frame(&s).1, |t| matches!(t, HitTarget::QuickAgent(_)))[0];
    s.mouse = (ring.x + ring.w * 0.5, ring.y + ring.h * 0.5);
    let (dl, _, _) = frame(&s);
    let card = dl
        .quads
        .iter()
        .rev()
        .find(|q| q.rect[2] == crate::orbital::popover_width() && q.rect[3] > 60.0)
        .expect("quota popover");
    assert_eq!(card.color, expected);

    s.mouse = (-10.0, -10.0);
    s.menu = Some(open_menu(
        context_menu::pane_menu_entries(None, false),
        (160.0, 160.0),
        0,
    ));
    let (dl, out, _) = frame(&s);
    let menu_rect = hits_of(&out, |t| matches!(t, HitTarget::ContextMenuCard))[0];
    let menu_card = dl
        .quads
        .iter()
        .rev()
        .find(|q| {
            (q.rect[0] - menu_rect.x).abs() < 0.5
                && (q.rect[1] - menu_rect.y).abs() < 0.5
                && (q.rect[2] - menu_rect.w).abs() < 0.5
                && (q.rect[3] - menu_rect.h).abs() < 0.5
        })
        .expect("context menu card");
    assert_eq!(menu_card.color, expected);
}

#[cfg(target_os = "macos")]
#[test]
fn compact_rail_seam_does_not_cross_the_traffic_lights() {
    let mut s = compact();
    // Hovering right between the yellow and green traffic lights must not activate resize.
    s.mouse = (crate::ui::SIDEBAR_COMPACT_W, 14.0);
    let (dl, out, _) = frame(&s);
    let grab = hits_of(&out, |t| matches!(t, HitTarget::SidebarResize))[0];
    assert!(
        grab.y >= crate::ui::TOPBAR_H,
        "sidebar resize hitbox entered topbar: {grab:?}"
    );
    let seam_in_topbar = dl.quads.iter().any(|q| {
        q.rect[0] >= crate::ui::SIDEBAR_COMPACT_W - 2.0
            && q.rect[0] <= crate::ui::SIDEBAR_COMPACT_W
            && q.rect[2] <= 2.5
            && q.rect[1] < crate::ui::TOPBAR_H
            && q.rect[3] > crate::ui::TOPBAR_H
    });
    assert!(
        !seam_in_topbar,
        "sidebar seam must start at TOPBAR_H when collapsed"
    );
}

#[test]
fn every_floating_surface_is_its_own_glass_panel() {
    let mut s = midnight_split();
    assert!(frame(&s).0.panels.is_empty());

    let ring = hits_of(&frame(&s).1, |t| matches!(t, HitTarget::QuickAgent(_)))[0];
    s.mouse = (ring.x + ring.w * 0.5, ring.y + ring.h * 0.5);
    let (dl, _, _) = frame(&s);
    assert_eq!(dl.panels.len(), 1);
    assert_eq!(dl.panels[0].rect.w, crate::orbital::popover_width());
    assert!(!dl.panel_ops(0).is_empty());

    // A menu over Settings: two panels, and the scrim stays under both of them.
    s.mouse = (-10.0, -10.0);
    s.settings = Some(SettingsTab::Notifications);
    s.menu = Some(open_menu(
        context_menu::sound_menu_entries(AgentKind::Claude, "default"),
        (600.0, 400.0),
        0,
    ));
    let (dl, out, _) = frame(&s);
    let card = |want: HitTarget| hits_of(&out, |t| *t == want)[0];
    assert_eq!(dl.panels.len(), 2);
    assert_eq!(dl.panels[0].rect, card(HitTarget::SettingsCard));
    assert_eq!(dl.panels[1].rect, card(HitTarget::ContextMenuCard));
    let is_scrim = |i: usize| dl.quads[i].rect == [0.0, 0.0, s.size.0, s.size.1];
    let quads = |ops: Vec<crate::renderer::DrawOp>| {
        ops.into_iter()
            .filter(|op| op.kind == crate::renderer::DrawBatchKind::Quads)
            .flat_map(|op| op.start..op.start + op.len)
            .collect::<Vec<_>>()
    };
    assert!(
        quads(dl.base_ops().copied().collect())
            .into_iter()
            .any(is_scrim)
    );
    for p in 0..2 {
        assert!(!quads(dl.panel_ops(p).to_vec()).into_iter().any(is_scrim));
    }
}

#[test]
fn the_sidebar_shows_only_the_chosen_quotas() {
    let rings = |s: &Scene| -> Vec<AgentKind> {
        let hits = frame(s).1.hit_regions;
        hits.iter()
            .filter_map(|h| match h.target {
                HitTarget::QuickAgent(a) => Some(a),
                _ => None,
            })
            .collect()
    };
    for mut s in [midnight_split(), compact()] {
        s.config.sidebar_quotas = vec![AgentKind::Codex, AgentKind::Gemini];
        assert_eq!(rings(&s), [AgentKind::Codex, AgentKind::Gemini]);
        let list_h = |s: &Scene| frame(s).1.sidebar_list_rect.expect("list").h;
        let with_rings = list_h(&s);
        s.config.sidebar_quotas.clear();
        assert!(rings(&s).is_empty());
        assert!(list_h(&s) > with_rings, "the list takes the free space");
    }
}

#[test]
fn settings_has_a_switch_for_every_quota() {
    let mut s = scene(false);
    s.size = (720.0, 480.0);
    s.settings = Some(SettingsTab::General);
    let out = frame(&s).1;
    let done = hits_of(&out, |t| matches!(t, HitTarget::SettingsClose))
        .into_iter()
        .map(|r| r.y)
        .fold(0.0, f32::max);
    for agent in rulo_core::config::QUOTA_AGENTS {
        let found = hits_of(&out, |t| *t == HitTarget::SettingsToggleQuota(agent));
        assert_eq!(found.len(), 1, "{agent:?}");
        assert!(
            found[0].y + found[0].h < done,
            "{agent:?} is under the footer"
        );
    }
}

fn balloon_hits(out: &UiFrameOutput) -> Vec<(Rect, HitTarget)> {
    out.hit_regions
        .iter()
        .filter(|h| h.target.is_balloon())
        .map(|h| (h.rect, h.target.clone()))
        .collect()
}

#[test]
fn a_question_from_another_session_can_be_answered_from_the_sidebar() {
    for (expanded, size) in [
        (true, (1280.0, 800.0)),
        (false, (820.0, 420.0)),
        (true, (640.0, 400.0)),
    ] {
        let mut s = asking();
        s.chrome.sidebar_expanded = expanded;
        s.size = size;
        let (_, out, _) = frame(&s);
        let hits = balloon_hits(&out);
        let card = hits[0].0;
        assert_eq!(hits[0].1, HitTarget::AnswerCard);
        assert!(card.y >= 38.0 && card.y + card.h <= size.1, "{card:?}");
        assert!(card.x + card.w <= size.0, "{card:?}");
        let options: Vec<_> = hits
            .iter()
            .filter_map(|(r, t)| match t {
                HitTarget::AnswerOption { pane, menu, id } => {
                    assert_eq!((pane.as_str(), *menu), ("p2", 7));
                    assert!(r.y + r.h <= card.y + card.h, "{id} is outside the balloon");
                    Some(id.as_str())
                }
                _ => None,
            })
            .collect();
        assert_eq!(options, ["opt_1", "opt_2", "opt_3"]);
        // The keyboard starts on the answers.
        assert_eq!(out.controls[0].0, ChromeControl::Answer(0));
    }
}

#[test]
fn a_balloon_only_shows_the_current_question_of_a_session_out_of_view() {
    let shown = |s: &Scene| !balloon_hits(&frame(s).1).is_empty();
    let sync = |s: &mut Scene| s.chrome.attention.sync(&s.view, true, Some(12.0), 1.0);
    let mut s = asking();
    assert!(shown(&s));

    // Another question takes its place at once, before anything is drawn for the old one.
    s.view.sessions[1].prompt.as_mut().unwrap().menu = 8;
    assert!(!shown(&s));
    sync(&mut s);
    assert_eq!(s.chrome.attention.balloon().unwrap().menu, 8);

    // It does not come back by itself once dismissed, only when asked for.
    s.chrome.attention.close_balloon();
    sync(&mut s);
    assert!(!shown(&s));
    assert!(s.chrome.attention.peek(&s.view, "p2", 1.0));
    assert!(shown(&s));

    // Opening the chat, or an answer given there, closes it.
    let mut opened = asking();
    opened.view.active_tab = 1;
    sync(&mut opened);
    assert!(opened.chrome.attention.balloon().is_none());
    s.view.sessions[1].prompt = None;
    sync(&mut s);
    assert!(s.chrome.attention.balloon().is_none());

    let mut quiet = asking();
    let attention = &mut quiet.chrome.attention;
    attention.sync(&quiet.view, true, None, 1.0);
    assert!(!attention.peek(&quiet.view, "p2", 2.0));
    assert!(!attention.recall(&quiet.view, 2.0));
    assert!(!shown(&quiet), "balloons are off");
    sync(&mut quiet);
    assert!(quiet.chrome.attention.balloon().is_some(), "on again");
}

#[test]
fn alerts_move_for_a_moment_and_then_leave_a_still_mark() {
    let tinted = |s: &Scene, anim: f32, r: Rect| {
        let mut atlas = GlyphAtlas::new(SCALE, &s.config.font_family, s.config.font_size);
        let mut dl = DrawList::new();
        let icons = IconAtlas::build();
        let out = build(s, &mut dl, &mut atlas, &icons, anim);
        let n = dl
            .quads
            .iter()
            .filter(|q| q.rect == [r.x, r.y, r.w, r.h] && q.color[3] > 0.0)
            .count();
        (n, out.filter_anim_interval_ms)
    };
    let mut s = scene(false);
    set_status(&mut s, AgentStatus::Done);
    let (_, out, _) = frame(&s);
    let row = row_of(&out, "p2");
    let tab = out.tab_rects.iter().find(|(i, _)| *i == 1).unwrap().1;
    for at in [row, tab] {
        s.chrome.attention = Default::default();
        assert_eq!(tinted(&s, 1.0, at), (0, None));
        s.chrome.attention.alert("p2", 0.5, false);
        assert_eq!(tinted(&s, 1.0, at), (1, Some(crate::ui::AMBIENT_ANIM_MS)));
        assert_eq!(tinted(&s, 60.0, at), (1, None), "still, but marked");
        s.reduce_motion = true;
        assert_eq!(tinted(&s, 1.0, at), (1, None));
        s.reduce_motion = false;
        s.view.active_tab = 1;
        s.chrome.attention.sync(&s.view, true, Some(12.0), 61.0);
        s.view.active_tab = 0;
        assert_eq!(tinted(&s, 61.0, at), (0, None), "seen");
    }
}
