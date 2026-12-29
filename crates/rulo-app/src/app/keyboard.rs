use crate::*;

impl RuloApp {
    pub(crate) fn on_keyboard_input(&mut self, event: winit::event::KeyEvent) {
        if self.context_menu.is_some() && self.context_menu_key(&event) {
            return;
        }
        if self.chrome.control_focus.is_some() && self.control_key(&event) {
            return;
        }
        if event.state == ElementState::Pressed
            && matches!(event.logical_key, Key::Named(NamedKey::Escape))
            && !self.modal_open()
            && self.over_balloon()
            && self.close_balloon()
        {
            return;
        }
        let term_mode = self.focused_pane_term_mode();
        if event.state != ElementState::Pressed {
            // Forward key release events only when Kitty REPORT_EVENT_TYPES is enabled
            if !self.modal_open()
                && !self.chrome.search_focused
                && term_mode.contains(alacritty_terminal::term::TermMode::REPORT_EVENT_TYPES)
            {
                if let Some(bytes) =
                    encode_key_for_pty(&event, self.modifiers, term_mode, self.alt_as_meta())
                {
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
                    let trigger_display = crate::input::format_trigger_display(&trigger);
                    self.show_toast(if rulo_core::is_es() {
                        format!("Atajo actualizado: {trigger_display}")
                    } else {
                        format!("Shortcut updated: {trigger_display}")
                    });
                }
                return;
            }
        }
        if let Some(shortcut) = self.keybinds.match_event(&event, self.modifiers) {
            if !event.repeat || shortcut_allows_repeat(&shortcut) {
                self.dispatch(shortcut);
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

        if self.chrome.phone.is_some() {
            if matches!(event.logical_key, Key::Named(NamedKey::Escape)) {
                self.chrome.phone = None;
                self.request_redraw();
            }
            return;
        }

        if self.chrome.panel.is_some() {
            self.panel_key(&event);
            return;
        }

        if self.chrome.review.is_some() {
            self.review_key(&event);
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
                            if let Some(cut) = self.warp_prompts.get_mut(&pid).cut_selection() {
                                if copy_to_clipboard(&cut) {
                                    self.show_toast(rulo_core::tr("Cut", "Cortado"));
                                }
                                self.request_redraw();
                            }
                            return;
                        }
                        // Cmd+Shift+C copies the currently selected Warp execution block's output.
                        if self.modifiers.shift_key()
                            && s.eq_ignore_ascii_case("c")
                            && let Some((sel_pid, bid)) = self.warp_blocks.selected.clone()
                            && sel_pid == pid
                            && let (Some(block), Some(snap)) = (
                                self.warp_blocks.find_block(&pid, bid).cloned(),
                                self.view.visible_panes.get(&pid),
                            )
                        {
                            let out = crate::warp_blocks::extract_block_output(snap, &block);
                            if !out.trim().is_empty() && copy_to_clipboard(&out) {
                                self.show_toast(rulo_core::tr(
                                    "Copied block output",
                                    "Salida del bloque copiada",
                                ));
                            }
                            return;
                        }
                    }

                    // Cmd+Up / Cmd+Down navigates Warp execution blocks above the composer.
                    let palette_open = self
                        .warp_prompts
                        .get(&pid)
                        .is_some_and(|p| p.has_open_palette());
                    if !palette_open && !self.modifiers.shift_key() {
                        match &event.logical_key {
                            Key::Named(NamedKey::ArrowUp) => {
                                if self.warp_blocks.select_prev_block(&pid) {
                                    self.request_redraw();
                                    return;
                                }
                            }
                            Key::Named(NamedKey::ArrowDown) => {
                                if self.warp_blocks.select_next_block(&pid) {
                                    self.request_redraw();
                                    return;
                                }
                            }
                            _ => {}
                        }
                    }
                }

                // Escape clears an active block selection when no draft/palette is open.
                if matches!(event.logical_key, Key::Named(NamedKey::Escape))
                    && self
                        .warp_prompts
                        .get(&pid)
                        .map(|p| p.is_empty() && !p.has_open_palette())
                        .unwrap_or(true)
                    && self.warp_blocks.clear_selection()
                {
                    self.request_redraw();
                    return;
                }

                let cwd = self
                    .view
                    .session(&pid)
                    .map(|s| s.cwd.clone())
                    .unwrap_or_else(initial_working_dir);
                let action = self
                    .warp_prompts
                    .handle_key(&pid, &event, self.modifiers, &cwd);
                match action {
                    WarpKeyAction::Handled => {
                        self.interaction.selection = None;
                        self.active_preview = None;
                        self.request_redraw();
                        return;
                    }
                    WarpKeyAction::Submit(cmd) => {
                        self.interaction.selection = None;
                        self.active_preview = None;
                        self.warp_blocks.clear_selection();
                        if cmd.is_empty() {
                            self.client.send(ClientRequest::WriteBytes {
                                pane_id: pid,
                                bytes: b"\r".to_vec(),
                            });
                        } else {
                            let cwd_s = cwd.display().to_string();
                            self.warp_blocks.record_submission(&pid, &cmd, &cwd_s);
                            self.client.send(ClientRequest::SubmitText {
                                pane_id: pid,
                                text: cmd,
                            });
                        }
                        self.request_redraw();
                        return;
                    }
                    WarpKeyAction::PassThroughBytes(bytes) => {
                        self.interaction.selection = None;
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

        if let Some(bytes) =
            encode_key_for_pty(&event, self.modifiers, term_mode, self.alt_as_meta())
        {
            self.interaction.selection = None;
            self.active_preview = None;
            if let Some(pid) = self.view.focused_pane_id().map(str::to_string) {
                self.client.send(ClientRequest::WriteBytes {
                    pane_id: pid,
                    bytes,
                });
            }
        }
    }
}
