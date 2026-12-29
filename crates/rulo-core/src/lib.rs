pub mod briefing;
pub mod checkpoints;
pub mod checks;
pub mod client;
pub mod compat;
pub mod config;
pub mod conflicts;
pub mod context;
pub mod daemon;
mod env_sanitize;
pub mod git;
pub mod i18n;
pub mod ipc;
pub mod journal;
pub mod limit_wait;
pub mod process;
pub mod process_table;
pub mod push;
pub mod remote_control;
pub mod resume;
pub mod review;
pub mod saved_workspace;
pub mod secrets;
pub mod shell_integration;
pub mod size_policy;
pub mod supervise;
pub mod tasks;
pub mod terminal;
pub mod theme;
pub mod themes;
pub mod transport;
pub mod usage;
pub mod workspace;
pub mod worktree;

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
pub use config::{
    APP_ICON_NAMES, AppConfig, DEFAULT_APP_ICON, MacosOptionAsAlt, QuotaRingMode, RightClickAction,
    TerminalInputMode, WarpDockStyle, WorkingAnimation, WorkingAnimationPosition,
    canonical_app_icon, parse_hex_color,
};
pub use git::{GitRepoStats, GitStatsCache};
pub use i18n::{Language, current_lang, is_es, set_lang, tr, tr_lang, translate_status_text};
pub use ipc::{
    AgentChatGroup, CELL_COLOR_CURSOR, CELL_COLOR_DEFAULT_BG, CELL_COLOR_DEFAULT_FG,
    CELL_FLAG_WRAPLINE, ClientRequest, CompactCell, CompactCommandBlock, CompactHyperlinkSpan,
    CompactPaneSnapshot, DaemonMessage, IPC_PROTOCOL_VERSION, ProjectChatGroup, ProjectSummary,
    QuotaView, RemoteControlState, RemoteControlView, SemanticCellColor, SessionView, TabView,
    TermModifiers, TermMouseAction, TermMouseButton, WorkspaceView, decode_semantic_color,
    is_default_cell_bg, pack_ansi_color, pack_rgba, resolve_cell_color, unpack_rgba,
};
pub use process::{
    LiveProcessInfo, ResourceUsage, compute_cpu_percent, inspect_pty_process, sample_pid_usage,
    sample_pty_tree_usage, sample_soc_temperature_c,
};
pub use remote_control::{RemoteControlManager, RemoteControlScreen, parse_screen};
pub use shell_integration::{OscEvent, OscScanner, ShellPromptState};
pub use terminal::{CellFlags, RenderCell, TerminalPane, TerminalRenderSnapshot};
pub use theme::{Rgba, Theme};
pub use workspace::{
    NavDirection, Rect, SessionFilter, SessionGroup, SessionMeta, SplitDirection, SplitDivider,
    SplitNode, StatusAge, Tab, Workspace, resolve_project_name, resolve_project_root,
};
