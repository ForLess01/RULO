use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentKind {
    Claude,
    Codex,
    Agy,
    Gemini,
    OpenCode,
    Shell,
}

impl AgentKind {
    pub fn id(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Agy => "agy",
            Self::Gemini => "gemini",
            Self::OpenCode => "opencode",
            Self::Shell => "shell",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Claude => "Claude Code",
            Self::Codex => "Codex",
            Self::Agy => "Antigravity",
            Self::Gemini => "Gemini",
            Self::OpenCode => "OpenCode",
            Self::Shell => "Zsh",
        }
    }

    pub fn sound_stem(self) -> Option<&'static str> {
        match self {
            Self::Claude => Some("RULO-Claude"),
            Self::Codex => Some("RULO-Codex"),
            Self::Agy => Some("RULO-Agy"),
            Self::Gemini => Some("RULO-Gemini"),
            Self::OpenCode => Some("RULO-OpenCode"),
            Self::Shell => None,
        }
    }

    pub fn brand_rgb(self) -> [f32; 3] {
        match self {
            // Warm Claude orange (#d97757)
            Self::Claude => [0.851, 0.467, 0.341],
            // Crisp Codex silver-white (#d4d4d8)
            Self::Codex => [0.831, 0.831, 0.847],
            // Electric Agy blue (#60a5fa)
            Self::Agy => [0.376, 0.647, 0.980],
            // Gemini violet (#a78bfa)
            Self::Gemini => [0.655, 0.545, 0.980],
            // OpenCode emerald (#34d399)
            Self::OpenCode => [0.204, 0.827, 0.600],
            // Shell neutral zinc (#8e8e98)
            Self::Shell => [0.557, 0.557, 0.596],
        }
    }

    pub fn is_ai_agent(self) -> bool {
        !matches!(self, Self::Shell)
    }

    pub fn launch_command(self) -> Option<&'static str> {
        match self {
            Self::Claude => Some("claude"),
            Self::Codex => Some("codex"),
            Self::Agy => Some("agy"),
            Self::Gemini => Some("gemini"),
            Self::OpenCode => Some("opencode"),
            Self::Shell => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentStatus {
    Idle,
    Working,
    Blocked,
    Done,
    Failed,
    RateLimited,
}

impl AgentStatus {
    pub fn is_waiting(self) -> bool {
        matches!(self, Self::Blocked | Self::RateLimited | Self::Failed)
    }

    pub fn is_working(self) -> bool {
        matches!(self, Self::Working)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Idle => "Idle",
            Self::Working => "Working",
            Self::Blocked => "Waiting",
            Self::Done => "Ready",
            Self::Failed => "Failed",
            Self::RateLimited => "Rate limited",
        }
    }
}

/// Active background work (subagents, background tasks/shells, or OS child processes)
/// running under a session even when the main chat prompt is already `Ready`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackgroundActivity {
    /// Total active background subagents/tasks/processes (`0` = none).
    pub count: u16,
    /// Compact summary label (e.g. `"2 subagents"`, `"1 bg task"`, `"1 bg proc"`).
    pub detail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotificationTransition {
    Blocked,
    Complete,
    Failed,
    RateLimited,
    /// It says it works, with nothing to show for it.
    Stalled,
    Test,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionMode {
    Keys,
    Text,
    TextSubmit,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotificationAction {
    pub id: String,
    /// Only selected TUI menus can be revalidated against the live terminal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub menu: Option<u64>,
    pub label: String,
    pub mode: ActionMode,
    #[serde(default)]
    pub keys: Vec<String>,
    #[serde(default)]
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PromptPlanKind {
    TuiMenu,
    BinaryYn,
    OpenBlocked,
    OpenComplete,
    NonInteractive,
}

impl PromptPlanKind {
    pub fn is_blocked_kind(self) -> bool {
        matches!(self, Self::TuiMenu | Self::BinaryYn | Self::OpenBlocked)
    }

    /// The agent offers fixed choices, so the banner carries them as buttons.
    pub fn needs_approval(self) -> bool {
        matches!(self, Self::TuiMenu | Self::BinaryYn)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptPlan {
    pub kind: PromptPlanKind,
    #[serde(default)]
    pub actions: Vec<NotificationAction>,
    pub reply_placeholder: Option<String>,
    #[serde(default)]
    pub reply_prefix_keys: Vec<String>,
    pub timeout_secs: u64,
}

impl PromptPlan {
    pub fn non_interactive() -> Self {
        Self {
            kind: PromptPlanKind::NonInteractive,
            actions: Vec::new(),
            reply_placeholder: None,
            reply_prefix_keys: Vec::new(),
            timeout_secs: 0,
        }
    }
}

/// One choice of a [`PendingPrompt`], in the agent's own words.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PromptOption {
    pub id: String,
    pub label: String,
    /// What the agent printed under the label.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
}

/// One line of what a [`PendingPrompt`] is about.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PromptLine {
    pub text: String,
    /// Part of the command or file the agent framed.
    #[serde(default)]
    pub code: bool,
}

/// A numbered question on an agent's screen that can be answered from outside its pane.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PendingPrompt {
    /// Fingerprint an answer must match, so it never reaches another question.
    pub menu: u64,
    /// What is being asked; the last line is the question itself.
    pub lines: Vec<PromptLine>,
    /// There is more above `lines` than fits here.
    #[serde(default)]
    pub clipped: bool,
    pub options: Vec<PromptOption>,
}

#[derive(Debug, Clone)]
pub struct PaneAgentSnapshot {
    pub pane_id: String,
    pub agent: AgentKind,
    pub status: AgentStatus,
    pub project: String,
    pub screen_text: String,
    pub title: String,
    pub git_branch: Option<String>,
    pub background_detail: String,
    /// Only while it works.
    pub health: Option<crate::health::Health>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentNotificationEvent {
    pub pane_id: String,
    pub agent: AgentKind,
    pub transition: NotificationTransition,
    pub title: String,
    pub subtitle: String,
    pub body: String,
    pub plan: PromptPlan,
    pub duration_secs: Option<f64>,
    /// True when the pane is already focused/viewed: play the audio cue without popping a banner.
    #[serde(default)]
    pub sound_only: bool,
}
