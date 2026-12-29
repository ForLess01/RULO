use crate::detector::{
    BannerContext, agent_is_accepting_input, build_prompt_plan, claude_permission_menu,
    compose_banner, detect_terminal_failure, detect_terminal_rate_limit, dialog_menu,
    drop_stock_question, extract_live_status_line, extract_smart_preview, has_no_messages,
    last_n_lines, menu_fingerprint, strip_prompt_footer_chrome,
};
use crate::health::HealthState;
use crate::types::{
    AgentKind, AgentNotificationEvent, AgentStatus, NotificationTransition, PaneAgentSnapshot,
};
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::time::{Duration, Instant};

/// How long an agent must stay settled at its idle prompt before a turn is declared
/// complete. Long enough to absorb brief pauses between tool calls or LLM chunks.
const AGENT_READY_DELAY: Duration = Duration::from_millis(2200);
const AGENT_READY_RECHECK: Duration = Duration::from_millis(1000);
/// Upper bound on waiting for a prompt to become ready after leaving `Working`;
/// avoids firing a stale completion minutes later on non-standard TUI screens.
const MAX_PENDING_COMPLETE_WAIT: Duration = Duration::from_secs(12);
/// Short settle debounce for Blocked / RateLimited so a single-tick TUI redraw glitch
/// never fires a phantom urgent alert.
const ALERT_SETTLE_DELAY: Duration = Duration::from_millis(600);
/// Minimum actual working time before a `Complete` notification can fire (excludes
/// the settle window so brief typing/resize blips never pass as finished turns).
const MIN_COMPLETE_WORK_SECS: f64 = 1.5;
/// Working time between two identical Blocked prompts above which the second prompt
/// is treated as a brand-new approval request rather than a redraw flicker.
const BLOCKED_REAL_WORK_SECS: f64 = 2.0;
/// Window during which an identical screen tail for the same transition is deduplicated
/// as a TUI redraw flicker. After this window, legitimate repeated turns/prompts notify.
const SAME_SCREEN_DEDUPE_WINDOW: Duration = Duration::from_secs(30);
/// Cooldown after a `Complete` notification during which short follow-up blips (< 2.5s)
/// are treated as trailing echo instead of a brand-new finished task.
const COMPLETE_ECHO_COOLDOWN: Duration = Duration::from_secs(6);
const COMPLETE_ECHO_MIN_WORK_SECS: f64 = 2.5;

#[derive(Debug, Clone)]
pub enum MonitorEffect {
    Notify(AgentNotificationEvent),
    Dismiss(String),
}

#[derive(Debug, Clone)]
struct PendingCompletion {
    next_check: Instant,
    started_at: Instant,
    entered_settle_at: Instant,
    /// Actual working duration before the pane entered the settle phase.
    worked_secs: f64,
    agent: AgentKind,
}

#[derive(Debug, Clone)]
struct PendingAlert {
    ready_at: Instant,
    status: AgentStatus,
    started_at: Option<Instant>,
    /// Actual working duration before entering this alert state (used to distinguish
    /// a brief redraw flicker from a genuine new approval prompt after real work).
    worked_secs: f64,
}

#[derive(Debug, Clone, Copy)]
struct LastNotified {
    transition: NotificationTransition,
    screen_hash: u64,
    at: Instant,
}

/// Content-based fingerprint of the meaningful tail of the pane (ignoring box chrome,
/// footers, and prompt lines) so identical screen states never re-notify on TUI redraws.
fn screen_tail_hash(screen_text: &str) -> u64 {
    let tail = last_n_lines(screen_text, 12).join("\n");
    let lines = strip_prompt_footer_chrome(&tail);
    let mut h = DefaultHasher::new();
    for line in lines {
        let trimmed = line.trim();
        if !trimmed.is_empty() {
            trimmed.hash(&mut h);
        }
    }
    h.finish()
}

#[derive(Debug, Default)]
pub struct AgentMonitor {
    previous_status: HashMap<String, AgentStatus>,
    working_started: HashMap<String, Instant>,
    pending_completions: HashMap<String, PendingCompletion>,
    pending_alerts: HashMap<String, PendingAlert>,
    last_notified: HashMap<String, LastNotified>,
    active_notifications: HashSet<String>,
    active_menus: HashMap<String, u64>,
    /// Panes whose current silence was already announced.
    stalled: HashSet<String>,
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
        let menu = if snap.status == AgentStatus::Blocked {
            menu_fingerprint(&snap.screen_text)
        } else {
            None
        };
        let changed_menu = match menu {
            Some(hash) => self
                .active_menus
                .insert(pane_id.clone(), hash)
                .is_some_and(|old| old != hash),
            None => {
                self.active_menus.remove(pane_id).is_some() && snap.status == AgentStatus::Blocked
            }
        };

        // A focused menu may have an actionable banner. Keep it until the
        // decision is resolved or replaced, even if RULO stays frontmost.
        if ((is_actively_viewed && menu.is_none()) || changed_menu)
            && self.active_notifications.remove(pane_id)
        {
            effects.push(MonitorEffect::Dismiss(pane_id.clone()));
        }

        if !snap.agent.is_ai_agent() {
            // The pane is no longer an agent: drop all per-pane state so a relaunch
            // starts clean and cannot fire a stale completion.
            self.previous_status.remove(pane_id);
            self.working_started.remove(pane_id);
            self.pending_completions.remove(pane_id);
            self.pending_alerts.remove(pane_id);
            self.last_notified.remove(pane_id);
            self.stalled.remove(pane_id);
            if self.active_notifications.remove(pane_id)
                && !effects
                    .iter()
                    .any(|e| matches!(e, MonitorEffect::Dismiss(_)))
            {
                effects.push(MonitorEffect::Dismiss(pane_id.clone()));
            }
            return effects;
        }

        let old_status = self
            .previous_status
            .insert(pane_id.clone(), snap.status)
            .or_else(|| menu.map(|_| AgentStatus::Idle));

        // First observation of this pane
        let Some(old_status) = old_status else {
            if snap.status == AgentStatus::Working {
                self.working_started.insert(pane_id.clone(), now);
            }
            return effects;
        };

        // Transition into Working -> start duration timer & cancel any unsettled timers
        if snap.status == AgentStatus::Working && old_status != AgentStatus::Working {
            // Re-entering Working while a completion or alert is still settling (mid-task
            // pause or TUI flicker) keeps the original start so duration stays accurate.
            let started_at = self
                .pending_completions
                .remove(pane_id)
                .map(|p| p.started_at)
                .or_else(|| {
                    self.pending_alerts
                        .remove(pane_id)
                        .and_then(|a| a.started_at)
                })
                .unwrap_or(now);
            self.working_started.insert(pane_id.clone(), started_at);
            if self.active_notifications.remove(pane_id) {
                effects.push(MonitorEffect::Dismiss(pane_id.clone()));
            }
        }

        // A silence is announced once, and the notice goes away with it.
        let quiet = snap.status == AgentStatus::Working
            && snap.health.is_some_and(|h| h.state == HealthState::Quiet);
        if quiet && self.stalled.insert(pane_id.clone()) {
            let mut event = self.build_event(snap, NotificationTransition::Stalled, None);
            event.sound_only = is_actively_viewed;
            effects.push(MonitorEffect::Notify(event));
            if !is_actively_viewed {
                self.active_notifications.insert(pane_id.clone());
            }
        } else if !quiet
            && self.stalled.remove(pane_id)
            && self.active_notifications.remove(pane_id)
        {
            effects.push(MonitorEffect::Dismiss(pane_id.clone()));
        }

        // Clear any pending alert if the pane left Blocked / RateLimited before it settled.
        if !matches!(snap.status, AgentStatus::Blocked | AgentStatus::RateLimited) {
            self.pending_alerts.remove(pane_id);
        }

        // Direct transition out of Blocked / RateLimited into Done / Idle / Failed (e.g.
        // resolved between poll ticks or from a remote client): dismiss the stale alert
        // banner, and schedule a Failed notification if the pane landed in Failed.
        if matches!(old_status, AgentStatus::Blocked | AgentStatus::RateLimited)
            && matches!(
                snap.status,
                AgentStatus::Done | AgentStatus::Idle | AgentStatus::Failed
            )
        {
            if self.active_notifications.remove(pane_id) {
                effects.push(MonitorEffect::Dismiss(pane_id.clone()));
            }
            if snap.status == AgentStatus::Failed {
                self.pending_completions.insert(
                    pane_id.clone(),
                    PendingCompletion {
                        next_check: now + ALERT_SETTLE_DELAY,
                        started_at: now,
                        entered_settle_at: now,
                        worked_secs: 0.0,
                        agent: snap.agent,
                    },
                );
            }
        }

        // Direct transition into Failed from Idle / Done (e.g. a fast failure within one poll
        // tick or an OSC 7501 `state=error` from Idle): settle briefly then notify.
        if snap.status == AgentStatus::Failed
            && matches!(old_status, AgentStatus::Idle | AgentStatus::Done)
        {
            self.pending_completions.insert(
                pane_id.clone(),
                PendingCompletion {
                    next_check: now + ALERT_SETTLE_DELAY,
                    started_at: now,
                    entered_settle_at: now,
                    worked_secs: 0.0,
                    agent: snap.agent,
                },
            );
        }

        // Transition into Blocked or RateLimited -> debounce briefly before firing so
        // 1-tick TUI redraw flickers never ring.
        if matches!(snap.status, AgentStatus::Blocked | AgentStatus::RateLimited)
            && (old_status != snap.status || changed_menu)
        {
            let (started_at, worked_secs) =
                if let Some(p) = self.pending_completions.remove(pane_id) {
                    (Some(p.started_at), p.worked_secs)
                } else if let Some(start) = self.working_started.remove(pane_id) {
                    (
                        Some(start),
                        now.saturating_duration_since(start).as_secs_f64(),
                    )
                } else {
                    (None, 0.0)
                };
            self.pending_alerts.insert(
                pane_id.clone(),
                PendingAlert {
                    ready_at: now + ALERT_SETTLE_DELAY,
                    status: snap.status,
                    started_at,
                    worked_secs,
                },
            );
        }

        // Emit settled Blocked / RateLimited alert (deduplicated by screen tail fingerprint).
        if let Some(pending_alert) = self.pending_alerts.get(pane_id) {
            if now >= pending_alert.ready_at && snap.status == pending_alert.status {
                let pending_alert = self.pending_alerts.remove(pane_id).unwrap();
                let duration = pending_alert
                    .started_at
                    .map(|start| now.saturating_duration_since(start).as_secs_f64());
                let transition = if snap.status == AgentStatus::RateLimited
                    || (detect_terminal_rate_limit(&snap.screen_text)
                        && !(snap.agent == AgentKind::Claude
                            && (claude_permission_menu(&snap.screen_text)
                                || dialog_menu(&snap.screen_text))))
                {
                    NotificationTransition::RateLimited
                } else {
                    NotificationTransition::Blocked
                };
                let hash = menu.unwrap_or_else(|| screen_tail_hash(&snap.screen_text));
                let is_duplicate = self.last_notified.get(pane_id).is_some_and(|prev| {
                    prev.transition == transition
                        && prev.screen_hash == hash
                        && pending_alert.worked_secs < BLOCKED_REAL_WORK_SECS
                        && now.saturating_duration_since(prev.at) < SAME_SCREEN_DEDUPE_WINDOW
                });
                if !is_duplicate {
                    self.last_notified.insert(
                        pane_id.clone(),
                        LastNotified {
                            transition,
                            screen_hash: hash,
                            at: now,
                        },
                    );
                    let mut event = self.build_event(snap, transition, duration);
                    event.sound_only = is_actively_viewed;
                    effects.push(MonitorEffect::Notify(event));
                    if !is_actively_viewed || menu.is_some() {
                        self.active_notifications.insert(pane_id.clone());
                    }
                }
                return effects;
            }
        }

        // Transition from Working -> Done / Idle / Failed: settle for 2.2s before confirming
        // so brief pauses between tool calls or LLM chunks do not fire mid-task.
        if old_status == AgentStatus::Working
            && matches!(
                snap.status,
                AgentStatus::Done | AgentStatus::Idle | AgentStatus::Failed
            )
        {
            let started_at = self.working_started.remove(pane_id).unwrap_or(now);
            let worked_secs = now.saturating_duration_since(started_at).as_secs_f64();
            self.pending_completions.insert(
                pane_id.clone(),
                PendingCompletion {
                    next_check: now + AGENT_READY_DELAY,
                    started_at,
                    entered_settle_at: now,
                    worked_secs,
                    agent: snap.agent,
                },
            );
        }

        // Check pending completion settle timer
        let mut drop_stale_pending = false;
        if let Some(pending) = self.pending_completions.get_mut(pane_id) {
            if now >= pending.next_check {
                let ready = agent_is_accepting_input(pending.agent, &snap.screen_text)
                    || snap.status == AgentStatus::Failed;
                if ready {
                    let pending = self.pending_completions.remove(pane_id).unwrap();
                    let duration_secs = now
                        .saturating_duration_since(pending.started_at)
                        .as_secs_f64();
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
                    let hash = screen_tail_hash(&snap.screen_text);
                    let prev = self.last_notified.get(pane_id).copied();
                    let same_content = prev.is_some_and(|p| {
                        p.transition == transition
                            && p.screen_hash == hash
                            && now.saturating_duration_since(p.at) < SAME_SCREEN_DEDUPE_WINDOW
                    });
                    let rapid_complete_echo = transition == NotificationTransition::Complete
                        && prev.is_some_and(|p| {
                            p.transition == NotificationTransition::Complete
                                && now.saturating_duration_since(p.at) < COMPLETE_ECHO_COOLDOWN
                                && pending.worked_secs < COMPLETE_ECHO_MIN_WORK_SECS
                        });
                    // Suppress sub-1.5s working blips for `Complete` (never a real finished turn),
                    // identical screen redraws within the dedupe window, and rapid trailing echoes.
                    let enough_work = transition != NotificationTransition::Complete
                        || pending.worked_secs >= MIN_COMPLETE_WORK_SECS;
                    let nothing_to_read = transition == NotificationTransition::Complete
                        && has_no_messages(snap.agent, &snap.screen_text);
                    let should_emit =
                        enough_work && !same_content && !rapid_complete_echo && !nothing_to_read;
                    if should_emit {
                        self.last_notified.insert(
                            pane_id.clone(),
                            LastNotified {
                                transition,
                                screen_hash: hash,
                                at: now,
                            },
                        );
                        let mut event = self.build_event(snap, transition, duration);
                        event.sound_only = is_actively_viewed;
                        effects.push(MonitorEffect::Notify(event));
                        if !is_actively_viewed {
                            self.active_notifications.insert(pane_id.clone());
                        }
                    }
                } else if now.saturating_duration_since(pending.entered_settle_at)
                    >= MAX_PENDING_COMPLETE_WAIT
                {
                    drop_stale_pending = true;
                } else {
                    pending.next_check = now + AGENT_READY_RECHECK;
                }
            }
        }
        if drop_stale_pending {
            self.pending_completions.remove(pane_id);
        }

        effects
    }

    pub fn remove_pane(&mut self, pane_id: &str) -> Option<MonitorEffect> {
        self.active_menus.remove(pane_id);
        self.previous_status.remove(pane_id);
        self.working_started.remove(pane_id);
        self.pending_completions.remove(pane_id);
        self.pending_alerts.remove(pane_id);
        self.last_notified.remove(pane_id);
        self.stalled.remove(pane_id);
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
        let (preview, question) = match transition {
            NotificationTransition::Stalled => (Some(stalled_body(snap)), None),
            _ => extract_smart_preview(&snap.screen_text, transition, snap.agent),
        };
        let plan = build_prompt_plan(
            transition,
            &snap.screen_text,
            preview.as_deref(),
            question.as_deref(),
            snap.agent,
        );
        let body = preview.unwrap_or_else(|| match transition {
            NotificationTransition::Blocked => {
                "The agent is waiting for input or approval.".to_string()
            }
            NotificationTransition::RateLimited => "API rate limit or quota exceeded.".to_string(),
            NotificationTransition::Failed => {
                "The task or command failed with an error.".to_string()
            }
            NotificationTransition::Complete => "The response is ready to review.".to_string(),
            NotificationTransition::Stalled => stalled_body(snap),
            NotificationTransition::Test => "Native RULO notification test.".to_string(),
        });
        let body = if transition == NotificationTransition::Blocked {
            drop_stock_question(body)
        } else {
            body
        };
        let (title, subtitle) = compose_banner(&BannerContext {
            transition,
            agent: snap.agent,
            project: &snap.project,
            chat: &snap.title,
            still_working: !snap.background_detail.is_empty(),
            needs_approval: plan.kind.needs_approval(),
            body: &body,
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

/// Only what was observed: a long build or a hard problem looks the same from outside.
fn stalled_body(snap: &PaneAgentSnapshot) -> String {
    let Some(health) = snap.health else {
        return String::new();
    };
    let mut lines = vec![format!(
        "No visible progress for {} minutes.",
        health.quiet_mins
    )];
    let doing = extract_live_status_line(snap.agent, AgentStatus::Working, &snap.screen_text);
    lines.push(if health.command {
        format!("A command is still running. Last seen: {doing}")
    } else {
        format!("Last seen: {doing}")
    });
    if health.retries > 0 {
        let times = if health.retries == 1 { "time" } else { "times" };
        lines.push(format!("It tried to reconnect {} {times}.", health.retries));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::health::Health;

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
            title: "Fix notifications".to_string(),
            git_branch: Some("main".to_string()),
            background_detail: String::new(),
            health: None,
        };
        assert!(monitor.evaluate_pane(&working, false, t0).is_empty());

        let done = PaneAgentSnapshot {
            status: AgentStatus::Done,
            screen_text: "Build succeeded.\n❯ ".to_string(),
            ..working.clone()
        };
        // Immediately after transition: still settling
        assert!(
            monitor
                .evaluate_pane(&done, false, t0 + Duration::from_secs(3))
                .is_empty()
        );
        // Still settling at +1.5s (absorbs brief pauses between tool calls)
        assert!(
            monitor
                .evaluate_pane(&done, false, t0 + Duration::from_millis(4500))
                .is_empty()
        );

        // After 2.2s settle delay: notification emitted
        let effects = monitor.evaluate_pane(&done, false, t0 + Duration::from_millis(5300));
        assert_eq!(effects.len(), 1);
        match &effects[0] {
            MonitorEffect::Notify(ev) => {
                assert_eq!(ev.transition, NotificationTransition::Complete);
                assert_eq!(ev.title, "RULO finished");
            }
            _ => panic!("expected Notify"),
        }

        // User clicks the pane -> auto-dismiss
        let dismiss = monitor.evaluate_pane(&done, true, t0 + Duration::from_secs(6));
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
            git_branch: None,
            background_detail: String::new(),
            health: None,
        };
        monitor.evaluate_pane(&working, true, t0);

        let blocked = PaneAgentSnapshot {
            status: AgentStatus::Blocked,
            screen_text: "Do you want to proceed?\n❯ 1. Yes\n  2. No".to_string(),
            ..working
        };
        // First tick debounces for 600ms so single-tick redraw glitches never ring
        assert!(
            monitor
                .evaluate_pane(&blocked, true, t0 + Duration::from_secs(2))
                .is_empty()
        );
        let effects = monitor.evaluate_pane(&blocked, true, t0 + Duration::from_millis(2700));
        assert_eq!(effects.len(), 1);
        match &effects[0] {
            MonitorEffect::Notify(ev) => {
                assert!(ev.sound_only);
                assert_eq!(ev.transition, NotificationTransition::Blocked);
            }
            _ => panic!("expected sound-only Notify"),
        }
    }

    fn snap(status: AgentStatus, screen: &str) -> PaneAgentSnapshot {
        PaneAgentSnapshot {
            pane_id: "p".to_string(),
            agent: AgentKind::Claude,
            status,
            project: "RULO".to_string(),
            screen_text: screen.to_string(),
            title: "Claude Code".to_string(),
            git_branch: None,
            background_detail: String::new(),
            health: None,
        }
    }

    #[test]
    fn quoted_error_in_final_answer_is_complete_not_failed() {
        let mut m = AgentMonitor::new();
        let t0 = Instant::now();
        m.evaluate_pane(&snap(AgentStatus::Working, "esc to cancel"), false, t0);
        let answer = "Rust prints \"error: expected one of `;`\" for that.\n❯ ";
        m.evaluate_pane(
            &snap(AgentStatus::Done, answer),
            false,
            t0 + Duration::from_secs(3),
        );
        let fx = m.evaluate_pane(
            &snap(AgentStatus::Done, answer),
            false,
            t0 + Duration::from_millis(5300),
        );
        match &fx[0] {
            MonitorEffect::Notify(ev) => {
                assert_eq!(ev.transition, NotificationTransition::Complete)
            }
            _ => panic!("expected Notify"),
        }
    }

    /// Effects of working for 3 s and then settling on `screen`.
    fn settle(status: AgentStatus, screen: &str) -> Vec<MonitorEffect> {
        let mut m = AgentMonitor::new();
        let t0 = Instant::now();
        m.evaluate_pane(&snap(AgentStatus::Working, "esc to cancel"), false, t0);
        let end = snap(status, screen);
        m.evaluate_pane(&end, false, t0 + Duration::from_secs(3));
        m.evaluate_pane(&end, false, t0 + Duration::from_millis(5300))
    }

    #[test]
    fn a_session_without_any_message_has_not_finished_anything() {
        let rule = "─".repeat(60);
        let header = "Claude Code v2.1.0\nOpus 5.6 with high effort · Claude Pro\n~/nuvi\n";
        let input = format!("{rule}\n❯ Te parece\n{rule}\n");
        assert!(settle(AgentStatus::Done, &format!("{header}\n{input}")).is_empty());

        let answered = format!("{header}\n❯ hi\n\n⏺ Hello.\n\n{input}");
        assert_eq!(settle(AgentStatus::Done, &answered).len(), 1);
        // The header has scrolled away: the message may have too.
        assert_eq!(
            settle(AgentStatus::Done, &format!("Hello.\n\n{input}")).len(),
            1
        );
    }

    #[test]
    fn claude_auto_mode_approval_reaches_the_banner_with_three_distinct_choices() {
        let screen = "A quote after an opening brace in this command can't be checked before it runs\n\n\
            Do you want to proceed?\n❯ 1. Yes\n  2. Yes, and switch to auto mode · auto mode handles these prompts for you\n  3. No\n\
            ↑ 662 more lines\ntab to amend · ctrl+x r to report unwanted prompt · esc to cancel";
        let status =
            crate::infer_agent_status(AgentKind::Claude, screen, true, AgentStatus::Working);
        assert_eq!(status, AgentStatus::Blocked);
        let effects = settle(status, screen);
        let [MonitorEffect::Notify(ev)] = &effects[..] else {
            panic!("{effects:?}")
        };
        assert_eq!(ev.transition, NotificationTransition::Blocked);
        assert!(!ev.sound_only);
        assert!(ev.body.contains("opening brace"), "{}", ev.body);
        assert!(!ev.body.contains("662"));
        assert_eq!(
            ev.plan
                .actions
                .iter()
                .map(|a| a.label.as_str())
                .collect::<Vec<_>>(),
            ["Yes", "Yes + auto mode", "No"]
        );
        assert!(ev.plan.reply_placeholder.is_none());
        assert_eq!(ev.plan.actions[2].keys, ["down", "down", "enter"]);
        let moved = screen.replace("❯ 1.", "  1.").replace("  2.", "❯ 2.");
        assert_eq!(settle_action(&moved, 2), ["down", "enter"]);
        fn settle_action(screen: &str, index: usize) -> Vec<String> {
            let status =
                crate::infer_agent_status(AgentKind::Claude, screen, false, AgentStatus::Working);
            let Some(MonitorEffect::Notify(ev)) = settle(status, screen).pop() else {
                panic!()
            };
            ev.plan.actions[index].keys.clone()
        }
        let resumed = format!("{screen}\n✻ Working… (esc to interrupt)");
        assert_eq!(
            crate::infer_agent_status(AgentKind::Claude, &resumed, true, AgentStatus::Blocked),
            AgentStatus::Working
        );
    }

    #[test]
    fn approval_stays_live_on_focus_and_is_rechecked_before_sending_keys() {
        let text = "Do you want to proceed?\n❯ 1. Yes\n  2. Yes, and switch to auto mode\n  3. No\ntab to amend · esc to cancel";
        let mut m = AgentMonitor::new();
        let t = Instant::now();
        let pane = snap(AgentStatus::Blocked, text);
        assert!(m.evaluate_pane(&pane, true, t).is_empty());
        let alerts = m.evaluate_pane(&pane, true, t + Duration::from_secs(1));
        let [MonitorEffect::Notify(ev)] = &alerts[..] else {
            panic!()
        };
        let action = &ev.plan.actions[2];
        let live = |screen| {
            crate::detector::live_menu_keys(
                AgentKind::Claude,
                screen,
                &action.id,
                action.menu.unwrap(),
            )
        };
        assert_eq!(live(text).unwrap(), ["down", "down", "enter"]);
        let moved = text.replace("❯ 1.", "  1.").replace("  2.", "❯ 2.");
        assert_eq!(live(&moved).unwrap(), ["down", "enter"]);
        assert!(
            m.evaluate_pane(
                &snap(AgentStatus::Blocked, &moved),
                true,
                t + Duration::from_secs(2)
            )
            .is_empty()
        );
        assert!(live("Working…\nesc to interrupt").is_none());
        let other = format!("another command\n{text}");
        assert!(live(&other).is_none());
        let next = snap(AgentStatus::Blocked, &other);
        assert!(matches!(
            &m.evaluate_pane(&next, true, t + Duration::from_secs(3))[..],
            [MonitorEffect::Dismiss(_)]
        ));
        assert!(matches!(
            &m.evaluate_pane(&next, true, t + Duration::from_secs(4))[..],
            [MonitorEffect::Notify(_)]
        ));
        assert!(matches!(
            &m.evaluate_pane(
                &snap(AgentStatus::Working, "Working…"),
                true,
                t + Duration::from_secs(5)
            )[..],
            [MonitorEffect::Dismiss(_)]
        ));
    }

    #[test]
    fn an_approval_banner_shows_what_is_asked_not_the_stock_question() {
        let body = |screen: &str| match settle(AgentStatus::Blocked, screen).pop() {
            Some(MonitorEffect::Notify(ev)) => ev.body,
            other => panic!("expected Notify, got {other:?}"),
        };
        let menu = "❯ 1. Yes\n  2. No";
        assert_eq!(
            body(&format!(
                "cargo test --workspace\nRun the tests\nDo you want to proceed?\n{menu}"
            )),
            "cargo test --workspace\nRun the tests"
        );
        assert_eq!(
            body(&format!("Do you want to proceed?\n{menu}")),
            "Do you want to proceed?"
        );
        assert_eq!(
            body(&format!(
                "Edit file\nDo you want to make this edit to store.rs?\n{menu}"
            )),
            "Edit file\nDo you want to make this edit to store.rs?"
        );
    }

    #[test]
    fn leaving_agent_state_clears_pending_and_relaunch_has_no_stale_complete() {
        let mut m = AgentMonitor::new();
        let t0 = Instant::now();
        m.evaluate_pane(&snap(AgentStatus::Working, "esc to cancel"), false, t0);
        m.evaluate_pane(
            &snap(AgentStatus::Done, "ok\n❯ "),
            false,
            t0 + Duration::from_secs(2),
        );
        // agent exits back to the shell before the settle delay elapses
        let mut shell = snap(AgentStatus::Idle, "$ ");
        shell.agent = AgentKind::Shell;
        m.evaluate_pane(&shell, false, t0 + Duration::from_millis(2500));
        // relaunch: no stale Complete may fire
        let fx = m.evaluate_pane(
            &snap(AgentStatus::Idle, "❯ "),
            false,
            t0 + Duration::from_secs(6),
        );
        assert!(fx.is_empty());
        let fx = m.evaluate_pane(
            &snap(AgentStatus::Idle, "❯ "),
            false,
            t0 + Duration::from_secs(9),
        );
        assert!(fx.is_empty());
    }

    #[test]
    fn working_done_working_flicker_keeps_the_original_start() {
        let mut m = AgentMonitor::new();
        let t0 = Instant::now();
        m.evaluate_pane(&snap(AgentStatus::Working, "esc to cancel"), true, t0);
        // Mid-task 1.6s pause between tool calls: must NOT notify
        m.evaluate_pane(
            &snap(AgentStatus::Done, "Step 1 complete.\n❯ "),
            true,
            t0 + Duration::from_secs(3),
        );
        assert!(
            m.evaluate_pane(
                &snap(AgentStatus::Done, "Step 1 complete.\n❯ "),
                true,
                t0 + Duration::from_millis(4600),
            )
            .is_empty()
        );
        // Agent resumes working before 2.2s settle elapses
        assert!(
            m.evaluate_pane(
                &snap(AgentStatus::Working, "esc to cancel"),
                true,
                t0 + Duration::from_millis(4800),
            )
            .is_empty()
        );
        // Now the task truly finishes
        m.evaluate_pane(
            &snap(AgentStatus::Done, "All done.\n❯ "),
            true,
            t0 + Duration::from_secs(10),
        );
        let fx = m.evaluate_pane(
            &snap(AgentStatus::Done, "All done.\n❯ "),
            true,
            t0 + Duration::from_millis(12300),
        );
        assert_eq!(fx.len(), 1);
        match &fx[0] {
            MonitorEffect::Notify(ev) => {
                let d = ev.duration_secs.unwrap();
                assert!(d >= 12.0, "duration {d}");
            }
            _ => panic!("expected Notify"),
        }
    }

    #[test]
    fn a_silence_is_announced_once_and_taken_back_when_work_shows() {
        let (mut monitor, now) = (AgentMonitor::new(), Instant::now());
        let at = |state, quiet_mins| PaneAgentSnapshot {
            health: Some(Health {
                state,
                quiet_mins,
                retries: 4,
                command: false,
            }),
            ..snap(AgentStatus::Working, "✻ Running tests… (esc to interrupt)")
        };
        let mut see = |snap: PaneAgentSnapshot| monitor.evaluate_pane(&snap, false, now);
        assert!(see(at(HealthState::Active, 0)).is_empty());
        assert!(see(at(HealthState::Thinking, 5)).is_empty());
        let effects = see(at(HealthState::Quiet, 8));
        let [MonitorEffect::Notify(event)] = effects.as_slice() else {
            panic!("one notice: {effects:?}");
        };
        assert_eq!(event.transition, NotificationTransition::Stalled);
        assert!(
            event.title.ends_with("shows no progress"),
            "{}",
            event.title
        );
        assert_eq!(
            event.body,
            "No visible progress for 8 minutes.\nLast seen: Running tests\nIt tried to reconnect 4 times."
        );
        let buttons: Vec<_> = event
            .plan
            .actions
            .iter()
            .map(|a| (&*a.label, a.keys.len()))
            .collect();
        assert_eq!(buttons, [("Keep Waiting", 0), ("Interrupt", 1)]);
        assert!(see(at(HealthState::Quiet, 9)).is_empty(), "only once");
        assert!(matches!(
            see(at(HealthState::Active, 0)).as_slice(),
            [MonitorEffect::Dismiss(_)]
        ));
        assert_eq!(see(at(HealthState::Quiet, 8)).len(), 1, "another silence");
    }

    #[test]
    fn duplicate_screen_and_short_blips_never_renotify() {
        let mut m = AgentMonitor::new();
        let t0 = Instant::now();
        let answer = "Finished refactoring.\n❯ ";
        m.evaluate_pane(&snap(AgentStatus::Working, "esc to cancel"), false, t0);
        m.evaluate_pane(
            &snap(AgentStatus::Done, answer),
            false,
            t0 + Duration::from_secs(3),
        );
        let first = m.evaluate_pane(
            &snap(AgentStatus::Done, answer),
            false,
            t0 + Duration::from_millis(5300),
        );
        assert_eq!(first.len(), 1);

        // Screen flickers back to Working and settles on the EXACT same answer -> suppressed
        m.evaluate_pane(
            &snap(AgentStatus::Working, "esc to cancel"),
            false,
            t0 + Duration::from_secs(8),
        );
        m.evaluate_pane(
            &snap(AgentStatus::Done, answer),
            false,
            t0 + Duration::from_secs(11),
        );
        let dup = m.evaluate_pane(
            &snap(AgentStatus::Done, answer),
            false,
            t0 + Duration::from_millis(13500),
        );
        assert!(
            dup.is_empty(),
            "identical finished answer must not re-notify"
        );

        // Sub-1.5s working blip on a different screen -> suppressed even unfocused
        m.evaluate_pane(
            &snap(AgentStatus::Working, "esc to cancel"),
            false,
            t0 + Duration::from_secs(20),
        );
        m.evaluate_pane(
            &snap(AgentStatus::Done, "New brief blip.\n❯ "),
            false,
            t0 + Duration::from_millis(20800),
        );
        let blip = m.evaluate_pane(
            &snap(AgentStatus::Done, "New brief blip.\n❯ "),
            false,
            t0 + Duration::from_millis(23500),
        );
        assert!(blip.is_empty(), "sub-1.5s working blip must not notify");
    }

    #[test]
    fn transient_blocked_flicker_and_same_prompt_redraw_do_not_spam() {
        let mut m = AgentMonitor::new();
        let t0 = Instant::now();
        let prompt = "Do you want to run `cargo test`?\n❯ 1. Yes\n  2. No";
        m.evaluate_pane(&snap(AgentStatus::Working, "esc to cancel"), false, t0);
        // Single-tick Blocked flicker followed immediately by Working -> no alert
        assert!(
            m.evaluate_pane(
                &snap(AgentStatus::Blocked, prompt),
                false,
                t0 + Duration::from_secs(2)
            )
            .is_empty()
        );
        assert!(
            m.evaluate_pane(
                &snap(AgentStatus::Working, "esc to cancel"),
                false,
                t0 + Duration::from_millis(2300),
            )
            .is_empty()
        );

        // Real persistent Blocked prompt settles after 600ms -> emits once
        m.evaluate_pane(
            &snap(AgentStatus::Blocked, prompt),
            false,
            t0 + Duration::from_secs(4),
        );
        let real = m.evaluate_pane(
            &snap(AgentStatus::Blocked, prompt),
            false,
            t0 + Duration::from_millis(4700),
        );
        assert_eq!(real.len(), 1);

        // Redraw flicker (Working -> Blocked) on the exact same prompt -> suppressed
        m.evaluate_pane(
            &snap(AgentStatus::Working, "esc to cancel"),
            false,
            t0 + Duration::from_secs(6),
        );
        m.evaluate_pane(
            &snap(AgentStatus::Blocked, prompt),
            false,
            t0 + Duration::from_secs(7),
        );
        let repeat = m.evaluate_pane(
            &snap(AgentStatus::Blocked, prompt),
            false,
            t0 + Duration::from_millis(7700),
        );
        assert!(repeat.is_empty(), "same blocked prompt must not ring twice");
    }

    #[test]
    fn repeated_blocked_prompt_after_real_work_notifies_again() {
        let mut m = AgentMonitor::new();
        let t0 = Instant::now();
        let prompt = "Do you want to run `cargo test`?\n❯ 1. Yes\n  2. No";

        m.evaluate_pane(&snap(AgentStatus::Working, "esc to cancel"), false, t0);
        m.evaluate_pane(
            &snap(AgentStatus::Blocked, prompt),
            false,
            t0 + Duration::from_secs(2),
        );
        let first = m.evaluate_pane(
            &snap(AgentStatus::Blocked, prompt),
            false,
            t0 + Duration::from_millis(2700),
        );
        assert_eq!(first.len(), 1);

        // User approves, agent works for 4s, then genuinely asks for the same tool again
        m.evaluate_pane(
            &snap(AgentStatus::Working, "esc to cancel"),
            false,
            t0 + Duration::from_secs(4),
        );
        m.evaluate_pane(
            &snap(AgentStatus::Blocked, prompt),
            false,
            t0 + Duration::from_secs(8),
        );
        let second = m.evaluate_pane(
            &snap(AgentStatus::Blocked, prompt),
            false,
            t0 + Duration::from_millis(8700),
        );
        assert_eq!(second.len(), 1);
        assert!(matches!(
            second[0],
            MonitorEffect::Notify(ref ev) if ev.transition == NotificationTransition::Blocked
        ));
    }

    #[test]
    fn blocked_to_failed_direct_dismisses_old_and_notifies_failure() {
        let mut m = AgentMonitor::new();
        let t0 = Instant::now();
        let prompt = "Do you want to run `cargo test`?\n❯ 1. Yes\n  2. No";

        m.evaluate_pane(&snap(AgentStatus::Working, "esc to cancel"), false, t0);
        m.evaluate_pane(
            &snap(AgentStatus::Blocked, prompt),
            false,
            t0 + Duration::from_secs(2),
        );
        let blocked = m.evaluate_pane(
            &snap(AgentStatus::Blocked, prompt),
            false,
            t0 + Duration::from_millis(2700),
        );
        assert_eq!(blocked.len(), 1);

        // Transitions directly to Failed between poll ticks -> dismisses Blocked banner
        let direct = m.evaluate_pane(
            &snap(AgentStatus::Failed, "error: build failed\n❯ "),
            false,
            t0 + Duration::from_secs(4),
        );
        assert_eq!(direct.len(), 1);
        assert!(matches!(direct[0], MonitorEffect::Dismiss(ref id) if id == "p"));

        // After settle delay -> emits Failed notification
        let failed = m.evaluate_pane(
            &snap(AgentStatus::Failed, "error: build failed\n❯ "),
            false,
            t0 + Duration::from_millis(4700),
        );
        assert_eq!(failed.len(), 1);
        assert!(matches!(
            failed[0],
            MonitorEffect::Notify(ref ev) if ev.transition == NotificationTransition::Failed
        ));
    }

    #[test]
    fn pending_completion_expires_if_prompt_never_becomes_ready() {
        let mut m = AgentMonitor::new();
        let t0 = Instant::now();
        m.evaluate_pane(&snap(AgentStatus::Working, "esc to cancel"), false, t0);
        m.evaluate_pane(
            &snap(AgentStatus::Done, "Fullscreen TUI without prompt"),
            false,
            t0 + Duration::from_secs(3),
        );
        // After MAX_PENDING_COMPLETE_WAIT (12s) with no ready prompt, pending entry is dropped.
        assert!(
            m.evaluate_pane(
                &snap(AgentStatus::Done, "Fullscreen TUI without prompt"),
                false,
                t0 + Duration::from_secs(16),
            )
            .is_empty()
        );
        // Later prompt appearance must NOT fire a stale completion.
        assert!(
            m.evaluate_pane(
                &snap(AgentStatus::Done, "Later output\n❯ "),
                false,
                t0 + Duration::from_secs(20),
            )
            .is_empty()
        );
    }
}
