//! Alerts and the sidebar balloon: when they appear, and what its buttons do.

use crate::ui::{ChromeControl, HitTarget};
use crate::*;

impl RuloApp {
    fn anim_now(&self) -> f32 {
        self.anim_epoch.elapsed().as_secs_f32()
    }

    pub(crate) fn sync_attention(&mut self) {
        let secs = self.config.answer_balloons;
        let secs = secs.then_some(f32::from(self.config.answer_balloon_secs));
        let now = self.anim_now();
        let looking = self.window_focused && !self.settings_open;
        self.chrome.attention.sync(&self.view, looking, secs, now);
    }

    /// Marks the session an alert is about, whether or not a banner or sound goes with it.
    pub(crate) fn mark_alert(&mut self, pane_id: &str) {
        let seen = self.window_focused
            && !self.settings_open
            && self.view.focused_pane_id() == Some(pane_id);
        let now = self.anim_now();
        self.chrome.attention.alert(pane_id, now, seen);
        self.request_redraw();
    }

    pub(crate) fn replay_attention(&mut self) {
        let now = self.anim_now();
        self.chrome.attention.replay(&self.view, now);
        self.sync_attention();
    }

    fn target_under_pointer(&self) -> Option<&HitTarget> {
        let (mx, my) = self.mouse_pos;
        self.hit_regions
            .iter()
            .rev()
            .find(|hr| hr.rect.contains(mx, my))
            .map(|hr| &hr.target)
    }

    pub(crate) fn over_balloon(&self) -> bool {
        self.chrome.attention.balloon().is_some()
            && self
                .target_under_pointer()
                .is_some_and(HitTarget::is_balloon)
    }

    /// Runs the balloon's clock, which stops while the user is on it or on its session.
    pub(crate) fn tick_balloon(&mut self) {
        let Some(balloon) = self.chrome.attention.balloon() else {
            return;
        };
        let on_row = matches!(
            self.target_under_pointer(),
            Some(HitTarget::SessionRow(id)) if *id == balloon.pane
        );
        let held = (self.chrome.attention.touched() && (on_row || self.over_balloon()))
            || !self.window_focused
            || self.settings_open
            || self.context_menu.is_some()
            || matches!(self.chrome.control_focus, Some(ChromeControl::Answer(_)));
        let now = self.anim_now();
        if self.chrome.attention.tick(now, held) {
            self.sync_attention();
        }
    }

    /// Shows the question of the session row under the pointer.
    pub(crate) fn peek_question(&mut self) {
        let Some(HitTarget::SessionRow(pane)) = self.target_under_pointer() else {
            return;
        };
        let pane = pane.clone();
        let now = self.anim_now();
        if self.chrome.attention.peek(&self.view, &pane, now) {
            self.request_redraw();
        }
    }

    /// Puts the keyboard on the first answer, bringing the balloon back if it is gone.
    pub(crate) fn focus_answers(&mut self) -> bool {
        let now = self.anim_now();
        let found = self.chrome.attention.recall(&self.view, now);
        if found {
            self.chrome.control_focus = Some(ChromeControl::Answer(0));
        }
        found
    }

    pub(crate) fn close_balloon(&mut self) -> bool {
        let closed = self.chrome.attention.close_balloon();
        if closed {
            self.request_redraw();
        }
        closed
    }

    /// Click or Enter on a part of the balloon.
    pub(crate) fn balloon_action(&mut self, target: &HitTarget) {
        let now = self.anim_now();
        // A click meant for what was under the balloon does nothing at all.
        if !self.chrome.attention.armed(now) {
            return;
        }
        match target {
            HitTarget::AnswerOption { pane, menu, id } => {
                if !self.chrome.attention.can_answer(pane, *menu, now) {
                    return;
                }
                // The daemon checks the question again before it sends any key.
                self.client.send(ClientRequest::SendNamedKeys {
                    pane_id: pane.clone(),
                    keys: Vec::new(),
                    menu_choice: Some((id.clone(), *menu)),
                });
                self.notifier.dismiss_pane(pane);
                self.close_balloon();
                self.leave_controls();
                self.sync_attention();
            }
            HitTarget::AnswerOpenChat(pane) => {
                self.close_balloon();
                self.leave_controls();
                self.dispatch(Command::FocusSession(pane.clone()));
            }
            HitTarget::AnswerClose => {
                self.close_balloon();
                self.sync_attention();
            }
            _ => {}
        }
    }
}
