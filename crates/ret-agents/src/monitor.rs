use crate::detector::{
    agent_is_accepting_input, build_prompt_plan, detect_terminal_failure,
    detect_terminal_rate_limit, extract_smart_preview, format_subtitle, format_title,
};
use crate::types::{
    AgentKind, AgentNotificationEvent, AgentStatus, NotificationTransition, PaneAgentSnapshot,
};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

const AGENT_READY_DELAY: Duration = Duration::from_millis(750);
const AGENT_READY_RECHECK: Duration = Duration::from_millis(1000);

#[derive(Debug, Clone)]
pub enum MonitorEffect {
    Notify(AgentNotificationEvent),
    Dismiss(String),
}

#[derive(Debug, Clone)]
struct PendingCompletion {
    next_check: Instant,
    started_at: Instant,
    project: String,
    agent: AgentKind,
}

#[derive(Debug, Default)]
pub struct AgentMonitor {
    previous_status: HashMap<String, AgentStatus>,
    working_started: HashMap<String, Instant>,
    pending_completions: HashMap<String, PendingCompletion>,
    active_notifications: HashSet<String>,
}

impl AgentMonitor {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn evaluate_pane(
        &mut self,
        snap: &PaneAgentSnapshot,
        is_actively_viewed: bool,
        now: Instant,
    ) -> Vec<MonitorEffect> {
        let mut effects = Vec::new();
        let pane_id = &snap.pane_id;

        // Auto-dismiss as soon as the user actively looks at this pane
        if is_actively_viewed && self.active_notifications.remove(pane_id) {
            effects.push(MonitorEffect::Dismiss(pane_id.clone()));
        }

        if !snap.agent.is_ai_agent() {
            self.previous_status.insert(pane_id.clone(), snap.status);
            return effects;
        }

        let old_status = self.previous_status.insert(pane_id.clone(), snap.status);

        // First observation of this pane
        let Some(old_status) = old_status else {
            if snap.status == AgentStatus::Working {
                self.working_started.insert(pane_id.clone(), now);
            }
            return effects;
        };

        // Transition into Working -> start duration timer & clear stale notifications
        if snap.status == AgentStatus::Working && old_status != AgentStatus::Working {
            self.working_started.insert(pane_id.clone(), now);
            self.pending_completions.remove(pane_id);
            if self.active_notifications.remove(pane_id) {
                effects.push(MonitorEffect::Dismiss(pane_id.clone()));
            }
        }

        // Transition into Blocked or RateLimited -> full notify when unfocused, sound-only when viewed
        if matches!(snap.status, AgentStatus::Blocked | AgentStatus::RateLimited)
            && old_status != snap.status
        {
            self.pending_completions.remove(pane_id);
            let duration = self
                .working_started
                .remove(pane_id)
                .map(|start| now.saturating_duration_since(start).as_secs_f64());

            let transition = if snap.status == AgentStatus::RateLimited
                || detect_terminal_rate_limit(&snap.screen_text)
            {
                NotificationTransition::RateLimited
            } else {
                NotificationTransition::Blocked
            };
            let mut event = self.build_event(snap, transition, duration);
            event.sound_only = is_actively_viewed;
            effects.push(MonitorEffect::Notify(event));
            if !is_actively_viewed {
                self.active_notifications.insert(pane_id.clone());
            }
            return effects;
        }

        // Transition from Working -> Done / Idle / Failed: settle for 750ms before confirming
        if old_status == AgentStatus::Working
            && matches!(
                snap.status,
                AgentStatus::Done | AgentStatus::Idle | AgentStatus::Failed
            )
        {
            let started_at = self.working_started.remove(pane_id).unwrap_or(now);
            self.pending_completions.insert(
                pane_id.clone(),
                PendingCompletion {
                    next_check: now + AGENT_READY_DELAY,
                    started_at,
                    project: snap.project.clone(),
                    agent: snap.agent,
                },
            );
        }

        // Check pending completion settle timer
        if let Some(pending) = self.pending_completions.get_mut(pane_id) {
            if now >= pending.next_check {
                let ready = agent_is_accepting_input(pending.agent, &snap.screen_text)
                    || snap.status == AgentStatus::Failed;
                if ready {
                    let pending = self.pending_completions.remove(pane_id).unwrap();
                    let duration_secs = now.saturating_duration_since(pending.started_at).as_secs_f64();
                    let duration = Some(duration_secs);
                    let transition = if detect_terminal_rate_limit(&snap.screen_text) {
                        NotificationTransition::RateLimited
                    } else if snap.status == AgentStatus::Failed
                        || detect_terminal_failure(&snap.screen_text)
                    {
                        NotificationTransition::Failed
                    } else {
                        NotificationTransition::Complete
                    };
                    // When unfocused: full banner + sound. When actively viewed: play sound cue
                    // for failures/rate limits or any real turn lasting >= 1.5s.
                    let should_emit = !is_actively_viewed
                        || transition != NotificationTransition::Complete
                        || duration_secs >= 1.5;
                    if should_emit {
                        let mut event = self.build_event(snap, transition, duration);
                        if event.title.is_empty() {
                            event.title = format_title(
                                transition,
                                pending.agent,
                                Some(&pending.project),
                                duration,
                            );
                        }
                        event.sound_only = is_actively_viewed;
                        effects.push(MonitorEffect::Notify(event));
                        if !is_actively_viewed {
                            self.active_notifications.insert(pane_id.clone());
                        }
                    }
                } else {
                    pending.next_check = now + AGENT_READY_RECHECK;
                }
            }
        }

        effects
    }

    pub fn remove_pane(&mut self, pane_id: &str) -> Option<MonitorEffect> {
        self.previous_status.remove(pane_id);
        self.working_started.remove(pane_id);
        self.pending_completions.remove(pane_id);
        if self.active_notifications.remove(pane_id) {
            Some(MonitorEffect::Dismiss(pane_id.to_string()))
        } else {
            None
        }
    }

    fn build_event(
        &self,
        snap: &PaneAgentSnapshot,
        transition: NotificationTransition,
        duration: Option<f64>,
    ) -> AgentNotificationEvent {
        let (preview, question) = extract_smart_preview(&snap.screen_text, transition, snap.agent);
        let plan = build_prompt_plan(
            transition,
            &snap.screen_text,
            preview.as_deref(),
            question.as_deref(),
            snap.agent,
        );
        let title = format_title(transition, snap.agent, Some(&snap.project), duration);
        let subtitle = format_subtitle(transition, question.as_deref(), Some(&plan));
        let body = preview.unwrap_or_else(|| match transition {
            NotificationTransition::Blocked => "The agent is waiting for input or approval.".to_string(),
            NotificationTransition::RateLimited => "API rate limit or quota exceeded.".to_string(),
            NotificationTransition::Failed => "The task or command failed with an error.".to_string(),
            NotificationTransition::Complete => "The response is ready to review.".to_string(),
            NotificationTransition::Test => "Native RULO notification test.".to_string(),
        });

        AgentNotificationEvent {
            pane_id: snap.pane_id.clone(),
            agent: snap.agent,
            transition,
            title,
            subtitle,
            body,
            plan,
            duration_secs: duration,
            sound_only: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emits_complete_after_settle_delay_and_auto_dismisses_on_focus() {
        let mut monitor = AgentMonitor::new();
        let t0 = Instant::now();

        let working = PaneAgentSnapshot {
            pane_id: "pane-1".to_string(),
            agent: AgentKind::Claude,
            status: AgentStatus::Working,
            project: "RULO".to_string(),
            screen_text: "Running cargo build...\nesc to cancel".to_string(),
            title: "Claude Code".to_string(),
        };
        assert!(monitor.evaluate_pane(&working, false, t0).is_empty());

        let done = PaneAgentSnapshot {
            status: AgentStatus::Done,
            screen_text: "Build succeeded.\n❯ ".to_string(),
            ..working.clone()
        };
        // Immediately after transition: still settling
        assert!(monitor
            .evaluate_pane(&done, false, t0 + Duration::from_secs(3))
            .is_empty());

        // After 750ms settle delay: notification emitted
        let effects = monitor.evaluate_pane(&done, false, t0 + Duration::from_millis(3800));
        assert_eq!(effects.len(), 1);
        match &effects[0] {
            MonitorEffect::Notify(ev) => {
                assert_eq!(ev.transition, NotificationTransition::Complete);
                assert!(ev.title.contains("Claude Code"));
                assert!(ev.title.contains("RULO"));
            }
            _ => panic!("expected Notify"),
        }

        // User clicks the pane -> auto-dismiss
        let dismiss = monitor.evaluate_pane(&done, true, t0 + Duration::from_secs(5));
        assert_eq!(dismiss.len(), 1);
        assert!(matches!(dismiss[0], MonitorEffect::Dismiss(ref id) if id == "pane-1"));
    }

    #[test]
    fn emits_sound_only_when_pane_actively_viewed() {
        let mut monitor = AgentMonitor::new();
        let t0 = Instant::now();
        let working = PaneAgentSnapshot {
            pane_id: "pane-2".to_string(),
            agent: AgentKind::Claude,
            status: AgentStatus::Working,
            project: "RULO".to_string(),
            screen_text: "Working...".to_string(),
            title: "Claude Code".to_string(),
        };
        monitor.evaluate_pane(&working, true, t0);

        let blocked = PaneAgentSnapshot {
            status: AgentStatus::Blocked,
            screen_text: "Do you want to proceed?\n❯ 1. Yes\n  2. No".to_string(),
            ..working
        };
        let effects = monitor.evaluate_pane(&blocked, true, t0 + Duration::from_secs(2));
        assert_eq!(effects.len(), 1);
        match &effects[0] {
            MonitorEffect::Notify(ev) => {
                assert!(ev.sound_only);
                assert_eq!(ev.transition, NotificationTransition::Blocked);
            }
            _ => panic!("expected sound-only Notify"),
        }
    }
}
