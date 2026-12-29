//! Opening, reading and moving around the changes panel.

use crate::review::{ReviewLayout, ReviewState};
use crate::*;

const LINES_PER_NOTCH: f32 = 3.0;

impl RuloApp {
    /// Whether a panel covers the workspace, so nothing under it reacts.
    pub(crate) fn modal_open(&self) -> bool {
        self.settings_open
            || self.chrome.review.is_some()
            || self.chrome.phone.is_some()
            || self.chrome.panel.is_some()
    }

    /// Decides what a shortcut does while the panel is open: go somewhere else (which closes it),
    /// change how it looks, or nothing when it would act on a terminal the user cannot see.
    pub(crate) fn review_allows(&mut self, command: &Command) -> bool {
        match command {
            Command::ToggleReview
            | Command::ReviewSession(_)
            | Command::FontSizeIncrease
            | Command::FontSizeDecrease
            | Command::FontSizeReset
            | Command::ToggleFullscreen
            | Command::ReloadConfig => true,
            Command::ClosePane | Command::CloseTab => {
                self.chrome.review = None;
                false
            }
            Command::CopySelection
            | Command::PasteClipboard
            | Command::SelectAll
            | Command::ClearTerminal
            | Command::SendText(_) => false,
            _ => {
                self.chrome.review = None;
                true
            }
        }
    }

    /// Shows the changes of a session, or of the focused one. The same command closes the panel.
    pub(crate) fn toggle_review(&mut self, pane_id: Option<String>) {
        if self.chrome.review.take().is_some() && pane_id.is_none() {
            return;
        }
        let pane_id = pane_id.or_else(|| self.view.focused_pane_id().map(str::to_owned));
        let Some(s) = pane_id.and_then(|id| self.view.session(&id)) else {
            return;
        };
        self.settings_open = false;
        self.chrome.panel = None;
        self.chrome.search_focused = false;
        self.chrome.review = Some(ReviewState::new(
            s.pane_id.clone(),
            s.display_title().to_string(),
            s.cwd.clone(),
            s.agent,
            (s.git_added, s.git_deleted),
        ));
        self.load_review();
    }

    /// Shows what changed since a checkpoint, in place of the Supervisor.
    pub(crate) fn review_diff(&mut self, pane_id: &str, diff: &str) {
        let Some(s) = self.view.session(pane_id) else {
            return;
        };
        let title = if rulo_core::is_es() {
            format!("Desde un punto de control  ·  {}", s.display_title())
        } else {
            format!("Since a checkpoint  ·  {}", s.display_title())
        };
        let (cwd, counts) = (s.cwd.clone(), (s.git_added, s.git_deleted));
        let mut review = ReviewState::new(pane_id.to_owned(), title, cwd.clone(), s.agent, counts);
        review.fixed = true;
        review.show(Ok(rulo_core::review::Review::from_diff(cwd, diff)));
        self.chrome.panel = None;
        self.chrome.review = Some(review);
        self.request_redraw();
    }

    fn load_review(&mut self) {
        let Some(review) = self.chrome.review.as_mut().filter(|r| !r.fixed) else {
            return;
        };
        review.request += 1;
        let request = review.request;
        let (pane_id, cwd) = (review.pane_id.clone(), review.cwd.clone());
        let proxy = self.proxy.clone();
        let spawned = thread::Builder::new()
            .name("rulo-review".to_string())
            .spawn(move || {
                let result = rulo_core::review::Review::load(&cwd);
                let _ = proxy.send_event(AppEvent::ReviewLoaded {
                    pane_id,
                    request,
                    result,
                });
            });
        if let Err(err) = spawned {
            tracing::warn!("failed to spawn the changes reader: {err}");
        }
    }

    pub(crate) fn finish_review(
        &mut self,
        pane_id: &str,
        request: u64,
        result: Result<rulo_core::review::Review, String>,
    ) {
        if let Some(review) = self
            .chrome
            .review
            .as_mut()
            .filter(|r| r.pane_id == pane_id && r.request == request)
        {
            review.show(result);
            self.request_redraw();
        }
    }

    /// Follows the session while the panel is open: reads again when its changes do.
    pub(crate) fn sync_review(&mut self) {
        let Some(review) = &mut self.chrome.review else {
            return;
        };
        let Some(s) = self.view.session(&review.pane_id) else {
            self.chrome.review = None;
            return;
        };
        let counts = (s.git_added, s.git_deleted);
        if review.counts != counts {
            review.counts = counts;
            self.load_review();
        }
    }

    fn review_rows(&self) -> usize {
        let (Some(window), Some(renderer)) = (&self.window, &self.renderer) else {
            return 1;
        };
        let size = window.inner_size().to_logical::<f32>(window.scale_factor());
        ReviewLayout::new(
            size.width,
            size.height,
            crate::ui::review_line_height(&renderer.atlas),
        )
        .rows
    }

    /// Keys of the open panel. They never reach the terminal under it.
    pub(crate) fn review_key(&mut self, event: &winit::event::KeyEvent) {
        let rows = self.review_rows();
        let page = rows.saturating_sub(2).max(1) as isize;
        let Some(review) = &mut self.chrome.review else {
            return;
        };
        match &event.logical_key {
            Key::Named(NamedKey::Escape) => self.chrome.review = None,
            Key::Named(NamedKey::ArrowDown) => review.step_file(1),
            Key::Named(NamedKey::ArrowUp) => review.step_file(-1),
            Key::Named(NamedKey::PageDown | NamedKey::Space) => review.scroll_lines(page, rows),
            Key::Named(NamedKey::PageUp) => review.scroll_lines(-page, rows),
            Key::Named(NamedKey::Home) => review.scroll_lines(isize::MIN / 2, rows),
            Key::Named(NamedKey::End) => review.scroll_lines(isize::MAX / 2, rows),
            Key::Named(NamedKey::Enter) => self.mention_reviewed_file(),
            Key::Character(c) => match c.as_str() {
                "j" => review.scroll_lines(1, rows),
                "k" => review.scroll_lines(-1, rows),
                "r" => self.load_review(),
                _ => return,
            },
            _ => return,
        }
        self.request_redraw();
    }

    pub(crate) fn review_wheel(&mut self, delta: MouseScrollDelta) {
        let rows = self.review_rows();
        let (scale, line_h) = match (&self.window, &self.renderer) {
            (Some(w), Some(r)) => (
                w.scale_factor() as f32,
                crate::ui::review_line_height(&r.atlas),
            ),
            _ => return,
        };
        let (lines, columns) = match delta {
            MouseScrollDelta::LineDelta(x, y) => (-y * LINES_PER_NOTCH, -x * LINES_PER_NOTCH),
            MouseScrollDelta::PixelDelta(pos) => (
                -(pos.y as f32) / scale / line_h,
                -(pos.x as f32) / scale / (line_h * 0.5),
            ),
        };
        if let Some(review) = &mut self.chrome.review {
            review.wheel(lines, columns, rows);
            self.request_redraw();
        }
    }

    pub(crate) fn review_click(&mut self, target: &HitTarget) {
        match target {
            HitTarget::ReviewBackdrop | HitTarget::ReviewClose => self.chrome.review = None,
            HitTarget::ReviewFile(at) => {
                if let Some(review) = &mut self.chrome.review {
                    review.select(*at);
                }
            }
            HitTarget::ReviewRefresh => self.load_review(),
            HitTarget::ReviewMention => self.mention_reviewed_file(),
            _ => {}
        }
    }

    /// Writes the file's name in the agent's prompt, without sending it, and goes there.
    fn mention_reviewed_file(&mut self) {
        let Some(review) = &self.chrome.review else {
            return;
        };
        let pane_id = review.pane_id.clone();
        let Some(text) = review.mention() else {
            return;
        };
        let Some(s) = self
            .view
            .session(&pane_id)
            .filter(|s| s.agent.is_ai_agent())
        else {
            self.show_toast(rulo_core::tr(
                "There is no agent in this session",
                "No hay ningún agente en esta sesión",
            ));
            return;
        };
        // An open question would take the text as its answer.
        if s.status == AgentStatus::Blocked {
            self.show_toast(rulo_core::tr(
                "Answer the agent's question first",
                "Responde primero a la pregunta del agente",
            ));
            return;
        }
        self.chrome.review = None;
        self.client.send(ClientRequest::FocusPane {
            pane_id: pane_id.clone(),
        });
        self.client.send(ClientRequest::WriteBytes {
            pane_id,
            bytes: text.into_bytes(),
        });
    }
}
