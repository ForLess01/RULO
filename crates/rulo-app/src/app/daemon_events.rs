use crate::*;

/// How long an alert stays in the window when macOS does not show its banner.
const ALERT_TOAST: Duration = Duration::from_secs(5);
const TEST_NOTIFICATION_PANE_ID: &str = "__rulo_test__";

impl RuloApp {
    pub(crate) fn handle_daemon_message(
        &mut self,
        msg: DaemonMessage,
        event_loop: &ActiveEventLoop,
    ) {
        match msg {
            DaemonMessage::Report(report) => self.accept_report(report),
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
                        rulo_core::tr(
                            "Daemon outdated — restart RULO daemon to apply updates",
                            "Daemon desactualizado — reinicia el daemon de RULO para aplicar actualizaciones",
                        )
                        .to_string()
                    });
                    self.toast = Some((msg, Instant::now() + Duration::from_secs(15)));
                    self.request_redraw();
                }
                if !view.visible_panes.is_empty() {
                    self.interaction.last_hover_cell = None;
                    for (pid, new) in &view.visible_panes {
                        if let Some(selection) = &mut self.interaction.selection
                            && selection.pane_id == *pid
                            && let Some(old) = self.view.visible_panes.get(pid)
                            && !selection.follow(old, new)
                        {
                            self.interaction.selection = None;
                        }
                        let replaced = self.view.visible_panes.remove(pid).map(|old| old.cells);
                        self.pane_cell_cache.mark_pane_dirty(pid, replaced);
                    }
                }
                view.apply_delta_cache(&mut self.view.visible_panes);
                // Re-classify unreadable status strings (e.g. OpenCode's raw `⬝⬝⬝⬝⬝⬝⬝⬝` spinner
                // emitted by an older running daemon) directly from the live pane snapshot so
                // upgrading the GUI alone immediately surfaces real activity labels.
                for s in &mut view.sessions {
                    if s.has_unreadable_status_detail() {
                        if let Some(snap) = view.visible_panes.get(&s.pane_id) {
                            let screen = extract_plain_screen_from_snapshot(snap);
                            s.status_detail =
                                rulo_agents::extract_live_status_line(s.agent, s.status, &screen);
                        } else {
                            s.status_detail = s.display_status_detail().to_string();
                        }
                    }
                }
                for pid in ui::fill_agent_panes(&mut view, self.config.input_mode) {
                    self.pane_cell_cache.mark_pane_dirty(&pid, None);
                }
                let (_, waiting, _, _) = view.counts();
                if waiting != self.last_waiting_badge {
                    self.last_waiting_badge = waiting;
                    self.notifier.update_dock_badge(waiting);
                }
                let live_ids: HashSet<&str> =
                    view.sessions.iter().map(|s| s.pane_id.as_str()).collect();
                self.warp_prompts.retain_panes(&live_ids);
                self.warp_blocks.retain_panes(&live_ids);
                self.pane_cell_cache
                    .retain_panes(&live_ids, |id| view.visible_panes.contains_key(id));
                self.chrome.project_changed(&self.view, &view);
                if view.left_behind > self.view.left_behind && self.view.supervision > 0 {
                    let n = view.left_behind as usize;
                    let msg = if rulo_core::is_es() {
                        if n == 1 {
                            "1 proceso sigue activo tras su sesión. Ver Supervisor".to_string()
                        } else {
                            format!("{n} procesos siguen activos tras su sesión. Ver Supervisor")
                        }
                    } else {
                        let still = if n == 1 { "runs" } else { "run" };
                        let what = crate::panel::counted(n, "process");
                        format!("{what} still {still} after its session. See Supervisor")
                    };
                    self.show_toast(msg);
                }
                let before = std::mem::replace(&mut self.view, view);
                self.sync_attention();
                self.sync_review();
                self.sync_panel(&before);
                self.request_redraw();
            }
            DaemonMessage::Selection { text } => {
                if !text.trim().is_empty() && copy_to_clipboard(&text) {
                    self.show_toast(rulo_core::tr("Copied", "Copiado"));
                }
            }
            DaemonMessage::Notify(mut event) => {
                self.mark_alert(&event.pane_id);
                if self.should_notify(event.transition) {
                    self.enrich_notification_from_view(&mut event);
                    let custom_sound = self.config.sound_for_agent(event.agent.id()).to_string();
                    let focused_approval = self.config.notify_focused_approvals
                        && event.transition == NotificationTransition::Blocked
                        && event.plan.actions.iter().any(|a| a.menu.is_some());
                    if event.sound_only && !focused_approval {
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
                        // Without a banner the sound alone would not say what happened.
                        if self.notifier.auth_status().blocks_banners() {
                            self.toast = Some((event.title, Instant::now() + ALERT_TOAST));
                        }
                    }
                }
            }
            DaemonMessage::Dismiss(pane_id) => {
                self.notifier.dismiss_pane(&pane_id);
            }
            DaemonMessage::ShutdownEmpty => {
                event_loop.exit();
            }
            // Only mirrors are disconnected.
            DaemonMessage::Disconnected => {}
        }
    }

    pub(crate) fn handle_notify_callback(&mut self, event: NotifyCallbackEvent) {
        match event {
            NotifyCallbackEvent::FocusPane { pane_id } if pane_id == TEST_NOTIFICATION_PANE_ID => {
                self.notifier.dismiss_pane(&pane_id);
                activate_app();
                if let Some(ref w) = self.window {
                    w.focus_window();
                }
                self.show_toast(rulo_core::tr(
                    "Test notification clicked",
                    "Notificación de prueba pulsada",
                ));
            }
            NotifyCallbackEvent::ExecuteAction {
                pane_id, action, ..
            } if pane_id == TEST_NOTIFICATION_PANE_ID => {
                self.notifier.dismiss_pane(&pane_id);
                self.show_toast(if rulo_core::is_es() {
                    format!("Acción de prueba recibida: {}", action.label)
                } else {
                    format!("Test action received: {}", action.label)
                });
            }
            NotifyCallbackEvent::QuickReply { pane_id, text, .. }
                if pane_id == TEST_NOTIFICATION_PANE_ID =>
            {
                self.notifier.dismiss_pane(&pane_id);
                let preview: String = text.trim().chars().take(36).collect();
                self.show_toast(if rulo_core::is_es() {
                    format!("Respuesta de prueba recibida: {preview}")
                } else {
                    format!("Test reply received: {preview}")
                });
            }
            NotifyCallbackEvent::FocusPane { pane_id } => {
                self.chrome.review = None;
                self.chrome.panel = None;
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
                if is_blocked_plan
                    && !self
                        .view
                        .session(&pane_id)
                        .is_some_and(|s| !s.archived && s.status == AgentStatus::Blocked)
                {
                    return;
                }
                // The notice may be older than the end of the turn, when Escape means something else.
                if action.id == rulo_agents::detector::INTERRUPT_ACTION
                    && !self
                        .view
                        .session(&pane_id)
                        .is_some_and(|s| s.status == AgentStatus::Working)
                {
                    self.notifier.dismiss_pane(&pane_id);
                    self.show_toast(rulo_core::tr(
                        "The agent already stopped",
                        "El agente ya se detuvo",
                    ));
                    return;
                }
                match action.mode {
                    ActionMode::Keys => {
                        if let Some(hash) = action.menu {
                            self.client.send(ClientRequest::SendNamedKeys {
                                pane_id: pane_id.clone(),
                                keys: Vec::new(),
                                menu_choice: Some((action.id, hash)),
                            });
                        } else if is_blocked_plan {
                            // An older daemon or a redraw without a cursor cannot verify a choice.
                            self.client.send(ClientRequest::FocusPane {
                                pane_id: pane_id.clone(),
                            });
                            self.show_toast(rulo_core::tr(
                                "Review this choice in the terminal",
                                "Revisa esta opción en la terminal",
                            ));
                            activate_app();
                        } else {
                            self.client.send(ClientRequest::SendNamedKeys {
                                pane_id: pane_id.clone(),
                                keys: action.keys,
                                menu_choice: None,
                            });
                        }
                    }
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
                if is_blocked_plan
                    && !self
                        .view
                        .session(&pane_id)
                        .is_some_and(|s| !s.archived && s.status == AgentStatus::Blocked)
                {
                    return;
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
                        menu_choice: None,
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
            NotifyCallbackEvent::AuthStatusChanged(_) => {
                self.request_redraw();
            }
        }
    }

    /// Words the banner from the live session, so it reads the same whatever build the running
    /// daemon is.
    fn enrich_notification_from_view(&self, event: &mut AgentNotificationEvent) {
        if let Some(session) = self.view.session(&event.pane_id) {
            (event.title, event.subtitle) = compose_banner_localized(&BannerContext {
                transition: event.transition,
                agent: event.agent,
                project: &session.project,
                chat: &session.title,
                still_working: session.background_tasks > 0,
                needs_approval: event.plan.kind.needs_approval(),
                body: &event.body,
            });
        }
        localize_prompt_plan(&mut event.plan);
    }

    pub(crate) fn send_test_notification(&mut self) {
        self.notifier.refresh_authorization_status();
        match self.notifier.auth_status() {
            NotificationAuthStatus::Unbundled => {
                self.show_toast(rulo_core::tr(
                    "Sound only — launch dist/RULO.app for macOS banners",
                    "Solo sonido — abre dist/RULO.app para banners de macOS",
                ));
            }
            NotificationAuthStatus::Denied => {
                open_notification_settings();
                self.show_toast(rulo_core::tr(
                    "Enable RULO in System Settings → Notifications",
                    "Activa RULO en Ajustes del Sistema → Notificaciones",
                ));
            }
            NotificationAuthStatus::BannersDisabled => {
                open_notification_settings();
                self.show_toast(rulo_core::tr(
                    "Set RULO alert style to Banners in System Settings",
                    "Cambia el estilo de alerta de RULO a Tiras en Ajustes del Sistema",
                ));
            }
            NotificationAuthStatus::NotDetermined => {
                self.notifier.request_authorization();
            }
            NotificationAuthStatus::Unknown | NotificationAuthStatus::Authorized => {}
        }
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

        // Looks like a real approval, the banner with the most to show.
        let (title, _) = compose_banner_localized(&BannerContext {
            transition: NotificationTransition::Blocked,
            agent,
            project: &project,
            chat: "",
            still_working: false,
            needs_approval: true,
            body: "",
        });

        // Use a dedicated synthetic pane id so clicking test buttons or sending a test
        // quick-reply never injects keystrokes into a real terminal or blocked agent.
        let event = AgentNotificationEvent {
            pane_id: TEST_NOTIFICATION_PANE_ID.to_string(),
            agent,
            transition: NotificationTransition::Test,
            title,
            subtitle: rulo_core::tr("Test notification", "Notificación de prueba").to_string(),
            body: "cargo test --workspace".to_string(),
            plan: PromptPlan {
                kind: PromptPlanKind::TuiMenu,
                actions: vec![
                    NotificationAction {
                        id: "opt_1".to_string(),
                        menu: None,
                        label: rulo_core::tr("Yes", "Sí").to_string(),
                        mode: ActionMode::Keys,
                        keys: vec!["enter".to_string()],
                        text: String::new(),
                    },
                    NotificationAction {
                        id: "opt_2".to_string(),
                        menu: None,
                        label: rulo_core::tr("Yes + auto mode", "Sí + modo automático").to_string(),
                        mode: ActionMode::Keys,
                        keys: vec!["enter".to_string()],
                        text: String::new(),
                    },
                    NotificationAction {
                        id: "opt_3".to_string(),
                        menu: None,
                        label: rulo_core::tr("No", "No").to_string(),
                        mode: ActionMode::Keys,
                        keys: vec!["down".to_string(), "enter".to_string()],
                        text: String::new(),
                    },
                ],
                reply_placeholder: Some(
                    rulo_core::tr("Type a test reply...", "Escribe una respuesta de prueba…")
                        .to_string(),
                ),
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

fn compose_banner_localized(ctx: &BannerContext) -> (String, String) {
    if !rulo_core::is_es() {
        return compose_banner(ctx);
    }
    let agent = ctx.agent.display_name();
    let project = ctx.project.trim();
    let who = if matches!(project, "" | "~") {
        agent
    } else {
        project
    };
    let title = match ctx.transition {
        NotificationTransition::Complete
            if ctx.body.lines().last().is_some_and(|l| l.ends_with('?')) =>
        {
            format!("{who} tiene una pregunta")
        }
        NotificationTransition::Complete => format!("{who} terminó"),
        NotificationTransition::Blocked if ctx.needs_approval => {
            format!("{who} necesita tu aprobación")
        }
        NotificationTransition::Blocked => format!("{who} te está esperando"),
        NotificationTransition::Failed => format!("{who} falló"),
        NotificationTransition::RateLimited => format!("{who} alcanzó su límite de uso"),
        NotificationTransition::Stalled => format!("{who} no muestra progreso"),
        NotificationTransition::Test => "Notificación de prueba".to_string(),
    };
    let chat = ctx.chat.trim();
    let repeats = [who, agent, ctx.agent.id()]
        .iter()
        .any(|known| chat.eq_ignore_ascii_case(known));
    let subtitle = if ctx.still_working && ctx.transition == NotificationTransition::Complete {
        "El trabajo en segundo plano sigue en curso"
    } else if repeats {
        ""
    } else {
        chat
    };
    (title, subtitle.to_string())
}

fn localize_prompt_plan(plan: &mut PromptPlan) {
    if !rulo_core::is_es() {
        return;
    }
    for action in &mut plan.actions {
        action.label = match action.label.as_str() {
            "Keep Waiting" => "Seguir esperando".to_string(),
            "Interrupt" => "Interrumpir".to_string(),
            "Yes" => "Sí".to_string(),
            "No" => "No".to_string(),
            _ => continue,
        };
    }
    if let Some(placeholder) = &mut plan.reply_placeholder {
        match placeholder.as_str() {
            "Type your reply..." => *placeholder = "Escribe tu respuesta…".to_string(),
            "Type your next instruction..." => {
                *placeholder = "Escribe tu siguiente instrucción…".to_string()
            }
            _ => {}
        }
    }
}

fn extract_plain_screen_from_snapshot(snap: &rulo_core::CompactPaneSnapshot) -> String {
    const WIDE_SPACER_FLAG: u8 = 1 << 5;
    let mut out = String::with_capacity(snap.rows.saturating_mul(snap.cols + 1));
    for row in 0..snap.rows {
        let start = row * snap.cols;
        let end = (start + snap.cols).min(snap.cells.len());
        if start >= end {
            break;
        }
        let mut line = String::with_capacity(snap.cols);
        for cell in &snap.cells[start..end] {
            if (cell.3 & WIDE_SPACER_FLAG) != 0 {
                continue;
            }
            line.push(cell.0);
        }
        out.push_str(line.trim_end());
        out.push('\n');
    }
    out
}
