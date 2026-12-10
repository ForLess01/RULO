#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(not(target_os = "macos"))]
pub mod desktop;
pub mod sound;

use rulo_agents::NotificationAction;

#[derive(Debug, Clone)]
pub enum NotifyCallbackEvent {
    FocusPane {
        pane_id: String,
    },
    ExecuteAction {
        pane_id: String,
        action: NotificationAction,
        is_blocked_plan: bool,
    },
    QuickReply {
        pane_id: String,
        text: String,
        prefix_keys: Vec<String>,
        is_blocked_plan: bool,
    },
}

#[cfg(target_os = "macos")]
pub use macos::{open_macos_notification_settings, RuloNotifier};
#[cfg(not(target_os = "macos"))]
pub use desktop::{open_macos_notification_settings, RuloNotifier};

pub use sound::{
    play_sound_async, play_sound_configured, resolve_sound_path, resolve_sound_path_with_override,
    AVAILABLE_SOUND_PRESETS,
};
