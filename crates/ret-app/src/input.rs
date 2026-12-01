use winit::event::KeyEvent;
use winit::keyboard::{Key, ModifiersState, NamedKey};

#[derive(Debug, Clone)]
pub enum AppShortcut {
    NewSession,
    ClosePane,
    SplitVertical,
    SplitHorizontal,
    ToggleSidebar,
    FocusSearch,
    SelectTab(usize),
    CyclePaneNext,
    CyclePanePrev,
    PasteClipboard,
    ClearTerminal,
    TestNotification,
}

pub fn match_shortcut(event: &KeyEvent, mods: ModifiersState) -> Option<AppShortcut> {
    if !mods.super_key() {
        return None;
    }
    let shift = mods.shift_key();
    let alt = mods.alt_key();

    match &event.logical_key {
        Key::Character(s) => match s.to_ascii_lowercase().as_str() {
            "t" if !alt => Some(AppShortcut::NewSession),
            "w" if !alt && !shift => Some(AppShortcut::ClosePane),
            "d" if !alt && !shift => Some(AppShortcut::SplitVertical),
            "d" if !alt && shift => Some(AppShortcut::SplitHorizontal),
            "b" if !alt && !shift => Some(AppShortcut::ToggleSidebar),
            "f" if !alt && !shift => Some(AppShortcut::FocusSearch),
            "v" if !alt && !shift => Some(AppShortcut::PasteClipboard),
            "k" if !alt && !shift => Some(AppShortcut::ClearTerminal),
            "n" if shift && !alt => Some(AppShortcut::TestNotification),
            "1" => Some(AppShortcut::SelectTab(0)),
            "2" => Some(AppShortcut::SelectTab(1)),
            "3" => Some(AppShortcut::SelectTab(2)),
            "4" => Some(AppShortcut::SelectTab(3)),
            "5" => Some(AppShortcut::SelectTab(4)),
            "6" => Some(AppShortcut::SelectTab(5)),
            "7" => Some(AppShortcut::SelectTab(6)),
            "8" => Some(AppShortcut::SelectTab(7)),
            "9" => Some(AppShortcut::SelectTab(8)),
            _ => None,
        },
        Key::Named(NamedKey::ArrowLeft) if alt => Some(AppShortcut::CyclePanePrev),
        Key::Named(NamedKey::ArrowRight) if alt => Some(AppShortcut::CyclePaneNext),
        Key::Named(NamedKey::ArrowUp) if alt => Some(AppShortcut::CyclePanePrev),
        Key::Named(NamedKey::ArrowDown) if alt => Some(AppShortcut::CyclePaneNext),
        _ => None,
    }
}

/// Encodes a winit key event into standard xterm/VT bytes for the PTY.
pub fn encode_key_for_pty(event: &KeyEvent, mods: ModifiersState) -> Option<Vec<u8>> {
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
                NamedKey::Space => b" ",
                NamedKey::ArrowUp => {
                    if alt {
                        b"\x1b[1;3A"
                    } else if ctrl {
                        b"\x1b[1;5A"
                    } else {
                        b"\x1b[A"
                    }
                }
                NamedKey::ArrowDown => {
                    if alt {
                        b"\x1b[1;3B"
                    } else if ctrl {
                        b"\x1b[1;5B"
                    } else {
                        b"\x1b[B"
                    }
                }
                NamedKey::ArrowRight => {
                    if alt {
                        b"\x1b[1;3C"
                    } else if ctrl {
                        b"\x1b[1;5C"
                    } else {
                        b"\x1b[C"
                    }
                }
                NamedKey::ArrowLeft => {
                    if alt {
                        b"\x1b[1;3D"
                    } else if ctrl {
                        b"\x1b[1;5D"
                    } else {
                        b"\x1b[D"
                    }
                }
                NamedKey::Home => b"\x1b[H",
                NamedKey::End => b"\x1b[F",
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
                    _ => None,
                };
                if let Some(byte) = code {
                    return Some(vec![byte]);
                }
            }
            // Option acts as Alt (macOS terminal standard)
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
