use crate::command::Command;
use alacritty_terminal::term::TermMode;
use rulo_core::NavDirection;
use std::collections::HashMap;
use winit::event::{ElementState, KeyEvent};
use winit::keyboard::{Key, KeyCode, ModifiersState, NamedKey, PhysicalKey};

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
    map: HashMap<KeyTrigger, Command>,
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

    pub fn match_event(&self, event: &KeyEvent, mods: ModifiersState) -> Option<Command> {
        let key = event_to_trigger_key(event)?;
        let trigger = KeyTrigger {
            super_key: mods.super_key(),
            ctrl: mods.control_key(),
            alt: mods.alt_key(),
            shift: mods.shift_key(),
            key,
        };
        let logical_plus = matches!(&event.logical_key, Key::Character(s) if s.as_str() == "+");
        self.resolve(trigger, logical_plus)
    }

    /// Resolves a trigger to a shortcut. `+` (Cmd+Shift+= on US layouts, Cmd++ elsewhere) must
    /// increase the font size even though the physical key is `=`: the default
    /// `super+shift+equal=equalize_splits` would otherwise shadow it. An explicit user binding of
    /// shift+equal to anything other than the default equalize action still wins.
    fn resolve(&self, trigger: KeyTrigger, logical_plus: bool) -> Option<Command> {
        let is_equal_key = matches!(trigger.key, TriggerKey::Char('=') | TriggerKey::Char('+'));
        if is_equal_key && (logical_plus || trigger.shift) {
            let base = KeyTrigger {
                shift: false,
                key: TriggerKey::Char('='),
                ..trigger
            };
            if self.map.get(&base) == Some(&Command::FontSizeIncrease) {
                let shifted = KeyTrigger {
                    shift: true,
                    ..base
                };
                let explicit_other =
                    matches!(self.map.get(&shifted), Some(a) if *a != Command::EqualizeSplits);
                if !explicit_other {
                    return Some(Command::FontSizeIncrease);
                }
            }
        }
        self.map.get(&trigger).cloned()
    }

    /// Keycap label of the shortest binding of `command` that carries a modifier.
    pub fn shortcut_label(&self, command: &Command) -> Option<String> {
        self.map
            .iter()
            .filter(|(t, c)| *c == command && (t.super_key || t.ctrl || t.alt))
            .filter(|(t, _)| self.resolve(**t, false).as_ref() == Some(command))
            .map(|(t, _)| trigger_label(t))
            .min_by_key(|label| (label.chars().count(), label.clone()))
    }

    /// Menu key equivalents for `shortcut`, in a stable order. Only triggers carrying a
    /// Cmd/Ctrl/Alt modifier qualify (a bare key would hijack typing) and a trigger shadowed by
    /// the font-size `+` resolution is skipped so AppKit does not consume it.
    pub fn accelerators_for(&self, shortcut: &Command) -> Vec<MenuAccelerator> {
        let mut out: Vec<MenuAccelerator> = self
            .map
            .iter()
            .filter(|(t, a)| *a == shortcut && (t.super_key || t.ctrl || t.alt))
            .filter(|(t, _)| self.resolve(**t, false).as_ref() == Some(shortcut))
            .map(|(t, _)| {
                let key = match t.key {
                    TriggerKey::Char(c) => c.to_string(),
                    TriggerKey::Enter => "\r".to_string(),
                    TriggerKey::Tab => "\t".to_string(),
                    TriggerKey::Escape => "\u{1b}".to_string(),
                    TriggerKey::Backspace => "\u{8}".to_string(),
                    TriggerKey::ArrowUp => "\u{f700}".to_string(),
                    TriggerKey::ArrowDown => "\u{f701}".to_string(),
                    TriggerKey::ArrowLeft => "\u{f702}".to_string(),
                    TriggerKey::ArrowRight => "\u{f703}".to_string(),
                };
                MenuAccelerator {
                    key,
                    super_key: t.super_key,
                    ctrl: t.ctrl,
                    alt: t.alt,
                    shift: t.shift,
                }
            })
            .collect();
        out.sort_by(|a, b| {
            (&a.key, a.super_key, a.ctrl, a.alt, a.shift).cmp(&(
                &b.key,
                b.super_key,
                b.ctrl,
                b.alt,
                b.shift,
            ))
        });
        out
    }
}

/// A menu key equivalent derived from a keybind trigger.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuAccelerator {
    pub key: String,
    pub super_key: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

/// Whether a shortcut may fire again on OS key auto-repeat. Everything else (close, new tab,
/// split, ...) must fire once per physical press.
pub fn shortcut_allows_repeat(shortcut: &Command) -> bool {
    matches!(
        shortcut,
        Command::FontSizeIncrease
            | Command::FontSizeDecrease
            | Command::PrevTab
            | Command::NextTab
            | Command::CyclePanePrev
            | Command::CyclePaneNext
    )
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
        Key::Character(s) => s
            .chars()
            .next()
            .map(|c| TriggerKey::Char(c.to_ascii_lowercase())),
        _ => None,
    }
}

/// Formats a live `winit` key press + modifiers into a canonical Ghostty-compatible trigger string
/// (e.g. `"super+shift+k"`, `"super+alt+left"`). Requires at least one primary modifier (`Cmd`/`Ctrl`/`Alt`).
pub fn format_trigger_for_config(event: &KeyEvent, mods: ModifiersState) -> Option<String> {
    if !mods.super_key() && !mods.control_key() && !mods.alt_key() {
        return None;
    }
    let key_token: String = match &event.logical_key {
        Key::Named(NamedKey::Enter) => "enter".to_string(),
        Key::Named(NamedKey::ArrowLeft) => "left".to_string(),
        Key::Named(NamedKey::ArrowRight) => "right".to_string(),
        Key::Named(NamedKey::ArrowUp) => "up".to_string(),
        Key::Named(NamedKey::ArrowDown) => "down".to_string(),
        Key::Named(NamedKey::Tab) => "tab".to_string(),
        Key::Named(NamedKey::Backspace) => "backspace".to_string(),
        Key::Named(NamedKey::Escape) => return None,
        Key::Character(s) => {
            let ch = s.chars().next()?.to_ascii_lowercase();
            match ch {
                '[' => "left_bracket".to_string(),
                ']' => "right_bracket".to_string(),
                ',' => "comma".to_string(),
                '.' => "period".to_string(),
                '=' | '+' => "equal".to_string(),
                '-' | '_' => "minus".to_string(),
                '\\' => "backslash".to_string(),
                '`' => "grave_accent".to_string(),
                '/' => "slash".to_string(),
                '0'..='9' => format!("digit_{ch}"),
                'a'..='z' => ch.to_string(),
                _ => return None,
            }
        }
        _ => return None,
    };

    let mut parts: Vec<String> = Vec::with_capacity(5);
    if mods.control_key() {
        parts.push("ctrl".to_string());
    }
    if mods.alt_key() {
        parts.push("alt".to_string());
    }
    if mods.shift_key() {
        parts.push("shift".to_string());
    }
    if mods.super_key() {
        parts.push("super".to_string());
    }
    parts.push(key_token);
    Some(parts.join("+"))
}

/// Formats a Ghostty trigger string (e.g. `"super+shift+enter"`) into compact platform keycap labels.
pub fn format_trigger_display(trigger: &str) -> String {
    match parse_trigger(trigger) {
        Some(t) => trigger_label(&t),
        None => trigger.to_string(),
    }
}

fn trigger_label(t: &KeyTrigger) -> String {
    #[cfg(target_os = "macos")]
    {
        let mut out = String::new();
        if t.ctrl {
            out.push('⌃');
        }
        if t.alt {
            out.push('⌥');
        }
        if t.shift {
            out.push('⇧');
        }
        if t.super_key {
            out.push('⌘');
        }
        match t.key {
            TriggerKey::Enter => out.push('↩'),
            TriggerKey::ArrowLeft => out.push('←'),
            TriggerKey::ArrowRight => out.push('→'),
            TriggerKey::ArrowUp => out.push('↑'),
            TriggerKey::ArrowDown => out.push('↓'),
            TriggerKey::Tab => out.push('⇥'),
            TriggerKey::Escape => out.push('⎋'),
            TriggerKey::Backspace => out.push('⌫'),
            TriggerKey::Char(c) => out.push(c.to_ascii_uppercase()),
        }
        out
    }
    #[cfg(not(target_os = "macos"))]
    {
        let mut parts: Vec<String> = Vec::with_capacity(5);
        if t.ctrl {
            parts.push("Ctrl".to_string());
        }
        if t.alt {
            parts.push("Alt".to_string());
        }
        if t.shift {
            parts.push("Shift".to_string());
        }
        if t.super_key {
            parts.push("Super".to_string());
        }
        let key_str = match t.key {
            TriggerKey::Enter => "Enter".to_string(),
            TriggerKey::ArrowLeft => "Left".to_string(),
            TriggerKey::ArrowRight => "Right".to_string(),
            TriggerKey::ArrowUp => "Up".to_string(),
            TriggerKey::ArrowDown => "Down".to_string(),
            TriggerKey::Tab => "Tab".to_string(),
            TriggerKey::Escape => "Esc".to_string(),
            TriggerKey::Backspace => "Bksp".to_string(),
            TriggerKey::Char(c) => c.to_ascii_uppercase().to_string(),
        };
        parts.push(key_str);
        parts.join("+")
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

fn parse_action(spec: &str) -> Option<Command> {
    if let Some(raw_text) = spec.strip_prefix("text:") {
        return Some(Command::SendText(unescape_ghostty_text(raw_text)));
    }
    let lower = spec.to_ascii_lowercase();
    if let Some(num) = lower.strip_prefix("select_tab:") {
        let idx = num.parse::<usize>().ok()?.checked_sub(1)?;
        return Some(Command::SelectTab(idx));
    }
    if let Some(num) = lower.strip_prefix("select_agent:") {
        let idx = num.parse::<usize>().ok()?.checked_sub(1)?;
        return Some(Command::SelectAgent(idx));
    }
    match lower.as_str() {
        "new_tab" | "new_session" => Some(Command::NewSession),
        "close_pane" | "close_surface" => Some(Command::ClosePane),
        "close_tab" => Some(Command::CloseTab),
        "reopen_closed" => Some(Command::ReopenClosed),
        "prev_tab" | "previous_tab" => Some(Command::PrevTab),
        "next_tab" => Some(Command::NextTab),
        "split_vertical" | "new_split:right" => Some(Command::SplitVertical),
        "split_horizontal" | "new_split:down" => Some(Command::SplitHorizontal),
        "focus_left" | "goto_split:left" => Some(Command::FocusSpatial(NavDirection::Left)),
        "focus_right" | "goto_split:right" => Some(Command::FocusSpatial(NavDirection::Right)),
        "focus_up" | "goto_split:up" => Some(Command::FocusSpatial(NavDirection::Up)),
        "focus_down" | "goto_split:down" => Some(Command::FocusSpatial(NavDirection::Down)),
        "cycle_pane_prev" => Some(Command::CyclePanePrev),
        "cycle_pane_next" => Some(Command::CyclePaneNext),
        "toggle_zoom" | "toggle_split_zoom" => Some(Command::ToggleZoomPane),
        "toggle_activity" => Some(Command::ToggleActivity),
        "toggle_focus" => Some(Command::ToggleFocus),
        "review_changes" => Some(Command::ToggleReview),
        "supervisor" => Some(Command::ToggleSupervisor),
        "focus_controls" => Some(Command::FocusControls),
        "resize_split_left" => Some(Command::ResizeSplit(NavDirection::Left)),
        "resize_split_right" => Some(Command::ResizeSplit(NavDirection::Right)),
        "resize_split_up" => Some(Command::ResizeSplit(NavDirection::Up)),
        "resize_split_down" => Some(Command::ResizeSplit(NavDirection::Down)),
        "equalize_splits" => Some(Command::EqualizeSplits),
        "toggle_sidebar" => Some(Command::ToggleSidebar),
        "new_project" | "new_space" => Some(Command::NewProject),
        "prev_project" => Some(Command::PrevProject),
        "next_project" => Some(Command::NextProject),
        "focus_search" => Some(Command::FocusSearch),
        "prev_agent" => Some(Command::PrevAgent),
        "next_agent" => Some(Command::NextAgent),
        "jump_waiting_agent" => Some(Command::JumpWaitingAgent),
        "copy" | "copy_to_clipboard" => Some(Command::CopySelection),
        "paste" | "paste_from_clipboard" => Some(Command::PasteClipboard),
        "clear_terminal" | "clear_screen" => Some(Command::ClearTerminal),
        "toggle_fullscreen" => Some(Command::ToggleFullscreen),
        "open_settings" => Some(Command::OpenSettings),
        "reload_config" => Some(Command::ReloadConfig),
        "test_notification" => Some(Command::TestNotification),
        "font_size_increase" | "increase_font_size" => Some(Command::FontSizeIncrease),
        "font_size_decrease" | "decrease_font_size" => Some(Command::FontSizeDecrease),
        "font_size_reset" | "reset_font_size" => Some(Command::FontSizeReset),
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

/// How long after an IME commit a key event carrying identical text is treated as a duplicate.
const IME_DUP_WINDOW: std::time::Duration = std::time::Duration::from_millis(50);

/// Pure IME composition state: preedit text and duplicate-delivery suppression.
#[derive(Debug, Default)]
pub struct ImeState {
    enabled: bool,
    preedit: String,
    /// Byte range of the IME cursor inside `preedit`, when reported.
    preedit_cursor: Option<(usize, usize)>,
    last_commit: Option<(String, std::time::Instant)>,
    /// Text cursor rect the system was last told about.
    cursor_area: Option<(f32, f32, f32, f32)>,
}

impl ImeState {
    /// Records where the text cursor is; `true` when the system has to be told. Telling it
    /// costs more than building a frame, so unchanged positions are not repeated.
    pub fn move_cursor_area(&mut self, area: (f32, f32, f32, f32)) -> bool {
        self.cursor_area.replace(area) != Some(area)
    }

    pub fn on_enabled(&mut self) {
        self.enabled = true;
    }

    pub fn on_disabled(&mut self) {
        self.enabled = false;
        self.preedit.clear();
        self.preedit_cursor = None;
    }

    pub fn on_preedit(&mut self, text: String, cursor: Option<(usize, usize)>) {
        self.preedit = text;
        self.preedit_cursor = cursor;
    }

    /// Records a commit and returns the text to deliver (None when empty).
    pub fn on_commit(&mut self, text: String, now: std::time::Instant) -> Option<String> {
        self.preedit.clear();
        self.preedit_cursor = None;
        if text.is_empty() {
            return None;
        }
        self.last_commit = Some((text.clone(), now));
        Some(text)
    }

    pub fn has_preedit(&self) -> bool {
        !self.preedit.is_empty()
    }

    pub fn preedit(&self) -> &str {
        &self.preedit
    }

    #[allow(dead_code)] // consumed by ui.rs once it draws the preedit
    pub fn preedit_cursor(&self) -> Option<(usize, usize)> {
        self.preedit_cursor
    }

    #[allow(dead_code)]
    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// True when a key press must not reach the PTY/dock/search box: the IME owns it
    /// while composing, or it merely repeats the text just committed (one-shot).
    pub fn should_suppress_key(
        &mut self,
        event_text: Option<&str>,
        now: std::time::Instant,
    ) -> bool {
        if self.has_preedit() {
            return true;
        }
        if let Some((committed, at)) = self.last_commit.take() {
            if event_text == Some(committed.as_str())
                && now.saturating_duration_since(at) <= IME_DUP_WINDOW
            {
                return true;
            }
        }
        false
    }
}

/// Encodes a winit key event into standard xterm/VT or Kitty Keyboard Protocol (`CSI u`) bytes.
///
/// Honors `TermMode::APP_CURSOR`, `TermMode::DISAMBIGUATE_ESC_CODES`,
/// `TermMode::REPORT_ALL_KEYS_AS_ESC`, and `TermMode::REPORT_EVENT_TYPES`.
/// Whether the Option key(s) currently held act as Alt/Meta under `setting`.
pub fn option_acts_as_alt(
    setting: rulo_core::MacosOptionAsAlt,
    left_pressed: bool,
    right_pressed: bool,
) -> bool {
    use rulo_core::MacosOptionAsAlt::*;
    match setting {
        False => false,
        Left => left_pressed,
        Right => right_pressed,
        True => left_pressed || right_pressed,
    }
}

/// Bytes for a character typed with Alt/Option held. As Meta it is ESC-prefixed
/// (readline Alt+b/f/d); otherwise it is the character the layout composed.
pub fn encode_alt_character(s: &str, alt_as_meta: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len() + 1);
    if alt_as_meta {
        out.push(0x1b);
    }
    out.extend_from_slice(s.as_bytes());
    out
}

/// `alt_as_meta` says whether a held Alt/Option should be sent as Meta (ESC prefix)
/// for printable characters; on macOS that depends on `macos-option-as-alt`.
pub fn encode_key_for_pty(
    event: &KeyEvent,
    mods: ModifiersState,
    mode: TermMode,
    alt_as_meta: bool,
) -> Option<Vec<u8>> {
    let report_types = mode.contains(TermMode::REPORT_EVENT_TYPES);
    if event.state == ElementState::Released && !report_types {
        return None;
    }

    // Native macOS text-editing shortcuts (Cmd+Arrows / Cmd+Backspace / Cmd+Delete) when not
    // claimed by an Command in KeybindTable.
    if mods.super_key() {
        if event.state != ElementState::Pressed || mods.control_key() || mods.alt_key() {
            return None;
        }
        return encode_macos_cmd_edit_key(&event.logical_key, mods.shift_key());
    }

    let event_type: Option<u8> = if report_types {
        match event.state {
            ElementState::Released => Some(3),
            ElementState::Pressed if event.repeat => Some(2),
            ElementState::Pressed => None,
        }
    } else {
        None
    };

    let ctrl = mods.control_key();
    let alt = mods.alt_key();
    let shift = mods.shift_key();
    let mod_param: u8 = 1 + (shift as u8) + ((alt as u8) << 1) + ((ctrl as u8) << 2);
    let has_mod = mod_param > 1;
    let app_cursor = mode.contains(TermMode::APP_CURSOR);
    let kitty_disambig =
        mode.intersects(TermMode::DISAMBIGUATE_ESC_CODES | TermMode::REPORT_ALL_KEYS_AS_ESC);
    let kitty_all = mode.contains(TermMode::REPORT_ALL_KEYS_AS_ESC);

    match &event.logical_key {
        Key::Named(named) => match named {
            NamedKey::Enter => {
                if kitty_disambig && (has_mod || kitty_all || event_type.is_some()) {
                    Some(format_csi_u(13, mod_param, event_type))
                } else if shift || alt {
                    // Legacy multiline newline (Claude Code, Codex, Gemini CLI, zsh)
                    Some(b"\x1b\r".to_vec())
                } else if event.state == ElementState::Pressed {
                    Some(b"\r".to_vec())
                } else {
                    None
                }
            }
            NamedKey::Backspace => {
                if kitty_disambig && (has_mod || kitty_all || event_type.is_some()) {
                    Some(format_csi_u(127, mod_param, event_type))
                } else if event.state == ElementState::Pressed {
                    Some(if alt {
                        b"\x1b\x7f".to_vec()
                    } else {
                        b"\x7f".to_vec()
                    })
                } else {
                    None
                }
            }
            NamedKey::Tab => {
                if kitty_all || (kitty_disambig && (ctrl || alt || event_type.is_some())) {
                    Some(format_csi_u(9, mod_param, event_type))
                } else if shift && !ctrl && !alt {
                    Some(b"\x1b[Z".to_vec())
                } else if event.state == ElementState::Pressed {
                    Some(b"\t".to_vec())
                } else {
                    None
                }
            }
            NamedKey::Escape => {
                if kitty_disambig {
                    Some(format_csi_u(27, mod_param, event_type))
                } else if event.state == ElementState::Pressed {
                    Some(b"\x1b".to_vec())
                } else {
                    None
                }
            }
            NamedKey::Space => {
                if kitty_disambig && (has_mod || kitty_all || event_type.is_some()) {
                    Some(format_csi_u(32, mod_param, event_type))
                } else if event.state == ElementState::Pressed {
                    Some(if ctrl {
                        b"\x00".to_vec()
                    } else {
                        b" ".to_vec()
                    })
                } else {
                    None
                }
            }
            NamedKey::ArrowUp => Some(encode_csi_final('A', app_cursor, mod_param, event_type)),
            NamedKey::ArrowDown => Some(encode_csi_final('B', app_cursor, mod_param, event_type)),
            NamedKey::ArrowRight => {
                // In non-Kitty shells (default macOS zsh/bash/readline), Option+Right is ESC f
                if alt && !ctrl && !shift && !kitty_disambig {
                    Some(b"\x1bf".to_vec())
                } else {
                    Some(encode_csi_final('C', app_cursor, mod_param, event_type))
                }
            }
            NamedKey::ArrowLeft => {
                // In non-Kitty shells (default macOS zsh/bash/readline), Option+Left is ESC b
                if alt && !ctrl && !shift && !kitty_disambig {
                    Some(b"\x1bb".to_vec())
                } else {
                    Some(encode_csi_final('D', app_cursor, mod_param, event_type))
                }
            }
            NamedKey::Home => Some(encode_csi_final('H', app_cursor, mod_param, event_type)),
            NamedKey::End => Some(encode_csi_final('F', app_cursor, mod_param, event_type)),
            NamedKey::Insert => Some(encode_csi_tilde(2, mod_param, event_type)),
            NamedKey::Delete => {
                if alt && !ctrl && !shift && !kitty_disambig {
                    Some(b"\x1bd".to_vec())
                } else {
                    Some(encode_csi_tilde(3, mod_param, event_type))
                }
            }
            NamedKey::PageUp => Some(encode_csi_tilde(5, mod_param, event_type)),
            NamedKey::PageDown => Some(encode_csi_tilde(6, mod_param, event_type)),
            NamedKey::F1 => Some(encode_ss3_or_csi('P', mod_param, event_type)),
            NamedKey::F2 => Some(encode_ss3_or_csi('Q', mod_param, event_type)),
            NamedKey::F3 => Some(encode_ss3_or_csi('R', mod_param, event_type)),
            NamedKey::F4 => Some(encode_ss3_or_csi('S', mod_param, event_type)),
            NamedKey::F5 => Some(encode_csi_tilde(15, mod_param, event_type)),
            NamedKey::F6 => Some(encode_csi_tilde(17, mod_param, event_type)),
            NamedKey::F7 => Some(encode_csi_tilde(18, mod_param, event_type)),
            NamedKey::F8 => Some(encode_csi_tilde(19, mod_param, event_type)),
            NamedKey::F9 => Some(encode_csi_tilde(20, mod_param, event_type)),
            NamedKey::F10 => Some(encode_csi_tilde(21, mod_param, event_type)),
            NamedKey::F11 => Some(encode_csi_tilde(23, mod_param, event_type)),
            NamedKey::F12 => Some(encode_csi_tilde(24, mod_param, event_type)),
            _ => None,
        },
        Key::Character(s) => {
            if kitty_disambig && (ctrl || alt || kitty_all || event_type.is_some()) {
                let base_ch = match event_to_trigger_key(event) {
                    Some(TriggerKey::Char(pc)) => pc,
                    _ => s.chars().next()?.to_ascii_lowercase(),
                };
                return Some(format_csi_u(base_ch as u32, mod_param, event_type));
            }
            if event.state != ElementState::Pressed {
                return None;
            }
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
                return Some(encode_alt_character(s, alt_as_meta));
            }
            if let Some(ref text) = event.text {
                if !text.is_empty() {
                    return Some(text.as_bytes().to_vec());
                }
            }
            Some(s.as_bytes().to_vec())
        }
        _ => {
            if event.state != ElementState::Pressed {
                return None;
            }
            event
                .text
                .as_ref()
                .filter(|t| !t.is_empty())
                .map(|t| t.as_bytes().to_vec())
        }
    }
}

fn encode_macos_cmd_edit_key(key: &Key, shift: bool) -> Option<Vec<u8>> {
    match key {
        Key::Named(NamedKey::ArrowLeft) => {
            if shift {
                // Shift+Home: select to beginning of line in TUIs (OpenCode, Agy, editors)
                Some(b"\x1b[1;2H".to_vec())
            } else {
                // Ctrl+A: beginning of line (works universally in zsh, bash, Agy, Claude, OpenCode, Codex)
                Some(vec![0x01])
            }
        }
        Key::Named(NamedKey::ArrowRight) => {
            if shift {
                // Shift+End: select to end of line in TUIs
                Some(b"\x1b[1;2F".to_vec())
            } else {
                // Ctrl+E: end of line
                Some(vec![0x05])
            }
        }
        Key::Named(NamedKey::Backspace) if !shift => {
            // Ctrl+U: delete to beginning of line
            Some(vec![0x15])
        }
        Key::Named(NamedKey::Delete) if !shift => {
            // Ctrl+K: delete to end of line
            Some(vec![0x0b])
        }
        _ => None,
    }
}

fn format_csi_u(codepoint: u32, mod_param: u8, event_type: Option<u8>) -> Vec<u8> {
    if let Some(et) = event_type {
        format!("\x1b[{codepoint};{mod_param}:{et}u").into_bytes()
    } else if mod_param > 1 {
        format!("\x1b[{codepoint};{mod_param}u").into_bytes()
    } else {
        format!("\x1b[{codepoint}u").into_bytes()
    }
}

fn encode_csi_final(
    final_ch: char,
    app_cursor: bool,
    mod_param: u8,
    event_type: Option<u8>,
) -> Vec<u8> {
    if let Some(et) = event_type {
        format!("\x1b[1;{mod_param}:{et}{final_ch}").into_bytes()
    } else if mod_param > 1 {
        format!("\x1b[1;{mod_param}{final_ch}").into_bytes()
    } else if app_cursor {
        format!("\x1bO{final_ch}").into_bytes()
    } else {
        format!("\x1b[{final_ch}").into_bytes()
    }
}

fn encode_ss3_or_csi(final_ch: char, mod_param: u8, event_type: Option<u8>) -> Vec<u8> {
    if let Some(et) = event_type {
        format!("\x1b[1;{mod_param}:{et}{final_ch}").into_bytes()
    } else if mod_param > 1 {
        format!("\x1b[1;{mod_param}{final_ch}").into_bytes()
    } else {
        format!("\x1bO{final_ch}").into_bytes()
    }
}

fn encode_csi_tilde(num: u8, mod_param: u8, event_type: Option<u8>) -> Vec<u8> {
    if let Some(et) = event_type {
        format!("\x1b[{num};{mod_param}:{et}~").into_bytes()
    } else if mod_param > 1 {
        format!("\x1b[{num};{mod_param}~").into_bytes()
    } else {
        format!("\x1b[{num}~").into_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rulo_core::config::MacosOptionAsAlt;

    fn default_table() -> KeybindTable {
        KeybindTable::from_config(&rulo_core::config::default_keybinds())
    }

    fn trig(spec: &str) -> KeyTrigger {
        parse_trigger(spec).unwrap()
    }

    #[test]
    fn the_system_hears_about_the_text_cursor_only_when_it_moves() {
        let mut ime = ImeState::default();
        assert!(ime.move_cursor_area((1.0, 2.0, 8.0, 16.0)));
        assert!(!ime.move_cursor_area((1.0, 2.0, 8.0, 16.0)));
        assert!(ime.move_cursor_area((9.0, 2.0, 8.0, 16.0)));
    }

    #[test]
    fn only_font_size_and_cycling_shortcuts_repeat() {
        assert!(shortcut_allows_repeat(&Command::FontSizeIncrease));
        assert!(shortcut_allows_repeat(&Command::FontSizeDecrease));
        assert!(shortcut_allows_repeat(&Command::PrevTab));
        assert!(shortcut_allows_repeat(&Command::NextTab));
        assert!(shortcut_allows_repeat(&Command::CyclePanePrev));
        assert!(shortcut_allows_repeat(&Command::CyclePaneNext));
        // Destructive / spawning shortcuts must fire once per physical press.
        assert!(!shortcut_allows_repeat(&Command::ClosePane));
        assert!(!shortcut_allows_repeat(&Command::CloseTab));
        assert!(!shortcut_allows_repeat(&Command::NewSession));
        assert!(!shortcut_allows_repeat(&Command::SplitVertical));
        assert!(!shortcut_allows_repeat(&Command::FontSizeReset));
    }

    // Pins the macOS default keybinds (Cmd-based); other platforms use ctrl+shift defaults.
    #[cfg(target_os = "macos")]
    #[test]
    fn cmd_w_still_resolves_to_close_pane_once_bound() {
        let table = default_table();
        assert_eq!(
            table.resolve(trig("super+w"), false),
            Some(Command::ClosePane)
        );
    }

    // Pins the macOS default keybinds (Cmd-based); other platforms use ctrl+shift defaults.
    #[cfg(target_os = "macos")]
    #[test]
    fn cmd_equal_and_cmd_plus_increase_font_size_by_default() {
        let table = default_table();
        // Cmd+=
        assert_eq!(
            table.resolve(trig("super+equal"), false),
            Some(Command::FontSizeIncrease)
        );
        // Cmd+Shift+= (logical '+' on US layouts) beats the default equalize binding.
        assert_eq!(
            table.resolve(trig("super+shift+equal"), true),
            Some(Command::FontSizeIncrease)
        );
        // Even when the platform reports only the physical key.
        assert_eq!(
            table.resolve(trig("super+shift+equal"), false),
            Some(Command::FontSizeIncrease)
        );
        // Layouts where '+' needs no shift.
        assert_eq!(
            table.resolve(trig("super+equal"), true),
            Some(Command::FontSizeIncrease)
        );
    }

    // Pins the macOS default keybinds (Cmd-based); other platforms use ctrl+shift defaults.
    #[cfg(target_os = "macos")]
    #[test]
    fn explicit_shift_equal_binding_is_respected() {
        let mut lines = rulo_core::config::default_keybinds();
        lines.push("super+shift+equal=toggle_sidebar".to_string());
        let table = KeybindTable::from_config(&lines);
        assert_eq!(
            table.resolve(trig("super+shift+equal"), true),
            Some(Command::ToggleSidebar)
        );
        assert_eq!(
            table.resolve(trig("super+equal"), false),
            Some(Command::FontSizeIncrease)
        );
    }

    // Pins the macOS default keybinds (Cmd-based); other platforms use ctrl+shift defaults.
    #[cfg(target_os = "macos")]
    #[test]
    fn menu_accelerators_follow_the_keybind_table() {
        let table = default_table();
        let acc = table.accelerators_for(&Command::ClosePane);
        assert_eq!(acc.len(), 1);
        assert_eq!(acc[0].key, "w");
        assert!(acc[0].super_key && !acc[0].shift);

        // Cmd+K and Cmd+L both clear the terminal: both are exposed.
        let keys: Vec<_> = table
            .accelerators_for(&Command::ClearTerminal)
            .into_iter()
            .map(|a| a.key)
            .collect();
        assert_eq!(keys, vec!["k".to_string(), "l".to_string()]);

        // Equalize splits defaults to Cmd+Ctrl+= so it no longer shadows Cmd++.
        let eq = table.accelerators_for(&Command::EqualizeSplits);
        assert_eq!(eq.len(), 1);
        assert!(eq[0].super_key && eq[0].ctrl && !eq[0].shift);

        let rebound = KeybindTable::from_config(&[
            "super+w=unbind".to_string(),
            "super+q=close_pane".to_string(),
        ]);
        let acc = rebound.accelerators_for(&Command::ClosePane);
        assert_eq!(acc.len(), 1);
        assert_eq!(acc[0].key, "q");

        // Unmodified keys must never become menu key equivalents.
        let plain = KeybindTable::from_config(&["a=close_pane".to_string()]);
        assert!(plain.accelerators_for(&Command::ClosePane).is_empty());
    }

    #[test]
    fn option_side_decides_whether_it_acts_as_alt() {
        use MacosOptionAsAlt::*;
        assert!(!option_acts_as_alt(False, true, true));
        assert!(option_acts_as_alt(Left, true, false));
        assert!(!option_acts_as_alt(Left, false, true));
        assert!(option_acts_as_alt(Right, false, true));
        assert!(!option_acts_as_alt(Right, true, false));
        assert!(option_acts_as_alt(True, true, false));
        assert!(option_acts_as_alt(True, false, true));
    }

    #[test]
    fn composed_option_characters_are_typed_not_escaped() {
        // Spanish/LatAm layouts type '@', '[', '#' with Option: they must reach the shell as-is.
        assert_eq!(encode_alt_character("@", false), b"@".to_vec());
        assert_eq!(encode_alt_character("[", false), b"[".to_vec());
        // When Option acts as Alt/Meta, readline gets ESC-prefixed keys (Alt+b, Alt+f, ...).
        assert_eq!(encode_alt_character("b", true), b"\x1bb".to_vec());
    }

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
            Some(&Command::ClearTerminal)
        );
        assert_eq!(
            table.map.get(&parse_trigger("super+alt+digit_3").unwrap()),
            Some(&Command::SelectAgent(2))
        );
        assert_eq!(
            table.map.get(&parse_trigger("super+ctrl+up").unwrap()),
            Some(&Command::PrevProject)
        );
        assert_eq!(
            table.map.get(&parse_trigger("super+k").unwrap()),
            Some(&Command::SendText(vec![0x0c]))
        );
    }

    #[test]
    fn encodes_kitty_csi_u_and_function_key_sequences() {
        assert_eq!(format_csi_u(13, 2, None), b"\x1b[13;2u");
        assert_eq!(format_csi_u(13, 2, Some(3)), b"\x1b[13;2:3u");
        assert_eq!(format_csi_u(27, 1, None), b"\x1b[27u");
        assert_eq!(format_csi_u('v' as u32, 5, None), b"\x1b[118;5u");
        assert_eq!(encode_csi_final('A', true, 1, None), b"\x1bOA");
        assert_eq!(encode_csi_final('A', true, 5, None), b"\x1b[1;5A");
        assert_eq!(encode_ss3_or_csi('P', 1, None), b"\x1bOP");
        assert_eq!(encode_ss3_or_csi('P', 2, None), b"\x1b[1;2P");
        assert_eq!(encode_csi_tilde(15, 1, None), b"\x1b[15~");
        assert_eq!(encode_csi_tilde(15, 5, Some(2)), b"\x1b[15;5:2~");
    }

    #[test]
    fn encodes_macos_cmd_line_navigation_selection_and_deletion() {
        assert_eq!(
            encode_macos_cmd_edit_key(&Key::Named(NamedKey::ArrowLeft), false),
            Some(vec![0x01])
        );
        assert_eq!(
            encode_macos_cmd_edit_key(&Key::Named(NamedKey::ArrowRight), false),
            Some(vec![0x05])
        );
        assert_eq!(
            encode_macos_cmd_edit_key(&Key::Named(NamedKey::ArrowLeft), true),
            Some(b"\x1b[1;2H".to_vec())
        );
        assert_eq!(
            encode_macos_cmd_edit_key(&Key::Named(NamedKey::ArrowRight), true),
            Some(b"\x1b[1;2F".to_vec())
        );
        assert_eq!(
            encode_macos_cmd_edit_key(&Key::Named(NamedKey::Backspace), false),
            Some(vec![0x15])
        );
        assert_eq!(
            encode_macos_cmd_edit_key(&Key::Named(NamedKey::Delete), false),
            Some(vec![0x0b])
        );
    }
    #[test]
    fn ime_preedit_tracks_text_and_clears_on_commit() {
        let mut ime = ImeState::default();
        assert!(!ime.has_preedit());
        ime.on_preedit("ni".into(), Some((2, 2)));
        assert!(ime.has_preedit());
        assert_eq!(ime.preedit(), "ni");
        let now = std::time::Instant::now();
        assert_eq!(ime.on_commit("你".into(), now), Some("你".to_string()));
        assert!(!ime.has_preedit());
        assert_eq!(ime.on_commit(String::new(), now), None);
    }

    #[test]
    fn ime_suppresses_keys_while_composing_and_duplicate_of_commit() {
        let mut ime = ImeState::default();
        let t0 = std::time::Instant::now();
        assert!(!ime.should_suppress_key(Some("a"), t0));
        ime.on_preedit("ka".into(), None);
        assert!(ime.should_suppress_key(None, t0));
        assert!(ime.should_suppress_key(Some("a"), t0));
        ime.on_commit("か".into(), t0);
        let soon = t0 + std::time::Duration::from_millis(10);
        assert!(ime.should_suppress_key(Some("か"), soon));
        // one-shot: the same text typed again is real input
        assert!(!ime.should_suppress_key(Some("か"), soon));
        // stale commit never swallows later typing
        ime.on_commit("a".into(), t0);
        let late = t0 + std::time::Duration::from_secs(1);
        assert!(!ime.should_suppress_key(Some("a"), late));
    }

    #[test]
    fn ime_disabled_drops_preedit() {
        let mut ime = ImeState::default();
        ime.on_enabled();
        ime.on_preedit("x".into(), None);
        ime.on_disabled();
        assert!(!ime.has_preedit());
    }

    #[test]
    fn plain_and_option_as_alt_typing_bytes_unchanged_without_ime() {
        let mut ime = ImeState::default();
        assert!(!ime.should_suppress_key(Some("b"), std::time::Instant::now()));
        assert_eq!(encode_alt_character("b", true), vec![0x1b, b'b']);
        assert_eq!(encode_alt_character("å", false), "å".as_bytes().to_vec());
    }
}
