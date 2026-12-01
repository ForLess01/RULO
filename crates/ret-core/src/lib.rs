pub mod client;
pub mod config;
pub mod daemon;
pub mod ipc;
pub mod process;
pub mod terminal;
pub mod theme;
pub mod workspace;

pub use client::DaemonClient;
pub use config::{AppConfig, QuotaRingMode};
pub use ipc::{
    ClientRequest, CompactCell, CompactPaneSnapshot, DaemonMessage, QuotaView, SessionView,
    TabView, WorkspaceView,
};
pub use process::{inspect_pty_process, LiveProcessInfo};
pub use terminal::{CellFlags, RenderCell, TerminalPane, TerminalRenderSnapshot};
pub use theme::{Rgba, Theme};
pub use workspace::{
    NavDirection, Rect, SessionFilter, SessionGroup, SessionMeta, SplitDirection, SplitDivider,
    SplitNode, Tab, Workspace,
};
