pub mod detector;
pub mod monitor;
pub mod quota;
pub mod types;

pub use detector::{
    agent_is_accepting_input, build_prompt_plan, detect_agent_kind, detect_background_activity,
    detect_terminal_failure, detect_terminal_rate_limit, extract_live_status_line,
    extract_smart_preview, format_duration, format_rich_subtitle, format_subtitle, format_title,
    infer_agent_status,
};
pub use monitor::{AgentMonitor, MonitorEffect};
pub use quota::{AgentQuota, QuotaTracker, parse_terminal_quota_bar};
pub use types::{
    ActionMode, AgentKind, AgentNotificationEvent, AgentStatus, BackgroundActivity,
    NotificationAction, NotificationTransition, PaneAgentSnapshot, PromptPlan, PromptPlanKind,
};
