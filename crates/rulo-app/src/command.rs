//! Single command vocabulary: keybinds, native menu items and hit-target clicks all
//! resolve to a [`Command`] and run through [`RuloApp::dispatch`].

use crate::menu::MenuAction;
use crate::ui::HitTarget;
use crate::*;
use rulo_core::NavDirection;

/// Size of a tab until its place in the window is known.
pub const NEW_TAB: (usize, usize) = (100, 32);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    // Tabs & Sessions
    NewSession,
    ClosePane,
    CloseTab,
    ReopenClosed,
    PrevTab,
    NextTab,
    SelectTab(usize),
    // Splits & Panes (Ghostty / Warp style)
    SplitVertical,
    SplitHorizontal,
    FocusSpatial(NavDirection),
    CyclePanePrev,
    CyclePaneNext,
    ToggleZoomPane,
    ToggleActivity,
    ToggleFocus,
    FocusControls,
    /// Shows the changes of the focused session, or closes the panel.
    ToggleReview,
    /// Shows the Supervisor, or closes it.
    ToggleSupervisor,
    /// Opens a page of the Supervisor about a session.
    Supervise {
        page: crate::panel::Page,
        pane_id: String,
    },
    ResizeSplit(NavDirection),
    EqualizeSplits,
    // Projects, Agents & Sidebar
    ToggleSidebar,
    NewProject,
    PrevProject,
    NextProject,
    FocusSearch,
    NextAgent,
    PrevAgent,
    JumpWaitingAgent,
    SelectAgent(usize),
    // Clipboard, Terminal & Window
    CopySelection,
    PasteClipboard,
    ClearTerminal,
    ToggleFullscreen,
    SendText(Vec<u8>),
    // Settings & Notifications
    OpenSettings,
    ReloadConfig,
    TestNotification,
    CheckForUpdates,
    SkipUpdate,
    FontSizeIncrease,
    FontSizeDecrease,
    FontSizeReset,
    // Launch / split primitives shared by the menu, the hit targets and the keybinds
    LaunchAgent(AgentKind),
    SpawnTab {
        agent: Option<AgentKind>,
    },
    SplitPane {
        direction: SplitDirection,
        agent: Option<AgentKind>,
    },
    NewSpace,
    // Context menu actions
    SelectAll,
    OpenTarget(String),
    OpenPath(std::path::PathBuf),
    CopyText {
        text: String,
        toast: &'static str,
    },
    FocusSession(String),
    ArchiveSession(String),
    ReviewSession(String),
    /// Creates a worktree of the repository of this session.
    NewWorktree(String),
    /// Asks before removing the worktree at this folder.
    AskRemoveWorktree(std::path::PathBuf),
    RemoveWorktree(std::path::PathBuf),
    ContinueAfterLimit {
        pane_id: String,
        on: bool,
    },
    CloseSession(String),
    CloseTabById(String),
    NewTabInProject(String),
    KillProjectProcesses(String),
    CloseProject(String),
    SetAgentSound {
        agent: AgentKind,
        preset: &'static str,
    },
}

impl From<MenuAction> for Command {
    fn from(action: MenuAction) -> Self {
        match action {
            MenuAction::OpenSettings => Command::OpenSettings,
            MenuAction::ReloadConfig => Command::ReloadConfig,
            MenuAction::TestNotification => Command::TestNotification,
            MenuAction::CheckForUpdates => Command::CheckForUpdates,
            MenuAction::NewSession => Command::NewSession,
            MenuAction::SplitVertical => Command::SplitVertical,
            MenuAction::SplitHorizontal => Command::SplitHorizontal,
            MenuAction::ToggleZoomPane => Command::ToggleZoomPane,
            MenuAction::EqualizeSplits => Command::EqualizeSplits,
            MenuAction::CyclePanePrev => Command::CyclePanePrev,
            MenuAction::CyclePaneNext => Command::CyclePaneNext,
            MenuAction::PrevTab => Command::PrevTab,
            MenuAction::NextTab => Command::NextTab,
            MenuAction::ClosePane => Command::ClosePane,
            MenuAction::CloseTab => Command::CloseTab,
            MenuAction::ReopenClosed => Command::ReopenClosed,
            MenuAction::JumpWaitingAgent => Command::JumpWaitingAgent,
            MenuAction::LaunchAgent(agent) => Command::LaunchAgent(agent),
            MenuAction::CopySelection => Command::CopySelection,
            MenuAction::PasteClipboard => Command::PasteClipboard,
            MenuAction::FocusSearch => Command::FocusSearch,
            MenuAction::ClearTerminal => Command::ClearTerminal,
            MenuAction::ToggleSidebar => Command::ToggleSidebar,
            MenuAction::ToggleSupervisor => Command::ToggleSupervisor,
            MenuAction::ToggleFullscreen => Command::ToggleFullscreen,
            MenuAction::FontSizeIncrease => Command::FontSizeIncrease,
            MenuAction::FontSizeDecrease => Command::FontSizeDecrease,
            MenuAction::FontSizeReset => Command::FontSizeReset,
        }
    }
}

impl Command {
    /// Hit targets whose click is a plain command (no drag or focus side effects).
    pub(crate) fn from_hit_target(target: &HitTarget, shift_held: bool) -> Option<Command> {
        match target {
            HitTarget::ToggleFocus => Some(Command::ToggleFocus),
            HitTarget::ToggleActivity => Some(Command::ToggleActivity),
            HitTarget::NewSessionBtn | HitTarget::NewTabBtn => {
                Some(Command::SpawnTab { agent: None })
            }
            HitTarget::SplitVertBtn => Some(Command::SplitPane {
                direction: SplitDirection::Vertical,
                agent: None,
            }),
            HitTarget::SplitHorizBtn => Some(Command::SplitPane {
                direction: SplitDirection::Horizontal,
                agent: None,
            }),
            HitTarget::QuickAgent(agent) if shift_held => Some(Command::SplitPane {
                direction: SplitDirection::Vertical,
                agent: Some(*agent),
            }),
            HitTarget::QuickAgent(agent) => Some(Command::SpawnTab {
                agent: Some(*agent),
            }),
            _ => None,
        }
    }
}

impl RuloApp {
    pub(crate) fn dispatch(&mut self, command: Command) {
        self.close_context_menu();
        if command != Command::FocusControls {
            self.chrome.control_focus = None;
        }
        // A shortcut leaves the sheet; closing something only closes the sheet.
        if self.chrome.phone.take().is_some()
            && matches!(command, Command::ClosePane | Command::CloseTab)
        {
            self.request_redraw();
            return;
        }
        if self.chrome.review.is_some() && !self.review_allows(&command) {
            self.request_redraw();
            return;
        }
        if self.chrome.panel.is_some() && !self.panel_allows(&command) {
            self.request_redraw();
            return;
        }
        match command {
            Command::ToggleSupervisor => self.toggle_panel(),
            Command::Supervise { page, pane_id } => self.open_panel(page, pane_id),
            Command::ToggleReview => self.toggle_review(None),
            Command::ReviewSession(pane_id) => self.toggle_review(Some(pane_id)),
            Command::FocusControls => self.focus_controls(),
            Command::OpenSettings => {
                self.settings_open = !self.settings_open;
            }
            Command::ReloadConfig => {
                self.reload_config();
                return;
            }
            Command::FontSizeIncrease => {
                self.config.font_size += 1.0;
                self.apply_config_and_save();
                return;
            }
            Command::FontSizeDecrease => {
                self.config.font_size -= 1.0;
                self.apply_config_and_save();
                return;
            }
            Command::FontSizeReset => {
                self.config.font_size = 13.5;
                self.apply_config_and_save();
                return;
            }
            Command::NewSession => {
                self.settings_open = false;
                self.chrome.search_focused = false;
                self.interaction.selection = None;
                self.spawn_tab(None);
            }
            Command::ClosePane => {
                if self.settings_open {
                    self.settings_open = false;
                    self.request_redraw();
                    return;
                }
                if let Some(id) = self.view.focused_pane_id().map(str::to_string) {
                    self.client.send(ClientRequest::ClosePane { pane_id: id });
                }
            }
            Command::CloseTab => {
                self.client.send(ClientRequest::CloseTab {
                    tab_idx: self.view.active_tab,
                });
            }
            Command::ReopenClosed => {
                if self.view.reopens {
                    self.client.send(ClientRequest::ReopenClosed);
                } else {
                    self.show_toast(rulo_core::tr("Nothing to reopen", "Nada que reabrir"));
                }
            }
            Command::PrevTab => {
                self.cycle_visible_tab(-1);
            }
            Command::NextTab => {
                self.cycle_visible_tab(1);
            }
            Command::SplitVertical => {
                self.settings_open = false;
                self.split_pane(SplitDirection::Vertical, None);
            }
            Command::SplitHorizontal => {
                self.settings_open = false;
                self.split_pane(SplitDirection::Horizontal, None);
            }
            Command::FocusSpatial(dir) => {
                self.client.send(ClientRequest::FocusSpatial {
                    dir,
                    main_rect: self.main_rect,
                });
            }
            Command::CyclePaneNext => {
                self.client
                    .send(ClientRequest::CycleFocusInTab { delta: 1 });
            }
            Command::CyclePanePrev => {
                self.client
                    .send(ClientRequest::CycleFocusInTab { delta: -1 });
            }
            Command::ToggleActivity | Command::ToggleFocus => {
                let origin = if command == Command::ToggleActivity {
                    self.chrome.toggle_activity(&self.view)
                } else {
                    self.chrome.toggle_focus(&self.view)
                };
                if let Some(pane_id) = origin {
                    if self.view.session(&pane_id).is_some_and(|s| !s.archived) {
                        self.client.send(ClientRequest::FocusPane { pane_id });
                    } else {
                        self.show_toast(rulo_core::tr("Session closed", "Sesión cerrada"));
                    }
                }
            }
            Command::ToggleZoomPane => {
                self.client.send(ClientRequest::ToggleZoom);
            }
            Command::ResizeSplit(dir) => {
                self.client
                    .send(ClientRequest::ResizeFocusedSplit { dir, step: 0.05 });
            }
            Command::EqualizeSplits => {
                self.client.send(ClientRequest::EqualizeSplits);
            }
            Command::ToggleSidebar if self.chrome.activity_open() => {
                self.dispatch(Command::ToggleActivity)
            }
            Command::ToggleSidebar => {
                self.chrome.sidebar_expanded = !self.chrome.sidebar_expanded;
                if !self.chrome.sidebar_expanded {
                    self.chrome.search_focused = false;
                }
            }
            Command::NewProject => {
                self.settings_open = false;
                self.chrome.search_focused = false;
                self.interaction.selection = None;
                // Herdr / Ghostty Spaces style: immediately create a brand-new Space with its own
                // isolated tab bar (following current CWD), with zero Finder modal interruption!
                self.new_space();
            }
            Command::PrevProject => {
                self.cycle_project(-1);
            }
            Command::NextProject => {
                self.cycle_project(1);
            }
            Command::FocusSearch => {
                if self.chrome.activity_open() {
                    self.dispatch(Command::ToggleActivity);
                }
                self.settings_open = false;
                self.chrome.sidebar_expanded = true;
                self.chrome.search_focused = true;
            }
            Command::NextAgent => {
                self.client.send(ClientRequest::FocusNextAgent { delta: 1 });
            }
            Command::PrevAgent => {
                self.client
                    .send(ClientRequest::FocusNextAgent { delta: -1 });
            }
            Command::JumpWaitingAgent => {
                self.client.send(ClientRequest::FocusNextWaitingAgent);
            }
            Command::SelectAgent(idx) => {
                let flat = self.view.sidebar_pane_order(SessionFilter::All, "", false);
                if let Some(pid) = flat.get(idx).cloned() {
                    self.notifier.dismiss_pane(&pid);
                    self.client.send(ClientRequest::FocusPane { pane_id: pid });
                }
            }
            Command::SendText(bytes) => {
                if let Some(pid) = self.view.focused_pane_id().map(str::to_string) {
                    self.client.send(ClientRequest::WriteBytes {
                        pane_id: pid,
                        bytes,
                    });
                }
            }
            Command::SelectTab(idx) => {
                let visible = self
                    .view
                    .visible_tab_indices(self.active_tab_space_filter());
                if let Some(&real_idx) = visible.get(idx) {
                    self.client
                        .send(ClientRequest::SelectTab { index: real_idx });
                }
            }
            Command::CopySelection => {
                if let Some(pid) = self.view.focused_pane_id().map(str::to_string) {
                    if self.is_pane_warp_dock_active(&pid) {
                        if let Some(sel) = self
                            .warp_prompts
                            .get(&pid)
                            .and_then(|p| p.selected_text())
                            .map(str::to_string)
                        {
                            if !sel.is_empty() && copy_to_clipboard(&sel) {
                                self.show_toast(rulo_core::tr("Copied", "Copiado"));
                            }
                            self.request_redraw();
                            return;
                        }
                    }
                }
                self.request_copy_active_selection();
            }
            Command::PasteClipboard => {
                self.handle_paste_clipboard();
            }
            Command::ClearTerminal => {
                if let Some(pid) = self.view.focused_pane_id().map(str::to_string) {
                    self.client.send(ClientRequest::WriteBytes {
                        pane_id: pid,
                        bytes: vec![0x0c],
                    });
                }
            }
            Command::ToggleFullscreen => {
                if let Some(ref w) = self.window {
                    if w.fullscreen().is_some() {
                        w.set_fullscreen(None);
                    } else {
                        w.set_fullscreen(Some(Fullscreen::Borderless(None)));
                    }
                }
            }
            Command::SetAgentSound { agent, preset } => {
                self.set_agent_sound(agent, preset);
                return;
            }
            Command::CheckForUpdates => self.check_for_updates(true),
            Command::SkipUpdate => self.skip_update(),
            Command::TestNotification => {
                self.send_test_notification();
            }
            Command::LaunchAgent(agent) => {
                self.settings_open = false;
                self.spawn_tab(Some(agent));
                self.request_redraw();
                return;
            }
            Command::SpawnTab { agent } => {
                self.spawn_tab(agent);
                return;
            }
            Command::SplitPane { direction, agent } => {
                self.split_pane(direction, agent);
                return;
            }
            Command::NewSpace => {
                self.new_space();
                return;
            }
            Command::SelectAll => {
                if let Some(pid) = self.view.focused_pane_id().map(str::to_string) {
                    if let Some(snap) = self.view.visible_panes.get(&pid) {
                        if snap.rows > 0 && snap.cols > 0 {
                            let end = (snap.rows - 1, snap.cols - 1);
                            self.interaction.selection =
                                Some(Selection::new(pid, snap, (0, 0), end));
                            self.interaction.selecting_pane = false;
                        }
                    }
                }
            }
            Command::OpenTarget(url) => {
                if open_target(&url) {
                    self.show_toast(rulo_core::tr("Opened URL", "URL abierta"));
                }
            }
            Command::OpenPath(path) => {
                if open_path(&path) {
                    let label = path
                        .file_name()
                        .map(|n| {
                            if rulo_core::is_es() {
                                format!("Abierto {}", n.to_string_lossy())
                            } else {
                                format!("Opened {}", n.to_string_lossy())
                            }
                        })
                        .unwrap_or_else(|| {
                            rulo_core::tr("Opened path", "Ruta abierta").to_string()
                        });
                    self.show_toast(label);
                }
            }
            Command::CopyText { text, toast } => {
                if copy_to_clipboard(&text) {
                    self.show_toast(toast);
                }
            }
            Command::FocusSession(pane_id) => {
                self.notifier.dismiss_pane(&pane_id);
                self.client.send(ClientRequest::FocusPane { pane_id });
            }
            Command::NewWorktree(pane_id) => self.create_worktree(&pane_id),
            Command::AskRemoveWorktree(root) => self.ask_to_remove_worktree(root),
            Command::RemoveWorktree(root) => self.remove_worktree(root),
            Command::ContinueAfterLimit { pane_id, on } => {
                self.client
                    .send(ClientRequest::ContinueAfterLimit { pane_id, on });
            }
            Command::ArchiveSession(pane_id) => {
                self.client.send(ClientRequest::ArchivePane { pane_id });
            }
            Command::CloseSession(pane_id) => {
                self.client.send(ClientRequest::ClosePane { pane_id });
            }
            Command::CloseTabById(tab_id) => {
                if let Some(tab_idx) = self.view.tabs.iter().position(|t| t.id == tab_id) {
                    self.client.send(ClientRequest::CloseTab { tab_idx });
                }
            }
            Command::NewTabInProject(space_id) => {
                self.client.send(ClientRequest::SpawnTabInSpace {
                    space_id,
                    agent: None,
                    cols: 100,
                    rows: 32,
                });
            }
            Command::KillProjectProcesses(space_id) => {
                let project_name = self
                    .view
                    .projects()
                    .into_iter()
                    .find(|p| p.id == space_id)
                    .map(|p| p.name);
                self.client
                    .send(ClientRequest::KillProjectProcesses { space_id });
                if let Some(name) = project_name {
                    self.show_toast(if rulo_core::is_es() {
                        format!("Se detuvieron los procesos en {name}")
                    } else {
                        format!("Killed all processes in {name}")
                    });
                } else {
                    self.show_toast(rulo_core::tr(
                        "Killed all project processes",
                        "Se detuvieron los procesos del proyecto",
                    ));
                }
            }
            Command::CloseProject(space_id) => {
                for pane_id in self
                    .view
                    .tabs
                    .iter()
                    .filter(|t| t.space_id == space_id)
                    .flat_map(|t| t.root.pane_ids())
                {
                    self.notifier.dismiss_pane(&pane_id);
                }
                self.client.send(ClientRequest::CloseProject { space_id });
            }
        }
        self.request_redraw();
    }

    fn spawn_tab(&mut self, agent: Option<AgentKind>) {
        self.client.send(ClientRequest::SpawnTab {
            cwd: None,
            agent,
            cols: NEW_TAB.0,
            rows: NEW_TAB.1,
            setup: None,
        });
    }

    fn split_pane(&mut self, direction: SplitDirection, agent: Option<AgentKind>) {
        let (cols, rows) = match direction {
            SplitDirection::Vertical => (80, 32),
            SplitDirection::Horizontal => (100, 18),
        };
        self.client.send(ClientRequest::SplitFocused {
            direction,
            agent,
            cols,
            rows,
        });
    }

    fn new_space(&mut self) {
        self.client.send(ClientRequest::NewSpace {
            cwd: None,
            agent: None,
            cols: 100,
            rows: 32,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_actions_map_to_the_same_named_command() {
        assert_eq!(Command::from(MenuAction::NewSession), Command::NewSession);
        assert_eq!(Command::from(MenuAction::ClosePane), Command::ClosePane);
        assert_eq!(
            Command::from(MenuAction::FontSizeReset),
            Command::FontSizeReset
        );
        assert_eq!(
            Command::from(MenuAction::LaunchAgent(AgentKind::Claude)),
            Command::LaunchAgent(AgentKind::Claude)
        );
    }

    #[test]
    fn plain_hit_targets_map_to_commands() {
        assert_eq!(
            Command::from_hit_target(&HitTarget::NewSessionBtn, false),
            Some(Command::SpawnTab { agent: None })
        );
        assert_eq!(
            Command::from_hit_target(&HitTarget::NewTabBtn, true),
            Some(Command::SpawnTab { agent: None })
        );
        assert_eq!(
            Command::from_hit_target(&HitTarget::SplitHorizBtn, false),
            Some(Command::SplitPane {
                direction: SplitDirection::Horizontal,
                agent: None
            })
        );
    }

    #[test]
    fn quick_agent_splits_only_with_shift() {
        assert_eq!(
            Command::from_hit_target(&HitTarget::QuickAgent(AgentKind::Codex), false),
            Some(Command::SpawnTab {
                agent: Some(AgentKind::Codex)
            })
        );
        assert_eq!(
            Command::from_hit_target(&HitTarget::QuickAgent(AgentKind::Codex), true),
            Some(Command::SplitPane {
                direction: SplitDirection::Vertical,
                agent: Some(AgentKind::Codex)
            })
        );
    }

    #[test]
    fn other_hit_targets_are_not_plain_commands() {
        assert_eq!(Command::from_hit_target(&HitTarget::SearchBox, false), None);
        assert_eq!(Command::from_hit_target(&HitTarget::Tab(2), false), None);
    }
}
