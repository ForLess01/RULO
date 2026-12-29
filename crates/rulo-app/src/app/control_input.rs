//! Keyboard access to the sidebar balloon, the hidden-tab counts and the quota rings. Visiting one only shows its
//! details; Enter does what a click does.

use crate::ui::{ChromeControl, HitTarget};
use crate::*;

#[derive(Debug, PartialEq, Eq)]
enum ControlKey {
    Step {
        forward: bool,
    },
    Activate,
    Leave,
    /// A modifier on its own: Shift comes before Shift+Tab.
    Wait,
    /// Anything else leaves the controls and goes where it was meant to.
    Pass,
}

fn control_key(key: &Key, shift: bool) -> ControlKey {
    let Key::Named(key) = key else {
        return ControlKey::Pass;
    };
    match key {
        NamedKey::Tab => ControlKey::Step { forward: !shift },
        NamedKey::ArrowRight | NamedKey::ArrowDown => ControlKey::Step { forward: true },
        NamedKey::ArrowLeft | NamedKey::ArrowUp => ControlKey::Step { forward: false },
        NamedKey::Enter | NamedKey::Space => ControlKey::Activate,
        NamedKey::Escape => ControlKey::Leave,
        NamedKey::Shift
        | NamedKey::Control
        | NamedKey::Alt
        | NamedKey::AltGraph
        | NamedKey::Super
        | NamedKey::Meta
        | NamedKey::CapsLock
        | NamedKey::Fn => ControlKey::Wait,
        _ => ControlKey::Pass,
    }
}

impl RuloApp {
    /// Puts the keyboard on the first control, or takes it off when it is already on one.
    pub(crate) fn focus_controls(&mut self) {
        if self.modal_open() {
            return;
        }
        if self.chrome.control_focus.is_some() {
            self.leave_controls();
            return;
        }
        self.chrome.search_focused = false;
        if self.focus_answers() {
            self.request_redraw();
            return;
        }
        self.chrome.step_control_focus(&self.controls, true);
        if self.chrome.control_focus.is_none() {
            self.show_toast(rulo_core::tr(
                "Nothing to answer, no hidden tabs and no quotas",
                "Nada que responder, sin pestañas ocultas ni cuotas",
            ));
        }
        self.request_redraw();
    }

    pub(crate) fn leave_controls(&mut self) {
        if self.chrome.control_focus.take().is_some() {
            self.request_redraw();
        }
    }

    /// Key event while the keyboard is on a control. Returns whether the control took it.
    pub(crate) fn control_key(&mut self, event: &winit::event::KeyEvent) -> bool {
        if event.state != ElementState::Pressed {
            return true;
        }
        if self.keybinds.match_event(event, self.modifiers).is_some() {
            return false;
        }
        match control_key(&event.logical_key, self.modifiers.shift_key()) {
            ControlKey::Step { forward } => {
                self.chrome.step_control_focus(&self.controls, forward);
                self.request_redraw();
            }
            // Holding Enter must not open a row of agents.
            ControlKey::Activate if !event.repeat => self.activate_control(),
            ControlKey::Activate | ControlKey::Wait => {}
            ControlKey::Leave => self.leave_controls(),
            ControlKey::Pass => {
                self.leave_controls();
                return false;
            }
        }
        true
    }

    fn activate_control(&mut self) {
        let target = self
            .controls
            .iter()
            .find(|(control, _)| Some(*control) == self.chrome.control_focus)
            .map(|(_, target)| target.clone());
        match target {
            // Stays on the count, so Enter keeps walking through the hidden tabs.
            Some(HitTarget::Tab(index)) => self.client.send(ClientRequest::SelectTab { index }),
            Some(target) if target.is_balloon() => self.balloon_action(&target),
            Some(target) => {
                if let Some(command) = Command::from_hit_target(&target, false) {
                    self.dispatch(command);
                }
            }
            None => self.leave_controls(),
        }
    }

    /// Leaves a control that is no longer on screen.
    pub(crate) fn drop_missing_control(&mut self) {
        let on_screen =
            |control: ChromeControl| self.controls.iter().any(|(other, _)| *other == control);
        if self
            .chrome
            .control_focus
            .is_some_and(|control| !on_screen(control))
        {
            self.leave_controls();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_enter_and_space_activate_a_control() {
        let named = |key, shift| control_key(&Key::Named(key), shift);
        assert_eq!(
            named(NamedKey::Tab, false),
            ControlKey::Step { forward: true }
        );
        assert_eq!(
            named(NamedKey::Tab, true),
            ControlKey::Step { forward: false }
        );
        assert_eq!(
            named(NamedKey::ArrowLeft, false),
            ControlKey::Step { forward: false }
        );
        assert_eq!(named(NamedKey::Enter, false), ControlKey::Activate);
        assert_eq!(named(NamedKey::Space, false), ControlKey::Activate);
        assert_eq!(named(NamedKey::Escape, false), ControlKey::Leave);
        assert_eq!(named(NamedKey::Shift, true), ControlKey::Wait);
        assert_eq!(named(NamedKey::Backspace, false), ControlKey::Pass);
        assert_eq!(
            control_key(&Key::Character("a".into()), false),
            ControlKey::Pass
        );
    }
}
