use crate::*;

impl RuloApp {
    pub(crate) fn term_mods(&self) -> TermModifiers {
        TermModifiers {
            shift: self.modifiers.shift_key(),
            alt: self.modifiers.alt_key(),
            ctrl: self.modifiers.control_key(),
        }
    }

    pub(crate) fn pane_mouse_reporting(&self, pane_id: &str) -> bool {
        self.view
            .visible_panes
            .get(pane_id)
            .map(|s| s.mouse_reporting())
            .unwrap_or(false)
    }

    pub(crate) fn pane_mouse_drag(&self, pane_id: &str) -> bool {
        self.view
            .visible_panes
            .get(pane_id)
            .map(|s| s.mouse_drag())
            .unwrap_or(false)
    }

    pub(crate) fn pane_mouse_motion(&self, pane_id: &str) -> bool {
        self.view
            .visible_panes
            .get(pane_id)
            .map(|s| s.mouse_motion())
            .unwrap_or(false)
    }

    pub(crate) fn focused_pane_term_mode(&self) -> alacritty_terminal::term::TermMode {
        self.view
            .focused_pane_id()
            .and_then(|pid| self.view.visible_panes.get(pid))
            .map(|s| s.mode())
            .unwrap_or_else(alacritty_terminal::term::TermMode::empty)
    }

    /// Clears every in-progress pointer interaction (drags, selection, TUI mouse-down). A TUI that
    /// received a press gets a matching release so it never stays in a drag state.
    pub(crate) fn reset_pointer_state(&mut self) {
        if let Some((pid, button)) = self.interaction.mouse_down_in_tui.take() {
            let (mx, my) = self.mouse_pos;
            let (row, col) = self.tui_cell_at_point(&pid, mx, my).unwrap_or((0, 0));
            self.client.send(ClientRequest::MouseEvent {
                pane_id: pid,
                button,
                action: TermMouseAction::Release,
                col,
                row,
                mods: self.term_mods(),
            });
        }
        let was_dragging_sidebar = self.interaction.dragging_sidebar;
        self.interaction.reset_pointer();
        if was_dragging_sidebar {
            self.chrome.sidebar_dragging = false;
            self.apply_config_and_save();
        }
        self.request_redraw();
    }

    pub(crate) fn handle_non_left_mouse_input(&mut self, button: TermMouseButton, pressed: bool) {
        if pressed && self.context_menu.is_some() {
            self.close_context_menu();
            return;
        }
        // A release must always reach a TUI that got the matching press, even if Shift was
        // pressed or settings opened in between; otherwise `mouse_down_in_tui` sticks forever.
        if !pressed {
            if let Some((pid, down_btn)) = self.interaction.mouse_down_in_tui.clone() {
                if down_btn == button {
                    self.interaction.mouse_down_in_tui = None;
                    self.interaction.last_tui_motion_cell = None;
                    let (mx, my) = self.mouse_pos;
                    let (row, col) = self.tui_cell_at_point(&pid, mx, my).unwrap_or((0, 0));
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
        if self.modal_open() || self.modifiers.shift_key() || self.over_balloon() {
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
            if let Some((row, col)) = self.tui_cell_at_point(&pane_id, mx, my) {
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
                self.interaction.mouse_down_in_tui = Some((pane_id.clone(), button));
                self.interaction.last_tui_motion_cell = Some((pane_id, row, col));
            }
        }
    }

    /// Right button: forwards to a mouse-reporting TUI, otherwise follows `right-click-action`;
    /// right-clicking a sidebar session row opens that row's menu.
    pub(crate) fn handle_right_mouse_input(&mut self, pressed: bool) {
        if !pressed {
            if !self.context_menu_release() {
                self.handle_non_left_mouse_input(TermMouseButton::Right, false);
            }
            return;
        }
        if self.modal_open() || (self.context_menu.is_none() && self.over_balloon()) {
            return;
        }
        if self.context_menu.is_some() {
            let pressed_menu = self.over_context_menu();
            self.context_menu_press();
            // Outside of the menu, the same click opens the one for what lies there.
            if pressed_menu {
                return;
            }
        }
        let (mx, my) = self.mouse_pos;
        let row_pane = self
            .hit_regions
            .iter()
            .rev()
            .find(|hr| hr.rect.contains(mx, my))
            .and_then(|hr| match &hr.target {
                HitTarget::SessionRow(id) | HitTarget::ArchiveSession(id) => Some(id.clone()),
                _ => None,
            });
        if let Some(pane_id) = row_pane {
            let session = self.view.session(&pane_id);
            let archived = session.is_some_and(|s| s.archived);
            let continues = session.and_then(|s| s.continues_after_limit);
            let entries = crate::context_menu::session_menu_entries(&pane_id, archived, continues);
            self.show_context_menu(entries, None);
            return;
        }
        let top_target = self
            .hit_regions
            .iter()
            .rev()
            .find(|hr| hr.rect.contains(mx, my))
            .map(|hr| hr.target.clone());
        match top_target {
            Some(HitTarget::Tab(idx) | HitTarget::TabChanges(idx)) => {
                if let Some(tab) = self.view.tabs.get(idx) {
                    let cwd = self
                        .view
                        .session(&tab.focused_pane)
                        .map(|s| s.cwd.as_path());
                    let entries = crate::context_menu::tab_menu_entries(
                        &tab.id,
                        &tab.space_id,
                        &tab.focused_pane,
                        cwd,
                        self.repo_place(&tab.focused_pane),
                    );
                    self.show_context_menu(entries, None);
                }
                return;
            }
            Some(HitTarget::QuickAgent(agent)) => {
                self.show_context_menu(crate::context_menu::agent_menu_entries(agent), None);
                return;
            }
            Some(HitTarget::PaneHeader(pane_id)) => {
                self.focus_pane_optimistic(&pane_id);
                let has_selection = self.has_selection();
                self.show_context_menu(
                    crate::context_menu::pane_menu_entries(None, has_selection),
                    Some(pane_id),
                );
                return;
            }
            _ => {}
        }
        // Right-clicking anywhere on a project header (including its count badge or Remote
        // Control icon, and project tiles in the compact rail) opens the project menu.
        let project_space = self
            .hit_regions
            .iter()
            .rev()
            .filter(|hr| hr.rect.contains(mx, my))
            .find_map(|hr| match &hr.target {
                HitTarget::SelectProject(space_id) => Some(space_id.clone()),
                _ => None,
            });
        if let Some(space_id) = project_space {
            let pane = self
                .view
                .tabs
                .iter()
                .find(|t| t.space_id == space_id)
                .map(|t| t.focused_pane.as_str());
            let repo = pane.and_then(|pane| self.repo_place(pane));
            let entries = crate::context_menu::project_menu_entries(&space_id, repo);
            self.show_context_menu(entries, None);
            return;
        }
        let Some((pane_id, _)) = self
            .pane_rects
            .iter()
            .find(|(_, r)| r.contains(mx, my))
            .cloned()
        else {
            return;
        };
        let behavior = crate::context_menu::right_click_behavior(
            self.config.right_click_action,
            self.pane_mouse_reporting(&pane_id),
            self.modifiers.shift_key(),
        );
        use crate::context_menu::RightClickBehavior;
        match behavior {
            RightClickBehavior::ForwardToTui => {
                self.handle_non_left_mouse_input(TermMouseButton::Right, true);
            }
            RightClickBehavior::ShowMenu => {
                self.focus_pane_optimistic(&pane_id);
                let link = self
                    .cell_at_point(&pane_id, mx, my)
                    .and_then(|(row, col)| self.link_at(&pane_id, row, col));
                let has_selection = self.has_selection();
                self.show_context_menu(
                    crate::context_menu::pane_menu_entries(link.as_ref(), has_selection),
                    Some(pane_id),
                );
            }
            RightClickBehavior::Paste => {
                self.active_preview = None;
                self.focus_pane_optimistic(&pane_id);
                self.handle_paste_clipboard();
            }
            RightClickBehavior::SelectWord => {
                self.active_preview = None;
                self.focus_pane_optimistic(&pane_id);
                if let Some((row, col)) = self.cell_at_point(&pane_id, mx, my) {
                    let bounds = self
                        .view
                        .visible_panes
                        .get(&pane_id)
                        .and_then(|snap| select_word_bounds_in_snapshot(snap, row, col));
                    if let Some((a, b)) = bounds {
                        self.select_cells(pane_id, a, b);
                        self.interaction.selecting_pane = false;
                        self.request_copy_active_selection();
                    }
                }
                self.request_redraw();
            }
        }
    }

    /// URL or existing path under cell `(row, col)` of `pane_id`.
    fn link_at(
        &mut self,
        pane_id: &str,
        row: usize,
        col: usize,
    ) -> Option<crate::context_menu::ContextLink> {
        use crate::context_menu::ContextLink;
        let snap = self.view.visible_panes.get(pane_id)?;
        if let Some(url) = detect_url_at(pane_id, snap, row, col) {
            return Some(ContextLink::Url(url.url));
        }
        let cwd = self.view.session(pane_id).map(|s| s.cwd.clone())?;
        self.path_cache
            .detect_at(pane_id, snap, row, col, &cwd)
            .map(|p| ContextLink::Path(p.resolved_path))
    }

    fn has_selection(&self) -> bool {
        let selection = self.interaction.selection.as_ref();
        selection.is_some_and(|s| !s.is_empty())
    }

    /// Selects from one cell of a pane to another.
    fn select_cells(&mut self, pane_id: String, a: (usize, usize), b: (usize, usize)) {
        let snap = self.view.visible_panes.get(&pane_id);
        self.interaction.selection = snap.map(|snap| Selection::new(pane_id.clone(), snap, a, b));
    }

    /// Takes the end of the selection to the pointer. Returns whether it moved.
    pub(crate) fn extend_selection_to_pointer(&mut self) -> bool {
        let (mx, my) = self.mouse_pos;
        let Some(pane_id) = self.interaction.selection.as_ref().map(|s| &s.pane_id) else {
            return false;
        };
        let Some(cell) = self.cell_at_point(pane_id, mx, my) else {
            return false;
        };
        let snap = self.view.visible_panes.get(pane_id);
        match (snap, &mut self.interaction.selection) {
            (Some(snap), Some(selection)) => selection.extend_to(snap, cell),
            _ => false,
        }
    }

    /// Scrolls while a selection is dragged above or below the text of its pane. Returns when
    /// to do it again.
    pub(crate) fn scroll_at_selection_edge(&mut self, now: Instant) -> Option<Instant> {
        const EVERY: Duration = Duration::from_millis(40);
        if !self.interaction.selecting_pane {
            return None;
        }
        let pane_id = self.interaction.selection.as_ref()?.pane_id.clone();
        let (_, text, _) = self
            .pane_output_layouts
            .iter()
            .find(|(id, _, _)| *id == pane_id)?;
        let cell_h = self.renderer.as_ref()?.atlas.term_metrics.cell_h;
        let delta = edge_scroll(self.mouse_pos.1, text.y, text.y + text.h, cell_h);
        let snap = self.view.visible_panes.get(&pane_id)?;
        // A full-screen program has no scrollback, and would take this for its own wheel.
        let alt = alacritty_terminal::term::TermMode::ALT_SCREEN.bits();
        if delta == 0 || snap.term_mode & alt != 0 || (delta < 0 && snap.display_offset == 0) {
            return None;
        }
        if let Some(at) = self.interaction.edge_scroll_at.filter(|at| now < *at) {
            return Some(at);
        }
        self.client.send(ClientRequest::ScrollLines {
            pane_id,
            delta,
            col: 0,
            row: 0,
            // Shift keeps it from the program.
            mods: TermModifiers {
                shift: true,
                ..Default::default()
            },
        });
        self.interaction.edge_scroll_at = Some(now + EVERY);
        self.interaction.edge_scroll_at
    }

    /// Switches pane focus optimistically on the client for 0ms visual latency and
    /// deduplicates redundant `FocusPane` IPC traffic during high-frequency mouse moves or clicks.
    pub(crate) fn focus_pane_optimistic(&mut self, pane_id: &str) {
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

    pub(crate) fn handle_mouse_press(&mut self) {
        self.leave_controls();
        let (mx, my) = self.mouse_pos;
        let target = self
            .hit_regions
            .iter()
            .rev()
            .find(|hr| hr.rect.contains(mx, my))
            .map(|hr| hr.target.clone());

        if self.context_menu.is_some() {
            self.context_menu_press();
            return;
        }

        // The footer list closes on any click outside of it (and its indicator).
        if !crate::ui::keeps_global_list_open(target.as_ref())
            && std::mem::take(&mut self.remote_ui.global_open)
        {
            self.request_redraw();
        }

        // Close any open Warp Dock History/Completions palette when clicking outside the dock & palette.
        let keeps_warp_palette = matches!(
            target,
            Some(
                HitTarget::WarpPaletteCard(_)
                    | HitTarget::WarpPaletteItem(_, _)
                    | HitTarget::WarpDockHistoryBtn(_)
            )
        );
        if !keeps_warp_palette {
            if let Some(pid) = self.view.focused_pane_id().map(str::to_string) {
                if self
                    .warp_prompts
                    .get(&pid)
                    .is_some_and(|p| p.has_open_palette())
                {
                    self.warp_prompts.get_mut(&pid).dismiss_palette_keep_text();
                    self.request_redraw();
                }
            }
        }

        let Some(target) = target else {
            return;
        };
        if target.is_balloon() {
            self.balloon_action(&target);
            self.request_redraw();
            return;
        }

        if !matches!(
            target,
            HitTarget::PreviewCard
                | HitTarget::PreviewOpenFile
                | HitTarget::PreviewCopyContent
                | HitTarget::PreviewCopyPath
                | HitTarget::PreviewOpenFinder
        ) {
            self.active_preview = None;
        }

        if target != HitTarget::SearchBox {
            self.chrome.search_focused = false;
        }

        if let Some(cmd) = Command::from_hit_target(&target, self.modifiers.shift_key()) {
            self.dispatch(cmd);
            self.request_redraw();
            return;
        }

        match target {
            // Handled by `context_menu_press` before anything else.
            HitTarget::ContextMenuBackdrop
            | HitTarget::ContextMenuCard
            | HitTarget::ContextMenuItem(_) => {}
            // Handled by `balloon_action` above.
            HitTarget::AnswerCard
            | HitTarget::AnswerClose
            | HitTarget::AnswerOpenChat(_)
            | HitTarget::AnswerOption { .. } => {}
            HitTarget::PanelCard
            | HitTarget::PanelClose
            | HitTarget::PanelPage(_)
            | HitTarget::PanelSession(_)
            | HitTarget::PanelField
            | HitTarget::PanelButton(..)
            | HitTarget::PanelTourOpen
            | HitTarget::PanelTourBackdrop
            | HitTarget::PanelTourCard
            | HitTarget::PanelTourBack
            | HitTarget::PanelTourNext
            | HitTarget::PanelTourClose
            | HitTarget::PanelTourStep(_) => self.panel_click(&target),
            HitTarget::ReviewBackdrop
            | HitTarget::ReviewCard
            | HitTarget::ReviewClose
            | HitTarget::ReviewRefresh
            | HitTarget::ReviewMention
            | HitTarget::ReviewFile(_) => self.review_click(&target),
            HitTarget::TabChanges(idx) => {
                if let Some(tab) = self.view.tabs.get(idx) {
                    self.dispatch(Command::ReviewSession(tab.focused_pane.clone()));
                }
            }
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
                if t == SettingsTab::Notifications {
                    self.notifier.refresh_authorization_status();
                }
            }
            HitTarget::SettingsLanguage(lang) => {
                self.config.language = lang;
                rulo_core::i18n::set_lang(lang);
                self.apply_config_and_save();
                self.rebuild_panel();
                return;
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
            HitTarget::SettingsDockDocked => {
                self.config.warp_dock_style = rulo_core::WarpDockStyle::Docked;
                self.apply_config_and_save();
                return;
            }
            HitTarget::SettingsDockFloating => {
                self.config.warp_dock_style = rulo_core::WarpDockStyle::Floating;
                self.apply_config_and_save();
                return;
            }
            HitTarget::SettingsGlass(glass) => {
                self.config.glass = glass;
                self.apply_config_and_save();
                return;
            }
            HitTarget::SettingsTheme(name) => {
                self.config.theme = name;
                self.apply_config_and_save();
                return;
            }
            HitTarget::SettingsAccent(hex) => {
                self.config.accent_color = hex;
                self.apply_config_and_save();
                return;
            }
            HitTarget::SettingsAppIcon(name) => {
                self.config.app_icon = name;
                self.apply_config_and_save();
                return;
            }
            HitTarget::SettingsRightClick(action) => {
                self.config.right_click_action = action;
                self.apply_config_and_save();
                return;
            }
            HitTarget::SettingsTintDec => {
                self.config.terminal_bg_tint -= 0.02;
                self.apply_config_and_save();
                return;
            }
            HitTarget::SettingsTintInc => {
                self.config.terminal_bg_tint += 0.02;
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
                if self.config.notifications_enabled {
                    self.notifier.request_authorization();
                }
                return;
            }
            HitTarget::SettingsOpenMacNotifications => {
                if open_notification_settings() {
                    self.show_toast(rulo_core::tr(
                        "Enable RULO in System Settings → Notifications",
                        "Activa RULO en Ajustes del Sistema → Notificaciones",
                    ));
                }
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
                self.play_finish_sound(AgentKind::Claude);
                return;
            }
            HitTarget::SettingsVolInc => {
                self.config.sound_volume += 0.1;
                self.apply_config_and_save();
                self.play_finish_sound(AgentKind::Claude);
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
            HitTarget::SettingsPickAgentSound(agent) => {
                let current = self.config.sound_for_agent(agent.id());
                let entries = crate::context_menu::sound_menu_entries(agent, current);
                self.show_context_menu(entries, None);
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
                self.show_toast(rulo_core::tr(
                    "Shortcuts reset to defaults",
                    "Atajos restablecidos",
                ));
                return;
            }
            HitTarget::SettingsToggleComplete => {
                self.config.notify_on_complete = !self.config.notify_on_complete;
                self.apply_config_and_save();
                return;
            }
            HitTarget::SettingsToggleFocusedApprovals => {
                self.config.notify_focused_approvals = !self.config.notify_focused_approvals;
                self.apply_config_and_save();
                return;
            }
            HitTarget::BriefingCard => {}
            HitTarget::BriefingClose(pane_id) => self.dismiss_briefing(pane_id),
            HitTarget::BriefingChanges(pane_id) => {
                self.dismiss_briefing(pane_id.clone());
                self.dispatch(Command::ReviewSession(pane_id));
            }
            HitTarget::BriefingDetails(pane_id) => {
                self.dismiss_briefing(pane_id.clone());
                let page = crate::panel::Page::Session;
                self.dispatch(Command::Supervise { page, pane_id });
            }
            HitTarget::SupervisorOpen => {
                let page = crate::panel::Page::Conflicts;
                let pane_id = self.view.focused_pane_id().unwrap_or_default().to_owned();
                self.dispatch(Command::Supervise { page, pane_id });
            }
            HitTarget::SupervisorNotice(page, pane_id) => {
                let focused = self.view.focused_pane_id().unwrap_or_default();
                let pane_id = pane_id.unwrap_or_else(|| focused.to_owned());
                self.dispatch(Command::Supervise { page, pane_id });
            }
            HitTarget::UpdateNotice => {
                self.show_update_menu();
                return;
            }
            HitTarget::SettingsToggleBriefing => {
                self.config.briefing = !self.config.briefing;
                self.apply_config_and_save();
                return;
            }
            HitTarget::SettingsToggleCheckpoints => {
                self.config.checkpoints = !self.config.checkpoints;
                self.apply_config_and_save();
                return;
            }
            HitTarget::SettingsToggleContinue => {
                self.config.continue_after_limit = !self.config.continue_after_limit;
                self.apply_config_and_save();
                return;
            }
            HitTarget::SettingsToggleRestore => {
                self.config.restore_sessions = !self.config.restore_sessions;
                self.apply_config_and_save();
                return;
            }
            HitTarget::SettingsToggleWorking => {
                self.config.working_animation = !self.config.working_animation;
                self.apply_config_and_save();
                return;
            }
            HitTarget::SettingsWorkingStyle(style) => {
                self.config.working_animation = true;
                self.config.working_animation_style = style;
                self.apply_config_and_save();
                return;
            }
            HitTarget::SettingsWorkingPosition(pos) => {
                self.config.working_animation = true;
                self.config.working_animation_position = pos;
                self.apply_config_and_save();
                return;
            }
            HitTarget::SettingsWorkingIntensityDec => {
                self.config.working_animation_intensity =
                    ((self.config.working_animation_intensity - 0.15) * 100.0).round() / 100.0;
                self.config.working_animation_intensity =
                    self.config.working_animation_intensity.clamp(0.30, 1.60);
                self.apply_config_and_save();
                return;
            }
            HitTarget::SettingsWorkingIntensityInc => {
                self.config.working_animation_intensity =
                    ((self.config.working_animation_intensity + 0.15) * 100.0).round() / 100.0;
                self.config.working_animation_intensity =
                    self.config.working_animation_intensity.clamp(0.30, 1.60);
                self.apply_config_and_save();
                return;
            }
            HitTarget::SettingsWorkingSpeedDec => {
                self.config.working_animation_speed =
                    ((self.config.working_animation_speed - 0.20) * 100.0).round() / 100.0;
                self.config.working_animation_speed =
                    self.config.working_animation_speed.clamp(0.40, 2.40);
                self.apply_config_and_save();
                return;
            }
            HitTarget::SettingsWorkingSpeedInc => {
                self.config.working_animation_speed =
                    ((self.config.working_animation_speed + 0.20) * 100.0).round() / 100.0;
                self.config.working_animation_speed =
                    self.config.working_animation_speed.clamp(0.40, 2.40);
                self.apply_config_and_save();
                return;
            }
            HitTarget::SettingsWorkingScaleDec => {
                self.config.working_animation_scale =
                    ((self.config.working_animation_scale - 0.15) * 100.0).round() / 100.0;
                self.config.working_animation_scale =
                    self.config.working_animation_scale.clamp(0.50, 1.60);
                self.apply_config_and_save();
                return;
            }
            HitTarget::SettingsWorkingScaleInc => {
                self.config.working_animation_scale =
                    ((self.config.working_animation_scale + 0.15) * 100.0).round() / 100.0;
                self.config.working_animation_scale =
                    self.config.working_animation_scale.clamp(0.50, 1.60);
                self.apply_config_and_save();
                return;
            }
            HitTarget::SettingsToggleUpdates => {
                self.toggle_update_checks();
                return;
            }
            HitTarget::SettingsCheckUpdates => {
                self.check_for_updates(true);
                return;
            }
            HitTarget::SettingsToggleBalloons => {
                self.config.answer_balloons = !self.config.answer_balloons;
                self.apply_config_and_save();
                self.sync_attention();
                return;
            }
            HitTarget::SettingsBalloonDec => {
                self.config.answer_balloon_secs = self.config.answer_balloon_secs.saturating_sub(2);
                self.apply_config_and_save();
                self.sync_attention();
                return;
            }
            HitTarget::SettingsBalloonInc => {
                self.config.answer_balloon_secs = self.config.answer_balloon_secs.saturating_add(2);
                self.apply_config_and_save();
                self.sync_attention();
                return;
            }
            HitTarget::SettingsToggleBlocked => {
                self.config.notify_on_blocked = !self.config.notify_on_blocked;
                self.apply_config_and_save();
                return;
            }
            HitTarget::SettingsToggleFailed => {
                self.config.notify_on_failed = !self.config.notify_on_failed;
                self.apply_config_and_save();
                return;
            }
            HitTarget::SettingsToggleQuota(agent) => {
                self.config.toggle_sidebar_quota(agent);
                self.apply_config_and_save();
                return;
            }
            HitTarget::SettingsToggleStalled => {
                self.config.notify_on_stalled = !self.config.notify_on_stalled;
                self.apply_config_and_save();
                return;
            }
            HitTarget::SettingsToggleRateLimit => {
                self.config.notify_on_rate_limit = !self.config.notify_on_rate_limit;
                self.apply_config_and_save();
                return;
            }
            HitTarget::TitlebarDrag | HitTarget::AppMetrics => {
                if let Some(ref w) = self.window {
                    begin_window_drag(w);
                }
            }
            HitTarget::ToggleActivity | HitTarget::ToggleFocus => {}
            HitTarget::ActivityRow(pane_id) => {
                if self.view.session(&pane_id).is_some_and(|s| {
                    !s.archived && (s.status.is_waiting() || s.status == AgentStatus::Done)
                }) {
                    self.client.send(ClientRequest::FocusPane { pane_id });
                } else {
                    self.show_toast(rulo_core::tr(
                        "Activity no longer available",
                        "La actividad ya no está disponible",
                    ));
                }
            }
            HitTarget::SidebarToggle if self.chrome.activity_open() => {
                self.dispatch(Command::ToggleActivity);
            }
            HitTarget::SidebarToggle => {
                self.chrome.sidebar_expanded = !self.chrome.sidebar_expanded;
                if !self.chrome.sidebar_expanded {
                    self.chrome.search_focused = false;
                }
            }
            HitTarget::SidebarResize => {
                let now = Instant::now();
                if let Some(prev) = self.interaction.last_sidebar_border_click {
                    if now.saturating_duration_since(prev) < Duration::from_millis(320) {
                        self.interaction.last_sidebar_border_click = None;
                        self.interaction.dragging_sidebar = false;
                        self.chrome.sidebar_dragging = false;
                        self.chrome.sidebar_expanded = true;
                        self.config.sidebar_width = 260.0;
                        self.apply_config_and_save();
                        return;
                    }
                }
                self.interaction.last_sidebar_border_click = Some(now);
                self.interaction.dragging_sidebar = true;
                self.chrome.sidebar_dragging = true;
            }
            HitTarget::NewProjectBtn => {
                self.dispatch(Command::NewSpace);
            }
            HitTarget::SearchBox => {
                self.chrome.sidebar_expanded = true;
                self.chrome.search_focused = true;
            }
            HitTarget::ClearFilter => {
                self.chrome.search_query.clear();
                self.chrome.search_focused = false;
                self.chrome.sidebar_scroll = 0.0;
                self.chrome.archived_expanded = false;
                self.chrome.filter = SessionFilter::All;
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
            HitTarget::SelectProject(space_id) => {
                self.client.send(ClientRequest::SelectSpace { space_id });
            }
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
                        self.interaction.dragging_session = Some(SessionDrag {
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
                self.interaction.dragging_tab = Some(TabDrag {
                    tab_idx: idx,
                    start_x: mx,
                    current_x: mx,
                    active: false,
                });
            }
            // Plain launch/split buttons are resolved by `Command::from_hit_target` above.
            HitTarget::NewSessionBtn
            | HitTarget::NewTabBtn
            | HitTarget::SplitVertBtn
            | HitTarget::SplitHorizBtn
            | HitTarget::QuickAgent(_) => {}
            HitTarget::SoundToggleBtn => {
                self.config.sound_enabled = !self.config.sound_enabled;
                self.apply_config_and_save();
                return;
            }
            HitTarget::RemoteToggle(root) => {
                self.client
                    .send(ClientRequest::ToggleRemoteControl { root });
            }
            HitTarget::PhoneOpen => self.open_phone_setup(),
            HitTarget::PhoneClose => self.chrome.phone = None,
            HitTarget::PhoneCard => {}
            HitTarget::PhoneRecheck => self.check_phone_setup(),
            HitTarget::Phone(action) => self.phone_action(action),
            HitTarget::MirrorDisconnect(id) => {
                self.client.send(ClientRequest::DisconnectMirror { id });
            }
            HitTarget::UseMySize => self.client.send(ClientRequest::UseMySize),
            HitTarget::RemoteOpenUrl(url) => {
                if !crate::platform::open_url(&url) {
                    self.show_toast(rulo_core::tr(
                        "Could not open the browser",
                        "No se pudo abrir el navegador",
                    ));
                }
            }
            HitTarget::RemoteConsoleToggle => {
                self.remote_ui.console_open = !self.remote_ui.console_open;
            }
            HitTarget::RemoteGlobal => {
                self.remote_ui.global_open = !self.remote_ui.global_open;
            }
            HitTarget::RemoteCard => {}
            HitTarget::NotifyToggleBtn => {
                self.config.notifications_enabled = !self.config.notifications_enabled;
                self.apply_config_and_save();
                if self.config.notifications_enabled {
                    self.notifier.request_authorization();
                }
                self.show_toast(if self.config.notifications_enabled {
                    rulo_core::tr("Notifications enabled", "Notificaciones activadas")
                } else {
                    rulo_core::tr("Notifications muted", "Notificaciones silenciadas")
                });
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
                if let Some(prev) = self.interaction.last_divider_click {
                    if now.saturating_duration_since(prev) < Duration::from_millis(320) {
                        self.client.send(ClientRequest::EqualizeSplits);
                        self.interaction.last_divider_click = None;
                        self.interaction.dragging_divider = None;
                        return;
                    }
                }
                self.interaction.last_divider_click = Some(now);
                self.interaction.dragging_divider = Some(DividerDrag {
                    path,
                    direction,
                    container_rect,
                });
            }
            HitTarget::PreviewCard => {}
            HitTarget::PreviewOpenFile => {
                if let Some(path) = self
                    .active_preview
                    .as_ref()
                    .map(|p| p.detected.resolved_path.clone())
                {
                    if open_path(&path) {
                        self.active_preview = None;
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
            }
            HitTarget::PreviewCopyContent => {
                if let Some((path, is_dir)) = self
                    .active_preview
                    .as_ref()
                    .map(|p| (p.detected.resolved_path.clone(), p.detected.is_dir))
                {
                    let proxy = self.proxy.clone();
                    let lang = self.config.language;
                    thread::spawn(move || {
                        rulo_core::i18n::set_lang(lang);
                        let result = read_file_for_copy(&path);
                        let _ = proxy.send_event(AppEvent::PreviewCopyFinished { is_dir, result });
                    });
                }
            }
            HitTarget::PreviewCopyPath => {
                if let Some(path_str) = self
                    .active_preview
                    .as_ref()
                    .map(|p| p.detected.resolved_path.display().to_string())
                {
                    if copy_to_clipboard(&path_str) {
                        self.show_toast(rulo_core::tr("Copied path", "Ruta copiada"));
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
                        self.show_toast(rulo_core::tr("Revealed in Finder", "Mostrado en Finder"));
                    }
                }
            }
            HitTarget::PaneHeader(pane_id) => {
                self.active_preview = None;
                self.focus_pane_optimistic(&pane_id);
                self.request_redraw();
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
                                    self.show_toast(rulo_core::tr("Opened URL", "URL abierta"));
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
                                            .map(|n| {
                                                if rulo_core::is_es() {
                                                    format!("Abierto {}", n.to_string_lossy())
                                                } else {
                                                    format!("Opened {}", n.to_string_lossy())
                                                }
                                            })
                                            .unwrap_or_else(|| {
                                                rulo_core::tr("Opened path", "Ruta abierta")
                                                    .to_string()
                                            });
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
                    self.interaction.selection = None;
                    self.interaction.selecting_pane = false;
                    if let Some((row, col)) = self.tui_cell_at_point(&pane_id, mx, my) {
                        self.client.send(ClientRequest::MouseEvent {
                            pane_id: pane_id.clone(),
                            button: TermMouseButton::Left,
                            action: TermMouseAction::Press,
                            col,
                            row,
                            mods: self.term_mods(),
                        });
                        self.interaction.mouse_down_in_tui =
                            Some((pane_id.clone(), TermMouseButton::Left));
                        self.interaction.last_tui_motion_cell = Some((pane_id, row, col));
                    }
                    self.request_redraw();
                    return;
                }

                if let Some(cell) = self.cell_at_point(&pane_id, mx, my) {
                    let now = Instant::now();
                    let click_count = match self.interaction.last_pane_click.as_ref() {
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
                    self.interaction.last_pane_click =
                        Some((now, pane_id.clone(), cell, click_count));

                    if click_count == 2 {
                        let bounds =
                            self.view.visible_panes.get(&pane_id).and_then(|snap| {
                                select_word_bounds_in_snapshot(snap, cell.0, cell.1)
                            });
                        if let Some((a, b)) = bounds {
                            self.select_cells(pane_id, a, b);
                            self.interaction.selecting_pane = false;
                            if self.config.copy_on_select {
                                self.request_copy_active_selection();
                            }
                        } else {
                            self.select_cells(pane_id, cell, cell);
                            self.interaction.selecting_pane = true;
                        }
                    } else if click_count == 3 {
                        let bounds = self
                            .view
                            .visible_panes
                            .get(&pane_id)
                            .and_then(|snap| select_line_bounds_in_snapshot(snap, cell.0));
                        if let Some((a, b)) = bounds {
                            self.select_cells(pane_id, a, b);
                            self.interaction.selecting_pane = false;
                            if self.config.copy_on_select {
                                self.request_copy_active_selection();
                            }
                        } else {
                            self.select_cells(pane_id, cell, cell);
                            self.interaction.selecting_pane = true;
                        }
                    } else {
                        self.select_cells(pane_id, cell, cell);
                        self.interaction.selecting_pane = true;
                    }
                } else {
                    self.interaction.selection = None;
                }
            }
            HitTarget::JumpToBottom(pane_id) => {
                self.client.send(ClientRequest::ScrollToBottom {
                    pane_id: pane_id.clone(),
                });
                self.client.send(ClientRequest::FocusPane { pane_id });
            }
            HitTarget::WarpDock(pane_id) => {
                self.interaction.selection = None;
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
                    let abs_line = layout.scroll_line + vis_line;
                    let pos = (abs_line, col);
                    let now = Instant::now();
                    let click_count = match self.interaction.last_dock_click.as_ref() {
                        Some((ts, prev_pid, prev_pos, count))
                            if *prev_pid == pane_id
                                && prev_pos.0 == pos.0
                                && prev_pos.1.abs_diff(pos.1) <= 1
                                && now.saturating_duration_since(*ts)
                                    < Duration::from_millis(360) =>
                        {
                            (*count % 3) + 1
                        }
                        _ => 1,
                    };
                    self.interaction.last_dock_click =
                        Some((now, pane_id.clone(), pos, click_count));

                    let prompt = self.warp_prompts.get_mut(&pane_id);
                    if click_count == 2 {
                        prompt.select_word_at_visual_pos(layout.max_cols, abs_line, col);
                        self.interaction.selecting_warp_dock = None;
                    } else if click_count == 3 {
                        prompt.select_line_at_visual_pos(layout.max_cols, abs_line);
                        self.interaction.selecting_warp_dock = None;
                    } else {
                        let extend = self.modifiers.shift_key();
                        prompt.set_cursor_from_visual_pos_ex(
                            layout.max_cols,
                            abs_line,
                            col,
                            extend,
                        );
                        self.interaction.selecting_warp_dock = Some(pane_id);
                    }
                }
            }
            HitTarget::WarpDockCwd(pane_id) => {
                self.focus_pane_optimistic(&pane_id);
                if let Some(cwd) = self.view.session(&pane_id).map(|s| s.cwd.clone()) {
                    if self.link_modifier_held() {
                        if reveal_in_finder(&cwd) {
                            self.show_toast(rulo_core::tr(
                                "Revealed folder in Finder",
                                "Carpeta mostrada en Finder",
                            ));
                        }
                    } else {
                        let path_str = cwd.display().to_string();
                        if copy_to_clipboard(&path_str) {
                            self.show_toast(rulo_core::tr("Copied path", "Ruta copiada"));
                        }
                    }
                }
            }
            HitTarget::WarpDockGit(pane_id) => {
                self.focus_pane_optimistic(&pane_id);
                let branch = self
                    .view
                    .session(&pane_id)
                    .and_then(|s| s.git_branch.clone());
                let prompt = self.warp_prompts.get_mut(&pane_id);
                if prompt.is_empty() {
                    prompt.set_text("git status");
                } else if let Some(b) = branch {
                    if copy_to_clipboard(&b) {
                        self.show_toast(if rulo_core::is_es() {
                            format!("Rama copiada: {b}")
                        } else {
                            format!("Copied branch {b}")
                        });
                    }
                }
            }
            HitTarget::WarpDockHistoryBtn(pane_id) => {
                self.interaction.selection = None;
                self.active_preview = None;
                self.focus_pane_optimistic(&pane_id);
                self.warp_prompts.toggle_history_search(&pane_id);
            }
            HitTarget::WarpDockAcceptGhost(pane_id) => {
                self.focus_pane_optimistic(&pane_id);
                self.warp_prompts.accept_ghost(&pane_id);
            }
            HitTarget::WarpDockClear(pane_id) => {
                self.focus_pane_optimistic(&pane_id);
                self.warp_prompts.get_mut(&pane_id).clear();
            }
            HitTarget::WarpDockRun(pane_id) => {
                self.interaction.selection = None;
                self.active_preview = None;
                self.focus_pane_optimistic(&pane_id);
                if let Some(cmd) = self.warp_prompts.submit_current(&pane_id) {
                    let cwd_s = self
                        .view
                        .session(&pane_id)
                        .map(|s| s.cwd.display().to_string())
                        .unwrap_or_default();
                    self.warp_blocks.clear_selection();
                    self.warp_blocks.record_submission(&pane_id, &cmd, &cwd_s);
                    self.client
                        .send(ClientRequest::SubmitText { pane_id, text: cmd });
                }
            }
            HitTarget::WarpPaletteCard(_) => {}
            HitTarget::WarpPaletteItem(pane_id, idx) => {
                self.focus_pane_optimistic(&pane_id);
                self.warp_prompts.get_mut(&pane_id).accept_palette_item(idx);
            }
            HitTarget::BlockSelect(pane_id, block_id) => {
                self.focus_pane_optimistic(&pane_id);
                if self.warp_blocks.selected.as_ref() == Some(&(pane_id.clone(), block_id)) {
                    self.warp_blocks.selected = None;
                } else {
                    self.warp_blocks.selected = Some((pane_id, block_id));
                }
            }
            HitTarget::BlockCopyOutput(pane_id, block_id) => {
                self.focus_pane_optimistic(&pane_id);
                if let (Some(block), Some(snap)) = (
                    self.warp_blocks.find_block(&pane_id, block_id).cloned(),
                    self.view.visible_panes.get(&pane_id),
                ) {
                    let text = crate::warp_blocks::extract_block_output(snap, &block);
                    if !text.trim().is_empty() && copy_to_clipboard(&text) {
                        self.show_toast(rulo_core::tr(
                            "Copied block output",
                            "Salida del bloque copiada",
                        ));
                    }
                }
            }
            HitTarget::BlockEdit(pane_id, block_id) => {
                self.focus_pane_optimistic(&pane_id);
                if let Some(cmd) = self
                    .warp_blocks
                    .find_block(&pane_id, block_id)
                    .map(|b| b.command.clone())
                    .filter(|c| !c.is_empty())
                {
                    self.warp_prompts.get_mut(&pane_id).set_text(&cmd);
                    self.warp_blocks.selected = Some((pane_id, block_id));
                }
            }
            HitTarget::BlockRerun(pane_id, block_id) => {
                self.interaction.selection = None;
                self.active_preview = None;
                self.focus_pane_optimistic(&pane_id);
                if let Some(cmd) = self
                    .warp_blocks
                    .find_block(&pane_id, block_id)
                    .map(|b| b.command.clone())
                    .filter(|c| !c.is_empty())
                {
                    let cwd_s = self
                        .view
                        .session(&pane_id)
                        .map(|s| s.cwd.display().to_string())
                        .unwrap_or_default();
                    self.warp_prompts.history.push(&cmd);
                    self.warp_blocks.clear_selection();
                    self.warp_blocks.record_submission(&pane_id, &cmd, &cwd_s);
                    self.client
                        .send(ClientRequest::SubmitText { pane_id, text: cmd });
                }
            }
        }
        self.request_redraw();
    }

    pub(crate) fn on_cursor_moved(&mut self, position: winit::dpi::PhysicalPosition<f64>) {
        let scale = self
            .window
            .as_ref()
            .map(|w| w.scale_factor() as f32)
            .unwrap_or(1.0);
        let mx = position.x as f32 / scale;
        let my = position.y as f32 / scale;
        self.mouse_pos = (mx, my);

        if self.context_menu.is_some() {
            self.context_menu_hover();
            return;
        }
        if !self.interaction.is_dragging() {
            // The panes under the balloon must not follow the pointer.
            if self.over_balloon() {
                self.chrome.attention.touch();
                self.active_preview = None;
                self.interaction.last_hovered_target = Some(HitTarget::AnswerCard);
                self.request_redraw();
                return;
            }
            self.peek_question();
        }

        if let Some(mut drag) = self.interaction.dragging_tab.take() {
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
            self.interaction.dragging_tab = Some(drag);
            self.update_cursor_icon();
            self.request_redraw();
            return;
        }

        if let Some(mut sdrag) = self.interaction.dragging_session.take() {
            sdrag.current_y = my;
            if !sdrag.active && (my - sdrag.start_y).abs() > 6.0 {
                sdrag.active = true;
                self.active_preview = None;
            }
            if sdrag.active {
                let target =
                    session_drop_target(&self.session_row_rects, &sdrag.pane_id, &sdrag.group, my)
                        .map(|(id, dy)| (id.to_string(), dy));
                if let Some((target_id, dy)) = target {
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
                    sdrag.start_y += dy;
                }
            }
            self.interaction.dragging_session = Some(sdrag);
            self.update_cursor_icon();
            self.request_redraw();
            return;
        }

        if self.interaction.dragging_sidebar {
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

        if let Some(ref drag) = self.interaction.dragging_divider {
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

        if let Some((pid, btn)) = self.interaction.mouse_down_in_tui.clone() {
            if self.pane_mouse_drag(&pid) {
                if let Some((row, col)) = self.tui_cell_at_point(&pid, mx, my) {
                    let key = (pid.clone(), row, col);
                    if self.interaction.last_tui_motion_cell.as_ref() != Some(&key) {
                        self.interaction.last_tui_motion_cell = Some(key);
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

        if let Some(pid_clone) = self.interaction.selecting_warp_dock.clone() {
            if let (Some(layout), Some(renderer)) = (
                self.warp_dock_layouts
                    .iter()
                    .find(|l| l.pane_id == pid_clone)
                    .cloned(),
                self.renderer.as_ref(),
            ) {
                let cell_w = renderer.atlas.term_metrics.cell_w;
                let cell_h = renderer.atlas.term_metrics.cell_h;
                let vis_line = ((my - layout.text_origin_y) / cell_h).floor().max(0.0) as usize;
                let col = ((mx - layout.text_origin_x) / cell_w).round().max(0.0) as usize;
                self.warp_prompts
                    .get_mut(&pid_clone)
                    .set_cursor_from_visual_pos_ex(
                        layout.max_cols,
                        layout.scroll_line + vis_line,
                        col,
                        true,
                    );
                self.request_redraw();
            }
            return;
        }

        if self.interaction.selecting_pane {
            self.extend_selection_to_pointer();
        } else if self.config.focus_follows_mouse
            && !self.modal_open()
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
                if let Some((pid, _)) = self.pane_rects.iter().find(|(_, r)| r.contains(mx, my)) {
                    let pid_owned = pid.clone();
                    self.focus_pane_optimistic(&pid_owned);
                }
            }
        }

        if !self.interaction.selecting_pane && !self.modal_open() && !self.modifiers.shift_key() {
            if let Some((pid, _)) = self
                .pane_rects
                .iter()
                .find(|(_, r)| r.contains(mx, my))
                .cloned()
            {
                if self.pane_mouse_motion(&pid) {
                    if let Some((row, col)) = self.tui_cell_at_point(&pid, mx, my) {
                        let key = (pid.clone(), row, col);
                        if self.interaction.last_tui_motion_cell.as_ref() != Some(&key) {
                            self.interaction.last_tui_motion_cell = Some(key);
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
        let current_block = if self.config.input_mode == TerminalInputMode::Warp {
            match current_target.as_ref() {
                Some(HitTarget::Pane(pid)) => self
                    .cell_at_point(pid, mx, my)
                    .and_then(|(row, _)| self.warp_blocks.block_id_at_row(pid, row))
                    .map(|bid| (pid.clone(), bid)),
                Some(
                    HitTarget::BlockSelect(pid, bid)
                    | HitTarget::BlockCopyOutput(pid, bid)
                    | HitTarget::BlockEdit(pid, bid)
                    | HitTarget::BlockRerun(pid, bid),
                ) => Some((pid.clone(), *bid)),
                _ => None,
            }
        } else {
            None
        };
        let target_changed = current_target != self.interaction.last_hovered_target;
        let block_changed = current_block != self.interaction.last_hovered_block;
        let steady_hover = !target_changed
            && !block_changed
            && !preview_changed
            && !url_changed
            && !self.interaction.selecting_pane
            && !self.modal_open();
        self.interaction.last_hovered_target = current_target;
        self.interaction.last_hovered_block = current_block;

        if !steady_hover {
            self.request_redraw();
        }
    }

    pub(crate) fn on_mouse_wheel(&mut self, delta: MouseScrollDelta, phase: TouchPhase) {
        if self.context_menu.is_some() || self.over_balloon() {
            return;
        }
        if self.chrome.phone.is_some() {
            return;
        }
        if self.chrome.panel.is_some() {
            self.panel_wheel(delta);
            return;
        }
        if self.chrome.review.is_some() {
            self.review_wheel(delta);
            return;
        }
        if self.settings_open {
            if matches!(
                self.settings_tab,
                SettingsTab::Shortcuts
                    | SettingsTab::Appearance
                    | SettingsTab::Notifications
                    | SettingsTab::Panes
            ) {
                let dy = match delta {
                    MouseScrollDelta::LineDelta(_, y) => -y * 28.0,
                    MouseScrollDelta::PixelDelta(pos) => -(pos.y as f32),
                };
                let win_h = self
                    .window
                    .as_ref()
                    .map(|w| w.inner_size().height as f32 / w.scale_factor() as f32)
                    .unwrap_or(840.0);
                let max = crate::ui::settings_max_scroll(
                    self.settings_tab,
                    win_h,
                    self.notifier.auth_status(),
                );
                self.settings_scroll = (self.settings_scroll + dy).clamp(0.0, max);
                self.request_redraw();
            }
            return;
        }
        if matches!(
            phase,
            TouchPhase::Started | TouchPhase::Ended | TouchPhase::Cancelled
        ) {
            self.interaction.scroll_accum_y = 0.0;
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
        if let Some((ref pid, pop)) = self.warp_palette_rect {
            if pop.contains(mx, my) {
                let delta_lines: isize = match delta {
                    MouseScrollDelta::LineDelta(_, y) => (-y * 2.0).round() as isize,
                    MouseScrollDelta::PixelDelta(pos) => {
                        let logical = -pos.y / scale;
                        (logical / 24.0).round() as isize
                    }
                };
                if delta_lines != 0 {
                    if let Some(palette) = self.warp_prompts.get_mut(pid).palette.as_mut() {
                        if palette.scroll_by(delta_lines) {
                            self.request_redraw();
                        }
                    }
                }
                return;
            }
        }
        if let Some(ref mut preview) = self.active_preview {
            if let Some(pop) = preview.popover_rect {
                if pop.contains(mx, my) {
                    if let Some(ref data) = preview.data {
                        let max_scroll = data
                            .scrollable_len()
                            .saturating_sub(data.visible_capacity());
                        let delta_lines: isize = match delta {
                            MouseScrollDelta::LineDelta(_, y) => (-y * 3.0).round() as isize,
                            MouseScrollDelta::PixelDelta(pos) => {
                                let logical = -pos.y / scale;
                                (logical / 14.0).round() as isize
                            }
                        };
                        if delta_lines != 0 && max_scroll > 0 {
                            let next = (preview.scroll_offset as isize + delta_lines)
                                .clamp(0, max_scroll as isize)
                                as usize;
                            if next != preview.scroll_offset {
                                preview.scroll_offset = next;
                                self.request_redraw();
                            }
                        }
                    }
                    return;
                }
            }
        }
        if let Some(srect) = self.sidebar_list_rect {
            if srect.contains(mx, my) {
                let px_delta = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y as f64 * 40.0,
                    MouseScrollDelta::PixelDelta(pos) => pos.y / scale,
                };
                if px_delta.abs() > 0.01 {
                    let next = (self.chrome.sidebar_scroll - px_delta as f32)
                        .clamp(0.0, self.sidebar_max_scroll);
                    if next != self.chrome.sidebar_scroll {
                        self.chrome.sidebar_scroll = next;
                        self.request_redraw();
                    }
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

        if self.interaction.scroll_accum_pane.as_deref() != Some(pane_id.as_str()) {
            self.interaction.scroll_accum_pane = Some(pane_id.clone());
            self.interaction.scroll_accum_y = 0.0;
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
                    if (self.interaction.scroll_accum_y > 0.0 && logical_dy < 0.0)
                        || (self.interaction.scroll_accum_y < 0.0 && logical_dy > 0.0)
                    {
                        self.interaction.scroll_accum_y = 0.0;
                    }
                    self.interaction.scroll_accum_y += logical_dy;
                    let step_px = cell_h;
                    let emitted = (self.interaction.scroll_accum_y / step_px).trunc() as i32;
                    if emitted != 0 {
                        self.interaction.scroll_accum_y -= emitted as f64 * step_px;
                    }
                    emitted
                }
            }
        };

        if lines != 0 {
            self.active_preview = None;
            let (row, col) = self.tui_cell_at_point(&pane_id, mx, my).unwrap_or((0, 0));
            self.client.send(ClientRequest::ScrollLines {
                pane_id,
                delta: lines,
                col,
                row,
                mods: self.term_mods(),
            });
        }
    }
}
