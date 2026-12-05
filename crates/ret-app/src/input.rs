use ret_core::NavDirection;
use std::collections::HashMap;
use winit::event::KeyEvent;
use winit::keyboard::{Key, KeyCode, ModifiersState, NamedKey, PhysicalKey};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppShortcut {
    // Tabs & Sessions
    NewSession,
    ClosePane,
    CloseTab,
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
    FontSizeIncrease,
    FontSizeDecrease,
    FontSizeReset,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct KeyTrigger {
    super_key: bool,
    ctrl: bool,
    alt: bool,
    shift: bool,
    key: TriggerKey,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum TriggerKey {
    Char(char),
    Enter,
    ArrowLeft,
    ArrowRight,
    ArrowUp,
    ArrowDown,
    Tab,
    Escape,
    Backspace,
}

#[derive(Debug, Clone)]
pub struct KeybindTable {
    map: HashMap<KeyTrigger, AppShortcut>,
}

impl KeybindTable {
    pub fn from_config(lines: &[String]) -> Self {
        let mut map = HashMap::new();
        for raw in lines {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }
            // Strip optional Ghostty prefixes like `performable:` or `global:`
            let cleaned = trimmed
                .strip_prefix("performable:")
                .or_else(|| trimmed.strip_prefix("global:"))
                .unwrap_or(trimmed);
            let Some((lhs, rhs)) = cleaned.split_once('=') else {
                continue;
            };
            let Some(trigger) = parse_trigger(lhs.trim()) else {
                continue;
            };
            let action_str = rhs.trim();
            if action_str.eq_ignore_ascii_case("unbind") {
                map.remove(&trigger);
            } else if let Some(action) = parse_action(action_str) {
                map.insert(trigger, action);
            }
        }
        Self { map }
    }

    pub fn match_event(&self, event: &KeyEvent, mods: ModifiersState) -> Option<AppShortcut> {
        let key = event_to_trigger_key(event)?;
        let trigger = KeyTrigger {
            super_key: mods.super_key(),
            ctrl: mods.control_key(),
            alt: mods.alt_key(),
            shift: mods.shift_key(),
            key,
        };
        if let Some(act) = self.map.get(&trigger) {
            return Some(act.clone());
        }
        // Handle Shift+Plus (`+` on US layout is Shift+`=`) cleanly if bound to `super+equal`
        if key == TriggerKey::Char('+') && trigger.shift {
            let alt_trig = KeyTrigger {
                shift: false,
                key: TriggerKey::Char('='),
                ..trigger
            };
            if let Some(act) = self.map.get(&alt_trig) {
                return Some(act.clone());
            }
        }
        None
    }
}

fn event_to_trigger_key(event: &KeyEvent) -> Option<TriggerKey> {
    // Prefer physical key for letters/digits/brackets/punctuation so Cmd+Alt+J/1 or Cmd+Shift+[
    // work reliably across macOS keyboard layouts (where Option remaps logical_key to symbols).
    if let PhysicalKey::Code(code) = event.physical_key {
        let mapped = match code {
            KeyCode::Digit0 => Some(TriggerKey::Char('0')),
            KeyCode::Digit1 => Some(TriggerKey::Char('1')),
            KeyCode::Digit2 => Some(TriggerKey::Char('2')),
            KeyCode::Digit3 => Some(TriggerKey::Char('3')),
            KeyCode::Digit4 => Some(TriggerKey::Char('4')),
            KeyCode::Digit5 => Some(TriggerKey::Char('5')),
            KeyCode::Digit6 => Some(TriggerKey::Char('6')),
            KeyCode::Digit7 => Some(TriggerKey::Char('7')),
            KeyCode::Digit8 => Some(TriggerKey::Char('8')),
            KeyCode::Digit9 => Some(TriggerKey::Char('9')),
            KeyCode::KeyA => Some(TriggerKey::Char('a')),
            KeyCode::KeyB => Some(TriggerKey::Char('b')),
            KeyCode::KeyC => Some(TriggerKey::Char('c')),
            KeyCode::KeyD => Some(TriggerKey::Char('d')),
            KeyCode::KeyE => Some(TriggerKey::Char('e')),
            KeyCode::KeyF => Some(TriggerKey::Char('f')),
            KeyCode::KeyG => Some(TriggerKey::Char('g')),
            KeyCode::KeyH => Some(TriggerKey::Char('h')),
            KeyCode::KeyI => Some(TriggerKey::Char('i')),
            KeyCode::KeyJ => Some(TriggerKey::Char('j')),
            KeyCode::KeyK => Some(TriggerKey::Char('k')),
            KeyCode::KeyL => Some(TriggerKey::Char('l')),
            KeyCode::KeyM => Some(TriggerKey::Char('m')),
            KeyCode::KeyN => Some(TriggerKey::Char('n')),
            KeyCode::KeyO => Some(TriggerKey::Char('o')),
            KeyCode::KeyP => Some(TriggerKey::Char('p')),
            KeyCode::KeyQ => Some(TriggerKey::Char('q')),
            KeyCode::KeyR => Some(TriggerKey::Char('r')),
            KeyCode::KeyS => Some(TriggerKey::Char('s')),
            KeyCode::KeyT => Some(TriggerKey::Char('t')),
            KeyCode::KeyU => Some(TriggerKey::Char('u')),
            KeyCode::KeyV => Some(TriggerKey::Char('v')),
            KeyCode::KeyW => Some(TriggerKey::Char('w')),
            KeyCode::KeyX => Some(TriggerKey::Char('x')),
            KeyCode::KeyY => Some(TriggerKey::Char('y')),
            KeyCode::KeyZ => Some(TriggerKey::Char('z')),
            KeyCode::BracketLeft => Some(TriggerKey::Char('[')),
            KeyCode::BracketRight => Some(TriggerKey::Char(']')),
            KeyCode::Comma => Some(TriggerKey::Char(',')),
            KeyCode::Period => Some(TriggerKey::Char('.')),
            KeyCode::Equal => Some(TriggerKey::Char('=')),
            KeyCode::Minus => Some(TriggerKey::Char('-')),
            KeyCode::Backslash => Some(TriggerKey::Char('\\')),
            KeyCode::Backquote => Some(TriggerKey::Char('`')),
            KeyCode::Slash => Some(TriggerKey::Char('/')),
            KeyCode::Enter | KeyCode::NumpadEnter => Some(TriggerKey::Enter),
            KeyCode::ArrowLeft => Some(TriggerKey::ArrowLeft),
            KeyCode::ArrowRight => Some(TriggerKey::ArrowRight),
            KeyCode::ArrowUp => Some(TriggerKey::ArrowUp),
            KeyCode::ArrowDown => Some(TriggerKey::ArrowDown),
            KeyCode::Tab => Some(TriggerKey::Tab),
            KeyCode::Escape => Some(TriggerKey::Escape),
            KeyCode::Backspace => Some(TriggerKey::Backspace),
            _ => None,
        };
        if mapped.is_some() {
            return mapped;
        }
    }

    match &event.logical_key {
        Key::Named(NamedKey::Enter) => Some(TriggerKey::Enter),
        Key::Named(NamedKey::ArrowLeft) => Some(TriggerKey::ArrowLeft),
        Key::Named(NamedKey::ArrowRight) => Some(TriggerKey::ArrowRight),
        Key::Named(NamedKey::ArrowUp) => Some(TriggerKey::ArrowUp),
        Key::Named(NamedKey::ArrowDown) => Some(TriggerKey::ArrowDown),
        Key::Named(NamedKey::Tab) => Some(TriggerKey::Tab),
        Key::Named(NamedKey::Escape) => Some(TriggerKey::Escape),
        Key::Named(NamedKey::Backspace) => Some(TriggerKey::Backspace),
        Key::Character(s) => s.chars().next().map(|c| TriggerKey::Char(c.to_ascii_lowercase())),
        _ => None,
    }
}

fn parse_trigger(spec: &str) -> Option<KeyTrigger> {
    let mut super_key = false;
    let mut ctrl = false;
    let mut alt = false;
    let mut shift = false;
    let mut key: Option<TriggerKey> = None;

    for raw_part in spec.split('+') {
        let part = raw_part.trim().to_ascii_lowercase();
        if part.is_empty() {
            continue;
        }
        match part.as_str() {
            "super" | "cmd" | "command" | "meta" => super_key = true,
            "ctrl" | "control" => ctrl = true,
            "alt" | "opt" | "option" => alt = true,
            "shift" => shift = true,
            "enter" | "return" => key = Some(TriggerKey::Enter),
            "left" | "arrow_left" => key = Some(TriggerKey::ArrowLeft),
            "right" | "arrow_right" => key = Some(TriggerKey::ArrowRight),
            "up" | "arrow_up" => key = Some(TriggerKey::ArrowUp),
            "down" | "arrow_down" => key = Some(TriggerKey::ArrowDown),
            "tab" => key = Some(TriggerKey::Tab),
            "esc" | "escape" => key = Some(TriggerKey::Escape),
            "backspace" => key = Some(TriggerKey::Backspace),
            "left_bracket" | "[" => key = Some(TriggerKey::Char('[')),
            "right_bracket" | "]" => key = Some(TriggerKey::Char(']')),
            "comma" | "," => key = Some(TriggerKey::Char(',')),
            "period" | "." => key = Some(TriggerKey::Char('.')),
            "equal" | "plus" | "=" | "+" => key = Some(TriggerKey::Char('=')),
            "minus" | "-" => key = Some(TriggerKey::Char('-')),
            "backslash" | "\\" => key = Some(TriggerKey::Char('\\')),
            "grave_accent" | "backquote" | "`" => key = Some(TriggerKey::Char('`')),
            "slash" | "/" => key = Some(TriggerKey::Char('/')),
            other => {
                if let Some(d) = other.strip_prefix("digit_") {
                    if let Some(ch) = d.chars().next() {
                        key = Some(TriggerKey::Char(ch));
                    }
                } else if other.chars().count() == 1 {
                    key = other.chars().next().map(TriggerKey::Char);
                }
            }
        }
    }

    Some(KeyTrigger {
        super_key,
        ctrl,
        alt,
        shift,
        key: key?,
    })
}

fn parse_action(spec: &str) -> Option<AppShortcut> {
    if let Some(raw_text) = spec.strip_prefix("text:") {
        return Some(AppShortcut::SendText(unescape_ghostty_text(raw_text)));
    }
    let lower = spec.to_ascii_lowercase();
    if let Some(num) = lower.strip_prefix("select_tab:") {
        let idx = num.parse::<usize>().ok()?.checked_sub(1)?;
        return Some(AppShortcut::SelectTab(idx));
    }
    if let Some(num) = lower.strip_prefix("select_agent:") {
        let idx = num.parse::<usize>().ok()?.checked_sub(1)?;
        return Some(AppShortcut::SelectAgent(idx));
    }
    match lower.as_str() {
        "new_tab" | "new_session" => Some(AppShortcut::NewSession),
        "close_pane" | "close_surface" => Some(AppShortcut::ClosePane),
        "close_tab" => Some(AppShortcut::CloseTab),
        "prev_tab" | "previous_tab" => Some(AppShortcut::PrevTab),
        "next_tab" => Some(AppShortcut::NextTab),
        "split_vertical" | "new_split:right" => Some(AppShortcut::SplitVertical),
        "split_horizontal" | "new_split:down" => Some(AppShortcut::SplitHorizontal),
        "focus_left" | "goto_split:left" => Some(AppShortcut::FocusSpatial(NavDirection::Left)),
        "focus_right" | "goto_split:right" => Some(AppShortcut::FocusSpatial(NavDirection::Right)),
        "focus_up" | "goto_split:up" => Some(AppShortcut::FocusSpatial(NavDirection::Up)),
        "focus_down" | "goto_split:down" => Some(AppShortcut::FocusSpatial(NavDirection::Down)),
        "cycle_pane_prev" => Some(AppShortcut::CyclePanePrev),
        "cycle_pane_next" => Some(AppShortcut::CyclePaneNext),
        "toggle_zoom" | "toggle_split_zoom" => Some(AppShortcut::ToggleZoomPane),
        "resize_split_left" => Some(AppShortcut::ResizeSplit(NavDirection::Left)),
        "resize_split_right" => Some(AppShortcut::ResizeSplit(NavDirection::Right)),
        "resize_split_up" => Some(AppShortcut::ResizeSplit(NavDirection::Up)),
        "resize_split_down" => Some(AppShortcut::ResizeSplit(NavDirection::Down)),
        "equalize_splits" => Some(AppShortcut::EqualizeSplits),
        "toggle_sidebar" => Some(AppShortcut::ToggleSidebar),
        "new_project" | "new_space" => Some(AppShortcut::NewProject),
        "prev_project" => Some(AppShortcut::PrevProject),
        "next_project" => Some(AppShortcut::NextProject),
        "focus_search" => Some(AppShortcut::FocusSearch),
        "prev_agent" => Some(AppShortcut::PrevAgent),
        "next_agent" => Some(AppShortcut::NextAgent),
        "jump_waiting_agent" => Some(AppShortcut::JumpWaitingAgent),
        "copy" | "copy_to_clipboard" => Some(AppShortcut::CopySelection),
        "paste" | "paste_from_clipboard" => Some(AppShortcut::PasteClipboard),
        "clear_terminal" | "clear_screen" => Some(AppShortcut::ClearTerminal),
        "toggle_fullscreen" => Some(AppShortcut::ToggleFullscreen),
        "open_settings" => Some(AppShortcut::OpenSettings),
        "reload_config" => Some(AppShortcut::ReloadConfig),
        "test_notification" => Some(AppShortcut::TestNotification),
        "font_size_increase" | "increase_font_size" => Some(AppShortcut::FontSizeIncrease),
        "font_size_decrease" | "decrease_font_size" => Some(AppShortcut::FontSizeDecrease),
        "font_size_reset" | "reset_font_size" => Some(AppShortcut::FontSizeReset),
        _ => None,
    }
}

fn unescape_ghostty_text(s: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len());
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            match bytes[i + 1] {
                b'x' if i + 3 < bytes.len() => {
                    if let Ok(hex) = std::str::from_utf8(&bytes[i + 2..i + 4]) {
                        if let Ok(val) = u8::from_str_radix(hex, 16) {
                            out.push(val);
                            i += 4;
                            continue;
                        }
                    }
                }
                b'n' => {
                    out.push(b'\n');
                    i += 2;
                    continue;
                }
                b'r' => {
                    out.push(b'\r');
                    i += 2;
                    continue;
                }
                b't' => {
                    out.push(b'\t');
                    i += 2;
                    continue;
                }
                b'\\' => {
                    out.push(b'\\');
                    i += 2;
                    continue;
                }
                _ => {}
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    out
}

/// Encodes a winit key event into standard xterm/VT bytes for the PTY.
pub fn encode_key_for_pty(
    event: &KeyEvent,
    mods: ModifiersState,
    app_cursor: bool,
) -> Option<Vec<u8>> {
    if mods.super_key() {
        return None;
    }

    let ctrl = mods.control_key();
    let alt = mods.alt_key();
    let shift = mods.shift_key();

    match &event.logical_key {
        Key::Named(named) => {
            let bytes: &[u8] = match named {
                NamedKey::Enter => b"\r",
                NamedKey::Backspace => {
                    if alt {
                        b"\x1b\x7f"
                    } else {
                        b"\x7f"
                    }
                }
                NamedKey::Tab => {
                    if shift {
                        b"\x1b[Z"
                    } else {
                        b"\t"
                    }
                }
                NamedKey::Escape => b"\x1b",
                NamedKey::Space => {
                    if ctrl {
                        b"\x00"
                    } else {
                        b" "
                    }
                }
                NamedKey::ArrowUp => {
                    if alt {
                        b"\x1b[1;3A"
                    } else if ctrl {
                        b"\x1b[1;5A"
                    } else if shift {
                        b"\x1b[1;2A"
                    } else if app_cursor {
                        b"\x1bOA"
                    } else {
                        b"\x1b[A"
                    }
                }
                NamedKey::ArrowDown => {
                    if alt {
                        b"\x1b[1;3B"
                    } else if ctrl {
                        b"\x1b[1;5B"
                    } else if shift {
                        b"\x1b[1;2B"
                    } else if app_cursor {
                        b"\x1bOB"
                    } else {
                        b"\x1b[B"
                    }
                }
                NamedKey::ArrowRight => {
                    if alt {
                        b"\x1b[1;3C"
                    } else if ctrl {
                        b"\x1b[1;5C"
                    } else if shift {
                        b"\x1b[1;2C"
                    } else if app_cursor {
                        b"\x1bOC"
                    } else {
                        b"\x1b[C"
                    }
                }
                NamedKey::ArrowLeft => {
                    if alt {
                        b"\x1b[1;3D"
                    } else if ctrl {
                        b"\x1b[1;5D"
                    } else if shift {
                        b"\x1b[1;2D"
                    } else if app_cursor {
                        b"\x1bOD"
                    } else {
                        b"\x1b[D"
                    }
                }
                NamedKey::Home => {
                    if app_cursor {
                        b"\x1bOH"
                    } else {
                        b"\x1b[H"
                    }
                }
                NamedKey::End => {
                    if app_cursor {
                        b"\x1bOF"
                    } else {
                        b"\x1b[F"
                    }
                }
                NamedKey::PageUp => b"\x1b[5~",
                NamedKey::PageDown => b"\x1b[6~",
                NamedKey::Delete => b"\x1b[3~",
                NamedKey::Insert => b"\x1b[2~",
                _ => return None,
            };
            Some(bytes.to_vec())
        }
        Key::Character(s) => {
            if ctrl {
                let ch = s.chars().next()?;
                let lower = ch.to_ascii_lowercase();
                let code = match lower {
                    'a'..='z' => Some((lower as u8) - b'a' + 1),
                    '@' | ' ' => Some(0x00),
                    '[' => Some(0x1b),
                    '\\' => Some(0x1c),
                    ']' => Some(0x1d),
                    '^' => Some(0x1e),
                    '_' => Some(0x1f),
                    // Fallback to physical key when macOS sends a control/layout char
                    _ => match event_to_trigger_key(event) {
                        Some(TriggerKey::Char(pc @ 'a'..='z')) => Some((pc as u8) - b'a' + 1),
                        Some(TriggerKey::Char('[')) => Some(0x1b),
                        Some(TriggerKey::Char('\\')) => Some(0x1c),
                        Some(TriggerKey::Char(']')) => Some(0x1d),
                        _ => None,
                    },
                };
                if let Some(byte) = code {
                    return Some(vec![byte]);
                }
            }
            if alt {
                let mut out = vec![0x1b];
                out.extend_from_slice(s.as_bytes());
                return Some(out);
            }
            if let Some(ref text) = event.text {
                if !text.is_empty() {
                    return Some(text.as_bytes().to_vec());
                }
            }
            Some(s.as_bytes().to_vec())
        }
        _ => event
            .text
            .as_ref()
            .filter(|t| !t.is_empty())
            .map(|t| t.as_bytes().to_vec()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ghostty_keybinds_including_unbind_and_text_escapes() {
        let table = KeybindTable::from_config(&[
            "super+d=split_vertical".to_string(),
            "super+l=clear_terminal".to_string(),
            "super+alt+digit_3=select_agent:3".to_string(),
            "super+ctrl+up=prev_project".to_string(),
            "super+k=text:\\x0c".to_string(),
            "super+d=unbind".to_string(),
        ]);

        assert!(table.map.get(&parse_trigger("super+d").unwrap()).is_none());
        assert_eq!(
            table.map.get(&parse_trigger("super+l").unwrap()),
            Some(&AppShortcut::ClearTerminal)
        );
        assert_eq!(
            table.map.get(&parse_trigger("super+alt+digit_3").unwrap()),
            Some(&AppShortcut::SelectAgent(2))
        );
        assert_eq!(
            table.map.get(&parse_trigger("super+ctrl+up").unwrap()),
            Some(&AppShortcut::PrevProject)
        );
        assert_eq!(
            table.map.get(&parse_trigger("super+k").unwrap()),
            Some(&AppShortcut::SendText(vec![0x0c]))
        );
    }
}
