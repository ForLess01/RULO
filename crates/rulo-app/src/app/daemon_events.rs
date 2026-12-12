use crate::*;

impl RuloApp {
    pub(crate) fn handle_daemon_message(&mut self, msg: DaemonMessage, event_loop: &ActiveEventLoop) {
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
                    self.interaction.last_hover_cell = None;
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

    pub(crate) fn handle_notify_callback(&mut self, event: NotifyCallbackEvent) {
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

    pub(crate) fn send_test_notification(&mut self) {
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
}
