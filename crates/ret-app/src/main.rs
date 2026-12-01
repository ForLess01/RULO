mod glyphs;
mod input;
mod platform;
mod renderer;
mod ui;

use crate::input::{encode_key_for_pty, match_shortcut, AppShortcut};
use crate::platform::{activate_app, configure_macos_window, is_app_frontmost};
use crate::renderer::MetalRenderer;
use crate::ui::{build_ui_frame, HitRegion, HitTarget};
use ret_agents::{
    ActionMode, AgentKind, AgentMonitor, AgentNotificationEvent, AgentStatus, MonitorEffect,
    NotificationAction, NotificationTransition, PromptPlan, PromptPlanKind,
};
use ret_core::{Rect, SessionFilter, SplitDirection, Theme, Workspace};
use ret_notify::{NotifyCallbackEvent, RetNotifier};
use std::path::PathBuf;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::window::{Window, WindowId};

#[derive(Debug)]
enum AppEvent {
    PtyWake,
    AgentTick,
    NotifyCallback(NotifyCallbackEvent),
}

struct RetApp {
    proxy: EventLoopProxy<AppEvent>,
    window: Option<Arc<Window>>,
    renderer: Option<MetalRenderer>,
    workspace: Workspace,
    monitor: AgentMonitor,
    notifier: RetNotifier,
    theme: Theme,
    modifiers: ModifiersState,
    mouse_pos: (f32, f32),
    window_focused: bool,
    hit_regions: Vec<HitRegion>,
    sidebar_list_rect: Option<Rect>,
    last_waiting_badge: usize,
}

impl RetApp {
    fn new(proxy: EventLoopProxy<AppEvent>) -> Self {
        let wake_proxy = proxy.clone();
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            let _ = wake_proxy.send_event(AppEvent::PtyWake);
        });

        let notify_proxy = proxy.clone();
        let notifier = RetNotifier::init(Arc::new(move |ev| {
            let _ = notify_proxy.send_event(AppEvent::NotifyCallback(ev));
        }));

        let mut workspace = Workspace::new(wake);
        let start_cwd = initial_working_dir();
        if let Err(err) = workspace.spawn_tab(start_cwd, None, 120, 36) {
            tracing::error!("failed to spawn initial session: {}", err);
        }

        Self {
            proxy,
            window: None,
            renderer: None,
            workspace,
            monitor: AgentMonitor::new(),
            notifier,
            theme: Theme::default(),
            modifiers: ModifiersState::empty(),
            mouse_pos: (0.0, 0.0),
            window_focused: true,
            hit_regions: Vec::new(),
            sidebar_list_rect: None,
            last_waiting_badge: 0,
        }
    }

    fn request_redraw(&self) {
        if let Some(ref w) = self.window {
            w.request_redraw();
        }
    }

    fn handle_agent_tick(&mut self) {
        let snapshots = self.workspace.refresh_agent_states();
        let frontmost = is_app_frontmost() && self.window_focused;
        let focused_pane = self.workspace.focused_pane_id().map(str::to_string);
        let now = Instant::now();

        for snap in &snapshots {
            let actively_viewed =
                frontmost && focused_pane.as_deref() == Some(snap.pane_id.as_str());
            let effects = self.monitor.evaluate_pane(snap, actively_viewed, now);
            for effect in effects {
                match effect {
                    MonitorEffect::Notify(event) => {
                        if self.workspace.notifications_enabled {
                            self.notifier.deliver(&event, self.workspace.sound_enabled);
                        }
                    }
                    MonitorEffect::Dismiss(pane_id) => {
                        self.notifier.dismiss_pane(&pane_id);
                    }
                }
            }
        }

        let (_, waiting, _, _) = self.workspace.counts();
        if waiting != self.last_waiting_badge {
            self.last_waiting_badge = waiting;
            self.notifier.update_dock_badge(waiting);
        }

        self.request_redraw();
    }

    fn handle_notify_callback(&mut self, event: NotifyCallbackEvent) {
        match event {
            NotifyCallbackEvent::FocusPane { pane_id } => {
                self.workspace.focus_pane(&pane_id);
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
                let Some(session) = self.workspace.session(&pane_id) else {
                    return;
                };
                // Stale-action safety guard: never inject approval keys if pane is no longer blocked
                if is_blocked_plan && session.status != AgentStatus::Blocked {
                    tracing::info!(
                        "skipped stale blocked notification action for pane {} (status={:?})",
                        pane_id,
                        session.status
                    );
                    return;
                }
                match action.mode {
                    ActionMode::Keys => session.pane.send_named_keys(&action.keys),
                    ActionMode::Text => session.pane.send_text(&action.text),
                    ActionMode::TextSubmit => session.pane.submit_text(&action.text),
                }
                self.notifier.dismiss_pane(&pane_id);
                self.request_redraw();
            }
            NotifyCallbackEvent::QuickReply {
                pane_id,
                text,
                prefix_keys,
                is_blocked_plan,
            } => {
                let Some(session) = self.workspace.session(&pane_id) else {
                    return;
                };
                if is_blocked_plan && session.status != AgentStatus::Blocked {
                    tracing::info!(
                        "skipped stale blocked quick reply for pane {} (status={:?})",
                        pane_id,
                        session.status
                    );
                    return;
                }
                if !prefix_keys.is_empty() {
                    session.pane.send_named_keys(&prefix_keys);
                    thread::sleep(Duration::from_millis(80));
                }
                session.pane.submit_text(&text);
                self.notifier.dismiss_pane(&pane_id);
                self.request_redraw();
            }
        }
    }

    fn send_test_notification(&self) {
        let pane_id = self
            .workspace
            .focused_pane_id()
            .unwrap_or("pane-1")
            .to_string();
        let (agent, project) = self
            .workspace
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
        self.notifier.deliver(&event, self.workspace.sound_enabled);
    }

    fn handle_shortcut(&mut self, shortcut: AppShortcut, event_loop: &ActiveEventLoop) {
        match shortcut {
            AppShortcut::NewSession => {
                let cwd = self
                    .workspace
                    .focused_session()
                    .map(|s| s.cwd.clone())
                    .unwrap_or_else(initial_working_dir);
                let _ = self.workspace.spawn_tab(cwd, None, 100, 32);
                self.workspace.search_focused = false;
            }
            AppShortcut::ClosePane => {
                if let Some(id) = self.workspace.focused_pane_id().map(str::to_string) {
                    if let Some(MonitorEffect::Dismiss(pid)) = self.monitor.remove_pane(&id) {
                        self.notifier.dismiss_pane(&pid);
                    }
                    let empty = self.workspace.close_pane(&id);
                    if empty {
                        event_loop.exit();
                        return;
                    }
                }
            }
            AppShortcut::SplitVertical => {
                let _ = self
                    .workspace
                    .split_focused(SplitDirection::Vertical, None, 80, 32);
            }
            AppShortcut::SplitHorizontal => {
                let _ = self
                    .workspace
                    .split_focused(SplitDirection::Horizontal, None, 100, 18);
            }
            AppShortcut::ToggleSidebar => {
                self.workspace.sidebar_visible = !self.workspace.sidebar_visible;
            }
            AppShortcut::FocusSearch => {
                self.workspace.sidebar_visible = true;
                self.workspace.search_focused = true;
            }
            AppShortcut::SelectTab(idx) => {
                self.workspace.select_tab(idx);
                if let Some(pid) = self.workspace.focused_pane_id().map(str::to_string) {
                    self.notifier.dismiss_pane(&pid);
                }
            }
            AppShortcut::CyclePaneNext => {
                self.workspace.cycle_focus_in_tab(1);
                if let Some(pid) = self.workspace.focused_pane_id().map(str::to_string) {
                    self.notifier.dismiss_pane(&pid);
                }
            }
            AppShortcut::CyclePanePrev => {
                self.workspace.cycle_focus_in_tab(-1);
                if let Some(pid) = self.workspace.focused_pane_id().map(str::to_string) {
                    self.notifier.dismiss_pane(&pid);
                }
            }
            AppShortcut::PasteClipboard => {
                if let Ok(mut cb) = arboard::Clipboard::new() {
                    if let Ok(text) = cb.get_text() {
                        if self.workspace.search_focused {
                            self.workspace.search_query.push_str(&text);
                        } else if let Some(s) = self.workspace.focused_session() {
                            // Bracketed paste safe write
                            s.pane.send_text(&text);
                        }
                    }
                }
            }
            AppShortcut::ClearTerminal => {
                if let Some(s) = self.workspace.focused_session() {
                    s.pane.write_bytes(b"\x0c");
                }
            }
            AppShortcut::TestNotification => {
                self.send_test_notification();
            }
        }
        self.request_redraw();
    }

    fn handle_click(&mut self, event_loop: &ActiveEventLoop) {
        let (mx, my) = self.mouse_pos;
        // Iterate in reverse so topmost drawn region wins (e.g. close button over tab, pill over pane)
        let target = self
            .hit_regions
            .iter()
            .rev()
            .find(|hr| hr.rect.contains(mx, my))
            .map(|hr| hr.target.clone());

        let Some(target) = target else {
            return;
        };

        // Clicking anywhere outside SearchBox unfocuses search
        if target != HitTarget::SearchBox {
            self.workspace.search_focused = false;
        }

        match target {
            HitTarget::TitlebarDrag => {
                if let Some(ref w) = self.window {
                    let _ = w.drag_window();
                }
            }
            HitTarget::SidebarToggle => {
                self.workspace.sidebar_visible = !self.workspace.sidebar_visible;
            }
            HitTarget::NewSessionBtn | HitTarget::NewTabBtn => {
                let cwd = self
                    .workspace
                    .focused_session()
                    .map(|s| s.cwd.clone())
                    .unwrap_or_else(initial_working_dir);
                let _ = self.workspace.spawn_tab(cwd, None, 100, 32);
            }
            HitTarget::SearchBox => {
                self.workspace.search_focused = true;
            }
            HitTarget::FilterAll => {
                self.workspace.archived_expanded = false;
                self.workspace.filter = SessionFilter::All;
            }
            HitTarget::FilterWaiting => {
                self.workspace.archived_expanded = false;
                self.workspace.filter = SessionFilter::Waiting;
            }
            HitTarget::FilterWorking => {
                self.workspace.archived_expanded = false;
                self.workspace.filter = SessionFilter::Working;
            }
            HitTarget::SessionRow(pane_id) => {
                if self.modifiers.alt_key() {
                    self.workspace.archive_pane(&pane_id);
                } else {
                    self.workspace.focus_pane(&pane_id);
                    self.notifier.dismiss_pane(&pane_id);
                }
            }
            HitTarget::ArchivedToggle => {
                self.workspace.archived_expanded = !self.workspace.archived_expanded;
            }
            HitTarget::Tab(idx) => {
                self.workspace.select_tab(idx);
                if let Some(pid) = self.workspace.focused_pane_id().map(str::to_string) {
                    self.notifier.dismiss_pane(&pid);
                }
            }
            HitTarget::TabClose(idx) => {
                if let Some(tab) = self.workspace.tabs.get(idx) {
                    let ids = tab.root.pane_ids();
                    for id in ids {
                        if let Some(MonitorEffect::Dismiss(pid)) = self.monitor.remove_pane(&id) {
                            self.notifier.dismiss_pane(&pid);
                        }
                        if self.workspace.close_pane(&id) {
                            event_loop.exit();
                            return;
                        }
                    }
                }
            }
            HitTarget::SplitVertBtn => {
                let _ = self
                    .workspace
                    .split_focused(SplitDirection::Vertical, None, 80, 32);
            }
            HitTarget::SplitHorizBtn => {
                let _ = self
                    .workspace
                    .split_focused(SplitDirection::Horizontal, None, 100, 18);
            }
            HitTarget::QuickAgent(agent) => {
                let cwd = self
                    .workspace
                    .focused_session()
                    .map(|s| s.cwd.clone())
                    .unwrap_or_else(initial_working_dir);
                if self.modifiers.shift_key() {
                    let _ = self
                        .workspace
                        .split_focused(SplitDirection::Vertical, Some(agent), 80, 32);
                } else {
                    let _ = self.workspace.spawn_tab(cwd, Some(agent), 100, 32);
                }
            }
            HitTarget::SoundToggleBtn => {
                self.workspace.sound_enabled = !self.workspace.sound_enabled;
            }
            HitTarget::NotifyTestBtn => {
                self.send_test_notification();
            }
            HitTarget::Pane(pane_id) => {
                self.workspace.focus_pane(&pane_id);
                self.notifier.dismiss_pane(&pane_id);
            }
            HitTarget::JumpToBottom(pane_id) => {
                if let Some(s) = self.workspace.session(&pane_id) {
                    s.pane.scroll_to_bottom();
                }
                self.workspace.focus_pane(&pane_id);
            }
        }
        self.request_redraw();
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

        let renderer = MetalRenderer::new(&window).expect("failed to initialize Metal renderer");
        self.window = Some(window);
        self.renderer = Some(renderer);

        // Background 250ms agent state & timer tick thread
        let tick_proxy = self.proxy.clone();
        thread::Builder::new()
            .name("ret-agent-ticker".to_string())
            .spawn(move || loop {
                thread::sleep(Duration::from_millis(250));
                if tick_proxy.send_event(AppEvent::AgentTick).is_err() {
                    break;
                }
            })
            .ok();

        self.request_redraw();
    }

    fn user_event(&mut self, _event_loop: &ActiveEventLoop, event: AppEvent) {
        match event {
            AppEvent::PtyWake => self.request_redraw(),
            AppEvent::AgentTick => self.handle_agent_tick(),
            AppEvent::NotifyCallback(cb) => self.handle_notify_callback(cb),
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Focused(focused) => {
                self.window_focused = focused;
                if focused {
                    if let Some(pid) = self.workspace.focused_pane_id().map(str::to_string) {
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
                self.mouse_pos = (position.x as f32 / scale, position.y as f32 / scale);
                self.request_redraw();
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Left,
                ..
            } => {
                self.handle_click(event_loop);
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let lines = match delta {
                    MouseScrollDelta::LineDelta(_, y) => (y * 3.0).round() as i32,
                    MouseScrollDelta::PixelDelta(pos) => (pos.y / 14.0).round() as i32,
                };
                if lines != 0 {
                    let (mx, my) = self.mouse_pos;
                    if let Some(srect) = self.sidebar_list_rect {
                        if srect.contains(mx, my) {
                            self.workspace.sidebar_scroll =
                                (self.workspace.sidebar_scroll - lines as f32 * 16.0).max(0.0);
                            self.request_redraw();
                            return;
                        }
                    }
                    // Scroll hovered pane
                    if let Some(HitRegion {
                        target: HitTarget::Pane(pane_id),
                        ..
                    }) = self
                        .hit_regions
                        .iter()
                        .rev()
                        .find(|hr| matches!(hr.target, HitTarget::Pane(_)) && hr.rect.contains(mx, my))
                    {
                        if let Some(s) = self.workspace.session(pane_id) {
                            s.pane.scroll_lines(lines);
                        }
                    }
                    self.request_redraw();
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

                // Typing into sidebar Search box
                if self.workspace.search_focused {
                    match &event.logical_key {
                        Key::Named(NamedKey::Escape) | Key::Named(NamedKey::Enter) => {
                            self.workspace.search_focused = false;
                        }
                        Key::Named(NamedKey::Backspace) => {
                            self.workspace.search_query.pop();
                        }
                        _ => {
                            if let Some(ref txt) = event.text {
                                for ch in txt.chars() {
                                    if !ch.is_control() {
                                        self.workspace.search_query.push(ch);
                                    }
                                }
                            }
                        }
                    }
                    self.request_redraw();
                    return;
                }

                // Forward to focused terminal PTY
                if let Some(bytes) = encode_key_for_pty(&event, self.modifiers) {
                    if let Some(s) = self.workspace.focused_session() {
                        if s.pane.display_offset() > 0 {
                            s.pane.scroll_to_bottom();
                        }
                        s.pane.write_bytes(&bytes);
                    }
                }
            }
            WindowEvent::RedrawRequested => {
                let Some(renderer) = &mut self.renderer else {
                    return;
                };
                let (w, h) = renderer.logical_size();
                let frame = build_ui_frame(
                    &self.workspace,
                    &self.theme,
                    &mut renderer.atlas,
                    w,
                    h,
                    self.mouse_pos,
                    self.window_focused,
                );
                self.hit_regions = frame.hit_regions;
                self.sidebar_list_rect = frame.sidebar_list_rect;
                renderer.render(&frame.draw_list, self.theme.window_bg);
            }
            _ => {}
        }
    }
}

fn initial_working_dir() -> PathBuf {
    if let Ok(cwd) = std::env::current_dir() {
        // When launched via Finder / open ReT.app, cwd is "/" — use $HOME/Developer or $HOME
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

    let event_loop = EventLoop::<AppEvent>::with_user_event()
        .build()
        .expect("failed to create event loop");
    event_loop.set_control_flow(ControlFlow::Wait);

    let proxy = event_loop.create_proxy();
    let mut app = RetApp::new(proxy);
    event_loop.run_app(&mut app).expect("event loop error");
}
