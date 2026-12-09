pub mod macos;
pub mod sound;

use ret_agents::NotificationAction;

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

pub use macos::{open_macos_notification_settings, RetNotifier};
pub use sound::{
    play_sound_async, play_sound_configured, resolve_sound_path, resolve_sound_path_with_override,
    AVAILABLE_SOUND_PRESETS,
};
