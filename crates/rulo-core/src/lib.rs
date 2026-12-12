pub mod client;
pub mod config;
pub mod daemon;
pub mod git;
pub mod ipc;
pub mod process;
pub mod terminal;
pub mod theme;
pub mod themes;
pub mod transport;
pub mod workspace;

use std::path::PathBuf;

/// Resolves the current user's home directory across macOS, Linux, and Windows.
pub fn home_dir() -> PathBuf {
    if let Ok(home) = std::env::var("HOME") {
        if !home.is_empty() {
            return PathBuf::from(home);
        }
    }
    #[cfg(target_os = "windows")]
    {
        if let Ok(profile) = std::env::var("USERPROFILE") {
            if !profile.is_empty() {
                return PathBuf::from(profile);
            }
        }
        if let (Ok(drive), Ok(path)) = (std::env::var("HOMEDRIVE"), std::env::var("HOMEPATH")) {
            let combined = format!("{drive}{path}");
            if !combined.is_empty() {
                return PathBuf::from(combined);
            }
        }
    }
    std::env::temp_dir()
}

pub use client::DaemonClient;
pub use config::{canonical_app_icon, parse_hex_color, AppConfig, RightClickAction, APP_ICON_NAMES, DEFAULT_APP_ICON, MacosOptionAsAlt, QuotaRingMode, TerminalInputMode};
pub use git::{GitRepoStats, GitStatsCache};
pub use ipc::{
    pack_rgba, unpack_rgba, AgentChatGroup, ProjectChatGroup, ClientRequest, CompactCell, CompactPaneSnapshot,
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
