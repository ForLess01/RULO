#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

mod app;
mod app_icon;
mod command;
mod context_menu;
mod frame_pacing;
#[cfg(all(target_os = "macos", not(feature = "wgpu-backend")))]
mod glass;
mod glyphs;
mod icons;
mod input;
mod interaction;
mod menu;
mod orbital;
mod panel;
mod path_preview;
mod phone_setup;
mod platform;
mod preview_media;
mod renderer;
mod review;
mod selection;
mod shaders;
mod syntax;
#[cfg(test)]
mod test_workspace;
mod thermometer;
mod ui;
#[cfg(all(test, target_os = "macos", not(feature = "wgpu-backend")))]
mod ui_gallery;
mod update;
mod warp_blocks;
mod warp_prompt;

#[cfg(target_os = "macos")]
use crate::app::config::winit_option_as_alt;
use crate::app::config::{CONFIG_SAVE_DEBOUNCE, theme_from_config};
use crate::app::pane_size_sync::PaneSizeSync;
use crate::command::Command;
use crate::frame_pacing::FramePacer;
use crate::input::{
    ImeState, KeybindTable, encode_key_for_pty, format_trigger_for_config, option_acts_as_alt,
    shortcut_allows_repeat,
};
use crate::interaction::{
    DividerDrag, InteractionState, SessionDrag, TabDrag, session_drop_target,
};
use crate::menu::{MenuAction, NativeMenuBar};
use crate::path_preview::{
    DetectedPath, FilePreviewData, PathPreviewCache, build_file_preview, copy_to_clipboard,
    detect_url_at, open_path, open_target, read_file_for_copy, reveal_in_finder,
    select_line_bounds_in_snapshot, select_word_bounds_in_snapshot,
};
use crate::platform::{
    ClipboardPayload, activate_app, begin_window_drag, configure_macos_window,
    format_paths_for_paste, is_app_frontmost, materialize_clipboard_media, read_clipboard_payload,
};
use crate::renderer::{DrawList, Renderer};
use crate::selection::{Copied, Selection, edge_scroll};
use crate::thermometer::Thermometer;
use crate::ui::{
    AppResourceMetrics, HitRegion, HitTarget, HoverPreviewView, SettingsTab, UiChromeState,
    UiFrameInput, WarpDockLayout, build_ui_frame,
};
use crate::warp_blocks::WarpBlockStore;
use crate::warp_prompt::{WarpKeyAction, WarpPromptStore};
use rulo_agents::{
    ActionMode, AgentKind, AgentNotificationEvent, AgentStatus, BannerContext, NotificationAction,
    NotificationTransition, PromptPlan, PromptPlanKind, compose_banner,
};
use rulo_core::{
    AppConfig, ClientRequest, DaemonClient, DaemonMessage, IPC_PROTOCOL_VERSION, Rect, Rgba,
    SessionFilter, SplitDirection, TermModifiers, TermMouseAction, TermMouseButton,
    TerminalInputMode, Theme, WorkspaceView, parse_hex_color,
};
use rulo_notify::{
    NotificationAuthStatus, NotifyCallbackEvent, RuloNotifier, open_notification_settings,
    play_sound_configured,
};
use std::collections::HashSet;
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
    /// A command chosen from the native context menu.
    /// Second half of a notification quick reply, delivered after the TUI had time to react.
    DelayedSubmit {
        pane_id: String,
        text: String,
    },
    /// A clipboard image finished encoding/saving on a worker thread.
    ClipboardMedia {
        pane_id: String,
        ext: &'static str,
        result: Result<PathBuf, String>,
    },
    /// A hovered file/directory preview finished loading off the UI thread.
    PathPreviewLoaded {
        request_id: u64,
        path: PathBuf,
        line_number: Option<usize>,
        end_line: Option<usize>,
        data: FilePreviewData,
    },
    /// A preview "Copy" file/directory read finished off the UI thread.
    PreviewCopyFinished {
        is_dir: bool,
        result: Result<String, String>,
    },
    /// The "Connect phone" checks finished off the UI thread.
    PhoneChecked(crate::phone_setup::Checks),
    /// The changes of a session finished loading off the UI thread.
    ReviewLoaded {
        pane_id: String,
        request: u64,
        result: Result<rulo_core::review::Review, String>,
    },
    WorktreeCreated {
        /// The session it was asked from, whose project it joins.
        pane_id: String,
        result: Result<rulo_core::worktree::Worktree, String>,
    },
    /// A worktree has nothing to lose, so its tabs can be closed.
    WorktreeChecked {
        root: PathBuf,
        result: Result<(), String>,
    },
    WorktreeRemoved {
        root: PathBuf,
        result: Result<(), String>,
    },
    UpdateCheckDue,
    UpdateChecked {
        /// The user asked for this check and expects an answer.
        asked: bool,
        result: Result<Option<String>, String>,
    },
}

struct ActivePathPreview {
    detected: DetectedPath,
    anchor_rect: Rect,
    popover_rect: Option<Rect>,
    /// `None` while the preview is loading asynchronously on a worker thread.
    data: Option<FilePreviewData>,
    /// First visible line index inside `data.lines` when scrolled.
    scroll_offset: usize,
    /// Hover dwell deadline before the floating card opens.
    show_after: Instant,
    /// Monotonic id matching the in-flight worker load.
    request_id: u64,
    /// Whether the background `build_file_preview` task has been spawned (deferred until dwell).
    load_started: bool,
    left_at: Option<Instant>,
}

struct RuloApp {
    proxy: EventLoopProxy<AppEvent>,
    window: Option<Arc<Window>>,
    renderer: Option<Renderer>,
    draw_list: DrawList,
    _menu_bar: Option<NativeMenuBar>,
    menu_keybinds: Vec<String>,
    menu_language: rulo_core::Language,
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
    /// App-icon variant last applied to the Dock (None until first applied).
    applied_app_icon: Option<String>,
    hit_regions: Vec<HitRegion>,
    controls: Vec<(ui::ChromeControl, ui::HitTarget)>,
    sidebar_list_rect: Option<Rect>,
    sidebar_max_scroll: f32,
    context_menu: Option<context_menu::ContextMenu>,
    tab_rects: Vec<(usize, Rect)>,
    session_row_rects: Vec<(String, String, Rect)>,
    filter_anim_interval_ms: Option<u64>,
    smooth_anim: bool,
    settings_move: bool,
    traffic_lights_alpha: f32,
    last_tl_tick: Instant,
    main_rect: Rect,
    pane_rects: Vec<(String, Rect)>,
    pane_output_layouts: Vec<(String, Rect, f32)>,
    warp_dock_layouts: Vec<WarpDockLayout>,
    warp_palette_rect: Option<(String, Rect)>,
    search_ime_anchor: Option<(f32, f32, f32)>,
    warp_prompts: WarpPromptStore,
    warp_blocks: WarpBlockStore,
    /// Transient pointer, drag, hover and selection state (see `interaction.rs`).
    interaction: InteractionState,
    /// Pane sizes already sent to the daemon (see `app/pane_size_sync.rs`).
    pane_size_sync: PaneSizeSync,
    pane_cell_cache: ui::PaneCellCache,
    ime: ImeState,
    pending_dropped_files: Vec<PathBuf>,
    protocol_warned: bool,
    path_cache: PathPreviewCache,
    active_preview: Option<ActivePathPreview>,
    preview_request_seq: u64,
    toast: Option<(String, Instant)>,
    anim_epoch: Instant,
    arc_anim: orbital::ArcAnimator,
    remote_ui: ui::RemoteUiState,
    frame_pacer: FramePacer,
    last_waiting_badge: usize,
    app_metrics: AppResourceMetrics,
    last_gui_cpu_ns: u64,
    last_metrics_sample: Instant,
    thermometer: Thermometer,
    /// When to draw a frame that came before the display could take it.
    deferred_redraw: Option<Instant>,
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
        rulo_core::i18n::set_lang(config.language);
        notifier.set_action_labels(
            rulo_core::tr("Reply", "Responder"),
            rulo_core::tr("Send", "Enviar"),
            rulo_core::tr("Focus", "Enfocar"),
        );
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
            menu_language: rulo_core::Language::default(),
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
            applied_app_icon: None,
            hit_regions: Vec::new(),
            controls: Vec::new(),
            sidebar_list_rect: None,
            sidebar_max_scroll: 0.0,
            context_menu: None,
            tab_rects: Vec::new(),
            session_row_rects: Vec::new(),
            filter_anim_interval_ms: None,
            smooth_anim: false,
            settings_move: false,
            traffic_lights_alpha: 0.0,
            last_tl_tick: Instant::now(),
            main_rect: Rect::new(260.0, 38.0, 1100.0, 800.0),
            pane_rects: Vec::new(),
            pane_output_layouts: Vec::new(),
            warp_dock_layouts: Vec::new(),
            warp_palette_rect: None,
            search_ime_anchor: None,
            interaction: InteractionState::default(),
            warp_prompts: WarpPromptStore::new(),
            warp_blocks: WarpBlockStore::default(),
            pane_size_sync: PaneSizeSync::default(),
            pane_cell_cache: ui::PaneCellCache::default(),
            ime: ImeState::default(),
            pending_dropped_files: Vec::new(),
            protocol_warned: false,
            path_cache: PathPreviewCache::new(),
            active_preview: None,
            preview_request_seq: 0,
            toast: None,
            anim_epoch: Instant::now(),
            arc_anim: orbital::ArcAnimator::default(),
            remote_ui: ui::RemoteUiState::default(),
            frame_pacer: FramePacer::new(Instant::now(), None),
            last_waiting_badge: 0,
            app_metrics: AppResourceMetrics {
                gui_rss_bytes: initial_usage.rss_bytes,
                gui_cpu_percent: 0.0,
                gpu_percent: 0.0,
                gpu_vram_bytes: 0,
                temp_celsius: None,
            },
            last_gui_cpu_ns: initial_usage.cpu_time_ns,
            last_metrics_sample: Instant::now() - Duration::from_secs(1),
            thermometer: Thermometer::start(rulo_core::sample_soc_temperature_c),
            deferred_redraw: None,
        }
    }

    fn cycle_project(&mut self, delta: isize) {
        self.client
            .send(ClientRequest::SelectSpaceRelative { delta });
    }

    fn active_tab_space_filter(&self) -> Option<&str> {
        self.view.active_space_id()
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
        self.config.should_notify(transition)
    }

    fn show_toast(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), Instant::now() + Duration::from_millis(1450)));
        self.request_redraw();
    }

    fn sync_monitor_refresh(&mut self) {
        let refresh_mhz = self
            .window
            .as_ref()
            .and_then(|w| w.current_monitor())
            .and_then(|m| m.refresh_rate_millihertz());
        if self.frame_pacer.update_refresh_mhz(refresh_mhz)
            && let Some(r) = &mut self.renderer
        {
            r.set_high_refresh(self.frame_pacer.is_high_refresh());
        }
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
        crate::platform::set_window_appearance(&window, self.theme.is_light());

        self.apply_app_icon();
        rulo_core::i18n::set_lang(self.config.language);
        self.menu_keybinds = self.config.keybinds.clone();
        self.menu_language = self.config.language;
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
        // Request/check macOS notification authorization AFTER the main window exists so
        // macOS can present its native permission sheet cleanly on first launch.
        self.notifier.request_authorization();
        self.sync_monitor_refresh();
        self.request_redraw();
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: AppEvent) {
        match event {
            AppEvent::Daemon(msg) => self.handle_daemon_message(msg, event_loop),
            AppEvent::NotifyCallback(cb) => self.handle_notify_callback(cb),
            AppEvent::Menu(act) => self.dispatch(Command::from(act)),
            AppEvent::DelayedSubmit { pane_id, text } => {
                self.client
                    .send(ClientRequest::SubmitText { pane_id, text });
            }
            AppEvent::ClipboardMedia {
                pane_id,
                ext,
                result,
            } => self.finish_clipboard_media(pane_id, ext, result),
            AppEvent::PathPreviewLoaded {
                request_id,
                path,
                line_number,
                end_line,
                data,
            } => self.finish_path_preview_loaded(request_id, path, line_number, end_line, data),
            AppEvent::PhoneChecked(checks) => self.finish_phone_checks(checks),
            AppEvent::PreviewCopyFinished { is_dir, result } => match result {
                Ok(content) => {
                    if copy_to_clipboard(&content) {
                        self.show_toast(if is_dir {
                            rulo_core::tr("Copied folder list", "Lista de carpeta copiada")
                        } else {
                            rulo_core::tr("Copied file content", "Contenido del archivo copiado")
                        });
                    }
                }
                Err(err) => self.show_toast(err),
            },
            AppEvent::ReviewLoaded {
                pane_id,
                request,
                result,
            } => self.finish_review(&pane_id, request, result),
            AppEvent::WorktreeCreated { pane_id, result } => {
                self.open_worktree(pane_id, result);
            }
            AppEvent::WorktreeChecked { root, result } => {
                self.close_and_remove_worktree(root, result);
            }
            AppEvent::WorktreeRemoved { root, result } => {
                self.finish_removing_worktree(&root, result);
            }
            AppEvent::UpdateCheckDue => self.check_for_updates(false),
            AppEvent::UpdateChecked { asked, result } => self.finish_update_check(asked, result),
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
                // An older daemon would hang up on it.
                if self.view.supervision > 0 {
                    let hidden = rulo_core::supervise::Supervise::Hidden { hidden: occluded };
                    self.client.send(ClientRequest::Supervise(hidden));
                }
                if !occluded {
                    if let Some(ref mut r) = self.renderer {
                        r.invalidate();
                    }
                    self.frame_pacer.present_next_at_once();
                    self.request_redraw();
                }
            }
            WindowEvent::Focused(focused) => {
                self.window_focused = focused;
                if !focused {
                    self.active_preview = None;
                    self.close_context_menu();
                    self.reset_pointer_state();
                }
                let front = focused && is_app_frontmost();
                self.client
                    .send(ClientRequest::SetClientFocus { frontmost: front });
                if focused {
                    self.replay_attention();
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
            WindowEvent::Moved(_) => {
                self.sync_monitor_refresh();
            }
            WindowEvent::Resized(size) => {
                self.close_context_menu();
                if let (Some(w), Some(r)) = (&self.window, &mut self.renderer) {
                    r.resize(size.width, size.height, w.scale_factor() as f32);
                }
                self.sync_monitor_refresh();
                self.frame_pacer.present_next_at_once();
                self.request_redraw();
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                if let (Some(w), Some(r)) = (&self.window, &mut self.renderer) {
                    let size = w.inner_size();
                    r.resize(size.width, size.height, scale_factor as f32);
                }
                self.sync_monitor_refresh();
                self.frame_pacer.present_next_at_once();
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
            WindowEvent::CursorMoved { position, .. } => self.on_cursor_moved(position),
            WindowEvent::CursorLeft { .. } => {
                self.mouse_pos = (-100.0, -100.0);
                self.request_redraw();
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
                if matches!(
                    self.interaction.mouse_down_in_tui,
                    Some((_, TermMouseButton::Left))
                ) {
                    if let Some((pid, _)) = self.interaction.mouse_down_in_tui.take() {
                        self.interaction.last_tui_motion_cell = None;
                        let (mx, my) = self.mouse_pos;
                        let (row, col) = self.tui_cell_at_point(&pid, mx, my).unwrap_or((0, 0));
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

                if self.interaction.dragging_tab.is_some()
                    || self.interaction.dragging_session.is_some()
                {
                    self.interaction.dragging_tab = None;
                    self.interaction.dragging_session = None;
                    self.request_redraw();
                }

                if self.interaction.dragging_sidebar {
                    self.interaction.dragging_sidebar = false;
                    self.chrome.sidebar_dragging = false;
                    self.apply_config_and_save();
                }
                self.interaction.dragging_divider = None;

                if let Some(pid) = self.interaction.selecting_warp_dock.take() {
                    if self.config.copy_on_select {
                        if let Some(sel) = self
                            .warp_prompts
                            .get(&pid)
                            .and_then(|p| p.selected_text())
                            .map(str::to_string)
                        {
                            if !sel.is_empty() && copy_to_clipboard(&sel) {
                                self.show_toast(rulo_core::tr("Copied", "Copiado"));
                            }
                        }
                    }
                    self.request_redraw();
                }

                if self.interaction.selecting_pane {
                    self.interaction.selecting_pane = false;
                    self.interaction.edge_scroll_at = None;
                    if let Some(selection) = &self.interaction.selection {
                        if selection.is_empty() {
                            self.interaction.selection = None;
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
                self.handle_right_mouse_input(state == ElementState::Pressed);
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
            WindowEvent::MouseWheel { delta, phase, .. } => self.on_mouse_wheel(delta, phase),
            WindowEvent::Ime(ime) => {
                use winit::event::Ime;
                if matches!(&ime, Ime::Commit(_)) {
                    self.close_context_menu();
                }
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
            WindowEvent::KeyboardInput { event, .. } => self.on_keyboard_input(event),
            WindowEvent::RedrawRequested => self.on_redraw_requested(),
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        self.on_about_to_wait(event_loop);
    }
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
    // `rulo mirror` (with `rulo attach` kept as an alias) drives the daemon from any terminal,
    // typically SSH from a phone. Logging stays off there: anything printed to the terminal
    // would corrupt the screen it draws.
    let args: Vec<String> = std::env::args().collect();
    if matches!(args.get(1).map(String::as_str), Some("mirror" | "attach")) {
        if let Err(err) = rulo_mirror::run(&args[2..]) {
            eprintln!("rulo mirror: {err}");
            std::process::exit(1);
        }
        return;
    }

    if args.get(1).map(String::as_str) == Some("push") {
        if let Err(err) = rulo_mirror::push::run(&args[2..]) {
            eprintln!("rulo push: {err}");
            std::process::exit(1);
        }
        return;
    }

    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    // Persistent background daemon mode (keeps all PTYs, tabs, splits & agents alive when GUI closes)
    if std::env::args().any(|a| a == "--daemon") {
        let detached_notify: Arc<dyn Fn(&AgentNotificationEvent) + Send + Sync> = Arc::new(|ev| {
            let cfg = AppConfig::load();
            if cfg.should_notify(ev.transition) && cfg.sound_enabled {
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
    app::updates::start_update_timer(proxy.clone());
    let mut app = RuloApp::new(proxy);
    event_loop.run_app(&mut app).expect("event loop error");
}
