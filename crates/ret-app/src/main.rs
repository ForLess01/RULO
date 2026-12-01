mod glyphs;
mod icons;
mod input;
mod menu;
mod platform;
mod renderer;
mod ui;

use crate::input::{encode_key_for_pty, match_shortcut, AppShortcut};
use crate::menu::{MenuAction, NativeMenuBar};
use crate::platform::{activate_app, configure_macos_window, is_app_frontmost};
use crate::renderer::MetalRenderer;
use crate::ui::{build_ui_frame, HitRegion, HitTarget, SettingsTab, UiChromeState};
use ret_agents::{
    ActionMode, AgentKind, AgentNotificationEvent, AgentStatus, NotificationAction,
    NotificationTransition, PromptPlan, PromptPlanKind,
};
use ret_core::{
    AppConfig, ClientRequest, DaemonClient, DaemonMessage, QuotaRingMode, Rect, SessionFilter,
    SplitDirection, Theme, WorkspaceView,
};
use ret_notify::{play_sound_async, NotifyCallbackEvent, RetNotifier};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::window::{CursorIcon, Fullscreen, Window, WindowId};

#[derive(Debug)]
enum AppEvent {
    Daemon(DaemonMessage),
    NotifyCallback(NotifyCallbackEvent),
    Menu(MenuAction),
}

struct DividerDrag {
    path: Vec<bool>,
    direction: SplitDirection,
    container_rect: Rect,
}

struct RetApp {
    proxy: EventLoopProxy<AppEvent>,
    window: Option<Arc<Window>>,
    renderer: Option<MetalRenderer>,
    _menu_bar: Option<NativeMenuBar>,
    client: DaemonClient,
    view: WorkspaceView,
    chrome: UiChromeState,
    config: AppConfig,
    notifier: RetNotifier,
    theme: Theme,
    modifiers: ModifiersState,
    mouse_pos: (f32, f32),
    window_focused: bool,
    settings_open: bool,
    settings_tab: SettingsTab,
    hit_regions: Vec<HitRegion>,
    sidebar_list_rect: Option<Rect>,
    main_rect: Rect,
    pane_rects: Vec<(String, Rect)>,
    last_pane_sizes: HashMap<String, (usize, usize)>,
    dragging_divider: Option<DividerDrag>,
    last_divider_click: Option<Instant>,
    selection: Option<(String, (usize, usize), (usize, usize))>,
    selecting_pane: bool,
    last_waiting_badge: usize,
}

impl RetApp {
    fn new(proxy: EventLoopProxy<AppEvent>) -> Self {
        let daemon_proxy = proxy.clone();
        let client = DaemonClient::connect_or_spawn(
            initial_working_dir(),
            Arc::new(move |msg| {
                let _ = daemon_proxy.send_event(AppEvent::Daemon(msg));
            }),
        )
        .expect("failed to attach to ReT persistent daemon");

        let notify_proxy = proxy.clone();
        let notifier = RetNotifier::init(Arc::new(move |ev| {
            let _ = notify_proxy.send_event(AppEvent::NotifyCallback(ev));
        }));

        let config = AppConfig::load();
        let chrome = UiChromeState::new(config.sidebar_width);

        Self {
            proxy,
            window: None,
            renderer: None,
            _menu_bar: None,
            client,
            view: WorkspaceView::default(),
            chrome,
            config,
            notifier,
            theme: Theme::default(),
            modifiers: ModifiersState::empty(),
            mouse_pos: (0.0, 0.0),
            window_focused: true,
            settings_open: false,
            settings_tab: SettingsTab::General,
            hit_regions: Vec::new(),
            sidebar_list_rect: None,
            main_rect: Rect::new(260.0, 38.0, 1100.0, 800.0),
            pane_rects: Vec::new(),
            last_pane_sizes: HashMap::new(),
            dragging_divider: None,
            last_divider_click: None,
            selection: None,
            selecting_pane: false,
            last_waiting_badge: 0,
        }
    }

    fn apply_config_and_save(&mut self) {
        self.config.clamp();
        self.chrome.sidebar_width = self.config.sidebar_width;
        if let Some(ref mut r) = self.renderer {
            r.set_font(&self.config.font_family, self.config.font_size);
        }
        self.config.save();
        self.request_redraw();
    }

    fn reload_config(&mut self) {
        self.config = AppConfig::load();
        self.chrome.sidebar_width = self.config.sidebar_width;
        if let Some(ref mut r) = self.renderer {
            r.set_font(&self.config.font_family, self.config.font_size);
        }
        self.request_redraw();
    }

    fn request_redraw(&self) {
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

    fn request_copy_active_selection(&self) {
        let Some((ref pid, a, b)) = self.selection else {
            return;
        };
        if a == b {
            return;
        }
        self.client.send(ClientRequest::ExtractSelection {
            pane_id: pid.clone(),
            start: a,
            end: b,
        });
    }

    fn cell_at_point(&self, pane_id: &str, px: f32, py: f32) -> Option<(usize, usize)> {
        let (_, prect) = self.pane_rects.iter().find(|(id, _)| id == pane_id)?;
        let renderer = self.renderer.as_ref()?;
        let cell_w = renderer.atlas.term_metrics.cell_w;
        let cell_h = renderer.atlas.term_metrics.cell_h;
        let pad_x = self.config.pane_padding;
        let pad_y = (self.config.pane_padding * 0.85).max(6.0);
        let col = ((px - (prect.x + pad_x)) / cell_w).floor().max(0.0) as usize;
        let row = ((py - (prect.y + pad_y)) / cell_h).floor().max(0.0) as usize;
        Some((row, col))
    }

    fn handle_daemon_message(&mut self, msg: DaemonMessage, event_loop: &ActiveEventLoop) {
        match msg {
            DaemonMessage::State(view) => {
                let (_, waiting, _, _) = view.counts();
                if waiting != self.last_waiting_badge {
                    self.last_waiting_badge = waiting;
                    self.notifier.update_dock_badge(waiting);
                }
                self.view = view;
                self.request_redraw();
            }
            DaemonMessage::Selection { text } => {
                if !text.is_empty() {
                    if let Ok(mut cb) = arboard::Clipboard::new() {
                        let _ = cb.set_text(text);
                    }
                }
            }
            DaemonMessage::Notify(event) => {
                if self.should_notify(event.transition) {
                    self.notifier.deliver(
                        &event,
                        self.config.sound_enabled,
                        self.config.sound_volume,
                    );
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
                if !prefix_keys.is_empty() {
                    self.client.send(ClientRequest::SendNamedKeys {
                        pane_id: pane_id.clone(),
                        keys: prefix_keys,
                    });
                    thread::sleep(Duration::from_millis(80));
                }
                self.client.send(ClientRequest::SubmitText {
                    pane_id: pane_id.clone(),
                    text,
                });
                self.notifier.dismiss_pane(&pane_id);
            }
        }
    }

    fn send_test_notification(&self) {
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
            .unwrap_or((AgentKind::Claude, "ReT".to_string()));

        let event = AgentNotificationEvent {
            pane_id,
            agent,
            transition: NotificationTransition::Test,
            title: format!("{} · {} · ReT Nativo", agent.display_name(), project),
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
        };
        self.notifier
            .deliver(&event, self.config.sound_enabled, self.config.sound_volume);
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
                self.client
                    .send(ClientRequest::SelectTabRelative { delta: -1 });
            }
            AppShortcut::NextTab => {
                self.client
                    .send(ClientRequest::SelectTabRelative { delta: 1 });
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
                self.chrome.sidebar_visible = !self.chrome.sidebar_visible;
            }
            AppShortcut::FocusSearch => {
                self.settings_open = false;
                self.chrome.sidebar_visible = true;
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
            AppShortcut::SelectTab(idx) => {
                self.client.send(ClientRequest::SelectTab { index: idx });
            }
            AppShortcut::CopySelection => {
                self.request_copy_active_selection();
            }
            AppShortcut::PasteClipboard => {
                if let Ok(mut cb) = arboard::Clipboard::new() {
                    if let Ok(text) = cb.get_text() {
                        if self.chrome.search_focused {
                            self.chrome.search_query.push_str(&text);
                        } else if let Some(pid) = self.view.focused_pane_id().map(str::to_string) {
                            self.client.send(ClientRequest::SendText {
                                pane_id: pid,
                                text,
                            });
                        }
                    }
                }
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

        if target != HitTarget::SearchBox {
            self.chrome.search_focused = false;
        }

        match target {
            HitTarget::SettingsBackdrop | HitTarget::SettingsClose => {
                self.settings_open = false;
            }
            HitTarget::SettingsCard => {}
            HitTarget::SettingsTabSelect(t) => {
                self.settings_tab = t;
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
            HitTarget::SettingsQuotaRemaining => {
                self.config.quota_ring_mode = QuotaRingMode::Remaining;
                self.apply_config_and_save();
                return;
            }
            HitTarget::SettingsQuotaUsed => {
                self.config.quota_ring_mode = QuotaRingMode::Used;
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
            HitTarget::TitlebarDrag => {
                if let Some(ref w) = self.window {
                    let _ = w.drag_window();
                }
            }
            HitTarget::SidebarToggle => {
                self.chrome.sidebar_visible = !self.chrome.sidebar_visible;
            }
            HitTarget::NewSessionBtn | HitTarget::NewTabBtn => {
                self.client.send(ClientRequest::SpawnTab {
                    cwd: None,
                    agent: None,
                    cols: 100,
                    rows: 32,
                });
            }
            HitTarget::SearchBox => {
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
            HitTarget::SessionRow(pane_id) => {
                if self.modifiers.alt_key() {
                    self.client.send(ClientRequest::ArchivePane { pane_id });
                } else {
                    self.notifier.dismiss_pane(&pane_id);
                    self.client.send(ClientRequest::FocusPane { pane_id });
                }
            }
            HitTarget::ArchivedToggle => {
                self.chrome.archived_expanded = !self.chrome.archived_expanded;
            }
            HitTarget::Tab(idx) => {
                self.client.send(ClientRequest::SelectTab { index: idx });
            }
            HitTarget::TabClose(idx) => {
                self.client.send(ClientRequest::CloseTab { tab_idx: idx });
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
            HitTarget::Pane(pane_id) => {
                self.notifier.dismiss_pane(&pane_id);
                self.client.send(ClientRequest::FocusPane {
                    pane_id: pane_id.clone(),
                });
                if let Some(cell) = self.cell_at_point(&pane_id, mx, my) {
                    self.selection = Some((pane_id, cell, cell));
                    self.selecting_pane = true;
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
                HitTarget::Divider { direction, .. } => match direction {
                    SplitDirection::Vertical => CursorIcon::ColResize,
                    SplitDirection::Horizontal => CursorIcon::RowResize,
                },
                HitTarget::Pane(_) => CursorIcon::Text,
                HitTarget::TitlebarDrag => CursorIcon::Default,
                _ => CursorIcon::Pointer,
            };
            w.set_cursor(icon);
        } else {
            w.set_cursor(CursorIcon::Default);
        }
    }
}

impl ApplicationHandler<AppEvent> for RetApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attrs = Window::default_attributes()
            .with_title("ReT")
            .with_inner_size(LogicalSize::new(1360.0, 840.0))
            .with_min_inner_size(LogicalSize::new(720.0, 480.0));

        let window = Arc::new(
            event_loop
                .create_window(attrs)
                .expect("failed to create main macOS window"),
        );

        if let Err(err) = configure_macos_window(&window) {
            tracing::warn!("macOS chrome configuration error: {}", err);
        }

        let menu_proxy = self.proxy.clone();
        self._menu_bar = NativeMenuBar::install(Arc::new(move |act| {
            let _ = menu_proxy.send_event(AppEvent::Menu(act));
        }));

        let renderer = MetalRenderer::new(&window, &self.config.font_family, self.config.font_size)
            .expect("failed to initialize Metal renderer");
        self.window = Some(window);
        self.renderer = Some(renderer);
        self.request_redraw();
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: AppEvent) {
        match event {
            AppEvent::Daemon(msg) => self.handle_daemon_message(msg, event_loop),
            AppEvent::NotifyCallback(cb) => self.handle_notify_callback(cb),
            AppEvent::Menu(act) => self.handle_menu_action(act, event_loop),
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
            WindowEvent::Focused(focused) => {
                self.window_focused = focused;
                let front = focused && is_app_frontmost();
                self.client
                    .send(ClientRequest::SetClientFocus { frontmost: front });
                if focused {
                    if let Some(pid) = self.view.focused_pane_id().map(str::to_string) {
                        self.notifier.dismiss_pane(&pid);
                    }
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
                    if let Some((pid, _)) = self
                        .pane_rects
                        .iter()
                        .find(|(_, r)| r.contains(mx, my))
                    {
                        if self.view.focused_pane_id() != Some(pid.as_str()) {
                            let pid_owned = pid.clone();
                            self.notifier.dismiss_pane(&pid_owned);
                            self.client
                                .send(ClientRequest::FocusPane { pane_id: pid_owned });
                        }
                    }
                }

                self.update_cursor_icon();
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
            WindowEvent::MouseWheel { delta, .. } => {
                if self.settings_open {
                    return;
                }
                let lines = match delta {
                    MouseScrollDelta::LineDelta(_, y) => (y * 3.0).round() as i32,
                    MouseScrollDelta::PixelDelta(pos) => (pos.y / 14.0).round() as i32,
                };
                if lines != 0 {
                    let (mx, my) = self.mouse_pos;
                    if let Some(srect) = self.sidebar_list_rect {
                        if srect.contains(mx, my) {
                            self.chrome.sidebar_scroll =
                                (self.chrome.sidebar_scroll - lines as f32 * 16.0).max(0.0);
                            self.request_redraw();
                            return;
                        }
                    }
                    if let Some((pane_id, _)) =
                        self.pane_rects.iter().find(|(_, r)| r.contains(mx, my))
                    {
                        self.client.send(ClientRequest::ScrollLines {
                            pane_id: pane_id.clone(),
                            delta: lines,
                        });
                    }
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state != ElementState::Pressed {
                    return;
                }
                if let Some(shortcut) = match_shortcut(&event, self.modifiers) {
                    self.handle_shortcut(shortcut, event_loop);
                    return;
                }

                if self.settings_open {
                    if matches!(event.logical_key, Key::Named(NamedKey::Escape)) {
                        self.settings_open = false;
                        self.request_redraw();
                    }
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
                            if let Some(ref txt) = event.text {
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

                if let Some(bytes) = encode_key_for_pty(&event, self.modifiers) {
                    self.selection = None;
                    if let Some(pid) = self.view.focused_pane_id().map(str::to_string) {
                        self.client.send(ClientRequest::WriteBytes {
                            pane_id: pid,
                            bytes,
                        });
                    }
                }
            }
            WindowEvent::RedrawRequested => {
                let Some(renderer) = &mut self.renderer else {
                    return;
                };
                let (w, h) = renderer.logical_size();
                let sel_ref = self
                    .selection
                    .as_ref()
                    .map(|(pid, a, b)| (pid.as_str(), *a, *b));
                let frame = build_ui_frame(
                    &self.view,
                    &self.chrome,
                    &self.config,
                    &self.theme,
                    &mut renderer.atlas,
                    &renderer.icons,
                    w,
                    h,
                    self.mouse_pos,
                    self.window_focused,
                    self.settings_open,
                    self.settings_tab,
                    sel_ref,
                );
                self.hit_regions = frame.hit_regions;
                self.sidebar_list_rect = frame.sidebar_list_rect;
                self.main_rect = frame.main_rect;
                self.pane_rects = frame.pane_rects;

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

                renderer.render(&frame.draw_list, self.theme.window_bg);
            }
            _ => {}
        }
    }
}

fn initial_working_dir() -> PathBuf {
    if let Ok(cwd) = std::env::current_dir() {
        if cwd != PathBuf::from("/") {
            return cwd;
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        let dev = PathBuf::from(&home).join("Developer");
        if dev.is_dir() {
            return dev;
        }
        return PathBuf::from(home);
    }
    PathBuf::from("/")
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
                    play_sound_async(ev.agent, ev.transition, cfg.sound_volume);
                }
            });
        if let Err(err) = ret_core::daemon::run_default_daemon(Some(detached_notify)) {
            tracing::error!("ReT daemon exited with error: {}", err);
            std::process::exit(1);
        }
        return;
    }

    let event_loop = EventLoop::<AppEvent>::with_user_event()
        .build()
        .expect("failed to create event loop");
    event_loop.set_control_flow(ControlFlow::Wait);

    let proxy = event_loop.create_proxy();
    let mut app = RetApp::new(proxy);
    event_loop.run_app(&mut app).expect("event loop error");
}
