pub mod client;
pub mod config;
pub mod daemon;
pub mod git;
pub mod ipc;
pub mod process;
pub mod terminal;
pub mod theme;
pub mod workspace;

pub use client::DaemonClient;
pub use config::{parse_hex_color, AppConfig, QuotaRingMode, TerminalInputMode};
pub use git::{GitRepoStats, GitStatsCache};
pub use ipc::{
    pack_rgba, unpack_rgba, AgentChatGroup, ClientRequest, CompactCell, CompactPaneSnapshot,
    DaemonMessage, ProjectSummary, QuotaView, SessionView, TabView, TermModifiers,
    TermMouseAction, TermMouseButton, WorkspaceView, IPC_PROTOCOL_VERSION,
};
pub use process::{
    compute_cpu_percent, inspect_pty_process, sample_pid_usage, sample_pty_tree_usage,
    sample_soc_temperature_c, LiveProcessInfo, ResourceUsage,
};
pub use terminal::{CellFlags, RenderCell, TerminalPane, TerminalRenderSnapshot};
pub use theme::{Rgba, Theme};
pub use workspace::{
    resolve_project_name, NavDirection, Rect, SessionFilter, SessionGroup, SessionMeta,
    SplitDirection, SplitDivider, SplitNode, Tab, Workspace,
};
