use ret_core::NavDirection;
use winit::event::KeyEvent;
use winit::keyboard::{Key, ModifiersState, NamedKey};

#[derive(Debug, Clone, Copy)]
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
    // Agents & Sidebar
    ToggleSidebar,
    FocusSearch,
    NextAgent,
    PrevAgent,
    JumpWaitingAgent,
    // Clipboard, Terminal & Window
    CopySelection,
    PasteClipboard,
    ClearTerminal,
    ToggleFullscreen,
    // Settings & Notifications
    OpenSettings,
    ReloadConfig,
    TestNotification,
    FontSizeIncrease,
    FontSizeDecrease,
    FontSizeReset,
}

pub fn match_shortcut(event: &KeyEvent, mods: ModifiersState) -> Option<AppShortcut> {
    if !mods.super_key() {
        return None;
    }
    let shift = mods.shift_key();
    let alt = mods.alt_key();
    let ctrl = mods.control_key();

    match &event.logical_key {
        Key::Named(NamedKey::Enter) => {
            if shift && !alt && !ctrl {
                return Some(AppShortcut::ToggleZoomPane);
            }
            if !shift && !alt && !ctrl {
                return Some(AppShortcut::ToggleFullscreen);
            }
            None
        }
        Key::Named(NamedKey::ArrowLeft) => {
            if ctrl && !alt {
                Some(AppShortcut::ResizeSplit(NavDirection::Left))
            } else if alt && !ctrl {
                Some(AppShortcut::FocusSpatial(NavDirection::Left))
            } else {
                None
            }
        }
        Key::Named(NamedKey::ArrowRight) => {
            if ctrl && !alt {
                Some(AppShortcut::ResizeSplit(NavDirection::Right))
            } else if alt && !ctrl {
                Some(AppShortcut::FocusSpatial(NavDirection::Right))
            } else {
                None
            }
        }
        Key::Named(NamedKey::ArrowUp) => {
            if ctrl && !alt {
                Some(AppShortcut::ResizeSplit(NavDirection::Up))
            } else if alt && !ctrl {
                Some(AppShortcut::FocusSpatial(NavDirection::Up))
            } else {
                None
            }
        }
        Key::Named(NamedKey::ArrowDown) => {
            if ctrl && !alt {
                Some(AppShortcut::ResizeSplit(NavDirection::Down))
            } else if alt && !ctrl {
                Some(AppShortcut::FocusSpatial(NavDirection::Down))
            } else {
                None
            }
        }
        Key::Character(s) => match s.to_ascii_lowercase().as_str() {
            "," if !alt && !ctrl && !shift => Some(AppShortcut::OpenSettings),
            "," if !alt && !ctrl && shift => Some(AppShortcut::ReloadConfig),
            "=" if shift && !alt && !ctrl => Some(AppShortcut::EqualizeSplits),
            "+" | "=" if !alt && !ctrl => Some(AppShortcut::FontSizeIncrease),
            "-" | "_" if !alt && !ctrl => Some(AppShortcut::FontSizeDecrease),
            "0" if !alt && !ctrl && !shift => Some(AppShortcut::FontSizeReset),
            "t" if !alt && !ctrl => Some(AppShortcut::NewSession),
            "w" if !alt && !ctrl && !shift => Some(AppShortcut::ClosePane),
            "w" if !alt && !ctrl && shift => Some(AppShortcut::CloseTab),
            "d" if !alt && !ctrl && !shift => Some(AppShortcut::SplitVertical),
            "d" if !alt && !ctrl && shift => Some(AppShortcut::SplitHorizontal),
            "[" | "{" if shift && !alt && !ctrl => Some(AppShortcut::PrevTab),
            "]" | "}" if shift && !alt && !ctrl => Some(AppShortcut::NextTab),
            "[" if !shift && !alt && !ctrl => Some(AppShortcut::CyclePanePrev),
            "]" if !shift && !alt && !ctrl => Some(AppShortcut::CyclePaneNext),
            "b" if !alt && !ctrl && !shift => Some(AppShortcut::ToggleSidebar),
            "f" if !alt && !ctrl && !shift => Some(AppShortcut::FocusSearch),
            "j" if alt && !ctrl => Some(AppShortcut::NextAgent),
            "k" if alt && !ctrl => Some(AppShortcut::PrevAgent),
            "a" if shift && !alt && !ctrl => Some(AppShortcut::JumpWaitingAgent),
            "c" if !alt && !ctrl && !shift => Some(AppShortcut::CopySelection),
            "v" if !alt && !ctrl && !shift => Some(AppShortcut::PasteClipboard),
            "k" if !alt && !ctrl && !shift => Some(AppShortcut::ClearTerminal),
            "n" if shift && !alt && !ctrl => Some(AppShortcut::TestNotification),
            "1" if !alt && !ctrl => Some(AppShortcut::SelectTab(0)),
            "2" if !alt && !ctrl => Some(AppShortcut::SelectTab(1)),
            "3" if !alt && !ctrl => Some(AppShortcut::SelectTab(2)),
            "4" if !alt && !ctrl => Some(AppShortcut::SelectTab(3)),
            "5" if !alt && !ctrl => Some(AppShortcut::SelectTab(4)),
            "6" if !alt && !ctrl => Some(AppShortcut::SelectTab(5)),
            "7" if !alt && !ctrl => Some(AppShortcut::SelectTab(6)),
            "8" if !alt && !ctrl => Some(AppShortcut::SelectTab(7)),
            "9" if !alt && !ctrl => Some(AppShortcut::SelectTab(8)),
            _ => None,
        },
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
