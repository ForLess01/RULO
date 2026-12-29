#[cfg(not(target_os = "macos"))]
pub mod desktop;
#[cfg(target_os = "macos")]
pub mod macos;
pub mod sound;

use rulo_agents::NotificationAction;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NotificationAuthStatus {
    #[default]
    Unknown,
    /// Running outside a macOS `.app` bundle (audio works, banners require `dist/RULO.app`).
    Unbundled,
    /// System has not asked the user for notification permission yet.
    NotDetermined,
    /// Authorized and banners/alerts are enabled.
    Authorized,
    /// Authorized in macOS, but alert style is set to None or alerts are disabled.
    BannersDisabled,
    /// Explicitly denied or rejected by macOS (`usernoted`).
    Denied,
}

impl NotificationAuthStatus {
    pub fn blocks_banners(self) -> bool {
        matches!(self, Self::Denied | Self::BannersDisabled | Self::Unbundled)
    }

    pub fn needs_system_settings(self) -> bool {
        matches!(self, Self::Denied | Self::BannersDisabled)
    }
}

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
    /// Emitted when async macOS `UNUserNotificationCenter` settings/auth state changes.
    AuthStatusChanged(NotificationAuthStatus),
}

#[cfg(not(target_os = "macos"))]
pub use desktop::{RuloNotifier, open_notification_settings};
#[cfg(target_os = "macos")]
pub use macos::{RuloNotifier, open_notification_settings};

pub use sound::{
    AVAILABLE_SOUND_PRESETS, play_sound_async, play_sound_configured, resolve_sound_path,
    resolve_sound_path_with_override,
};

/// `title · subtitle`, without a dangling separator when either side is blank.
#[allow(dead_code)]
pub(crate) fn join_summary(title: &str, subtitle: &str) -> String {
    let (t, st) = (title.trim(), subtitle.trim());
    match (t.is_empty(), st.is_empty()) {
        (_, true) => t.to_string(),
        (true, false) => st.to_string(),
        (false, false) => format!("{t} · {st}"),
    }
}

/// Plan stored for one delivered banner, keyed by its notification request id.
#[allow(dead_code)]
#[derive(Clone)]
pub(crate) struct PlanEntry<P> {
    pub pane_id: String,
    pub category_id: Option<String>,
    pub plan: P,
}

/// Bounded map of request id -> plan so each banner acts on its own plan.
#[allow(dead_code)]
pub(crate) struct PlanStore<P> {
    cap: usize,
    order: std::collections::VecDeque<String>,
    map: std::collections::HashMap<String, PlanEntry<P>>,
}

#[allow(dead_code)]
impl<P: Clone> PlanStore<P> {
    pub fn new(cap: usize) -> Self {
        Self {
            cap: cap.max(1),
            order: Default::default(),
            map: Default::default(),
        }
    }

    pub fn insert(
        &mut self,
        request_id: &str,
        pane_id: &str,
        category_id: Option<String>,
        plan: P,
    ) {
        self.remove(request_id);
        self.order.push_back(request_id.to_string());
        self.map.insert(
            request_id.to_string(),
            PlanEntry {
                pane_id: pane_id.to_string(),
                category_id,
                plan,
            },
        );
        while self.order.len() > self.cap {
            if let Some(old) = self.order.pop_front() {
                self.map.remove(&old);
            }
        }
    }

    pub fn get(&self, request_id: &str) -> Option<PlanEntry<P>> {
        self.map.get(request_id).cloned()
    }

    pub fn remove(&mut self, request_id: &str) {
        if self.map.remove(request_id).is_some() {
            self.order.retain(|id| id != request_id);
        }
    }

    pub fn remove_pane(&mut self, pane_id: &str) {
        self.map.retain(|_, e| e.pane_id != pane_id);
        let map = &self.map;
        self.order.retain(|id| map.contains_key(id));
    }

    pub fn category_ids(&self) -> std::collections::HashSet<String> {
        self.map
            .values()
            .filter_map(|e| e.category_id.clone())
            .collect()
    }
}

/// Stable category id for an action signature (action ids + labels + reply labels + placeholder).
#[allow(dead_code)]
pub(crate) fn category_signature(
    actions: &[(&str, &str)],
    reply_placeholder: Option<&str>,
    reply_labels: (&str, &str),
) -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    actions.hash(&mut h);
    reply_placeholder.hash(&mut h);
    if reply_placeholder.is_some() {
        reply_labels.hash(&mut h);
    }
    format!("rulo.cat.{:016x}", h.finish())
}

/// Drops the oldest registered categories above `max` that no live banner uses
/// (never `current`). Returns the removed ids.
#[allow(dead_code)]
pub(crate) fn prune_categories(
    order: &mut Vec<String>,
    in_use: &std::collections::HashSet<String>,
    current: &str,
    max: usize,
) -> Vec<String> {
    let mut removed = Vec::new();
    let mut i = 0;
    while order.len() > max && i < order.len() {
        if order[i] != current && !in_use.contains(&order[i]) {
            removed.push(order.remove(i));
        } else {
            i += 1;
        }
    }
    removed
}

/// Resolves a notification reply/action against its stored plan entry.
/// Returns `None` when the plan was already dismissed, superseded, or evicted so stale
/// banners can never inject text or keystrokes into a pane.
#[allow(dead_code)]
pub(crate) fn resolve_plan_callback(
    pane_id: String,
    action_id: &str,
    reply_action_id: &str,
    reply_text: Option<String>,
    plan: Option<rulo_agents::PromptPlan>,
) -> Option<NotifyCallbackEvent> {
    let plan = plan?;
    if action_id == reply_action_id {
        let text = reply_text?;
        if text.trim().is_empty() {
            return None;
        }
        return Some(NotifyCallbackEvent::QuickReply {
            pane_id,
            text,
            prefix_keys: plan.reply_prefix_keys,
            is_blocked_plan: plan.kind.is_blocked_kind(),
        });
    }
    let is_blocked_plan = plan.kind.is_blocked_kind();
    plan.actions
        .into_iter()
        .find(|a| a.id == action_id)
        .map(|action| NotifyCallbackEvent::ExecuteAction {
            pane_id,
            action,
            is_blocked_plan,
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn summary_has_no_trailing_separator_for_empty_subtitle() {
        assert_eq!(join_summary("Claude", ""), "Claude");
        assert_eq!(join_summary("Claude", "  "), "Claude");
        assert_eq!(join_summary("Claude", "Blocked"), "Claude · Blocked");
        assert_eq!(join_summary("", "Blocked"), "Blocked");
    }

    #[test]
    fn plan_store_resolves_each_request_to_its_own_plan() {
        let mut s: PlanStore<&str> = PlanStore::new(8);
        s.insert("r1", "pane", Some("cat".into()), "old");
        s.insert("r2", "pane", Some("cat".into()), "new");
        assert_eq!(s.get("r1").map(|e| e.plan), Some("old"));
        assert_eq!(s.get("r2").map(|e| e.plan), Some("new"));
        s.remove("r1");
        assert!(s.get("r1").is_none());
        assert!(s.get("r2").is_some());
    }

    #[test]
    fn plan_store_is_bounded_and_removes_by_pane() {
        let mut s: PlanStore<u8> = PlanStore::new(2);
        s.insert("a", "p1", None, 1);
        s.insert("b", "p2", None, 2);
        s.insert("c", "p1", None, 3);
        assert!(s.get("a").is_none());
        s.remove_pane("p1");
        assert!(s.get("c").is_none());
        assert!(s.get("b").is_some());
    }

    #[test]
    fn category_signature_dedupes_identical_actions_only() {
        let a = [("opt_1", "Yes"), ("opt_2", "No")];
        let b = [("opt_1", "Yes"), ("opt_3", "No")];
        let en = ("Reply", "Send");
        let es = ("Responder", "Enviar");
        assert_eq!(
            category_signature(&a, None, en),
            category_signature(&a, None, en)
        );
        assert_ne!(
            category_signature(&a, None, en),
            category_signature(&b, None, en)
        );
        assert_ne!(
            category_signature(&a, None, en),
            category_signature(&a, Some("Reply"), en)
        );
        assert_ne!(
            category_signature(&a, Some("Reply"), en),
            category_signature(&a, Some("Reply"), es)
        );
    }

    #[test]
    fn prune_keeps_categories_in_use_and_current() {
        let mut order: Vec<String> = ["a", "b", "c", "d"].iter().map(|s| s.to_string()).collect();
        let in_use: HashSet<String> = ["a".to_string()].into();
        let removed = prune_categories(&mut order, &in_use, "d", 2);
        assert_eq!(removed, vec!["b".to_string(), "c".to_string()]);
        assert_eq!(order, vec!["a".to_string(), "d".to_string()]);
    }

    #[test]
    fn stale_quick_reply_without_plan_is_dropped() {
        let ev = resolve_plan_callback(
            "pane-1".into(),
            "rulo.reply",
            "rulo.reply",
            Some("rm -rf /".into()),
            None,
        );
        assert!(ev.is_none());
    }

    #[test]
    fn live_quick_reply_preserves_plan_blocked_flag_and_prefix_keys() {
        let plan = rulo_agents::PromptPlan {
            kind: rulo_agents::PromptPlanKind::TuiMenu,
            actions: Vec::new(),
            reply_placeholder: Some("Type your reply...".into()),
            reply_prefix_keys: vec!["esc".into()],
            timeout_secs: 60,
        };
        let ev = resolve_plan_callback(
            "pane-1".into(),
            "rulo.reply",
            "rulo.reply",
            Some("continue".into()),
            Some(plan),
        );
        match ev {
            Some(NotifyCallbackEvent::QuickReply {
                pane_id,
                text,
                prefix_keys,
                is_blocked_plan,
            }) => {
                assert_eq!(pane_id, "pane-1");
                assert_eq!(text, "continue");
                assert_eq!(prefix_keys, vec!["esc"]);
                assert!(is_blocked_plan);
            }
            other => panic!("expected QuickReply, got {other:?}"),
        }
    }

    #[test]
    fn notification_auth_status_flags_system_settings_and_banner_blocks() {
        use NotificationAuthStatus::*;
        assert!(!Unknown.blocks_banners());
        assert!(!NotDetermined.blocks_banners());
        assert!(!Authorized.blocks_banners());
        assert!(Unbundled.blocks_banners());
        assert!(!Unbundled.needs_system_settings());
        assert!(Denied.blocks_banners());
        assert!(Denied.needs_system_settings());
        assert!(BannersDisabled.blocks_banners());
        assert!(BannersDisabled.needs_system_settings());
    }
}
