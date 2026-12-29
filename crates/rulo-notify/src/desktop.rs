//! Native desktop notification backend for Linux (XDG D-Bus via `zbus`) and Windows 11 (WinRT Toast).

use crate::NotifyCallbackEvent;
use crate::sound::play_sound_configured;
use notify_rust::{Notification, Timeout, Urgency};
use parking_lot::Mutex;
use rulo_agents::{AgentNotificationEvent, NotificationAction, NotificationTransition};
use std::collections::HashMap;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

/// Opens the OS notification settings panel on Linux or Windows 11.
pub fn open_notification_settings() -> bool {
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

/// Upper bound for how long a blocked-agent notification (and its waiter thread) lives.
const BLOCKED_TIMEOUT_MS: u32 = 10 * 60 * 1000;
/// Cap concurrent `wait_for_action` threads so a burst of notifications never exhausts OS threads.
const MAX_ACTIVE_WAITERS: usize = 32;

struct WaiterGuard {
    active_waiters: Arc<AtomicUsize>,
    active_ids: Arc<Mutex<HashMap<String, u64>>>,
    pane_id: String,
    my_gen: u64,
}

impl Drop for WaiterGuard {
    fn drop(&mut self) {
        self.active_waiters.fetch_sub(1, Ordering::AcqRel);
        let mut map = self.active_ids.lock();
        if map.get(&self.pane_id).copied() == Some(self.my_gen) {
            map.remove(&self.pane_id);
        }
    }
}

pub struct RuloNotifier {
    callback: Arc<dyn Fn(NotifyCallbackEvent) + Send + Sync>,
    active_ids: Arc<Mutex<HashMap<String, u64>>>,
    next_gen: Arc<Mutex<u64>>,
    active_waiters: Arc<AtomicUsize>,
    focus_label: Arc<Mutex<String>>,
}

impl RuloNotifier {
    pub fn init(callback: Arc<dyn Fn(NotifyCallbackEvent) + Send + Sync>) -> Self {
        Self {
            callback,
            active_ids: Arc::new(Mutex::new(HashMap::new())),
            next_gen: Arc::new(Mutex::new(1)),
            active_waiters: Arc::new(AtomicUsize::new(0)),
            focus_label: Arc::new(Mutex::new("Focus".to_string())),
        }
    }

    pub fn set_action_labels(&self, _reply: &str, _send: &str, focus: &str) {
        let mut label = self.focus_label.lock();
        label.clear();
        label.push_str(focus);
    }

    pub fn request_authorization(&self) {}

    pub fn refresh_authorization_status(&self) {}

    pub fn auth_status(&self) -> crate::NotificationAuthStatus {
        crate::NotificationAuthStatus::Authorized
    }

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

        let summary = crate::join_summary(&event.title, &event.subtitle);
        let body = event.body.clone();
        let urgency = match event.transition {
            NotificationTransition::Failed
            | NotificationTransition::RateLimited
            | NotificationTransition::Blocked => Urgency::Critical,
            NotificationTransition::Complete
            | NotificationTransition::Stalled
            | NotificationTransition::Test => Urgency::Normal,
        };
        let timeout = match event.transition {
            // Bounded: wait_for_action blocks its thread until the notification closes, and
            // `Timeout::Never` would pin that thread forever.
            NotificationTransition::Blocked => Timeout::Milliseconds(BLOCKED_TIMEOUT_MS),
            _ => Timeout::Milliseconds(8000),
        };

        let is_blocked_plan = event.plan.kind.is_blocked_kind();
        let actions: Vec<(String, NotificationAction)> = event
            .plan
            .actions
            .iter()
            .take(4)
            .enumerate()
            .map(|(idx, act)| (format!("act_{idx}"), act.clone()))
            .collect();

        let my_gen = {
            let mut g = self.next_gen.lock();
            let id = *g;
            *g = g.wrapping_add(1);
            id
        };
        self.active_ids.lock().insert(event.pane_id.clone(), my_gen);

        let pane_id = event.pane_id.clone();
        let callback = Arc::clone(&self.callback);
        let active_ids = Arc::clone(&self.active_ids);
        let active_waiters = Arc::clone(&self.active_waiters);
        #[cfg(target_os = "linux")]
        let focus_label = self.focus_label.lock().clone();
        let prev_waiters = active_waiters.fetch_add(1, Ordering::AcqRel);
        if prev_waiters >= MAX_ACTIVE_WAITERS {
            active_waiters.fetch_sub(1, Ordering::AcqRel);
            tracing::debug!("skipping notification waiter thread: cap reached");
            return;
        }

        let spawn_res = thread::Builder::new()
            .name("rulo-notify-dispatch".to_string())
            .spawn(move || {
                let _guard = WaiterGuard {
                    active_waiters,
                    active_ids: Arc::clone(&active_ids),
                    pane_id: pane_id.clone(),
                    my_gen,
                };
                let mut notif = Notification::new();
                notif
                    .appname("RULO")
                    .summary(&summary)
                    .body(&body)
                    .urgency(urgency)
                    .timeout(timeout);

                #[cfg(target_os = "linux")]
                {
                    notif.action("default", &focus_label);
                }
                for (id, act) in &actions {
                    notif.action(id, &act.label);
                }

                match notif.show() {
                    Ok(handle) => {
                        handle.wait_for_action(|action_id| {
                            // Ignore stale notifications if pane was already dismissed/replaced.
                            let still_active =
                                active_ids.lock().get(&pane_id).copied() == Some(my_gen);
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
                            if let Some((_, act)) = actions.iter().find(|(id, _)| id == action_id) {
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
        if spawn_res.is_err() {
            self.active_waiters.fetch_sub(1, Ordering::AcqRel);
        }
    }

    /// Forgets the pane so a still-visible notification is ignored when acted on.
    ///
    /// notify-rust's `wait_for_action` consumes the handle, so the notification cannot be
    /// closed from here; the waiter thread ends when the server closes it (bounded timeout).
    pub fn dismiss_pane(&self, pane_id: &str) {
        self.active_ids.lock().remove(pane_id);
    }

    pub fn update_dock_badge(&self, _waiting_count: usize) {}

    pub fn request_dock_attention(&self) {}
}
