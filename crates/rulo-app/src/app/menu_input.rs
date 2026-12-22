//! Opens the right-click menu and routes input to it while it is on screen.

use crate::context_menu::{ContextEntry, ContextMenu};
use crate::ui::HitTarget;
use crate::*;

impl RuloApp {
    /// Opens a menu at the pointer. `pane` is the pane its commands act on, if any.
    pub(crate) fn show_context_menu(&mut self, entries: Vec<ContextEntry>, pane: Option<String>) {
        self.active_preview = None;
        self.remote_ui.global_open = false;
        self.context_menu = Some(ContextMenu::new(
            entries,
            self.mouse_pos,
            pane,
            &self.keybinds,
            Instant::now(),
        ));
        self.update_cursor_icon();
        self.request_redraw();
    }

    pub(crate) fn close_context_menu(&mut self) {
        if self.context_menu.take().is_some() {
            // Whatever lies under the menu is clickable again before the next frame.
            self.hit_regions.retain(|h| {
                !matches!(
                    h.target,
                    HitTarget::ContextMenuBackdrop
                        | HitTarget::ContextMenuCard
                        | HitTarget::ContextMenuItem(_)
                )
            });
            self.update_cursor_icon();
            self.request_redraw();
        }
    }

    /// Whether the pointer is over the open menu.
    pub(crate) fn over_context_menu(&self) -> bool {
        let (mx, my) = self.mouse_pos;
        self.hit_regions
            .iter()
            .any(|h| h.target == HitTarget::ContextMenuCard && h.rect.contains(mx, my))
    }

    /// Press while the menu is open: runs an item, or closes the menu outside of it.
    pub(crate) fn context_menu_press(&mut self) {
        let (mx, my) = self.mouse_pos;
        let target = self
            .hit_regions
            .iter()
            .rev()
            .find(|h| h.rect.contains(mx, my))
            .map(|h| h.target.clone());
        match target {
            Some(HitTarget::ContextMenuItem(idx)) => self.run_context_item(idx),
            Some(HitTarget::ContextMenuCard) => {}
            _ => self.close_context_menu(),
        }
    }

    /// Right release while the menu is open. Returns whether the menu took it.
    pub(crate) fn context_menu_release(&mut self) -> bool {
        let Some(menu) = &self.context_menu else {
            return false;
        };
        if let Some(idx) = menu.highlighted
            && menu.release_selects(self.mouse_pos, Instant::now())
        {
            self.run_context_item(idx);
        }
        true
    }

    pub(crate) fn context_menu_hover(&mut self) {
        let (mx, my) = self.mouse_pos;
        let idx = self
            .hit_regions
            .iter()
            .rev()
            .find(|h| h.rect.contains(mx, my))
            .and_then(|h| match h.target {
                HitTarget::ContextMenuItem(idx) => Some(idx),
                _ => None,
            });
        if self.context_menu.as_mut().is_some_and(|m| m.hover(idx)) {
            self.request_redraw();
        }
    }

    /// Key event while the menu is open. Returns whether the menu took it: a bound shortcut
    /// closes the menu and still runs, anything else must not reach the terminal.
    pub(crate) fn context_menu_key(&mut self, event: &winit::event::KeyEvent) -> bool {
        if event.state != ElementState::Pressed {
            return true;
        }
        let Some(menu) = &mut self.context_menu else {
            return false;
        };
        match &event.logical_key {
            Key::Named(NamedKey::ArrowDown) => menu.step(true),
            Key::Named(NamedKey::ArrowUp) => menu.step(false),
            Key::Named(NamedKey::Enter | NamedKey::Space) => {
                if let Some(idx) = menu.highlighted {
                    self.run_context_item(idx);
                }
                return true;
            }
            Key::Named(NamedKey::Escape) => {
                self.close_context_menu();
                return true;
            }
            _ => {
                if self.keybinds.match_event(event, self.modifiers).is_some() {
                    self.close_context_menu();
                    return false;
                }
                return true;
            }
        }
        self.request_redraw();
        true
    }

    /// Gives `agent` a finish sound and plays it.
    pub(crate) fn set_agent_sound(&mut self, agent: AgentKind, preset: &str) {
        self.config.set_sound_for_agent(agent.id(), preset);
        self.apply_config_and_save();
        self.play_finish_sound(agent);
    }

    /// Plays the sound `agent` finishes with, once.
    pub(crate) fn play_finish_sound(&self, agent: AgentKind) {
        if self.config.sound_enabled {
            play_sound_configured(
                agent,
                NotificationTransition::Complete,
                self.config.sound_volume,
                1,
                Some(self.config.sound_for_agent(agent.id())),
            );
        }
    }

    fn run_context_item(&mut self, idx: usize) {
        let Some(menu) = &self.context_menu else {
            return;
        };
        let Some(command) = menu.command(idx).cloned() else {
            return;
        };
        if let Command::SetAgentSound { agent, preset } = command {
            // Stays open, so several sounds can be tried in a row.
            self.set_agent_sound(agent, preset);
            if let Some(menu) = &mut self.context_menu {
                menu.entries = crate::context_menu::sound_menu_entries(agent, preset);
            }
            return;
        }
        let pane = menu.pane.clone();
        self.close_context_menu();
        if let Some(pane) = pane {
            // Pane commands act on the focused pane, which may have changed (or closed) since.
            self.focus_pane_optimistic(&pane);
            if self.view.focused_pane_id() != Some(pane.as_str()) {
                return;
            }
        }
        self.dispatch(command);
    }
}
