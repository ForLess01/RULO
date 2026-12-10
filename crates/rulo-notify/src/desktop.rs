//! Native desktop notification backend for Linux (XDG D-Bus via `zbus`) and Windows 11 (WinRT Toast).

use crate::sound::play_sound_configured;
use crate::NotifyCallbackEvent;
use notify_rust::{Notification, Timeout, Urgency};
use parking_lot::Mutex;
use rulo_agents::{AgentNotificationEvent, NotificationAction, NotificationTransition};
use std::collections::HashMap;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::thread;

/// Opens the OS notification settings panel on Linux or Windows 11.
pub fn open_macos_notification_settings() -> bool {
    #[cfg(target_os = "windows")]
    {
        Command::new("cmd")
            .args(["/C", "start", "", "ms-settings:notifications"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .is_ok()
    }
    #[cfg(target_os = "linux")]
    {
        for (cmd, args) in [
            ("gnome-control-center", &["notifications"][..]),
            ("systemsettings", &["kcm_notifications"][..]),
            ("systemsettings5", &["kcm_notifications"][..]),
        ] {
            if Command::new(cmd)
                .args(args)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .is_ok()
            {
                return true;
            }
        }
        false
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        false
    }
}

pub struct RuloNotifier {
    callback: Arc<dyn Fn(NotifyCallbackEvent) + Send + Sync>,
    active_ids: Arc<Mutex<HashMap<String, u64>>>,
    next_gen: Arc<Mutex<u64>>,
}

impl RuloNotifier {
    pub fn init(callback: Arc<dyn Fn(NotifyCallbackEvent) + Send + Sync>) -> Self {
        Self {
            callback,
            active_ids: Arc::new(Mutex::new(HashMap::new())),
            next_gen: Arc::new(Mutex::new(1)),
        }
    }

    pub fn refresh_authorization_status(&self) {}

    pub fn is_permission_denied(&self) -> bool {
        false
    }

    pub fn is_bundled(&self) -> bool {
        true
    }

    pub fn deliver(&self, event: &AgentNotificationEvent, play_sound: bool, sound_volume: f32) {
        self.deliver_with_sound_opts(event, play_sound, sound_volume, 1, None);
    }

    pub fn deliver_with_sound_opts(
        &self,
        event: &AgentNotificationEvent,
        play_sound: bool,
        sound_volume: f32,
        sound_repeat: u8,
        custom_sound: Option<&str>,
    ) {
        if play_sound {
            play_sound_configured(
                event.agent,
                event.transition,
                sound_volume,
                sound_repeat,
                custom_sound,
            );
        }

        let summary = format!("{} · {}", event.title, event.subtitle);
        let body = event.body.clone();
        let urgency = match event.transition {
            NotificationTransition::Failed
            | NotificationTransition::RateLimited
            | NotificationTransition::Blocked => Urgency::Critical,
            NotificationTransition::Complete => Urgency::Normal,
        };
        let timeout = match event.transition {
            NotificationTransition::Blocked => Timeout::Never,
            _ => Timeout::Milliseconds(8000),
        };

        let is_blocked_plan = event.transition == NotificationTransition::Blocked;
        let actions: Vec<(String, NotificationAction)> = event
            .prompt_plan
            .as_ref()
            .map(|plan| {
                plan.actions
                    .iter()
                    .take(4)
                    .enumerate()
                    .map(|(idx, act)| (format!("act_{idx}"), act.clone()))
                    .collect()
            })
            .unwrap_or_default();

        let my_gen = {
            let mut g = self.next_gen.lock();
            let id = *g;
            *g = g.wrapping_add(1);
            id
        };
        self.active_ids
            .lock()
            .insert(event.pane_id.clone(), my_gen);

        let pane_id = event.pane_id.clone();
        let callback = Arc::clone(&self.callback);
        let active_ids = Arc::clone(&self.active_ids);

        let _ = thread::Builder::new()
            .name("rulo-notify-dispatch".to_string())
            .spawn(move || {
                let mut notif = Notification::new();
                notif
                    .appname("RULO")
                    .summary(&summary)
                    .body(&body)
                    .urgency(urgency)
                    .timeout(timeout);

                #[cfg(target_os = "linux")]
                {
                    notif.action("default", "Focus");
                }
                for (id, act) in &actions {
                    notif.action(id, &act.label);
                }

                match notif.show() {
                    Ok(handle) => {
                        handle.wait_for_action(|action_id| {
                            // Ignore stale notifications if pane was already dismissed/replaced.
                            let still_active = active_ids
                                .lock()
                                .get(&pane_id)
                                .copied()
                                == Some(my_gen);
                            if !still_active {
                                return;
                            }
                            if action_id == "__closed" {
                                return;
                            }
                            if action_id == "default" || action_id.is_empty() {
                                (callback)(NotifyCallbackEvent::FocusPane {
                                    pane_id: pane_id.clone(),
                                });
                                return;
                            }
                            if let Some((_, act)) =
                                actions.iter().find(|(id, _)| id == action_id)
                            {
                                (callback)(NotifyCallbackEvent::ExecuteAction {
                                    pane_id: pane_id.clone(),
                                    action: act.clone(),
                                    is_blocked_plan,
                                });
                            } else {
                                (callback)(NotifyCallbackEvent::FocusPane {
                                    pane_id: pane_id.clone(),
                                });
                            }
                        });
                    }
                    Err(err) => {
                        tracing::debug!("desktop notification delivery failed: {}", err);
                    }
                }
            });
    }

    pub fn dismiss_pane(&self, pane_id: &str) {
        self.active_ids.lock().remove(pane_id);
    }

    pub fn update_dock_badge(&self, _waiting_count: usize) {}

    pub fn request_dock_attention(&self) {}
}
