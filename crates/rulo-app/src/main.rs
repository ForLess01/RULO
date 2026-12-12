#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

mod glyphs;
mod icons;
mod input;
mod menu;
mod orbital;
mod path_preview;
mod platform;
mod renderer;
mod ui;
mod warp_prompt;

use crate::input::{
    encode_key_for_pty, format_trigger_for_config, option_acts_as_alt, shortcut_allows_repeat,
    AppShortcut, ImeState, KeybindTable,
};
use crate::menu::{MenuAction, NativeMenuBar};
use crate::path_preview::{
    copy_to_clipboard, detect_url_at, extract_selection_from_snapshot, open_path, open_target,
    read_file_for_copy, reveal_in_finder, select_line_bounds_in_snapshot,
    select_word_bounds_in_snapshot, DetectedPath, DetectedUrl, FilePreviewData, PathPreviewCache,
};
use crate::platform::{
    activate_app, begin_window_drag, configure_macos_window, format_paths_for_paste,
    is_app_frontmost, materialize_clipboard_media, read_clipboard_payload, ClipboardPayload,
};
use crate::renderer::{DrawList, Renderer};
use crate::ui::{
    build_ui_frame, AppResourceMetrics, UiFrameInput, HitRegion, HitTarget, HoverPreviewView, SettingsTab,
    UiChromeState, WarpDockLayout,
};
use crate::warp_prompt::{WarpKeyAction, WarpPromptStore};
use rulo_agents::{
    ActionMode, AgentKind, AgentNotificationEvent, AgentStatus, NotificationAction,
    NotificationTransition, PromptPlan, PromptPlanKind,
};
use rulo_core::{
    parse_hex_color, AppConfig, ClientRequest, DaemonClient, DaemonMessage, Rect,
    Rgba, SessionFilter, SplitDirection, TermModifiers, TermMouseAction, TermMouseButton,
    TerminalInputMode, Theme, WorkspaceView, IPC_PROTOCOL_VERSION,
};
use rulo_notify::{
    open_macos_notification_settings, play_sound_configured, NotifyCallbackEvent, RuloNotifier,
    AVAILABLE_SOUND_PRESETS,
};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalPosition, LogicalSize};
use winit::event::{ElementState, MouseButton, MouseScrollDelta, TouchPhase, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{Key, ModifiersKeyState, ModifiersState, NamedKey};
use winit::window::{CursorIcon, Fullscreen, Window, WindowId};

#[derive(Debug)]
enum AppEvent {
    Daemon(DaemonMessage),
    NotifyCallback(NotifyCallbackEvent),
    Menu(MenuAction),
    /// Second half of a notification quick reply, delivered after the TUI had time to react.
    DelayedSubmit { pane_id: String, text: String },
    /// A clipboard image finished encoding/saving on a worker thread.
    ClipboardMedia {
        pane_id: String,
        ext: &'static str,
        result: Result<PathBuf, String>,
    },
}

struct DividerDrag {
    path: Vec<bool>,
    direction: SplitDirection,
    container_rect: Rect,
}

struct TabDrag {
    tab_idx: usize,
    start_x: f32,
    current_x: f32,
    active: bool,
}

struct SessionDrag {
    pane_id: String,
    /// Project group of the dragged row; rows only reorder within their group.
    group: String,
    start_y: f32,
    current_y: f32,
    active: bool,
}

struct ActivePathPreview {
    detected: DetectedPath,
    anchor_rect: Rect,
    popover_rect: Option<Rect>,
    data: FilePreviewData,
    left_at: Option<Instant>,
}

struct RuloApp {
    proxy: EventLoopProxy<AppEvent>,
    window: Option<Arc<Window>>,
    renderer: Option<Renderer>,
    draw_list: DrawList,
    _menu_bar: Option<NativeMenuBar>,
    menu_keybinds: Vec<String>,
    config_dirty: bool,
    last_config_save: Option<Instant>,
    client: DaemonClient,
    view: WorkspaceView,
    chrome: UiChromeState,
    config: AppConfig,
    keybinds: KeybindTable,
    notifier: RuloNotifier,
    theme: Theme,
    modifiers: ModifiersState,
    /// Which Option/Alt keys are held (left, right), for `macos-option-as-alt`.
    alt_sides: (bool, bool),
    mouse_pos: (f32, f32),
    window_focused: bool,
    window_occluded: bool,
    settings_open: bool,
    settings_tab: SettingsTab,
    capturing_shortcut: Option<String>,
    settings_scroll: f32,
    hit_regions: Vec<HitRegion>,
    sidebar_list_rect: Option<Rect>,
    action_row_rects: Option<(Rect, Rect)>,
    tab_rects: Vec<(usize, Rect)>,
    session_row_rects: Vec<(String, String, Rect)>,
    filter_anim_interval_ms: Option<u64>,
    main_rect: Rect,
    pane_rects: Vec<(String, Rect)>,
    pane_output_layouts: Vec<(String, Rect, f32)>,
    warp_dock_layouts: Vec<WarpDockLayout>,
    search_ime_anchor: Option<(f32, f32, f32)>,
    warp_prompts: WarpPromptStore,
    last_pane_sizes: HashMap<String, (usize, usize)>,
    dragging_divider: Option<DividerDrag>,
    last_divider_click: Option<Instant>,
    dragging_sidebar: bool,
    last_sidebar_border_click: Option<Instant>,
    dragging_tab: Option<TabDrag>,
    dragging_session: Option<SessionDrag>,
    selection: Option<(String, (usize, usize), (usize, usize))>,
    ime: ImeState,
    selecting_pane: bool,
    last_pane_click: Option<(Instant, String, (usize, usize), u8)>,
    scroll_accum_y: f64,
    scroll_accum_pane: Option<String>,
    mouse_down_in_tui: Option<(String, TermMouseButton)>,
    last_tui_motion_cell: Option<(String, usize, usize)>,
    pending_dropped_files: Vec<PathBuf>,
    last_hover_cell: Option<(String, usize, usize)>,
    last_hovered_target: Option<HitTarget>,
    protocol_warned: bool,
    hovered_url: Option<DetectedUrl>,
    path_cache: PathPreviewCache,
    active_preview: Option<ActivePathPreview>,
    toast: Option<(String, Instant)>,
    anim_epoch: Instant,
    arc_anim: orbital::ArcAnimator,
    last_anim_frame: Instant,
    last_waiting_badge: usize,
    app_metrics: AppResourceMetrics,
    last_gui_cpu_ns: u64,
    last_metrics_sample: Instant,
}

impl RuloApp {
    fn new(proxy: EventLoopProxy<AppEvent>) -> Self {
        let daemon_proxy = proxy.clone();
        let client = DaemonClient::connect_or_spawn(
            initial_working_dir(),
            Arc::new(move |msg| {
                let _ = daemon_proxy.send_event(AppEvent::Daemon(msg));
            }),
        )
        .expect("failed to attach to RULO persistent daemon");

        let notify_proxy = proxy.clone();
        let notifier = RuloNotifier::init(Arc::new(move |ev| {
            let _ = notify_proxy.send_event(AppEvent::NotifyCallback(ev));
        }));

        let config = AppConfig::load();
        let keybinds = KeybindTable::from_config(&config.keybinds);
        let chrome = UiChromeState::new(config.sidebar_width);
        let theme = theme_from_config(&config);
        let initial_usage = rulo_core::sample_pid_usage(std::process::id() as i32);

        Self {
            proxy,
            window: None,
            renderer: None,
            draw_list: DrawList::new(),
            _menu_bar: None,
            menu_keybinds: Vec::new(),
            config_dirty: false,
            last_config_save: None,
            client,
            view: WorkspaceView::default(),
            chrome,
            config,
            keybinds,
            notifier,
            theme,
            modifiers: ModifiersState::empty(),
            alt_sides: (false, false),
            mouse_pos: (0.0, 0.0),
            window_focused: true,
            window_occluded: false,
            settings_open: false,
            settings_tab: SettingsTab::General,
            capturing_shortcut: None,
            settings_scroll: 0.0,
            hit_regions: Vec::new(),
            sidebar_list_rect: None,
            action_row_rects: None,
            tab_rects: Vec::new(),
            session_row_rects: Vec::new(),
            filter_anim_interval_ms: None,
            main_rect: Rect::new(260.0, 38.0, 1100.0, 800.0),
            pane_rects: Vec::new(),
            pane_output_layouts: Vec::new(),
            warp_dock_layouts: Vec::new(),
            search_ime_anchor: None,
            warp_prompts: WarpPromptStore::new(),
            last_pane_sizes: HashMap::new(),
            dragging_divider: None,
            last_divider_click: None,
            dragging_sidebar: false,
            last_sidebar_border_click: None,
            dragging_tab: None,
            dragging_session: None,
            selection: None,
            ime: ImeState::default(),
            selecting_pane: false,
            last_pane_click: None,
            scroll_accum_y: 0.0,
            scroll_accum_pane: None,
            mouse_down_in_tui: None,
            last_tui_motion_cell: None,
            pending_dropped_files: Vec::new(),
            last_hover_cell: None,
            last_hovered_target: None,
            protocol_warned: false,
            hovered_url: None,
            path_cache: PathPreviewCache::new(),
            active_preview: None,
            toast: None,
            anim_epoch: Instant::now(),
            arc_anim: orbital::ArcAnimator::default(),
            last_anim_frame: Instant::now(),
            last_waiting_badge: 0,
            app_metrics: AppResourceMetrics {
                gui_rss_bytes: initial_usage.rss_bytes,
                gui_cpu_percent: 0.0,
                gpu_percent: 0.0,
                gpu_vram_bytes: 0,
                temp_celsius: rulo_core::sample_soc_temperature_c(),
            },
            last_gui_cpu_ns: initial_usage.cpu_time_ns,
            last_metrics_sample: Instant::now() - Duration::from_secs(1),
        }
    }

    /// Whether a held Alt/Option is sent to the PTY as Meta (ESC prefix). Off macOS
    /// Alt is always Meta; on macOS it follows `macos-option-as-alt`.
    fn alt_as_meta(&self) -> bool {
        if cfg!(target_os = "macos") {
            let (left, right) = self.alt_sides;
            option_acts_as_alt(self.config.macos_option_as_alt, left, right)
        } else {
            true
        }
    }

    /// Applies `macos-option-as-alt` to the window so AppKit stops composing
    /// characters for the Option key(s) that act as Alt.
    fn apply_option_as_alt(&self) {
        #[cfg(target_os = "macos")]
        if let Some(window) = self.window.as_ref() {
            use winit::platform::macos::WindowExtMacOS;
            window.set_option_as_alt(winit_option_as_alt(self.config.macos_option_as_alt));
        }
    }

    fn apply_config_and_save(&mut self) {
        self.apply_option_as_alt();
        self.config.clamp();
        self.chrome.sidebar_width = self.config.sidebar_width;
        self.keybinds = KeybindTable::from_config(&self.config.keybinds);
        self.theme = theme_from_config(&self.config);
        if let Some(ref mut r) = self.renderer {
            r.set_font(&self.config.font_family, self.config.font_size);
        }
        self.config_dirty = true;
        self.flush_config_if_due();
        self.rebuild_menu_if_needed();
        self.request_redraw();
    }

    /// Saves the config when dirty and the debounce window has elapsed; otherwise `about_to_wait`
    /// schedules the save so rapid +/- clicks do not hit the disk every time.
    fn flush_config_if_due(&mut self) {
        let since = self.last_config_save.map(|t| t.elapsed());
        if config_save_step(self.config_dirty, since) == ConfigSaveStep::SaveNow {
            self.config.save();
            self.config_dirty = false;
            self.last_config_save = Some(Instant::now());
        }
    }

    /// (Re)builds the native menu so its key equivalents follow the effective keybind table.
    fn rebuild_menu_if_needed(&mut self) {
        if self.window.is_none() || self.menu_keybinds == self.config.keybinds {
            return;
        }
        self.menu_keybinds = self.config.keybinds.clone();
        let menu_proxy = self.proxy.clone();
        self._menu_bar = NativeMenuBar::install(
            Arc::new(move |act| {
                let _ = menu_proxy.send_event(AppEvent::Menu(act));
            }),
            &self.keybinds,
        );
    }

    fn reload_config(&mut self) {
        self.config = AppConfig::load();
        self.chrome.sidebar_width = self.config.sidebar_width;
        self.keybinds = KeybindTable::from_config(&self.config.keybinds);
        self.theme = theme_from_config(&self.config);
        if let Some(ref mut r) = self.renderer {
            r.set_font(&self.config.font_family, self.config.font_size);
        }
        self.apply_option_as_alt();
        self.rebuild_menu_if_needed();
        self.show_toast("Config reloaded");
        self.request_redraw();
    }

    fn cycle_project(&mut self, delta: isize) {
        self.chrome.show_all_tabs = false;
        self.client
            .send(ClientRequest::SelectSpaceRelative { delta });
    }

    fn active_tab_space_filter(&self) -> Option<&str> {
        if self.chrome.show_all_tabs {
            None
        } else {
            self.view.active_space_id()
        }
    }

    fn cycle_visible_tab(&mut self, delta: isize) {
        let visible = self
            .view
            .visible_tab_indices(self.active_tab_space_filter());
        if visible.len() <= 1 {
            return;
        }
        let pos = visible
            .iter()
            .position(|&idx| idx == self.view.active_tab)
            .unwrap_or(0) as isize;
        let next_pos = (pos + delta).rem_euclid(visible.len() as isize) as usize;
        self.client.send(ClientRequest::SelectTab {
            index: visible[next_pos],
        });
    }

    fn request_redraw(&self) {
        if self.window_occluded {
            return;
        }
        if let Some(ref w) = self.window {
            w.request_redraw();
        }
    }

    fn should_notify(&self, transition: NotificationTransition) -> bool {
        if !self.config.notifications_enabled {
            return false;
        }
        match transition {
            NotificationTransition::Complete => self.config.notify_on_complete,
            NotificationTransition::Blocked => self.config.notify_on_blocked,
            NotificationTransition::Failed => self.config.notify_on_failed,
            NotificationTransition::RateLimited => self.config.notify_on_rate_limit,
            NotificationTransition::Test => true,
        }
    }

    fn show_toast(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), Instant::now() + Duration::from_millis(1450)));
        self.request_redraw();
    }

    fn term_mods(&self) -> TermModifiers {
        TermModifiers {
            shift: self.modifiers.shift_key(),
            alt: self.modifiers.alt_key(),
            ctrl: self.modifiers.control_key(),
        }
    }

    fn pane_mouse_reporting(&self, pane_id: &str) -> bool {
        self.view
            .visible_panes
            .get(pane_id)
            .map(|s| s.mouse_reporting())
            .unwrap_or(false)
    }

    fn pane_mouse_drag(&self, pane_id: &str) -> bool {
        self.view
            .visible_panes
            .get(pane_id)
            .map(|s| s.mouse_drag())
            .unwrap_or(false)
    }

    fn pane_mouse_motion(&self, pane_id: &str) -> bool {
        self.view
            .visible_panes
            .get(pane_id)
            .map(|s| s.mouse_motion())
            .unwrap_or(false)
    }

    fn focused_pane_term_mode(&self) -> alacritty_terminal::term::TermMode {
        self.view
            .focused_pane_id()
            .and_then(|pid| self.view.visible_panes.get(pid))
            .map(|s| s.mode())
            .unwrap_or_else(alacritty_terminal::term::TermMode::empty)
    }

    #[inline]
    fn link_modifier_held(&self) -> bool {
        #[cfg(target_os = "macos")]
        {
            self.modifiers.super_key()
        }
        #[cfg(not(target_os = "macos"))]
        {
            self.modifiers.control_key()
        }
    }

    /// Updates Cmd+Hover (macOS) / Ctrl+Hover (Linux & Windows) URL detection under the cursor.
    fn update_hovered_url(&mut self) -> bool {
        if !self.link_modifier_held()
            || self.settings_open
            || self.dragging_sidebar
            || self.dragging_divider.is_some()
            || self.selecting_pane
        {
            let had = self.hovered_url.is_some();
            self.hovered_url = None;
            return had;
        }
        let (mx, my) = self.mouse_pos;
        let next = self
            .pane_rects
            .iter()
            .find(|(_, r)| r.contains(mx, my))
            .and_then(|(pid, _)| {
                let (row, col) = self.cell_at_point(pid, mx, my)?;
                let snap = self.view.visible_panes.get(pid)?;
                detect_url_at(pid, snap, row, col)
            });
        if next != self.hovered_url {
            self.hovered_url = next;
            true
        } else {
            false
        }
    }

    fn handle_paste_clipboard(&mut self) {
        let Some(payload) = read_clipboard_payload() else {
            return;
        };

        if self.chrome.search_focused {
            match payload {
                ClipboardPayload::Text(text) => self.chrome.search_query.push_str(&text),
                ClipboardPayload::Files(paths) => {
                    if let Some(name) = paths.first().and_then(|p| p.file_name()) {
                        self.chrome.search_query.push_str(&name.to_string_lossy());
                    }
                }
                ClipboardPayload::Media { .. } => {}
            }
            return;
        }

        let Some(pid) = self.view.focused_pane_id().map(str::to_string) else {
            return;
        };
        self.selection = None;
        self.active_preview = None;
        let to_warp_dock = self.is_pane_warp_dock_active(&pid);

        match payload {
            ClipboardPayload::Text(text) => {
                if to_warp_dock {
                    self.warp_prompts.get_mut(&pid).insert_str(&text);
                    self.request_redraw();
                } else {
                    self.client.send(ClientRequest::PasteText {
                        pane_id: pid,
                        text,
                    });
                }
            }
            ClipboardPayload::Files(paths) => {
                let formatted = format_paths_for_paste(&paths);
                if to_warp_dock {
                    self.warp_prompts.get_mut(&pid).insert_str(&formatted);
                    self.request_redraw();
                } else {
                    self.client.send(ClientRequest::PasteText {
                        pane_id: pid,
                        text: formatted,
                    });
                }
                let label = if paths.len() == 1 {
                    paths[0]
                        .file_name()
                        .map(|n| format!("Pasted {}", n.to_string_lossy()))
                        .unwrap_or_else(|| "Pasted file".to_string())
                } else {
                    format!("Pasted {} files", paths.len())
                };
                self.show_toast(label);
            }
            ClipboardPayload::Media { ext, bytes } => {
                // Encoding (TIFF -> PNG) and writing the file can take long for big screenshots:
                // do it on a worker and finish the paste when the event comes back.
                let proxy = self.proxy.clone();
                thread::spawn(move || {
                    let result = materialize_clipboard_media(ext, &bytes);
                    let _ = proxy.send_event(AppEvent::ClipboardMedia {
                        pane_id: pid,
                        ext: if ext == "pdf" { "pdf" } else { "png" },
                        result,
                    });
                });
            }
        }
    }

    fn finish_clipboard_media(
        &mut self,
        pid: String,
        ext: &'static str,
        result: Result<PathBuf, String>,
    ) {
        match result {
            Ok(path) => {
                let formatted = format_paths_for_paste(&[path]);
                if self.is_pane_warp_dock_active(&pid) {
                    self.warp_prompts.get_mut(&pid).insert_str(&formatted);
                    self.request_redraw();
                } else {
                    self.client.send(ClientRequest::PasteText {
                        pane_id: pid,
                        text: formatted,
                    });
                }
                self.show_toast(if ext == "pdf" {
                    "Pasted PDF"
                } else {
                    "Pasted image"
                });
            }
            Err(err) => {
                tracing::warn!("failed to save clipboard media: {}", err);
                self.show_toast("Could not paste image");
            }
        }
    }

    /// Clears every in-progress pointer interaction (drags, selection, TUI mouse-down). A TUI that
    /// received a press gets a matching release so it never stays in a drag state.
    fn reset_pointer_state(&mut self) {
        if let Some((pid, button)) = self.mouse_down_in_tui.take() {
            let (mx, my) = self.mouse_pos;
            let (row, col) = self.cell_at_point(&pid, mx, my).unwrap_or((0, 0));
            self.client.send(ClientRequest::MouseEvent {
                pane_id: pid,
                button,
                action: TermMouseAction::Release,
                col,
                row,
                mods: self.term_mods(),
            });
        }
        self.last_tui_motion_cell = None;
        self.dragging_divider = None;
        self.dragging_tab = None;
        self.dragging_session = None;
        self.selecting_pane = false;
        if self.dragging_sidebar {
            self.dragging_sidebar = false;
            self.chrome.sidebar_dragging = false;
            self.apply_config_and_save();
        }
        self.request_redraw();
    }

    fn handle_non_left_mouse_input(&mut self, button: TermMouseButton, pressed: bool) {
        // A release must always reach a TUI that got the matching press, even if Shift was
        // pressed or settings opened in between; otherwise `mouse_down_in_tui` sticks forever.
        if !pressed {
            if let Some((pid, down_btn)) = self.mouse_down_in_tui.clone() {
                if down_btn == button {
                    self.mouse_down_in_tui = None;
                    self.last_tui_motion_cell = None;
                    let (mx, my) = self.mouse_pos;
                    let (row, col) = self.cell_at_point(&pid, mx, my).unwrap_or((0, 0));
                    self.client.send(ClientRequest::MouseEvent {
                        pane_id: pid,
                        button,
                        action: TermMouseAction::Release,
                        col,
                        row,
                        mods: self.term_mods(),
                    });
                }
            }
            return;
        }
        if self.settings_open || self.modifiers.shift_key() {
            return;
        }
        let (mx, my) = self.mouse_pos;
        {
            let Some((pane_id, _)) = self
                .pane_rects
                .iter()
                .find(|(_, r)| r.contains(mx, my))
                .cloned()
            else {
                return;
            };
            if !self.pane_mouse_reporting(&pane_id) {
                return;
            }
            if let Some((row, col)) = self.cell_at_point(&pane_id, mx, my) {
                self.active_preview = None;
                self.client.send(ClientRequest::FocusPane {
                    pane_id: pane_id.clone(),
                });
                self.client.send(ClientRequest::MouseEvent {
                    pane_id: pane_id.clone(),
                    button,
                    action: TermMouseAction::Press,
                    col,
                    row,
                    mods: self.term_mods(),
                });
                self.mouse_down_in_tui = Some((pane_id.clone(), button));
                self.last_tui_motion_cell = Some((pane_id, row, col));
            }
        }
    }

    fn request_copy_active_selection(&mut self) {
        let Some((pid, a, b)) = self.selection.clone() else {
            return;
        };
        if let Some(snap) = self.view.visible_panes.get(&pid) {
            let text = extract_selection_from_snapshot(snap, a, b);
            if !text.trim().is_empty() && copy_to_clipboard(&text) {
                self.show_toast("Copied");
            }
            return;
        }
        if a == b {
            return;
        }
        self.client.send(ClientRequest::ExtractSelection {
            pane_id: pid,
            start: a,
            end: b,
        });
    }

    /// Switches pane focus optimistically on the client for 0ms visual latency and
    /// deduplicates redundant `FocusPane` IPC traffic during high-frequency mouse moves or clicks.
    fn focus_pane_optimistic(&mut self, pane_id: &str) {
        if self.view.focused_pane_id() == Some(pane_id) {
            return;
        }
        if let Some(tab) = self.view.tabs.get_mut(self.view.active_tab) {
            if tab.root.pane_ids().iter().any(|id| id == pane_id) {
                tab.focused_pane = pane_id.to_string();
                self.request_redraw();
            }
        }
        self.notifier.dismiss_pane(pane_id);
        self.client.send(ClientRequest::FocusPane {
            pane_id: pane_id.to_string(),
        });
    }

    /// Pixel rect (x, y, w, h) of the focused text cursor, for IME candidate placement.
    fn focused_cursor_rect(&self) -> Option<(f32, f32, f32, f32)> {
        let renderer = self.renderer.as_ref()?;
        let cell_w = renderer.atlas.term_metrics.cell_w;
        let cell_h = renderer.atlas.term_metrics.cell_h;
        let pid = self.view.focused_pane_id()?;
        if self.is_pane_warp_dock_active(pid) {
            let layout = self.warp_dock_layouts.iter().find(|l| l.pane_id == pid)?;
            let state = self.warp_prompts.get(pid)?;
            let (line, col) = state.cursor_visual_pos(layout.max_cols);
            let (x, y) = ui::dock_caret_xy(
                layout.text_origin_x,
                layout.text_origin_y,
                layout.scroll_line,
                line,
                col,
                cell_w,
                cell_h,
            );
            return Some((x, y, cell_w, cell_h));
        }
        let compact = self.view.visible_panes.get(pid)?;
        let (_, out_rect, oy) = self.pane_output_layouts.iter().find(|(id, _, _)| id == pid)?;
        Some((
            out_rect.x + self.config.pane_padding + compact.cursor_col as f32 * cell_w,
            *oy + compact.cursor_row as f32 * cell_h,
            cell_w,
            cell_h,
        ))
    }

    /// Positions the OS IME candidate window next to the focused cursor.
    fn update_ime_cursor_area(&self) {
        if self.settings_open {
            return;
        }
        let rect = if self.chrome.search_focused {
            self.search_ime_anchor.map(|(x, y, h)| (x, y, 1.0, h))
        } else {
            self.focused_cursor_rect()
        };
        let (Some(w), Some((x, y, cw, ch))) = (self.window.as_ref(), rect) else {
            return;
        };
        w.set_ime_cursor_area(LogicalPosition::new(x, y), LogicalSize::new(cw, ch));
    }

    /// Delivers IME-committed text to whichever input target currently has focus.
    fn deliver_ime_commit(&mut self, text: String) {
        if self.settings_open {
            return;
        }
        if self.chrome.search_focused {
            self.chrome
                .search_query
                .extend(text.chars().filter(|c| !c.is_control()));
        } else if let Some(pid) = self.view.focused_pane_id().map(str::to_string) {
            if self.is_pane_warp_dock_active(&pid) {
                self.warp_prompts.get_mut(&pid).insert_str(&text);
            } else {
                self.selection = None;
                self.active_preview = None;
                self.client.send(ClientRequest::WriteBytes {
                    pane_id: pid,
                    bytes: text.into_bytes(),
                });
            }
        }
        self.request_redraw();
    }

    fn is_pane_warp_dock_active(&self, pane_id: &str) -> bool {
        self.config.input_mode == TerminalInputMode::Warp
            && self.warp_dock_layouts.iter().any(|l| l.pane_id == pane_id)
    }

    fn cell_at_point(&self, pane_id: &str, px: f32, py: f32) -> Option<(usize, usize)> {
        let renderer = self.renderer.as_ref()?;
        let cell_w = renderer.atlas.term_metrics.cell_w;
        let cell_h = renderer.atlas.term_metrics.cell_h;
        let pad_x = self.config.pane_padding;
        let (origin_x, origin_y) = if let Some((_, out_rect, oy)) = self
            .pane_output_layouts
            .iter()
            .find(|(id, _, _)| id == pane_id)
        {
            (out_rect.x + pad_x, *oy)
        } else {
            let (_, prect) = self.pane_rects.iter().find(|(id, _)| id == pane_id)?;
            let pad_y = (self.config.pane_padding * 0.85).max(6.0);
            (prect.x + pad_x, prect.y + pad_y)
        };
        let col = ((px - origin_x) / cell_w).floor().max(0.0) as usize;
        let row = ((py - origin_y) / cell_h).floor().max(0.0) as usize;
        Some((row, col))
    }

    fn span_rect_for_path(&self, detected: &DetectedPath) -> Option<Rect> {
        let renderer = self.renderer.as_ref()?;
        let cell_w = renderer.atlas.term_metrics.cell_w;
        let cell_h = renderer.atlas.term_metrics.cell_h;
        let pad_x = self.config.pane_padding;
        let (origin_x, origin_y) = if let Some((_, out_rect, oy)) = self
            .pane_output_layouts
            .iter()
            .find(|(id, _, _)| id == &detected.pane_id)
        {
            (out_rect.x + pad_x, *oy)
        } else {
            let (_, prect) = self
                .pane_rects
                .iter()
                .find(|(id, _)| id == &detected.pane_id)?;
            let pad_y = (self.config.pane_padding * 0.85).max(6.0);
            (prect.x + pad_x, prect.y + pad_y)
        };
        let x = origin_x + detected.col_start as f32 * cell_w;
        let y = origin_y + detected.row as f32 * cell_h;
        let cols = (detected.col_end.saturating_sub(detected.col_start) + 1) as f32;
        Some(Rect::new(x, y, (cols * cell_w).max(cell_w), cell_h))
    }

    /// Updates the hovered filesystem-path preview card. Returns `true` if visual state changed.
    fn update_hover_preview(&mut self) -> bool {
        if self.settings_open
            || self.dragging_sidebar
            || self.dragging_divider.is_some()
            || self.selecting_pane
        {
            self.last_hover_cell = None;
            let had = self.active_preview.is_some();
            self.active_preview = None;
            return had;
        }

        let (mx, my) = self.mouse_pos;

        // If cursor is currently inside the open popover card, keep it pinned & interactive!
        if let Some(ref mut preview) = self.active_preview {
            if let Some(pop) = preview.popover_rect {
                let padded = Rect::new(pop.x - 4.0, pop.y - 4.0, pop.w + 8.0, pop.h + 8.0);
                if padded.contains(mx, my) {
                    preview.left_at = None;
                    return false;
                }
            }
        }

        // Check if hovering a terminal pane cell that contains an existing filesystem path
        let hovered_pane = self
            .pane_rects
            .iter()
            .find(|(_, r)| r.contains(mx, my))
            .map(|(id, _)| id.clone());

        if let Some(pane_id) = hovered_pane {
            if let Some((row, col)) = self.cell_at_point(&pane_id, mx, my) {
                let cell_key = (pane_id.clone(), row, col);
                // Fast path: subpixel mouse motion inside the exact same terminal cell never changes
                // path detection results unless the pane content changed (which clears last_hover_cell).
                if self.last_hover_cell.as_ref() == Some(&cell_key) {
                    if let Some(ref mut preview) = self.active_preview {
                        if point_keeps_preview_open(
                            mx,
                            my,
                            preview.anchor_rect,
                            preview.popover_rect,
                        ) {
                            preview.left_at = None;
                        } else if preview.left_at.is_none() {
                            preview.left_at = Some(Instant::now());
                        }
                    }
                    return false;
                }
                self.last_hover_cell = Some(cell_key);

                if let (Some(snap), Some(sess)) = (
                    self.view.visible_panes.get(&pane_id),
                    self.view.session(&pane_id),
                ) {
                    let cwd = sess.cwd.clone();
                    if let Some(detected) =
                        self.path_cache.detect_at(&pane_id, snap, row, col, &cwd)
                    {
                        if let Some(anchor_rect) = self.span_rect_for_path(&detected) {
                            let is_same = self
                                .active_preview
                                .as_ref()
                                .map(|p| p.detected == detected)
                                .unwrap_or(false);
                            if is_same {
                                if let Some(ref mut p) = self.active_preview {
                                    p.anchor_rect = anchor_rect;
                                    p.left_at = None;
                                }
                                return false;
                            } else {
                                let data = self
                                    .path_cache
                                    .load_preview(&detected.resolved_path, detected.line_number);
                                self.active_preview = Some(ActivePathPreview {
                                    detected,
                                    anchor_rect,
                                    popover_rect: None,
                                    data,
                                    left_at: None,
                                });
                                return true;
                            }
                        }
                    }
                }
            }
        } else {
            self.last_hover_cell = None;
        }

        // Cursor is not directly on a path: keep open if inside bridge corridor, else start grace timer
        if let Some(ref mut preview) = self.active_preview {
            if point_keeps_preview_open(mx, my, preview.anchor_rect, preview.popover_rect) {
                preview.left_at = None;
            } else if preview.left_at.is_none() {
                preview.left_at = Some(Instant::now());
            }
        }
        false
    }

    fn handle_daemon_message(&mut self, msg: DaemonMessage, event_loop: &ActiveEventLoop) {
        match msg {
            DaemonMessage::State(mut view) => {
                if !self.protocol_warned && view.protocol_version != IPC_PROTOCOL_VERSION {
                    self.protocol_warned = true;
                    tracing::warn!(
                        "RULO daemon IPC version mismatch (daemon v{}, client v{})",
                        view.protocol_version,
                        IPC_PROTOCOL_VERSION
                    );
                    // The daemon refuses mismatched clients and closes the connection, so
                    // keep the actionable message on screen instead of a brief toast.
                    let msg = self.client.protocol_error().unwrap_or_else(|| {
                        "Daemon outdated — restart RULO daemon to apply updates".to_string()
                    });
                    self.toast = Some((msg, Instant::now() + Duration::from_secs(15)));
                    self.request_redraw();
                }
                if !view.visible_panes.is_empty() {
                    self.last_hover_cell = None;
                }
                view.apply_delta_cache(&mut self.view.visible_panes);
                let (_, waiting, _, _) = view.counts();
                if waiting != self.last_waiting_badge {
                    self.last_waiting_badge = waiting;
                    self.notifier.update_dock_badge(waiting);
                }
                let live_ids: HashSet<&str> =
                    view.sessions.iter().map(|s| s.pane_id.as_str()).collect();
                self.warp_prompts.retain_panes(&live_ids);
                self.view = view;
                self.request_redraw();
            }
            DaemonMessage::Selection { text } => {
                if !text.trim().is_empty() && copy_to_clipboard(&text) {
                    self.show_toast("Copied");
                }
            }
            DaemonMessage::Notify(event) => {
                if self.should_notify(event.transition) {
                    let custom_sound = self.config.sound_for_agent(event.agent.id()).to_string();
                    if event.sound_only {
                        if self.config.sound_enabled {
                            play_sound_configured(
                                event.agent,
                                event.transition,
                                self.config.sound_volume,
                                self.config.sound_repeat,
                                Some(&custom_sound),
                            );
                        }
                    } else {
                        self.notifier.deliver_with_sound_opts(
                            &event,
                            self.config.sound_enabled,
                            self.config.sound_volume,
                            self.config.sound_repeat,
                            Some(&custom_sound),
                        );
                    }
                }
            }
            DaemonMessage::Dismiss(pane_id) => {
                self.notifier.dismiss_pane(&pane_id);
            }
            DaemonMessage::ShutdownEmpty => {
                event_loop.exit();
            }
        }
    }

    fn handle_notify_callback(&mut self, event: NotifyCallbackEvent) {
        match event {
            NotifyCallbackEvent::FocusPane { pane_id } => {
                self.client.send(ClientRequest::FocusPane {
                    pane_id: pane_id.clone(),
                });
                self.notifier.dismiss_pane(&pane_id);
                activate_app();
                if let Some(ref w) = self.window {
                    w.focus_window();
                }
                self.request_redraw();
            }
            NotifyCallbackEvent::ExecuteAction {
                pane_id,
                action,
                is_blocked_plan,
            } => {
                if is_blocked_plan {
                    if let Some(s) = self.view.session(&pane_id) {
                        if s.status != AgentStatus::Blocked {
                            tracing::info!(
                                "skipped stale blocked action for pane {} (status={:?})",
                                pane_id,
                                s.status
                            );
                            return;
                        }
                    }
                }
                match action.mode {
                    ActionMode::Keys => self.client.send(ClientRequest::SendNamedKeys {
                        pane_id: pane_id.clone(),
                        keys: action.keys,
                    }),
                    ActionMode::Text => self.client.send(ClientRequest::SendText {
                        pane_id: pane_id.clone(),
                        text: action.text,
                    }),
                    ActionMode::TextSubmit => self.client.send(ClientRequest::SubmitText {
                        pane_id: pane_id.clone(),
                        text: action.text,
                    }),
                }
                self.notifier.dismiss_pane(&pane_id);
            }
            NotifyCallbackEvent::QuickReply {
                pane_id,
                text,
                prefix_keys,
                is_blocked_plan,
            } => {
                if is_blocked_plan {
                    if let Some(s) = self.view.session(&pane_id) {
                        if s.status != AgentStatus::Blocked {
                            return;
                        }
                    }
                }
                if prefix_keys.is_empty() {
                    self.client.send(ClientRequest::SubmitText {
                        pane_id: pane_id.clone(),
                        text,
                    });
                } else {
                    self.client.send(ClientRequest::SendNamedKeys {
                        pane_id: pane_id.clone(),
                        keys: prefix_keys,
                    });
                    // Give the TUI a moment to react to the keys without blocking the UI thread.
                    let proxy = self.proxy.clone();
                    let delayed_pane = pane_id.clone();
                    thread::spawn(move || {
                        thread::sleep(Duration::from_millis(80));
                        let _ = proxy.send_event(AppEvent::DelayedSubmit {
                            pane_id: delayed_pane,
                            text,
                        });
                    });
                }
                self.notifier.dismiss_pane(&pane_id);
            }
        }
    }

    fn send_test_notification(&mut self) {
        self.notifier.refresh_authorization_status();
        if self.notifier.is_permission_denied() {
            open_macos_notification_settings();
            self.show_toast("Enable RULO in System Settings → Notifications");
        }
        let pane_id = self
            .view
            .focused_pane_id()
            .unwrap_or("pane-1")
            .to_string();
        let (agent, project) = self
            .view
            .focused_session()
            .map(|s| {
                let a = if s.agent.is_ai_agent() {
                    s.agent
                } else {
                    AgentKind::Claude
                };
                (a, s.project.clone())
            })
            .unwrap_or((AgentKind::Claude, "RULO".to_string()));

        let event = AgentNotificationEvent {
            pane_id,
            agent,
            transition: NotificationTransition::Test,
            title: format!("{} · {} · RULO Nativo", agent.display_name(), project),
            subtitle: "🧪 Notificación interactiva nativa activa".to_string(),
            body: "Click para enfocar la sesión, o usá los botones / Responder directo al PTY."
                .to_string(),
            plan: PromptPlan {
                kind: PromptPlanKind::TuiMenu,
                actions: vec![
                    NotificationAction {
                        id: "opt_1".to_string(),
                        label: "1. Sí".to_string(),
                        mode: ActionMode::Keys,
                        keys: vec!["enter".to_string()],
                        text: String::new(),
                    },
                    NotificationAction {
                        id: "opt_2".to_string(),
                        label: "2. No".to_string(),
                        mode: ActionMode::Keys,
                        keys: vec!["down".to_string(), "enter".to_string()],
                        text: String::new(),
                    },
                ],
                reply_placeholder: Some("Escribe una respuesta al PTY...".to_string()),
                reply_prefix_keys: Vec::new(),
                timeout_secs: 180,
            },
            duration_secs: None,
            sound_only: false,
        };
        let custom_sound = self.config.sound_for_agent(event.agent.id()).to_string();
        self.notifier.deliver_with_sound_opts(
            &event,
            self.config.sound_enabled,
            self.config.sound_volume,
            self.config.sound_repeat,
            Some(&custom_sound),
        );
    }

    fn handle_menu_action(&mut self, action: MenuAction, event_loop: &ActiveEventLoop) {
        match action {
            MenuAction::OpenSettings => self.handle_shortcut(AppShortcut::OpenSettings, event_loop),
            MenuAction::ReloadConfig => self.handle_shortcut(AppShortcut::ReloadConfig, event_loop),
            MenuAction::TestNotification => {
                self.handle_shortcut(AppShortcut::TestNotification, event_loop)
            }
            MenuAction::NewSession => self.handle_shortcut(AppShortcut::NewSession, event_loop),
            MenuAction::SplitVertical => {
                self.handle_shortcut(AppShortcut::SplitVertical, event_loop)
            }
            MenuAction::SplitHorizontal => {
                self.handle_shortcut(AppShortcut::SplitHorizontal, event_loop)
            }
            MenuAction::ToggleZoomPane => {
                self.handle_shortcut(AppShortcut::ToggleZoomPane, event_loop)
            }
            MenuAction::EqualizeSplits => {
                self.handle_shortcut(AppShortcut::EqualizeSplits, event_loop)
            }
            MenuAction::CyclePanePrev => {
                self.handle_shortcut(AppShortcut::CyclePanePrev, event_loop)
            }
            MenuAction::CyclePaneNext => {
                self.handle_shortcut(AppShortcut::CyclePaneNext, event_loop)
            }
            MenuAction::PrevTab => self.handle_shortcut(AppShortcut::PrevTab, event_loop),
            MenuAction::NextTab => self.handle_shortcut(AppShortcut::NextTab, event_loop),
            MenuAction::ClosePane => self.handle_shortcut(AppShortcut::ClosePane, event_loop),
            MenuAction::CloseTab => self.handle_shortcut(AppShortcut::CloseTab, event_loop),
            MenuAction::JumpWaitingAgent => {
                self.handle_shortcut(AppShortcut::JumpWaitingAgent, event_loop)
            }
            MenuAction::LaunchAgent(agent) => {
                self.settings_open = false;
                self.client.send(ClientRequest::SpawnTab {
                    cwd: None,
                    agent: Some(agent),
                    cols: 100,
                    rows: 32,
                });
                self.request_redraw();
            }
            MenuAction::CopySelection => {
                self.handle_shortcut(AppShortcut::CopySelection, event_loop)
            }
            MenuAction::PasteClipboard => {
                self.handle_shortcut(AppShortcut::PasteClipboard, event_loop)
            }
            MenuAction::FocusSearch => self.handle_shortcut(AppShortcut::FocusSearch, event_loop),
            MenuAction::ClearTerminal => {
                self.handle_shortcut(AppShortcut::ClearTerminal, event_loop)
            }
            MenuAction::ToggleSidebar => {
                self.handle_shortcut(AppShortcut::ToggleSidebar, event_loop)
            }
            MenuAction::ToggleFullscreen => {
                self.handle_shortcut(AppShortcut::ToggleFullscreen, event_loop)
            }
            MenuAction::FontSizeIncrease => {
                self.handle_shortcut(AppShortcut::FontSizeIncrease, event_loop)
            }
            MenuAction::FontSizeDecrease => {
                self.handle_shortcut(AppShortcut::FontSizeDecrease, event_loop)
            }
            MenuAction::FontSizeReset => {
                self.handle_shortcut(AppShortcut::FontSizeReset, event_loop)
            }
        }
    }

    fn handle_shortcut(&mut self, shortcut: AppShortcut, _event_loop: &ActiveEventLoop) {
        match shortcut {
            AppShortcut::OpenSettings => {
                self.settings_open = !self.settings_open;
            }
            AppShortcut::ReloadConfig => {
                self.reload_config();
                return;
            }
            AppShortcut::FontSizeIncrease => {
                self.config.font_size += 1.0;
                self.apply_config_and_save();
                return;
            }
            AppShortcut::FontSizeDecrease => {
                self.config.font_size -= 1.0;
                self.apply_config_and_save();
                return;
            }
            AppShortcut::FontSizeReset => {
                self.config.font_size = 13.5;
                self.apply_config_and_save();
                return;
            }
            AppShortcut::NewSession => {
                self.settings_open = false;
                self.chrome.search_focused = false;
                self.selection = None;
                self.client.send(ClientRequest::SpawnTab {
                    cwd: None,
                    agent: None,
                    cols: 100,
                    rows: 32,
                });
            }
            AppShortcut::ClosePane => {
                if self.settings_open {
                    self.settings_open = false;
                    self.request_redraw();
                    return;
                }
                if let Some(id) = self.view.focused_pane_id().map(str::to_string) {
                    self.client.send(ClientRequest::ClosePane { pane_id: id });
                }
            }
            AppShortcut::CloseTab => {
                self.client.send(ClientRequest::CloseTab {
                    tab_idx: self.view.active_tab,
                });
            }
            AppShortcut::PrevTab => {
                self.cycle_visible_tab(-1);
            }
            AppShortcut::NextTab => {
                self.cycle_visible_tab(1);
            }
            AppShortcut::SplitVertical => {
                self.settings_open = false;
                self.client.send(ClientRequest::SplitFocused {
                    direction: SplitDirection::Vertical,
                    agent: None,
                    cols: 80,
                    rows: 32,
                });
            }
            AppShortcut::SplitHorizontal => {
                self.settings_open = false;
                self.client.send(ClientRequest::SplitFocused {
                    direction: SplitDirection::Horizontal,
                    agent: None,
                    cols: 100,
                    rows: 18,
                });
            }
            AppShortcut::FocusSpatial(dir) => {
                self.client.send(ClientRequest::FocusSpatial {
                    dir,
                    main_rect: self.main_rect,
                });
            }
            AppShortcut::CyclePaneNext => {
                self.client
                    .send(ClientRequest::CycleFocusInTab { delta: 1 });
            }
            AppShortcut::CyclePanePrev => {
                self.client
                    .send(ClientRequest::CycleFocusInTab { delta: -1 });
            }
            AppShortcut::ToggleZoomPane => {
                self.client.send(ClientRequest::ToggleZoom);
            }
            AppShortcut::ResizeSplit(dir) => {
                self.client
                    .send(ClientRequest::ResizeFocusedSplit { dir, step: 0.05 });
            }
            AppShortcut::EqualizeSplits => {
                self.client.send(ClientRequest::EqualizeSplits);
            }
            AppShortcut::ToggleSidebar => {
                self.chrome.sidebar_expanded = !self.chrome.sidebar_expanded;
                if !self.chrome.sidebar_expanded {
                    self.chrome.search_focused = false;
                }
            }
            AppShortcut::NewProject => {
                self.settings_open = false;
                self.chrome.search_focused = false;
                self.selection = None;
                self.chrome.show_all_tabs = false;
                // Herdr / Ghostty Spaces style: immediately create a brand-new Space with its own
                // isolated tab bar (following current CWD), with zero Finder modal interruption!
                self.client.send(ClientRequest::NewSpace {
                    cwd: None,
                    agent: None,
                    cols: 100,
                    rows: 32,
                });
            }
            AppShortcut::PrevProject => {
                self.cycle_project(-1);
            }
            AppShortcut::NextProject => {
                self.cycle_project(1);
            }
            AppShortcut::FocusSearch => {
                self.settings_open = false;
                self.chrome.sidebar_expanded = true;
                self.chrome.search_focused = true;
            }
            AppShortcut::NextAgent => {
                self.client.send(ClientRequest::FocusNextAgent { delta: 1 });
            }
            AppShortcut::PrevAgent => {
                self.client
                    .send(ClientRequest::FocusNextAgent { delta: -1 });
            }
            AppShortcut::JumpWaitingAgent => {
                self.client.send(ClientRequest::FocusNextWaitingAgent);
            }
            AppShortcut::SelectAgent(idx) => {
                let flat = self
                    .view
                    .sidebar_pane_order(SessionFilter::All, "", false);
                if let Some(pid) = flat.get(idx).cloned() {
                    self.notifier.dismiss_pane(&pid);
                    self.client.send(ClientRequest::FocusPane { pane_id: pid });
                }
            }
            AppShortcut::SendText(bytes) => {
                if let Some(pid) = self.view.focused_pane_id().map(str::to_string) {
                    self.client.send(ClientRequest::WriteBytes {
                        pane_id: pid,
                        bytes,
                    });
                }
            }
            AppShortcut::SelectTab(idx) => {
                let visible = self
                    .view
                    .visible_tab_indices(self.active_tab_space_filter());
                if let Some(&real_idx) = visible.get(idx) {
                    self.client.send(ClientRequest::SelectTab { index: real_idx });
                }
            }
            AppShortcut::CopySelection => {
                if let Some(pid) = self.view.focused_pane_id().map(str::to_string) {
                    if self.is_pane_warp_dock_active(&pid) {
                        if let Some(sel) = self
                            .warp_prompts
                            .get(&pid)
                            .and_then(|p| p.selected_text())
                            .map(str::to_string)
                        {
                            if !sel.is_empty() && copy_to_clipboard(&sel) {
                                self.show_toast("Copied");
                            }
                            self.request_redraw();
                            return;
                        }
                    }
                }
                self.request_copy_active_selection();
            }
            AppShortcut::PasteClipboard => {
                self.handle_paste_clipboard();
            }
            AppShortcut::ClearTerminal => {
                if let Some(pid) = self.view.focused_pane_id().map(str::to_string) {
                    self.client.send(ClientRequest::WriteBytes {
                        pane_id: pid,
                        bytes: vec![0x0c],
                    });
                }
            }
            AppShortcut::ToggleFullscreen => {
                if let Some(ref w) = self.window {
                    if w.fullscreen().is_some() {
                        w.set_fullscreen(None);
                    } else {
                        w.set_fullscreen(Some(Fullscreen::Borderless(None)));
                    }
                }
            }
            AppShortcut::TestNotification => {
                self.send_test_notification();
            }
        }
        self.request_redraw();
    }

    fn handle_mouse_press(&mut self) {
        let (mx, my) = self.mouse_pos;
        let target = self
            .hit_regions
            .iter()
            .rev()
            .find(|hr| hr.rect.contains(mx, my))
            .map(|hr| hr.target.clone());

        let Some(target) = target else {
            return;
        };

        if !matches!(
            target,
            HitTarget::PreviewCard
                | HitTarget::PreviewCopyContent
                | HitTarget::PreviewCopyPath
                | HitTarget::PreviewOpenFinder
        ) {
            self.active_preview = None;
        }

        if target != HitTarget::SearchBox {
            self.chrome.search_focused = false;
        }

        match target {
            HitTarget::SettingsBackdrop | HitTarget::SettingsClose => {
                self.settings_open = false;
                self.capturing_shortcut = None;
            }
            HitTarget::SettingsCard => {
                self.capturing_shortcut = None;
            }
            HitTarget::SettingsTabSelect(t) => {
                self.settings_tab = t;
                self.capturing_shortcut = None;
                self.settings_scroll = 0.0;
            }
            HitTarget::SettingsCycleFont => {
                self.config.cycle_font_family();
                self.apply_config_and_save();
                return;
            }
            HitTarget::SettingsFontDec => {
                self.config.font_size -= 0.5;
                self.apply_config_and_save();
                return;
            }
            HitTarget::SettingsFontInc => {
                self.config.font_size += 0.5;
                self.apply_config_and_save();
                return;
            }
            HitTarget::SettingsSidebarDec => {
                self.config.sidebar_width -= 15.0;
                self.apply_config_and_save();
                return;
            }
            HitTarget::SettingsSidebarInc => {
                self.config.sidebar_width += 15.0;
                self.apply_config_and_save();
                return;
            }
            HitTarget::SettingsInputClassic => {
                self.config.input_mode = TerminalInputMode::Classic;
                self.apply_config_and_save();
                return;
            }
            HitTarget::SettingsInputWarp => {
                self.config.input_mode = TerminalInputMode::Warp;
                self.apply_config_and_save();
                return;
            }
            HitTarget::SettingsDimDec => {
                self.config.unfocused_split_dim -= 0.05;
                self.apply_config_and_save();
                return;
            }
            HitTarget::SettingsDimInc => {
                self.config.unfocused_split_dim += 0.05;
                self.apply_config_and_save();
                return;
            }
            HitTarget::SettingsToggleFocusMouse => {
                self.config.focus_follows_mouse = !self.config.focus_follows_mouse;
                self.apply_config_and_save();
                return;
            }
            HitTarget::SettingsToggleCopySelect => {
                self.config.copy_on_select = !self.config.copy_on_select;
                self.apply_config_and_save();
                return;
            }
            HitTarget::SettingsToggleActiveBorder => {
                self.config.active_pane_border = !self.config.active_pane_border;
                self.apply_config_and_save();
                return;
            }
            HitTarget::SettingsPaddingDec => {
                self.config.pane_padding -= 2.0;
                self.apply_config_and_save();
                return;
            }
            HitTarget::SettingsPaddingInc => {
                self.config.pane_padding += 2.0;
                self.apply_config_and_save();
                return;
            }
            HitTarget::SettingsToggleNotify => {
                self.config.notifications_enabled = !self.config.notifications_enabled;
                self.apply_config_and_save();
                return;
            }
            HitTarget::SettingsToggleSound => {
                self.config.sound_enabled = !self.config.sound_enabled;
                self.apply_config_and_save();
                return;
            }
            HitTarget::SettingsVolDec => {
                self.config.sound_volume -= 0.1;
                self.apply_config_and_save();
                return;
            }
            HitTarget::SettingsVolInc => {
                self.config.sound_volume += 0.1;
                self.apply_config_and_save();
                return;
            }
            HitTarget::SettingsRepeatDec => {
                self.config.sound_repeat = self.config.sound_repeat.saturating_sub(1).max(1);
                self.apply_config_and_save();
                return;
            }
            HitTarget::SettingsRepeatInc => {
                self.config.sound_repeat = (self.config.sound_repeat + 1).min(5);
                self.apply_config_and_save();
                return;
            }
            HitTarget::SettingsCycleAgentSound(agent) => {
                let current = self.config.sound_for_agent(agent.id());
                let idx = AVAILABLE_SOUND_PRESETS
                    .iter()
                    .position(|p| p.eq_ignore_ascii_case(current))
                    .unwrap_or(0);
                let next = AVAILABLE_SOUND_PRESETS[(idx + 1) % AVAILABLE_SOUND_PRESETS.len()];
                self.config.set_sound_for_agent(agent.id(), next);
                self.apply_config_and_save();
                if self.config.sound_enabled && !next.eq_ignore_ascii_case("none") {
                    play_sound_configured(
                        agent,
                        NotificationTransition::Complete,
                        self.config.sound_volume,
                        1,
                        Some(next),
                    );
                }
                return;
            }
            HitTarget::SettingsPreviewAgentSound(agent) => {
                let preset = self.config.sound_for_agent(agent.id()).to_string();
                play_sound_configured(
                    agent,
                    NotificationTransition::Complete,
                    self.config.sound_volume.max(0.25),
                    self.config.sound_repeat,
                    Some(&preset),
                );
                return;
            }
            HitTarget::SettingsStartRebind(action) => {
                if self.capturing_shortcut.as_deref() == Some(action.as_str()) {
                    self.capturing_shortcut = None;
                } else {
                    self.capturing_shortcut = Some(action);
                }
                self.request_redraw();
                return;
            }
            HitTarget::SettingsResetShortcuts => {
                self.capturing_shortcut = None;
                self.config.keybinds = rulo_core::config::default_keybinds();
                self.apply_config_and_save();
                self.show_toast("Shortcuts reset to defaults");
                return;
            }
            HitTarget::SettingsToggleComplete => {
                self.config.notify_on_complete = !self.config.notify_on_complete;
                self.apply_config_and_save();
                return;
            }
            HitTarget::SettingsToggleBlocked => {
                self.config.notify_on_blocked = !self.config.notify_on_blocked;
                self.apply_config_and_save();
                return;
            }
            HitTarget::SettingsToggleFailed => {
                let next = !(self.config.notify_on_failed && self.config.notify_on_rate_limit);
                self.config.notify_on_failed = next;
                self.config.notify_on_rate_limit = next;
                self.apply_config_and_save();
                return;
            }
            HitTarget::TitlebarDrag | HitTarget::AppMetrics => {
                if let Some(ref w) = self.window {
                    begin_window_drag(w);
                }
            }
            HitTarget::SidebarToggle => {
                self.chrome.sidebar_expanded = !self.chrome.sidebar_expanded;
                if !self.chrome.sidebar_expanded {
                    self.chrome.search_focused = false;
                }
            }
            HitTarget::SidebarResize => {
                let now = Instant::now();
                if let Some(prev) = self.last_sidebar_border_click {
                    if now.saturating_duration_since(prev) < Duration::from_millis(320) {
                        self.last_sidebar_border_click = None;
                        self.dragging_sidebar = false;
                        self.chrome.sidebar_dragging = false;
                        self.chrome.sidebar_expanded = true;
                        self.config.sidebar_width = 260.0;
                        self.apply_config_and_save();
                        return;
                    }
                }
                self.last_sidebar_border_click = Some(now);
                self.dragging_sidebar = true;
                self.chrome.sidebar_dragging = true;
            }
            HitTarget::NewSessionBtn | HitTarget::NewTabBtn => {
                self.client.send(ClientRequest::SpawnTab {
                    cwd: None,
                    agent: None,
                    cols: 100,
                    rows: 32,
                });
            }
            HitTarget::NewProjectBtn => {
                self.chrome.show_all_tabs = false;
                self.client.send(ClientRequest::NewSpace {
                    cwd: None,
                    agent: None,
                    cols: 100,
                    rows: 32,
                });
            }
            HitTarget::SearchBox => {
                self.chrome.sidebar_expanded = true;
                self.chrome.search_focused = true;
            }
            HitTarget::FilterAll => {
                self.chrome.archived_expanded = false;
                self.chrome.filter = SessionFilter::All;
            }
            HitTarget::FilterWaiting => {
                self.chrome.archived_expanded = false;
                self.chrome.filter = SessionFilter::Waiting;
            }
            HitTarget::FilterWorking => {
                self.chrome.archived_expanded = false;
                self.chrome.filter = SessionFilter::Working;
            }
            HitTarget::FilterCycle => {
                self.chrome.archived_expanded = false;
                self.chrome.filter = match self.chrome.filter {
                    SessionFilter::All => SessionFilter::Waiting,
                    SessionFilter::Waiting => SessionFilter::Working,
                    SessionFilter::Working => SessionFilter::All,
                };
            }
            HitTarget::SelectProject(space_opt) => match space_opt {
                Some(space_id) => {
                    self.chrome.show_all_tabs = false;
                    self.client.send(ClientRequest::SelectSpace { space_id });
                }
                None => {
                    self.chrome.show_all_tabs = !self.chrome.show_all_tabs;
                }
            },
            HitTarget::ToggleProjectGroup(key) => {
                if !self.chrome.collapsed_projects.remove(&key) {
                    self.chrome.collapsed_projects.insert(key);
                }
            }
            HitTarget::SessionRow(pane_id) => {
                if self.modifiers.alt_key() {
                    self.client.send(ClientRequest::ArchivePane { pane_id });
                } else {
                    if let Some(group) = self
                        .session_row_rects
                        .iter()
                        .find(|(id, _, _)| *id == pane_id)
                        .map(|(_, g, _)| g.clone())
                    {
                        self.dragging_session = Some(SessionDrag {
                            pane_id: pane_id.clone(),
                            group,
                            start_y: my,
                            current_y: my,
                            active: false,
                        });
                    }
                    self.notifier.dismiss_pane(&pane_id);
                    self.client.send(ClientRequest::FocusPane { pane_id });
                }
            }
            HitTarget::ArchiveSession(pane_id) => {
                self.client.send(ClientRequest::ArchivePane { pane_id });
            }
            HitTarget::ArchivedToggle => {
                self.chrome.archived_expanded = !self.chrome.archived_expanded;
            }
            HitTarget::Tab(idx) => {
                self.client.send(ClientRequest::SelectTab { index: idx });
                self.dragging_tab = Some(TabDrag {
                    tab_idx: idx,
                    start_x: mx,
                    current_x: mx,
                    active: false,
                });
            }
            HitTarget::SplitVertBtn => {
                self.client.send(ClientRequest::SplitFocused {
                    direction: SplitDirection::Vertical,
                    agent: None,
                    cols: 80,
                    rows: 32,
                });
            }
            HitTarget::SplitHorizBtn => {
                self.client.send(ClientRequest::SplitFocused {
                    direction: SplitDirection::Horizontal,
                    agent: None,
                    cols: 100,
                    rows: 18,
                });
            }
            HitTarget::QuickAgent(agent) => {
                if self.modifiers.shift_key() {
                    self.client.send(ClientRequest::SplitFocused {
                        direction: SplitDirection::Vertical,
                        agent: Some(agent),
                        cols: 80,
                        rows: 32,
                    });
                } else {
                    self.client.send(ClientRequest::SpawnTab {
                        cwd: None,
                        agent: Some(agent),
                        cols: 100,
                        rows: 32,
                    });
                }
            }
            HitTarget::SoundToggleBtn => {
                self.config.sound_enabled = !self.config.sound_enabled;
                self.apply_config_and_save();
                return;
            }
            HitTarget::NotifyTestBtn => {
                self.send_test_notification();
            }
            HitTarget::Divider {
                path,
                direction,
                container_rect,
            } => {
                let now = Instant::now();
                if let Some(prev) = self.last_divider_click {
                    if now.saturating_duration_since(prev) < Duration::from_millis(320) {
                        self.client.send(ClientRequest::EqualizeSplits);
                        self.last_divider_click = None;
                        self.dragging_divider = None;
                        return;
                    }
                }
                self.last_divider_click = Some(now);
                self.dragging_divider = Some(DividerDrag {
                    path,
                    direction,
                    container_rect,
                });
            }
            HitTarget::PreviewCard => {}
            HitTarget::PreviewCopyContent => {
                if let Some(path) = self
                    .active_preview
                    .as_ref()
                    .map(|p| (p.detected.resolved_path.clone(), p.detected.is_dir))
                {
                    match read_file_for_copy(&path.0) {
                        Ok(content) => {
                            if copy_to_clipboard(&content) {
                                self.show_toast(if path.1 {
                                    "Copied folder list"
                                } else {
                                    "Copied file content"
                                });
                            }
                        }
                        Err(err) => self.show_toast(err),
                    }
                }
            }
            HitTarget::PreviewCopyPath => {
                if let Some(path_str) = self
                    .active_preview
                    .as_ref()
                    .map(|p| p.detected.resolved_path.display().to_string())
                {
                    if copy_to_clipboard(&path_str) {
                        self.show_toast("Copied path");
                    }
                }
            }
            HitTarget::PreviewOpenFinder => {
                if let Some(path) = self
                    .active_preview
                    .as_ref()
                    .map(|p| p.detected.resolved_path.clone())
                {
                    if reveal_in_finder(&path) {
                        self.active_preview = None;
                        self.show_toast("Revealed in Finder");
                    }
                }
            }
            HitTarget::Pane(pane_id) => {
                self.active_preview = None;
                self.focus_pane_optimistic(&pane_id);

                // Cmd+Click (macOS) / Ctrl+Click (Linux & Windows) opens clickable URLs or paths
                if self.link_modifier_held() {
                    if let Some((row, col)) = self.cell_at_point(&pane_id, mx, my) {
                        if let Some(snap) = self.view.visible_panes.get(&pane_id) {
                            if let Some(detected_url) = detect_url_at(&pane_id, snap, row, col) {
                                if open_target(&detected_url.url) {
                                    self.show_toast("Opened URL");
                                }
                                return;
                            }
                            if let Some(cwd) = self.view.session(&pane_id).map(|s| s.cwd.clone()) {
                                if let Some(detected_path) =
                                    self.path_cache.detect_at(&pane_id, snap, row, col, &cwd)
                                {
                                    if open_path(&detected_path.resolved_path) {
                                        let label = detected_path
                                            .resolved_path
                                            .file_name()
                                            .map(|n| format!("Opened {}", n.to_string_lossy()))
                                            .unwrap_or_else(|| "Opened path".to_string());
                                        self.show_toast(label);
                                    }
                                    return;
                                }
                            }
                        }
                    }
                }

                // When the running TUI (OpenCode, Claude Code, vim, tmux, etc.) enabled mouse
                // reporting and Shift is not held, forward the click directly to the PTY instead
                // of starting a native selection highlight. Hold Shift to force native selection.
                if self.pane_mouse_reporting(&pane_id) && !self.modifiers.shift_key() {
                    self.selection = None;
                    self.selecting_pane = false;
                    if let Some((row, col)) = self.cell_at_point(&pane_id, mx, my) {
                        self.client.send(ClientRequest::MouseEvent {
                            pane_id: pane_id.clone(),
                            button: TermMouseButton::Left,
                            action: TermMouseAction::Press,
                            col,
                            row,
                            mods: self.term_mods(),
                        });
                        self.mouse_down_in_tui = Some((pane_id.clone(), TermMouseButton::Left));
                        self.last_tui_motion_cell = Some((pane_id, row, col));
                    }
                    self.request_redraw();
                    return;
                }

                if let Some(cell) = self.cell_at_point(&pane_id, mx, my) {
                    let now = Instant::now();
                    let click_count = match self.last_pane_click.as_ref() {
                        Some((ts, prev_pid, prev_cell, count))
                            if *prev_pid == pane_id
                                && prev_cell.0 == cell.0
                                && prev_cell.1.abs_diff(cell.1) <= 1
                                && now.saturating_duration_since(*ts)
                                    < Duration::from_millis(360) =>
                        {
                            (*count % 3) + 1
                        }
                        _ => 1,
                    };
                    self.last_pane_click = Some((now, pane_id.clone(), cell, click_count));

                    if click_count == 2 {
                        let bounds = self
                            .view
                            .visible_panes
                            .get(&pane_id)
                            .and_then(|snap| select_word_bounds_in_snapshot(snap, cell.0, cell.1));
                        if let Some((a, b)) = bounds {
                            self.selection = Some((pane_id, a, b));
                            self.selecting_pane = false;
                            if self.config.copy_on_select {
                                self.request_copy_active_selection();
                            }
                        } else {
                            self.selection = Some((pane_id, cell, cell));
                            self.selecting_pane = true;
                        }
                    } else if click_count == 3 {
                        let bounds = self
                            .view
                            .visible_panes
                            .get(&pane_id)
                            .and_then(|snap| select_line_bounds_in_snapshot(snap, cell.0));
                        if let Some((a, b)) = bounds {
                            self.selection = Some((pane_id, a, b));
                            self.selecting_pane = false;
                            if self.config.copy_on_select {
                                self.request_copy_active_selection();
                            }
                        } else {
                            self.selection = Some((pane_id, cell, cell));
                            self.selecting_pane = true;
                        }
                    } else {
                        self.selection = Some((pane_id, cell, cell));
                        self.selecting_pane = true;
                    }
                } else {
                    self.selection = None;
                }
            }
            HitTarget::JumpToBottom(pane_id) => {
                self.client.send(ClientRequest::ScrollToBottom {
                    pane_id: pane_id.clone(),
                });
                self.client.send(ClientRequest::FocusPane { pane_id });
            }
            HitTarget::WarpDock(pane_id) => {
                self.selection = None;
                self.active_preview = None;
                self.focus_pane_optimistic(&pane_id);
                if let (Some(layout), Some(renderer)) = (
                    self.warp_dock_layouts
                        .iter()
                        .find(|l| l.pane_id == pane_id)
                        .cloned(),
                    self.renderer.as_ref(),
                ) {
                    let cell_w = renderer.atlas.term_metrics.cell_w;
                    let cell_h = renderer.atlas.term_metrics.cell_h;
                    let vis_line = ((my - layout.text_origin_y) / cell_h).floor().max(0.0) as usize;
                    let col = ((mx - layout.text_origin_x) / cell_w).round().max(0.0) as usize;
                    self.warp_prompts.get_mut(&pane_id).set_cursor_from_visual_pos(
                        layout.max_cols,
                        layout.scroll_line + vis_line,
                        col,
                    );
                }
            }
        }
        self.request_redraw();
    }

    fn update_cursor_icon(&self) {
        let Some(ref w) = self.window else {
            return;
        };
        if self.settings_open {
            w.set_cursor(CursorIcon::Default);
            return;
        }
        if self.dragging_tab.as_ref().map(|d| d.active).unwrap_or(false)
            || self.dragging_session.as_ref().map(|d| d.active).unwrap_or(false)
        {
            w.set_cursor(CursorIcon::Grabbing);
            return;
        }
        if self.dragging_sidebar {
            w.set_cursor(CursorIcon::ColResize);
            return;
        }
        if let Some(ref drag) = self.dragging_divider {
            w.set_cursor(match drag.direction {
                SplitDirection::Vertical => CursorIcon::ColResize,
                SplitDirection::Horizontal => CursorIcon::RowResize,
            });
            return;
        }
        let (mx, my) = self.mouse_pos;
        if let Some(hr) = self.hit_regions.iter().rev().find(|h| h.rect.contains(mx, my)) {
            let icon = match hr.target {
                HitTarget::SidebarResize => CursorIcon::ColResize,
                HitTarget::Divider { direction, .. } => match direction {
                    SplitDirection::Vertical => CursorIcon::ColResize,
                    SplitDirection::Horizontal => CursorIcon::RowResize,
                },
                HitTarget::Pane(ref pid) => {
                    let over_path = self
                        .active_preview
                        .as_ref()
                        .map(|p| p.anchor_rect.contains(mx, my))
                        .unwrap_or(false);
                    let over_url = self
                        .hovered_url
                        .as_ref()
                        .map(|u| u.pane_id == *pid)
                        .unwrap_or(false);
                    if over_path || over_url {
                        CursorIcon::Pointer
                    } else if self.pane_mouse_reporting(pid) && !self.modifiers.shift_key() {
                        CursorIcon::Default
                    } else {
                        CursorIcon::Text
                    }
                }
                HitTarget::WarpDock(_) => CursorIcon::Text,
                HitTarget::PreviewCard | HitTarget::TitlebarDrag | HitTarget::AppMetrics => {
                    CursorIcon::Default
                }
                _ => CursorIcon::Pointer,
            };
            w.set_cursor(icon);
        } else {
            w.set_cursor(CursorIcon::Default);
        }
    }
}

#[cfg(target_os = "macos")]
fn winit_option_as_alt(
    setting: rulo_core::MacosOptionAsAlt,
) -> winit::platform::macos::OptionAsAlt {
    use rulo_core::MacosOptionAsAlt;
    use winit::platform::macos::OptionAsAlt;
    match setting {
        MacosOptionAsAlt::False => OptionAsAlt::None,
        MacosOptionAsAlt::Left => OptionAsAlt::OnlyLeft,
        MacosOptionAsAlt::Right => OptionAsAlt::OnlyRight,
        MacosOptionAsAlt::True => OptionAsAlt::Both,
    }
}

impl ApplicationHandler<AppEvent> for RuloApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attrs = Window::default_attributes()
            .with_title("RULO")
            .with_inner_size(LogicalSize::new(1360.0, 840.0))
            .with_min_inner_size(LogicalSize::new(720.0, 480.0));
        #[cfg(target_os = "macos")]
        let attrs = {
            use winit::platform::macos::WindowAttributesExtMacOS;
            attrs.with_option_as_alt(winit_option_as_alt(self.config.macos_option_as_alt))
        };

        let window = Arc::new(
            event_loop
                .create_window(attrs)
                .expect("failed to create main macOS window"),
        );

        if let Err(err) = configure_macos_window(&window) {
            tracing::warn!("macOS chrome configuration error: {}", err);
        }

        self.menu_keybinds = self.config.keybinds.clone();
        let menu_proxy = self.proxy.clone();
        self._menu_bar = NativeMenuBar::install(
            Arc::new(move |act| {
                let _ = menu_proxy.send_event(AppEvent::Menu(act));
            }),
            &self.keybinds,
        );

        let renderer = Renderer::new(
            Arc::clone(&window),
            &self.config.font_family,
            self.config.font_size,
        )
        .expect("failed to initialize GPU renderer");
        window.set_ime_allowed(true);
        self.window = Some(window);
        self.renderer = Some(renderer);
        self.request_redraw();
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: AppEvent) {
        match event {
            AppEvent::Daemon(msg) => self.handle_daemon_message(msg, event_loop),
            AppEvent::NotifyCallback(cb) => self.handle_notify_callback(cb),
            AppEvent::Menu(act) => self.handle_menu_action(act, event_loop),
            AppEvent::DelayedSubmit { pane_id, text } => {
                self.client.send(ClientRequest::SubmitText { pane_id, text });
            }
            AppEvent::ClipboardMedia {
                pane_id,
                ext,
                result,
            } => self.finish_clipboard_media(pane_id, ext, result),
        }
    }

    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        if self.config_dirty {
            self.config.save();
            self.config_dirty = false;
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        match event {
            // Closing window detaches GUI cleanly — persistent daemon keeps EVERY PTY & agent running!
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Occluded(occluded) => {
                self.window_occluded = occluded;
                if !occluded {
                    self.request_redraw();
                }
            }
            WindowEvent::Focused(focused) => {
                self.window_focused = focused;
                if !focused {
                    self.active_preview = None;
                    self.reset_pointer_state();
                }
                let front = focused && is_app_frontmost();
                self.client
                    .send(ClientRequest::SetClientFocus { frontmost: front });
                if focused {
                    self.notifier.refresh_authorization_status();
                    if let Some(pid) = self.view.focused_pane_id().map(str::to_string) {
                        self.notifier.dismiss_pane(&pid);
                        self.client.send(ClientRequest::FocusChanged {
                            pane_id: pid,
                            focused: true,
                        });
                    }
                } else if let Some(pid) = self.view.focused_pane_id().map(str::to_string) {
                    self.client.send(ClientRequest::FocusChanged {
                        pane_id: pid,
                        focused: false,
                    });
                }
                self.request_redraw();
            }
            WindowEvent::Resized(size) => {
                if let (Some(w), Some(r)) = (&self.window, &mut self.renderer) {
                    r.resize(size.width, size.height, w.scale_factor() as f32);
                }
                self.request_redraw();
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                if let (Some(w), Some(r)) = (&self.window, &mut self.renderer) {
                    let size = w.inner_size();
                    r.resize(size.width, size.height, scale_factor as f32);
                }
                self.request_redraw();
            }
            WindowEvent::ModifiersChanged(mods) => {
                self.modifiers = mods.state();
                self.alt_sides = (
                    mods.lalt_state() == ModifiersKeyState::Pressed,
                    mods.ralt_state() == ModifiersKeyState::Pressed,
                );
                let url_changed = self.update_hovered_url();
                self.update_cursor_icon();
                if url_changed {
                    self.request_redraw();
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                let scale = self
                    .window
                    .as_ref()
                    .map(|w| w.scale_factor() as f32)
                    .unwrap_or(1.0);
                let mx = position.x as f32 / scale;
                let my = position.y as f32 / scale;
                self.mouse_pos = (mx, my);

                if let Some(mut drag) = self.dragging_tab.take() {
                    drag.current_x = mx;
                    if !drag.active && (mx - drag.start_x).abs() > 6.0 {
                        drag.active = true;
                        self.active_preview = None;
                    }
                    if drag.active {
                        let cur_rect_x = self
                            .tab_rects
                            .iter()
                            .find(|(i, _)| *i == drag.tab_idx)
                            .map(|(_, r)| r.x);
                        let swap_target = self.tab_rects.iter().find_map(|&(other_idx, other_rect)| {
                            if other_idx == drag.tab_idx {
                                return None;
                            }
                            let mid = other_rect.x + other_rect.w * 0.5;
                            if (other_idx > drag.tab_idx && mx > mid)
                                || (other_idx < drag.tab_idx && mx < mid)
                            {
                                Some((other_idx, other_rect.x))
                            } else {
                                None
                            }
                        });
                        if let Some((to_idx, target_x)) = swap_target {
                            let from_idx = drag.tab_idx;
                            self.client.send(ClientRequest::MoveTab {
                                from: from_idx,
                                to: to_idx,
                            });
                            if from_idx < self.view.tabs.len() && to_idx < self.view.tabs.len() {
                                let tab = self.view.tabs.remove(from_idx);
                                self.view.tabs.insert(to_idx, tab);
                                if self.view.active_tab == from_idx {
                                    self.view.active_tab = to_idx;
                                }
                            }
                            if let Some(old_x) = cur_rect_x {
                                drag.start_x += target_x - old_x;
                            } else {
                                drag.start_x = mx;
                            }
                            drag.tab_idx = to_idx;
                        }
                    }
                    self.dragging_tab = Some(drag);
                    self.update_cursor_icon();
                    self.request_redraw();
                    return;
                }

                if let Some(mut sdrag) = self.dragging_session.take() {
                    sdrag.current_y = my;
                    if !sdrag.active && (my - sdrag.start_y).abs() > 6.0 {
                        sdrag.active = true;
                        self.active_preview = None;
                    }
                    if sdrag.active {
                        let cur_pos = self
                            .session_row_rects
                            .iter()
                            .enumerate()
                            .find(|(_, (id, _, _))| *id == sdrag.pane_id)
                            .map(|(i, (_, _, r))| (i, r.y));
                        if let Some((cur_order, old_y)) = cur_pos {
                            let target = self
                                .session_row_rects
                                .iter()
                                .enumerate()
                                .find_map(|(other_order, (other_id, other_group, other_rect))| {
                                    if *other_id == sdrag.pane_id || *other_group != sdrag.group {
                                        return None;
                                    }
                                    let mid = other_rect.y + other_rect.h * 0.5;
                                    if (other_order > cur_order && my > mid)
                                        || (other_order < cur_order && my < mid)
                                    {
                                        Some((other_id.clone(), other_rect.y))
                                    } else {
                                        None
                                    }
                                });
                            if let Some((target_id, target_y)) = target {
                                self.client.send(ClientRequest::MoveSession {
                                    pane_id: sdrag.pane_id.clone(),
                                    target_pane_id: target_id.clone(),
                                });
                                // Optimistic local reorder for instant smooth visual feedback
                                if let (Some(from_i), Some(to_i)) = (
                                    self.view
                                        .sessions
                                        .iter()
                                        .position(|s| s.pane_id == sdrag.pane_id),
                                    self.view
                                        .sessions
                                        .iter()
                                        .position(|s| s.pane_id == target_id),
                                ) {
                                    let item = self.view.sessions.remove(from_i);
                                    let ins = to_i.min(self.view.sessions.len());
                                    self.view.sessions.insert(ins, item);
                                }
                                sdrag.start_y += target_y - old_y;
                            }
                        }
                    }
                    self.dragging_session = Some(sdrag);
                    self.update_cursor_icon();
                    self.request_redraw();
                    return;
                }

                if self.dragging_sidebar {
                    let win_w = self
                        .renderer
                        .as_ref()
                        .map(|r| r.logical_size().0)
                        .unwrap_or(1360.0);
                    if mx < 125.0 {
                        self.chrome.sidebar_expanded = false;
                        self.chrome.search_focused = false;
                    } else {
                        self.chrome.sidebar_expanded = true;
                        let max_w = (win_w * 0.45).max(200.0).min(440.0);
                        let new_w = mx.clamp(190.0, max_w);
                        self.chrome.sidebar_width = new_w;
                        self.config.sidebar_width = new_w;
                    }
                    self.update_cursor_icon();
                    self.request_redraw();
                    return;
                }

                if let Some(ref drag) = self.dragging_divider {
                    let new_ratio = match drag.direction {
                        SplitDirection::Vertical => {
                            (mx - drag.container_rect.x) / drag.container_rect.w.max(1.0)
                        }
                        SplitDirection::Horizontal => {
                            (my - drag.container_rect.y) / drag.container_rect.h.max(1.0)
                        }
                    };
                    self.client.send(ClientRequest::SetDividerRatio {
                        path: drag.path.clone(),
                        ratio: new_ratio,
                    });
                    self.update_cursor_icon();
                    return;
                }

                if let Some((pid, btn)) = self.mouse_down_in_tui.clone() {
                    if self.pane_mouse_drag(&pid) {
                        if let Some((row, col)) = self.cell_at_point(&pid, mx, my) {
                            let key = (pid.clone(), row, col);
                            if self.last_tui_motion_cell.as_ref() != Some(&key) {
                                self.last_tui_motion_cell = Some(key);
                                self.client.send(ClientRequest::MouseEvent {
                                    pane_id: pid,
                                    button: btn,
                                    action: TermMouseAction::Move,
                                    col,
                                    row,
                                    mods: self.term_mods(),
                                });
                            }
                        }
                    }
                    return;
                }

                if self.selecting_pane {
                    if let Some(pid_clone) = self.selection.as_ref().map(|(pid, _, _)| pid.clone())
                    {
                        if let Some(cell) = self.cell_at_point(&pid_clone, mx, my) {
                            if let Some((_, _, ref mut end)) = self.selection {
                                *end = cell;
                            }
                        }
                    }
                } else if self.config.focus_follows_mouse
                    && !self.settings_open
                    && !self.chrome.search_focused
                    && self.pane_rects.len() > 1
                {
                    let over_popover = self
                        .active_preview
                        .as_ref()
                        .and_then(|p| p.popover_rect)
                        .map(|r| r.contains(mx, my))
                        .unwrap_or(false);
                    if !over_popover {
                        if let Some((pid, _)) = self
                            .pane_rects
                            .iter()
                            .find(|(_, r)| r.contains(mx, my))
                        {
                            let pid_owned = pid.clone();
                            self.focus_pane_optimistic(&pid_owned);
                        }
                    }
                }

                if !self.selecting_pane
                    && !self.settings_open
                    && !self.modifiers.shift_key()
                {
                    if let Some((pid, _)) = self
                        .pane_rects
                        .iter()
                        .find(|(_, r)| r.contains(mx, my))
                        .cloned()
                    {
                        if self.pane_mouse_motion(&pid) {
                            if let Some((row, col)) = self.cell_at_point(&pid, mx, my) {
                                let key = (pid.clone(), row, col);
                                if self.last_tui_motion_cell.as_ref() != Some(&key) {
                                    self.last_tui_motion_cell = Some(key);
                                    self.client.send(ClientRequest::MouseEvent {
                                        pane_id: pid,
                                        button: TermMouseButton::None,
                                        action: TermMouseAction::Move,
                                        col,
                                        row,
                                        mods: self.term_mods(),
                                    });
                                }
                            }
                        }
                    }
                }

                let preview_changed = self.update_hover_preview();
                let url_changed = self.update_hovered_url();
                self.update_cursor_icon();

                // Skip redundant 120Hz full GPU redraws when moving the cursor within the same
                // static hit target (pane, tab, project, chat row, metrics pill, titlebar, etc.)
                // with no selection drag, hover preview change, or target transition!
                let current_target = self
                    .hit_regions
                    .iter()
                    .rev()
                    .find(|hr| hr.rect.contains(mx, my))
                    .map(|hr| hr.target.clone());
                let target_changed = current_target != self.last_hovered_target;
                let steady_hover = !target_changed
                    && !preview_changed
                    && !url_changed
                    && !self.selecting_pane
                    && !self.settings_open;
                self.last_hovered_target = current_target;

                if !steady_hover {
                    self.request_redraw();
                }
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Left,
                ..
            } => {
                self.handle_mouse_press();
            }
            WindowEvent::MouseInput {
                state: ElementState::Released,
                button: MouseButton::Left,
                ..
            } => {
                if matches!(self.mouse_down_in_tui, Some((_, TermMouseButton::Left))) {
                    if let Some((pid, _)) = self.mouse_down_in_tui.take() {
                        self.last_tui_motion_cell = None;
                        let (mx, my) = self.mouse_pos;
                        let (row, col) = self.cell_at_point(&pid, mx, my).unwrap_or((0, 0));
                        self.client.send(ClientRequest::MouseEvent {
                            pane_id: pid,
                            button: TermMouseButton::Left,
                            action: TermMouseAction::Release,
                            col,
                            row,
                            mods: self.term_mods(),
                        });
                    }
                }

                if self.dragging_tab.is_some() || self.dragging_session.is_some() {
                    self.dragging_tab = None;
                    self.dragging_session = None;
                    self.request_redraw();
                }

                if self.dragging_sidebar {
                    self.dragging_sidebar = false;
                    self.chrome.sidebar_dragging = false;
                    self.apply_config_and_save();
                }
                self.dragging_divider = None;

                if self.selecting_pane {
                    self.selecting_pane = false;
                    if let Some((_, a, b)) = self.selection {
                        if a == b {
                            self.selection = None;
                        } else if self.config.copy_on_select {
                            self.request_copy_active_selection();
                        }
                    }
                    self.request_redraw();
                }
                self.update_cursor_icon();
            }
            WindowEvent::MouseInput {
                state,
                button: MouseButton::Right,
                ..
            } => {
                self.handle_non_left_mouse_input(
                    TermMouseButton::Right,
                    state == ElementState::Pressed,
                );
            }
            WindowEvent::MouseInput {
                state,
                button: MouseButton::Middle,
                ..
            } => {
                self.handle_non_left_mouse_input(
                    TermMouseButton::Middle,
                    state == ElementState::Pressed,
                );
            }
            WindowEvent::DroppedFile(path) => {
                self.pending_dropped_files.push(path);
            }
            WindowEvent::MouseWheel { delta, phase, .. } => {
                if self.settings_open {
                    if self.settings_tab == SettingsTab::Shortcuts {
                        let dy = match delta {
                            MouseScrollDelta::LineDelta(_, y) => -y * 28.0,
                            MouseScrollDelta::PixelDelta(pos) => -(pos.y as f32),
                        };
                        self.settings_scroll = (self.settings_scroll + dy).clamp(0.0, 420.0);
                        self.request_redraw();
                    }
                    return;
                }
                if matches!(
                    phase,
                    TouchPhase::Started | TouchPhase::Ended | TouchPhase::Cancelled
                ) {
                    self.scroll_accum_y = 0.0;
                }

                let scale = self
                    .window
                    .as_ref()
                    .map(|w| w.scale_factor())
                    .unwrap_or(1.0)
                    .max(1.0);
                let cell_h = self
                    .renderer
                    .as_ref()
                    .map(|r| r.atlas.term_metrics.cell_h as f64)
                    .unwrap_or(18.0)
                    .clamp(12.0, 26.0);

                let (mx, my) = self.mouse_pos;
                if let Some(srect) = self.sidebar_list_rect {
                    if srect.contains(mx, my) {
                        let px_delta = match delta {
                            MouseScrollDelta::LineDelta(_, y) => y as f64 * 40.0,
                            MouseScrollDelta::PixelDelta(pos) => pos.y / scale,
                        };
                        if px_delta.abs() > 0.01 {
                            self.chrome.sidebar_scroll =
                                (self.chrome.sidebar_scroll - px_delta as f32).max(0.0);
                            self.request_redraw();
                        }
                        return;
                    }
                }

                let hovered_pane = self
                    .pane_rects
                    .iter()
                    .find(|(_, r)| r.contains(mx, my))
                    .map(|(id, _)| id.clone());
                let Some(pane_id) = hovered_pane else {
                    return;
                };

                if self.scroll_accum_pane.as_deref() != Some(pane_id.as_str()) {
                    self.scroll_accum_pane = Some(pane_id.clone());
                    self.scroll_accum_y = 0.0;
                }

                let lines: i32 = match delta {
                    MouseScrollDelta::LineDelta(_, y) => {
                        let scaled = (y * 3.0).round() as i32;
                        if scaled == 0 && y.abs() > 0.01 {
                            y.signum() as i32
                        } else {
                            scaled
                        }
                    }
                    MouseScrollDelta::PixelDelta(pos) => {
                        let logical_dy = pos.y / scale;
                        if logical_dy.abs() < 0.01 {
                            0
                        } else {
                            // Reset immediately when user reverses scroll direction
                            if (self.scroll_accum_y > 0.0 && logical_dy < 0.0)
                                || (self.scroll_accum_y < 0.0 && logical_dy > 0.0)
                            {
                                self.scroll_accum_y = 0.0;
                            }
                            self.scroll_accum_y += logical_dy;
                            let step_px = cell_h;
                            let emitted = (self.scroll_accum_y / step_px).trunc() as i32;
                            if emitted != 0 {
                                self.scroll_accum_y -= emitted as f64 * step_px;
                            }
                            emitted
                        }
                    }
                };

                if lines != 0 {
                    self.active_preview = None;
                    let (row, col) = self.cell_at_point(&pane_id, mx, my).unwrap_or((0, 0));
                    self.client.send(ClientRequest::ScrollLines {
                        pane_id,
                        delta: lines,
                        col,
                        row,
                        mods: self.term_mods(),
                    });
                }
            }
            WindowEvent::Ime(ime) => {
                use winit::event::Ime;
                match ime {
                    Ime::Enabled => self.ime.on_enabled(),
                    Ime::Disabled => self.ime.on_disabled(),
                    Ime::Preedit(text, cursor) => {
                        self.ime.on_preedit(text, cursor);
                        self.request_redraw();
                    }
                    Ime::Commit(text) => {
                        if let Some(text) = self.ime.on_commit(text, Instant::now()) {
                            self.deliver_ime_commit(text);
                        }
                    }
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                let term_mode = self.focused_pane_term_mode();
                if event.state != ElementState::Pressed {
                    // Forward key release events only when Kitty REPORT_EVENT_TYPES is enabled
                    if !self.settings_open
                        && !self.chrome.search_focused
                        && term_mode.contains(alacritty_terminal::term::TermMode::REPORT_EVENT_TYPES)
                    {
                        if let Some(bytes) = encode_key_for_pty(&event, self.modifiers, term_mode, self.alt_as_meta()) {
                            if let Some(pid) = self.view.focused_pane_id().map(str::to_string) {
                                self.client.send(ClientRequest::WriteBytes {
                                    pane_id: pid,
                                    bytes,
                                });
                            }
                        }
                    }
                    return;
                }
                // Interactive shortcut capture in Settings -> Shortcuts takes top priority!
                if self.settings_open {
                    if let Some(action) = self.capturing_shortcut.clone() {
                        if matches!(event.logical_key, Key::Named(NamedKey::Escape)) {
                            self.capturing_shortcut = None;
                            self.request_redraw();
                            return;
                        }
                        if let Some(trigger) = format_trigger_for_config(&event, self.modifiers) {
                            self.config.rebind_action(&action, &trigger);
                            self.capturing_shortcut = None;
                            self.apply_config_and_save();
                            self.show_toast(&format!(
                                "Shortcut updated: {}",
                                crate::input::format_trigger_display(&trigger)
                            ));
                        }
                        return;
                    }
                }
                if let Some(shortcut) = self.keybinds.match_event(&event, self.modifiers) {
                    if !event.repeat || shortcut_allows_repeat(&shortcut) {
                        self.handle_shortcut(shortcut, event_loop);
                    }
                    return;
                }

                if self.settings_open {
                    if matches!(event.logical_key, Key::Named(NamedKey::Escape)) {
                        self.settings_open = false;
                        self.capturing_shortcut = None;
                        self.request_redraw();
                    }
                    return;
                }

                // While composing (or for a duplicate of just-committed text) the IME owns
                // the key; do not also deliver it to the search box, dock or PTY.
                if self
                    .ime
                    .should_suppress_key(event.text.as_deref(), Instant::now())
                {
                    return;
                }

                if self.chrome.search_focused {
                    match &event.logical_key {
                        Key::Named(NamedKey::Escape) | Key::Named(NamedKey::Enter) => {
                            self.chrome.search_focused = false;
                        }
                        Key::Named(NamedKey::Backspace) => {
                            self.chrome.search_query.pop();
                        }
                        _ => {
                            if let Some(txt) = event.text.as_ref().filter(|_| !self.modifiers.super_key()) {
                                for ch in txt.chars() {
                                    if !ch.is_control() {
                                        self.chrome.search_query.push(ch);
                                    }
                                }
                            }
                        }
                    }
                    self.request_redraw();
                    return;
                }

                // Route keyboard input to the Warp Command Dock when active for the focused Shell pane
                if let Some(pid) = self.view.focused_pane_id().map(str::to_string) {
                    if self.is_pane_warp_dock_active(&pid) {
                        if self.modifiers.super_key()
                            && !self.modifiers.control_key()
                            && !self.modifiers.alt_key()
                        {
                            if let Key::Character(ref s) = event.logical_key {
                                if s.eq_ignore_ascii_case("x") {
                                    if let Some(cut) =
                                        self.warp_prompts.get_mut(&pid).cut_selection()
                                    {
                                        if copy_to_clipboard(&cut) {
                                            self.show_toast("Cut");
                                        }
                                        self.request_redraw();
                                    }
                                    return;
                                }
                            }
                        }

                        let cwd = self
                            .view
                            .session(&pid)
                            .map(|s| s.cwd.clone())
                            .unwrap_or_else(initial_working_dir);
                        let action = self.warp_prompts.handle_key(
                            &pid,
                            &event,
                            self.modifiers,
                            &cwd,
                        );
                        match action {
                            WarpKeyAction::Handled => {
                                self.selection = None;
                                self.active_preview = None;
                                self.request_redraw();
                                return;
                            }
                            WarpKeyAction::Submit(cmd) => {
                                self.selection = None;
                                self.active_preview = None;
                                if cmd.is_empty() {
                                    self.client.send(ClientRequest::WriteBytes {
                                        pane_id: pid,
                                        bytes: b"\r".to_vec(),
                                    });
                                } else {
                                    self.client.send(ClientRequest::SubmitText {
                                        pane_id: pid,
                                        text: cmd,
                                    });
                                }
                                self.request_redraw();
                                return;
                            }
                            WarpKeyAction::PassThroughBytes(bytes) => {
                                self.selection = None;
                                self.active_preview = None;
                                self.client.send(ClientRequest::WriteBytes {
                                    pane_id: pid,
                                    bytes,
                                });
                                self.request_redraw();
                                return;
                            }
                            WarpKeyAction::Ignored => {
                                return;
                            }
                        }
                    }
                }

                if let Some(bytes) = encode_key_for_pty(&event, self.modifiers, term_mode, self.alt_as_meta()) {
                    self.selection = None;
                    self.active_preview = None;
                    if let Some(pid) = self.view.focused_pane_id().map(str::to_string) {
                        self.client.send(ClientRequest::WriteBytes {
                            pane_id: pid,
                            bytes,
                        });
                    }
                }
            }
            WindowEvent::RedrawRequested => {
                if self.window_occluded {
                    return;
                }
                let Some(renderer) = &mut self.renderer else {
                    return;
                };
                let (w, h) = renderer.logical_size();
                let sel_ref = self
                    .selection
                    .as_ref()
                    .map(|(pid, a, b)| (pid.as_str(), *a, *b));
                let preview_ref = self.active_preview.as_ref().map(|p| HoverPreviewView {
                    detected: &p.detected,
                    data: &p.data,
                    anchor_rect: p.anchor_rect,
                });
                let now = Instant::now();
                let toast_ref = self
                    .toast
                    .as_ref()
                    .and_then(|(msg, exp)| if now < *exp { Some(msg.as_str()) } else { None });
                let anim_time = self.anim_epoch.elapsed().as_secs_f32();
                self.last_anim_frame = now;
                let dragging_tab_param = self
                    .dragging_tab
                    .as_ref()
                    .filter(|d| d.active)
                    .map(|d| (d.tab_idx, d.current_x - d.start_x));
                let dragging_session_param = self
                    .dragging_session
                    .as_ref()
                    .filter(|d| d.active)
                    .map(|d| (d.pane_id.as_str(), d.current_y - d.start_y));
                let hovered_url_ref = self
                    .hovered_url
                    .as_ref()
                    .map(|u| (u.pane_id.as_str(), u.row, u.col_start, u.col_end));
                let frame = build_ui_frame(UiFrameInput {
                    dl: &mut self.draw_list,
                    view: &self.view,
                    chrome: &self.chrome,
                    config: &self.config,
                    theme: &self.theme,
                    atlas: &mut renderer.atlas,
                    icons: &renderer.icons,
                    width: w,
                    height: h,
                    mouse_pos: self.mouse_pos,
                    window_focused: self.window_focused,
                    settings_open: self.settings_open,
                    settings_tab: self.settings_tab,
                    capturing_shortcut: self.capturing_shortcut.as_deref(),
                    settings_scroll: self.settings_scroll,
                    selection: sel_ref,
                    hover_preview: preview_ref,
                    hovered_url: hovered_url_ref,
                    toast: toast_ref,
                    anim_time_secs: anim_time,
                    arc_anim: &mut self.arc_anim,
                    dragging_tab: dragging_tab_param,
                    dragging_session: dragging_session_param,
                    app_metrics: self.app_metrics,
                    warp_prompts: &self.warp_prompts,
                    ime_preedit: Some(self.ime.preedit()).filter(|p| !p.is_empty()),
                });
                self.hit_regions = frame.hit_regions;
                self.sidebar_list_rect = frame.sidebar_list_rect;
                self.action_row_rects = frame.action_row_rects;
                self.tab_rects = frame.tab_rects;
                self.session_row_rects = frame.session_row_rects;
                self.filter_anim_interval_ms = frame.filter_anim_interval_ms;
                self.main_rect = frame.main_rect;
                self.pane_rects = frame.pane_rects;
                self.pane_output_layouts = frame.pane_output_layouts;
                self.warp_dock_layouts = frame.warp_dock_layouts;
                self.search_ime_anchor = frame.search_ime_anchor;
                if let Some(ref mut preview) = self.active_preview {
                    preview.popover_rect = frame.preview_popover_rect;
                }

                self.last_pane_sizes
                    .retain(|pid, _| self.view.session(pid).is_some());
                // Notify daemon only when a visible pane's grid (cols, rows) changed
                for (pid, cols, rows) in frame.pane_sizes {
                    if self.last_pane_sizes.get(&pid).copied() != Some((cols, rows)) {
                        self.last_pane_sizes.insert(pid.clone(), (cols, rows));
                        self.client.send(ClientRequest::ResizePane {
                            pane_id: pid,
                            cols,
                            rows,
                        });
                    }
                }

                renderer.render(&self.draw_list, self.theme.window_bg);
                self.update_ime_cursor_area();
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if !self.pending_dropped_files.is_empty() {
            let paths = std::mem::take(&mut self.pending_dropped_files);
            let (mx, my) = self.mouse_pos;
            let target_pane = self
                .pane_rects
                .iter()
                .find(|(_, r)| r.contains(mx, my))
                .map(|(id, _)| id.clone())
                .or_else(|| self.view.focused_pane_id().map(str::to_string));
            if let Some(pid) = target_pane {
                self.selection = None;
                self.active_preview = None;
                self.client.send(ClientRequest::FocusPane {
                    pane_id: pid.clone(),
                });
                let formatted = format_paths_for_paste(&paths);
                if self.is_pane_warp_dock_active(&pid) {
                    self.warp_prompts.get_mut(&pid).insert_str(&formatted);
                    self.request_redraw();
                } else {
                    self.client.send(ClientRequest::PasteText {
                        pane_id: pid,
                        text: formatted,
                    });
                }
                let label = if paths.len() == 1 {
                    paths[0]
                        .file_name()
                        .map(|n| format!("Attached {}", n.to_string_lossy()))
                        .unwrap_or_else(|| "Attached file".to_string())
                } else {
                    format!("Attached {} files", paths.len())
                };
                self.show_toast(label);
            }
        }

        let now = Instant::now();
        let mut next_wakeup: Option<Instant> = None;
        let mut need_redraw = false;

        if let Some((_, exp)) = self.toast {
            if now >= exp {
                self.toast = None;
                need_redraw = true;
            } else {
                next_wakeup = Some(exp);
            }
        }

        if let Some(ref preview) = self.active_preview {
            if let Some(left_at) = preview.left_at {
                let close_at = left_at + Duration::from_millis(220);
                if now >= close_at {
                    self.active_preview = None;
                    need_redraw = true;
                } else {
                    next_wakeup = Some(match next_wakeup {
                        Some(cur) => cur.min(close_at),
                        None => close_at,
                    });
                }
            }
        }

        // Smooth 60fps hover-split animation for the full-width [New session | Search] row
        let mut animate_action_row = false;
        if !self.window_occluded && self.chrome.sidebar_expanded && !self.settings_open {
            let (mx, my) = self.mouse_pos;
            let (hover_new, hover_search) = match self.action_row_rects {
                Some((nr, sr)) => (nr.contains(mx, my), sr.contains(mx, my)),
                None => (false, false),
            };
            let target_split: f32 =
                if self.chrome.search_focused || !self.chrome.search_query.is_empty() || hover_search {
                    1.0
                } else if hover_new {
                    -1.0
                } else {
                    0.0
                };

            let dt = now
                .saturating_duration_since(self.last_anim_frame)
                .as_secs_f32()
                .clamp(0.004, 0.05);
            let k = (dt * 18.0).min(1.0);
            let diff = target_split - self.chrome.action_split;
            if diff.abs() <= 0.008 {
                if (self.chrome.action_split - target_split).abs() > f32::EPSILON {
                    self.chrome.action_split = target_split;
                    need_redraw = true;
                }
            } else {
                self.chrome.action_split += diff * k;
                need_redraw = true;
                animate_action_row = true;
            }
        }

        // Drive smooth 60fps animation when compact rail has Working AI chat OR action row is easing
        let animate_compact_loader = !self.window_occluded
            && self.window_focused
            && !self.chrome.sidebar_expanded
            && !self.settings_open
            && self
                .view
                .sessions
                .iter()
                .any(|s| !s.archived && s.agent.is_ai_agent() && s.status == AgentStatus::Working);
        if animate_compact_loader || animate_action_row {
            let next_frame = self.last_anim_frame + Duration::from_millis(16);
            let wake_at = if now >= next_frame {
                self.request_redraw();
                now + Duration::from_millis(16)
            } else {
                next_frame
            };
            next_wakeup = Some(match next_wakeup {
                Some(cur) => cur.min(wake_at),
                None => wake_at,
            });
        } else if !self.window_occluded && self.window_focused && !self.settings_open {
            if let Some(interval_ms) = self.filter_anim_interval_ms {
                let step = Duration::from_millis(interval_ms);
                let next_frame = self.last_anim_frame + step;
                let wake_at = if now >= next_frame {
                    self.request_redraw();
                    now + step
                } else {
                    next_frame
                };
                next_wakeup = Some(match next_wakeup {
                    Some(cur) => cur.min(wake_at),
                    None => wake_at,
                });
            }
        }

        // Low-frequency (2s) native GUI + Metal GPU telemetry sampling (zero wakeups when occluded/unfocused)
        if !self.window_occluded && self.window_focused && self.chrome.sidebar_expanded {
            let metrics_interval = Duration::from_secs(2);
            let next_sample = self.last_metrics_sample + metrics_interval;
            if now >= next_sample {
                let elapsed = now
                    .saturating_duration_since(self.last_metrics_sample)
                    .as_secs_f64();
                let usage = rulo_core::sample_pid_usage(std::process::id() as i32);
                let gui_cpu = if self.last_gui_cpu_ns > 0 {
                    rulo_core::compute_cpu_percent(self.last_gui_cpu_ns, usage.cpu_time_ns, elapsed)
                } else {
                    0.0
                };
                let (gpu_pct, gpu_vram) = self
                    .renderer
                    .as_mut()
                    .map(|r| r.sample_gpu_metrics(elapsed))
                    .unwrap_or((0.0, 0));

                let temp_c = rulo_core::sample_soc_temperature_c();

                let prev = self.app_metrics;
                self.app_metrics = AppResourceMetrics {
                    gui_rss_bytes: usage.rss_bytes,
                    gui_cpu_percent: gui_cpu,
                    gpu_percent: gpu_pct,
                    gpu_vram_bytes: gpu_vram,
                    temp_celsius: temp_c,
                };
                self.last_gui_cpu_ns = usage.cpu_time_ns;
                self.last_metrics_sample = now;

                let changed = (prev.gui_rss_bytes / (1024 * 1024))
                    != (usage.rss_bytes / (1024 * 1024))
                    || (prev.gui_cpu_percent.round() as u32) != (gui_cpu.round() as u32)
                    || (prev.gpu_percent.round() as u32) != (gpu_pct.round() as u32)
                    || (prev.gpu_vram_bytes / (1024 * 1024)) != (gpu_vram / (1024 * 1024))
                    || prev.temp_celsius.map(|t| t.round() as i32)
                        != temp_c.map(|t| t.round() as i32);
                if changed {
                    need_redraw = true;
                }
                let wake_at = now + metrics_interval;
                next_wakeup = Some(match next_wakeup {
                    Some(cur) => cur.min(wake_at),
                    None => wake_at,
                });
            } else {
                next_wakeup = Some(match next_wakeup {
                    Some(cur) => cur.min(next_sample),
                    None => next_sample,
                });
            }
        }

        if need_redraw {
            self.update_cursor_icon();
            self.request_redraw();
        }

        self.flush_config_if_due();
        if self.config_dirty {
            let due = self.last_config_save.unwrap_or(now) + CONFIG_SAVE_DEBOUNCE;
            next_wakeup = Some(next_wakeup.map_or(due, |cur| cur.min(due)));
        }

        if let Some(until) = next_wakeup {
            event_loop.set_control_flow(ControlFlow::WaitUntil(until));
        } else {
            event_loop.set_control_flow(ControlFlow::Wait);
        }
    }
}

fn point_keeps_preview_open(mx: f32, my: f32, anchor: Rect, popover: Option<Rect>) -> bool {
    let anchor_pad = Rect::new(anchor.x - 4.0, anchor.y - 4.0, anchor.w + 8.0, anchor.h + 8.0);
    if anchor_pad.contains(mx, my) {
        return true;
    }
    let Some(pop) = popover else {
        return false;
    };
    let pop_pad = Rect::new(pop.x - 6.0, pop.y - 6.0, pop.w + 12.0, pop.h + 12.0);
    if pop_pad.contains(mx, my) {
        return true;
    }
    // Bridge corridor between anchor and popover so moving straight to the buttons never dismisses it
    let bridge_left = anchor.x.min(pop.x) - 6.0;
    let bridge_right = (anchor.x + anchor.w).max(pop.x + pop.w) + 6.0;
    let (bridge_top, bridge_bot) = if pop.y + pop.h <= anchor.y {
        (pop.y + pop.h - 2.0, anchor.y + 2.0)
    } else {
        (anchor.y + anchor.h - 2.0, pop.y + 2.0)
    };
    mx >= bridge_left && mx <= bridge_right && my >= bridge_top && my <= bridge_bot
}

fn theme_from_config(cfg: &AppConfig) -> Theme {
    let mut theme = Theme::default();
    if let Some(bg) = parse_hex_color(&cfg.background) {
        theme.terminal_bg = Rgba::from_hex(bg);
    }
    if let Some(cc) = parse_hex_color(&cfg.cursor_color) {
        theme.cursor_bg = Rgba::from_hex(cc);
    }
    if let Some(ct) = parse_hex_color(&cfg.cursor_text) {
        theme.cursor_fg = Rgba::from_hex(ct);
    }
    if let Some(ac) = parse_hex_color(&cfg.accent_color) {
        theme.accent_orange = Rgba::from_hex(ac);
    }
    theme
}

fn initial_working_dir() -> PathBuf {
    if let Ok(cwd) = std::env::current_dir() {
        if cwd != PathBuf::from("/") {
            return cwd;
        }
    }
    let home = rulo_core::home_dir();
    let dev = home.join("Developer");
    if dev.is_dir() {
        return dev;
    }
    home
}

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    // Persistent background daemon mode (keeps all PTYs, tabs, splits & agents alive when GUI closes)
    if std::env::args().any(|a| a == "--daemon") {
        let detached_notify: Arc<dyn Fn(&AgentNotificationEvent) + Send + Sync> =
            Arc::new(|ev| {
                let cfg = AppConfig::load();
                if cfg.notifications_enabled && cfg.sound_enabled {
                    let custom = cfg.sound_for_agent(ev.agent.id()).to_string();
                    play_sound_configured(
                        ev.agent,
                        ev.transition,
                        cfg.sound_volume,
                        cfg.sound_repeat,
                        Some(&custom),
                    );
                }
            });
        if let Err(err) = rulo_core::daemon::run_default_daemon(Some(detached_notify)) {
            tracing::error!("RULO daemon exited with error: {}", err);
            std::process::exit(1);
        }
        return;
    }

    let event_loop = EventLoop::<AppEvent>::with_user_event()
        .build()
        .expect("failed to create event loop");
    event_loop.set_control_flow(ControlFlow::Wait);

    let proxy = event_loop.create_proxy();
    let mut app = RuloApp::new(proxy);
    event_loop.run_app(&mut app).expect("event loop error");
}

const CONFIG_SAVE_DEBOUNCE: Duration = Duration::from_millis(500);

#[derive(Debug, PartialEq, Eq)]
enum ConfigSaveStep {
    Idle,
    SaveNow,
    Wait,
}

/// Debounce decision for persisting the config: save at most once per `CONFIG_SAVE_DEBOUNCE`.
fn config_save_step(dirty: bool, since_last_save: Option<Duration>) -> ConfigSaveStep {
    if !dirty {
        return ConfigSaveStep::Idle;
    }
    match since_last_save {
        Some(d) if d < CONFIG_SAVE_DEBOUNCE => ConfigSaveStep::Wait,
        _ => ConfigSaveStep::SaveNow,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_save_is_debounced() {
        assert_eq!(config_save_step(false, None), ConfigSaveStep::Idle);
        assert_eq!(config_save_step(true, None), ConfigSaveStep::SaveNow);
        assert_eq!(
            config_save_step(true, Some(Duration::from_millis(100))),
            ConfigSaveStep::Wait
        );
        assert_eq!(
            config_save_step(true, Some(Duration::from_millis(500))),
            ConfigSaveStep::SaveNow
        );
    }
}
