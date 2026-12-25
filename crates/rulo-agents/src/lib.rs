pub mod detector;
pub mod health;
pub mod monitor;
pub mod program_status;
pub mod quota;
pub mod types;
pub mod usage_limit;

pub use detector::{
    BannerContext, agent_is_accepting_input, build_prompt_plan, compose_banner, detect_agent_kind,
    detect_background_activity, detect_terminal_failure, detect_terminal_rate_limit,
    extract_live_status_line, extract_smart_preview, extract_turn_tokens, format_duration,
    infer_agent_status, pending_prompt, shows_dialog,
};
pub use health::{Health, HealthState};
pub use monitor::{AgentMonitor, MonitorEffect};
pub use program_status::{ProgramStatus, StatusRecords, StatusReport, resolve_agent_status};
pub use quota::{AgentQuota, QuotaTracker, parse_terminal_quota_bar};
pub use types::{
    ActionMode, AgentKind, AgentNotificationEvent, AgentStatus, BackgroundActivity,
    NotificationAction, NotificationTransition, PaneAgentSnapshot, PendingPrompt, PromptLine,
    PromptOption, PromptPlan, PromptPlanKind,
};
