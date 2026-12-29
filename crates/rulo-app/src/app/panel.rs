//! Opening the Supervisor, asking the daemon for what it shows, and doing what its buttons say.

use crate::command::NEW_TAB;
use crate::panel::{self, Do, Kept, Page, Panel, PanelLayout, Queue, Told};
use crate::*;
use rulo_core::supervise::{Report, Supervise};

const PIXELS_PER_NOTCH: f32 = 48.0;

impl RuloApp {
    /// Shows the Supervisor about the focused session. The same command closes it.
    pub(crate) fn toggle_panel(&mut self) {
        if let Some(panel) = self.chrome.panel.take() {
            if panel.tour.is_some() {
                self.mark_tour_seen();
            }
            return;
        }
        let pane_id = self.view.focused_pane_id().unwrap_or_default().to_owned();
        self.open_panel(Page::Session, pane_id);
    }

    pub(crate) fn open_panel(&mut self, page: Page, pane_id: String) {
        if self.view.supervision == 0 {
            // It would hang up on a request it does not know.
            self.show_toast(rulo_core::tr(
                "Restart the RULO daemon to use the Supervisor",
                "Reinicia el daemon de RULO para usar el Supervisor",
            ));
            return;
        }
        self.settings_open = false;
        self.chrome.search_focused = false;
        self.chrome.review = None;
        self.chrome.phone = None;
        let mut panel = Panel::new(page, pane_id);
        if !self.config.supervisor_tour_seen {
            panel.start_tour();
        }
        self.chrome.panel = Some(panel);
        self.load_panel();
    }

    fn mark_tour_seen(&mut self) {
        if !self.config.supervisor_tour_seen {
            self.config.supervisor_tour_seen = true;
            self.apply_config_and_save();
        }
    }

    fn close_panel_tour(&mut self) {
        if let Some(panel) = &mut self.chrome.panel {
            panel.finish_tour();
        }
        self.mark_tour_seen();
        self.load_panel();
    }

    /// Asks for what the page shows and draws what is already known.
    pub(crate) fn load_panel(&mut self) {
        let Some(panel) = &self.chrome.panel else {
            return;
        };
        let ask = match panel.page {
            Page::Session => Supervise::Work {
                pane_id: panel.pane_id.clone(),
            },
            Page::Processes => Supervise::Processes,
            Page::Usage => Supervise::Usage,
            Page::Agents => Supervise::Agents,
            Page::Tasks => Supervise::Tasks,
            Page::Context => Supervise::Context {
                pane_id: panel.pane_id.clone(),
            },
            Page::Checks => Supervise::Checks {
                pane_id: panel.pane_id.clone(),
            },
            Page::Checkpoints => Supervise::Checkpoints {
                pane_id: panel.pane_id.clone(),
            },
            // The state of the workspace brings it.
            Page::Conflicts => {
                self.rebuild_panel();
                return;
            }
        };
        self.client.send(ClientRequest::Supervise(ask));
        self.rebuild_panel();
    }

    pub(crate) fn rebuild_panel(&mut self) {
        if let Some(panel) = &mut self.chrome.panel {
            panel.rebuild(&self.view, panel::now());
            self.request_redraw();
        }
    }

    /// Follows the workspace while the panel is open.
    pub(crate) fn sync_panel(&mut self, before: &rulo_core::WorkspaceView) {
        let Some(panel) = &self.chrome.panel else {
            return;
        };
        let work = |view: &rulo_core::WorkspaceView| {
            view.session(&panel.pane_id).and_then(|s| s.work.clone())
        };
        if matches!(panel.page, Page::Session | Page::Context | Page::Checks)
            && work(before) != work(&self.view)
            || panel.page == Page::Tasks && before.tasks_seen != self.view.tasks_seen
        {
            self.load_panel();
        } else {
            self.rebuild_panel();
        }
    }

    pub(crate) fn accept_report(&mut self, report: Report) {
        match report {
            Report::Work { pane_id, journal } => {
                if let Some(panel) = &mut self.chrome.panel {
                    panel.known.journal = Some((pane_id, journal));
                }
            }
            Report::Processes(found) => {
                if let Some(panel) = &mut self.chrome.panel {
                    panel.known.processes = Some(found);
                }
            }
            Report::Context {
                pane_id,
                context,
                handoff,
                reminder,
            } => {
                if let Some(panel) = &mut self.chrome.panel {
                    panel.known.context = Some(Told {
                        pane_id,
                        context,
                        handoff,
                        reminder,
                    });
                }
            }
            Report::Agents {
                agents,
                diagnostics,
            } => {
                if let Some(panel) = &mut self.chrome.panel {
                    panel.known.agents = Some((agents, diagnostics));
                }
            }
            Report::Tasks { tasks, models, .. } => {
                // The daemon reads the settings a moment after they change here.
                let alone = self.config.start_tasks;
                if let Some(panel) = &mut self.chrome.panel {
                    panel.known.tasks = Some(Queue {
                        tasks,
                        alone,
                        models,
                    });
                }
            }
            Report::Sample { text } => {
                let toast = rulo_core::tr(
                    "Copied the screen. Read it before you share it",
                    "Pantalla copiada. Revísala antes de compartirla",
                );
                self.dispatch(Command::CopyText { text, toast });
            }
            Report::Usage { agents } => {
                if let Some(panel) = &mut self.chrome.panel {
                    panel.known.usage = Some(agents);
                }
            }
            Report::Checkpoints {
                pane_id,
                list,
                problem,
            } => {
                if let Some(panel) = &mut self.chrome.panel {
                    panel.known.checkpoints = Some(Kept {
                        pane_id,
                        list,
                        problem,
                    });
                }
            }
            Report::Checks {
                pane_id,
                folder,
                verification,
            } => {
                if let Some(panel) = &mut self.chrome.panel {
                    panel.known.checks = Some((pane_id, folder, verification));
                }
            }
            Report::CheckpointFiles { id, files, .. } => {
                if let Some(panel) = &mut self.chrome.panel
                    && let Some((shown, known)) = &mut panel.known.files
                    && *shown == id
                {
                    *known = Some(files);
                }
            }
            Report::CheckpointDiff { pane_id, diff, .. } => self.review_diff(&pane_id, &diff),
            Report::Outcome { text, .. } => {
                self.show_toast(panel::translate_outcome(&text));
                self.load_panel();
                self.load_checkpoint_files();
            }
            Report::Unknown => {}
        }
        self.rebuild_panel();
    }

    /// Whether a shortcut still works with the panel open; anything else closes it first.
    pub(crate) fn panel_allows(&mut self, command: &Command) -> bool {
        match command {
            Command::ToggleSupervisor
            | Command::Supervise { .. }
            | Command::FontSizeIncrease
            | Command::FontSizeDecrease
            | Command::FontSizeReset
            | Command::ToggleFullscreen
            | Command::ReloadConfig => true,
            Command::ClosePane | Command::CloseTab => {
                self.chrome.panel = None;
                false
            }
            Command::PasteClipboard => {
                if let Some(ClipboardPayload::Text(text)) = read_clipboard_payload() {
                    self.panel_write(&text);
                }
                false
            }
            Command::CopySelection
            | Command::SelectAll
            | Command::ClearTerminal
            | Command::SendText(_) => false,
            _ => {
                self.chrome.panel = None;
                true
            }
        }
    }

    /// Asks which files changed since the checkpoint that is open.
    fn load_checkpoint_files(&mut self) {
        if let Some(panel) = &self.chrome.panel
            && let Some((id, _)) = panel.known.files
        {
            let pane_id = panel.pane_id.clone();
            let ask = Supervise::CheckpointFiles { pane_id, id };
            self.client.send(ClientRequest::Supervise(ask));
        }
    }

    fn act(&mut self, act: Do) {
        let Some(panel) = &mut self.chrome.panel else {
            return;
        };
        let pane_id = panel.pane_id.clone();
        let ask = match act {
            Do::Run(command) => {
                self.chrome.panel = None;
                self.dispatch(command);
                return;
            }
            Do::ShowFiles(id) => {
                let open = panel
                    .known
                    .files
                    .as_ref()
                    .is_some_and(|(shown, _)| *shown == id);
                panel.known.files = (!open).then_some((id, None));
                self.load_checkpoint_files();
                self.rebuild_panel();
                return;
            }
            Do::DismissConflict(id) => Supervise::DismissConflict { id },
            Do::CloseProcess { pid, started } => {
                self.show_toast(rulo_core::tr(
                    "Ending the process…",
                    "Terminando el proceso…",
                ));
                Supervise::CloseProcess { pid, started }
            }
            Do::ShowPoint(id) => {
                let shown = panel.known.shown_point == Some(id);
                panel.known.shown_point = (!shown).then_some(id);
                self.rebuild_panel();
                return;
            }
            Do::KeepPoint { id, keep } => Supervise::KeepPoint { pane_id, id, keep },
            Do::AddPoint(text) => Supervise::AddPoint { pane_id, text },
            Do::CopyContext => {
                let text = panel.known.context.as_ref().map(|t| t.handoff.clone());
                if let Some(text) = text {
                    let toast = rulo_core::tr("Copied the context", "Contexto copiado");
                    self.dispatch(Command::CopyText { text, toast });
                }
                return;
            }
            Do::QueueContext => {
                let Some(told) = &panel.known.context else {
                    return;
                };
                let objective = told.context.points.iter().find(|p| !p.left_out);
                let title = objective.map(|p| {
                    if rulo_core::is_es() {
                        format!("Continuar: {}", p.text)
                    } else {
                        format!("Go on: {}", p.text)
                    }
                });
                let text = told.handoff.clone();
                let agent = self.view.session(&pane_id).map(|s| s.agent);
                panel.open_page(Page::Tasks);
                Supervise::AddTask {
                    pane_id,
                    title: title.unwrap_or_default(),
                    text,
                    agent,
                }
            }
            Do::AddTask(text) => Supervise::AddTask {
                pane_id,
                title: String::new(),
                text,
                agent: None,
            },
            Do::ShowTask(id) => {
                let shown = panel.known.shown_task == Some(id);
                panel.known.shown_task = (!shown).then_some(id);
                self.rebuild_panel();
                return;
            }
            Do::EditTask { id, change } => Supervise::EditTask { id, change },
            Do::StartTask(id) => {
                let (cols, rows) = NEW_TAB;
                Supervise::StartTask { id, cols, rows }
            }
            Do::StartAlone(on) => {
                if let Some(queue) = &mut panel.known.tasks {
                    queue.alone = on;
                }
                self.config.start_tasks = on;
                self.apply_config_and_save();
                self.rebuild_panel();
                return;
            }
            Do::CopyDiagnostics => {
                let text = panel.known.agents.as_ref().map(|(_, text)| text.clone());
                if let Some(text) = text {
                    let toast = rulo_core::tr("Copied the diagnostics", "Diagnóstico copiado");
                    self.dispatch(Command::CopyText { text, toast });
                }
                return;
            }
            Do::CopyScreen => Supervise::Sample { pane_id },
            Do::Remind => {
                let text = panel.known.context.as_ref().map(|t| t.reminder.clone());
                let session = self.view.session(&pane_id);
                if session.is_some_and(|s| s.status == AgentStatus::Blocked) {
                    // It would answer the question instead.
                    self.show_toast(rulo_core::tr(
                        "Answer its question first",
                        "Responde primero a su pregunta",
                    ));
                } else if let Some(text) = text {
                    self.chrome.panel = None;
                    self.dispatch(Command::FocusSession(pane_id.clone()));
                    self.client.send(ClientRequest::PasteText { pane_id, text });
                    self.show_toast(rulo_core::tr(
                        "Press Enter to send it",
                        "Pulsa Enter para enviarlo",
                    ));
                }
                return;
            }
            Do::HandOff(to) => {
                let Some(text) = panel.known.context.as_ref().map(|t| t.handoff.clone()) else {
                    return;
                };
                self.chrome.panel = None;
                let (cols, rows) = NEW_TAB;
                Supervise::HandOff {
                    pane_id,
                    to,
                    cols,
                    rows,
                    text,
                }
            }
            Do::RunChecks(command) => Supervise::RunChecks { pane_id, command },
            Do::StopChecks => Supervise::StopChecks { pane_id },
            Do::ChooseChecks(commands) => Supervise::ChooseChecks { pane_id, commands },
            Do::TakeCheckpoint => Supervise::TakeCheckpoint { pane_id },
            Do::CompareCheckpoint(id) => Supervise::CheckpointDiff { pane_id, id },
            Do::BranchFrom(id) => Supervise::BranchFromCheckpoint { pane_id, id },
            Do::Restore { id, path } => {
                let paths = path.into_iter().collect();
                Supervise::RestoreCheckpoint { pane_id, id, paths }
            }
        };
        self.client.send(ClientRequest::Supervise(ask));
    }

    fn press_panel(&mut self, at: (usize, usize)) {
        if let Some(act) = self.chrome.panel.as_mut().and_then(|p| p.press(at)) {
            self.act(act);
        }
        self.request_redraw();
    }

    pub(crate) fn panel_click(&mut self, target: &HitTarget) {
        match target {
            HitTarget::PanelClose => {
                if self.chrome.panel.as_ref().is_some_and(|p| p.tour.is_some()) {
                    self.mark_tour_seen();
                }
                self.chrome.panel = None;
            }
            HitTarget::PanelTourOpen => {
                let open = self.chrome.panel.as_ref().is_some_and(|p| p.tour.is_some());
                if open {
                    self.close_panel_tour();
                } else {
                    if let Some(panel) = &mut self.chrome.panel {
                        panel.start_tour();
                    }
                    self.load_panel();
                }
            }
            HitTarget::PanelTourNext => {
                let still_open = self.chrome.panel.as_mut().is_some_and(|p| p.advance_tour());
                if !still_open {
                    self.mark_tour_seen();
                }
                self.load_panel();
            }
            HitTarget::PanelTourBack => {
                if let Some(panel) = &mut self.chrome.panel {
                    panel.retreat_tour();
                }
                self.load_panel();
            }
            HitTarget::PanelTourStep(idx) => {
                if let Some(panel) = &mut self.chrome.panel {
                    panel.set_tour_step(*idx);
                }
                self.load_panel();
            }
            HitTarget::PanelTourClose | HitTarget::PanelTourBackdrop => self.close_panel_tour(),
            HitTarget::PanelTourCard => {}
            HitTarget::PanelPage(page) => {
                if let Some(panel) = &mut self.chrome.panel {
                    panel.open_page(*page);
                }
                self.load_panel();
            }
            HitTarget::PanelSession(at) => {
                let pane_id = self.view.sessions.get(*at).map(|s| s.pane_id.clone());
                if let (Some(panel), Some(pane_id)) = (&mut self.chrome.panel, pane_id) {
                    let nav_scroll = panel.nav_scroll;
                    panel.open_page(panel.page);
                    panel.nav_scroll = nav_scroll;
                    panel.pane_id = pane_id;
                    panel.known.files = None;
                }
                self.load_panel();
            }
            HitTarget::PanelButton(row, at) => self.press_panel((*row, *at)),
            HitTarget::PanelField => {
                if let Some(panel) = &mut self.chrome.panel {
                    panel.typing = true;
                    panel.focus = None;
                }
                self.rebuild_panel();
            }
            _ => {}
        }
    }

    pub(crate) fn panel_key(&mut self, event: &winit::event::KeyEvent) {
        let tour_open = self.chrome.panel.as_ref().is_some_and(|p| p.tour.is_some());
        if tour_open {
            match &event.logical_key {
                Key::Named(NamedKey::Escape) => self.close_panel_tour(),
                Key::Named(NamedKey::Enter) if !event.repeat => {
                    let still_open = self.chrome.panel.as_mut().is_some_and(|p| p.advance_tour());
                    if !still_open {
                        self.mark_tour_seen();
                    }
                    self.load_panel();
                }
                Key::Named(NamedKey::ArrowRight | NamedKey::Tab | NamedKey::Space) => {
                    let still_open = self.chrome.panel.as_mut().is_some_and(|p| p.advance_tour());
                    if !still_open {
                        self.mark_tour_seen();
                    }
                    self.load_panel();
                }
                Key::Named(NamedKey::ArrowLeft | NamedKey::Backspace) => {
                    if let Some(panel) = &mut self.chrome.panel {
                        panel.retreat_tour();
                    }
                    self.load_panel();
                }
                _ => return,
            }
            self.request_redraw();
            return;
        }
        let Some(panel) = &mut self.chrome.panel else {
            return;
        };
        if panel.typing {
            match &event.logical_key {
                Key::Named(NamedKey::Escape) => panel.typing = false,
                Key::Named(NamedKey::Enter) => {
                    if let Some(act) = panel.submit() {
                        self.act(act);
                    }
                }
                Key::Named(NamedKey::Backspace) => {
                    panel.draft.pop();
                }
                _ if self.modifiers.super_key() || self.modifiers.control_key() => return,
                _ => panel.write(event.text.as_deref().unwrap_or("")),
            }
            self.rebuild_panel();
            return;
        }
        match &event.logical_key {
            Key::Character(c) if c.as_str() == "/" && panel.has_field() => {
                panel.typing = true;
                panel.focus = None;
                self.rebuild_panel();
            }
            Key::Character(c) if c.as_str() == "?" => {
                panel.start_tour();
                self.load_panel();
            }
            Key::Named(NamedKey::Escape) => self.chrome.panel = None,
            Key::Named(NamedKey::ArrowRight | NamedKey::Tab) => {
                panel.turn(1);
                self.load_panel();
            }
            Key::Named(NamedKey::ArrowLeft) => {
                panel.turn(-1);
                self.load_panel();
            }
            Key::Named(key @ (NamedKey::ArrowDown | NamedKey::ArrowUp)) => {
                let delta = if *key == NamedKey::ArrowDown { 1 } else { -1 };
                if panel.step(delta) {
                    self.scroll_panel(0.0, true);
                } else {
                    self.scroll_panel(PIXELS_PER_NOTCH * delta as f32, false);
                }
            }
            Key::Named(NamedKey::Enter) if !event.repeat => {
                if let Some(at) = panel.focus {
                    self.press_panel(at);
                }
            }
            Key::Named(NamedKey::PageDown | NamedKey::Space) => self.scroll_panel(300.0, false),
            Key::Named(NamedKey::PageUp) => self.scroll_panel(-300.0, false),
            Key::Named(NamedKey::Home) => self.scroll_panel(f32::MIN, false),
            Key::Named(NamedKey::End) => self.scroll_panel(f32::MAX, false),
            Key::Character(c) if c.as_str() == "r" => self.load_panel(),
            _ => return,
        }
        self.request_redraw();
    }

    pub(crate) fn dismiss_briefing(&mut self, pane_id: String) {
        // At once, without waiting for the daemon.
        let session = self.view.sessions.iter_mut().find(|s| s.pane_id == pane_id);
        if let Some(work) = session.and_then(|s| s.work.as_mut()) {
            work.away = None;
        }
        let ask = Supervise::DismissBriefing { pane_id };
        self.client.send(ClientRequest::Supervise(ask));
        self.request_redraw();
    }

    /// Text from the clipboard or an input method, for the field.
    pub(crate) fn panel_write(&mut self, text: &str) {
        if let Some(panel) = self.chrome.panel.as_mut().filter(|p| p.typing) {
            panel.write(text);
            self.rebuild_panel();
        }
    }

    pub(crate) fn panel_wheel(&mut self, delta: MouseScrollDelta) {
        if self.chrome.panel.as_ref().is_some_and(|p| p.tour.is_some()) {
            return;
        }
        let scale = self.window.as_ref().map_or(1.0, |w| w.scale_factor());
        let by = match delta {
            MouseScrollDelta::LineDelta(_, y) => -y * PIXELS_PER_NOTCH,
            MouseScrollDelta::PixelDelta(pos) => -(pos.y / scale) as f32,
        };
        if let (Some(window), Some(panel)) = (&self.window, &mut self.chrome.panel) {
            let size = window.inner_size().to_logical::<f32>(scale);
            let nav = PanelLayout::new(size.width, size.height).nav;
            if nav.contains(self.mouse_pos.0, self.mouse_pos.1) {
                let max = crate::ui::nav_extent(panel, &self.view, nav);
                if max > 0.0 {
                    panel.nav_scroll = (panel.nav_scroll.min(max) + by).clamp(0.0, max);
                    self.request_redraw();
                    return;
                }
            }
        }
        self.scroll_panel(by, false);
    }

    /// Scrolls by `by`, or as little as shows the button under the keyboard.
    fn scroll_panel(&mut self, by: f32, to_focus: bool) {
        let (Some(window), Some(renderer)) = (&self.window, &mut self.renderer) else {
            return;
        };
        let Some(panel) = &mut self.chrome.panel else {
            return;
        };
        let size = window.inner_size().to_logical::<f32>(window.scale_factor());
        let body = PanelLayout::new(size.width, size.height).body;
        let (max, focus) = crate::ui::panel_extent(&mut renderer.atlas, panel, body);
        let mut scroll = panel.scroll.min(max) + by;
        if let Some((top, h)) = focus.filter(|_| to_focus) {
            scroll = scroll.min(top - 8.0).max(top + h + 8.0 - body.h);
        }
        panel.scroll = scroll.clamp(0.0, max);
        self.request_redraw();
    }
}
