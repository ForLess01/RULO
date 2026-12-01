use crate::terminal::{CellFlags, RenderCell, TerminalRenderSnapshot};
use crate::theme::Rgba;
use crate::workspace::{NavDirection, Rect, SessionFilter, SessionGroup, SplitDirection, SplitNode};
use ret_agents::{AgentKind, AgentNotificationEvent, AgentQuota, AgentStatus};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::io::{self, Read, Write};
use std::path::PathBuf;

pub fn pack_rgba(c: Rgba) -> u32 {
    let r = (c.r.clamp(0.0, 1.0) * 255.0).round() as u32;
    let g = (c.g.clamp(0.0, 1.0) * 255.0).round() as u32;
    let b = (c.b.clamp(0.0, 1.0) * 255.0).round() as u32;
    let a = (c.a.clamp(0.0, 1.0) * 255.0).round() as u32;
    (r << 24) | (g << 16) | (b << 8) | a
}

pub fn unpack_rgba(v: u32) -> Rgba {
    Rgba {
        r: ((v >> 24) & 0xFF) as f32 / 255.0,
        g: ((v >> 16) & 0xFF) as f32 / 255.0,
        b: ((v >> 8) & 0xFF) as f32 / 255.0,
        a: (v & 0xFF) as f32 / 255.0,
    }
}

pub fn pack_flags(f: CellFlags) -> u8 {
    let mut b = 0u8;
    if f.bold {
        b |= 1 << 0;
    }
    if f.italic {
        b |= 1 << 1;
    }
    if f.underline {
        b |= 1 << 2;
    }
    if f.dim {
        b |= 1 << 3;
    }
    if f.wide {
        b |= 1 << 4;
    }
    if f.wide_spacer {
        b |= 1 << 5;
    }
    b
}

pub fn unpack_flags(b: u8) -> CellFlags {
    CellFlags {
        bold: (b & (1 << 0)) != 0,
        italic: (b & (1 << 1)) != 0,
        underline: (b & (1 << 2)) != 0,
        dim: (b & (1 << 3)) != 0,
        wide: (b & (1 << 4)) != 0,
        wide_spacer: (b & (1 << 5)) != 0,
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct CompactCell(pub char, pub u32, pub u32, pub u8);

impl CompactCell {
    pub fn from_cell(c: &RenderCell) -> Self {
        Self(c.ch, pack_rgba(c.fg), pack_rgba(c.bg), pack_flags(c.flags))
    }

    pub fn to_cell(self) -> RenderCell {
        RenderCell {
            ch: self.0,
            fg: unpack_rgba(self.1),
            bg: unpack_rgba(self.2),
            flags: unpack_flags(self.3),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompactPaneSnapshot {
    pub cols: usize,
    pub rows: usize,
    pub cells: Vec<CompactCell>,
    pub cursor_col: usize,
    pub cursor_row: usize,
    pub cursor_visible: bool,
    pub display_offset: usize,
    pub title: String,
}

impl CompactPaneSnapshot {
    pub fn from_snapshot(s: &TerminalRenderSnapshot) -> Self {
        Self {
            cols: s.cols,
            rows: s.rows,
            cells: s.cells.iter().map(CompactCell::from_cell).collect(),
            cursor_col: s.cursor_col,
            cursor_row: s.cursor_row,
            cursor_visible: s.cursor_visible,
            display_offset: s.display_offset,
            title: s.title.clone(),
        }
    }

    pub fn to_snapshot(&self) -> TerminalRenderSnapshot {
        TerminalRenderSnapshot {
            cols: self.cols,
            rows: self.rows,
            cells: self.cells.iter().map(|c| c.to_cell()).collect(),
            cursor_col: self.cursor_col,
            cursor_row: self.cursor_row,
            cursor_visible: self.cursor_visible,
            display_offset: self.display_offset,
            title: self.title.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionView {
    pub pane_id: String,
    pub tab_id: String,
    pub title: String,
    pub project: String,
    pub cwd: PathBuf,
    pub agent: AgentKind,
    pub status: AgentStatus,
    pub status_detail: String,
    pub elapsed_secs: f64,
    pub archived: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TabView {
    pub id: String,
    pub root: SplitNode,
    pub focused_pane: String,
    pub zoomed: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct QuotaView {
    pub used_percent: Option<f32>,
    pub resets_in: Option<String>,
    pub window_label: Option<String>,
    pub rate_limited: bool,
}

impl QuotaView {
    pub fn from_quota(q: &AgentQuota) -> Self {
        Self {
            used_percent: q.used_percent,
            resets_in: q.resets_in.clone(),
            window_label: q.window_label.clone(),
            rate_limited: q.rate_limited,
        }
    }

    pub fn remaining_percent(&self) -> Option<f32> {
        if self.rate_limited {
            return Some(0.0);
        }
        self.used_percent.map(|u| (100.0 - u).clamp(0.0, 100.0))
    }

    pub fn effective_used_percent(&self) -> Option<f32> {
        if self.rate_limited {
            return Some(100.0);
        }
        self.used_percent.map(|u| u.clamp(0.0, 100.0))
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WorkspaceView {
    pub sessions: Vec<SessionView>,
    pub tabs: Vec<TabView>,
    pub active_tab: usize,
    pub visible_panes: HashMap<String, CompactPaneSnapshot>,
    pub quotas: HashMap<AgentKind, QuotaView>,
}

impl WorkspaceView {
    pub fn active_tab(&self) -> Option<&TabView> {
        self.tabs.get(self.active_tab)
    }

    pub fn focused_pane_id(&self) -> Option<&str> {
        self.active_tab().map(|t| t.focused_pane.as_str())
    }

    pub fn session(&self, pane_id: &str) -> Option<&SessionView> {
        self.sessions.iter().find(|s| s.pane_id == pane_id)
    }

    pub fn focused_session(&self) -> Option<&SessionView> {
        let id = self.focused_pane_id()?;
        self.session(id)
    }

    pub fn quota(&self, agent: AgentKind) -> QuotaView {
        self.quotas.get(&agent).cloned().unwrap_or_default()
    }

    pub fn counts(&self) -> (usize, usize, usize, usize) {
        let mut all = 0;
        let mut waiting = 0;
        let mut working = 0;
        let mut archived = 0;
        for s in &self.sessions {
            if s.archived {
                archived += 1;
                continue;
            }
            all += 1;
            if s.status.is_waiting() {
                waiting += 1;
            }
            if s.status.is_working() {
                working += 1;
            }
        }
        (all, waiting, working, archived)
    }

    pub fn grouped_sessions(
        &self,
        filter: SessionFilter,
        search_query: &str,
        archived_expanded: bool,
    ) -> Vec<SessionGroup> {
        let query = search_query.trim().to_ascii_lowercase();
        let mut groups: BTreeMap<String, Vec<String>> = BTreeMap::new();

        for s in &self.sessions {
            if s.archived != archived_expanded {
                continue;
            }
            if !archived_expanded {
                match filter {
                    SessionFilter::All => {}
                    SessionFilter::Waiting if !s.status.is_waiting() => continue,
                    SessionFilter::Working if !s.status.is_working() => continue,
                    _ => {}
                }
            }
            if !query.is_empty() {
                let hay = format!(
                    "{} {} {} {}",
                    s.project,
                    s.title,
                    s.agent.display_name(),
                    s.status_detail
                )
                .to_ascii_lowercase();
                if !hay.contains(&query) {
                    continue;
                }
            }
            groups
                .entry(s.project.clone())
                .or_default()
                .push(s.pane_id.clone());
        }

        groups
            .into_iter()
            .map(|(project, pane_ids)| SessionGroup { project, pane_ids })
            .collect()
    }

    pub fn tab_display_info(&self, tab: &TabView) -> (AgentKind, String, AgentStatus, bool) {
        if let Some(s) = self.session(&tab.focused_pane) {
            return (s.agent, s.title.clone(), s.status, tab.zoomed);
        }
        (
            AgentKind::Shell,
            "Zsh".to_string(),
            AgentStatus::Idle,
            tab.zoomed,
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ClientRequest {
    Attach {
        initial_cwd: PathBuf,
    },
    SpawnTab {
        cwd: Option<PathBuf>,
        agent: Option<AgentKind>,
        cols: usize,
        rows: usize,
    },
    SplitFocused {
        direction: SplitDirection,
        agent: Option<AgentKind>,
        cols: usize,
        rows: usize,
    },
    ClosePane {
        pane_id: String,
    },
    CloseTab {
        tab_idx: usize,
    },
    FocusPane {
        pane_id: String,
    },
    SelectTab {
        index: usize,
    },
    SelectTabRelative {
        delta: isize,
    },
    CycleFocusInTab {
        delta: isize,
    },
    FocusSpatial {
        dir: NavDirection,
        main_rect: Rect,
    },
    FocusNextAgent {
        delta: isize,
    },
    FocusNextWaitingAgent,
    ToggleZoom,
    EqualizeSplits,
    SetDividerRatio {
        path: Vec<bool>,
        ratio: f32,
    },
    ResizeFocusedSplit {
        dir: NavDirection,
        step: f32,
    },
    ArchivePane {
        pane_id: String,
    },
    ResizePane {
        pane_id: String,
        cols: usize,
        rows: usize,
    },
    WriteBytes {
        pane_id: String,
        bytes: Vec<u8>,
    },
    SendText {
        pane_id: String,
        text: String,
    },
    SubmitText {
        pane_id: String,
        text: String,
    },
    SendNamedKeys {
        pane_id: String,
        keys: Vec<String>,
    },
    ScrollLines {
        pane_id: String,
        delta: i32,
    },
    ScrollToBottom {
        pane_id: String,
    },
    ExtractSelection {
        pane_id: String,
        start: (usize, usize),
        end: (usize, usize),
    },
    SetClientFocus {
        frontmost: bool,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum DaemonMessage {
    State(WorkspaceView),
    Selection { text: String },
    Notify(AgentNotificationEvent),
    Dismiss(String),
    ShutdownEmpty,
}

const MAX_FRAME_LEN: usize = 32 * 1024 * 1024;

pub fn write_frame<W: Write, T: Serialize>(writer: &mut W, msg: &T) -> io::Result<()> {
    let payload = serde_json::to_vec(msg)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
    let len = payload.len() as u32;
    writer.write_all(&len.to_le_bytes())?;
    writer.write_all(&payload)?;
    writer.flush()
}

pub fn read_frame<R: Read, T: for<'de> Deserialize<'de>>(reader: &mut R) -> io::Result<T> {
    let mut len_buf = [0u8; 4];
    reader.read_exact(&mut len_buf)?;
    let len = u32::from_le_bytes(len_buf) as usize;
    if len == 0 || len > MAX_FRAME_LEN {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("invalid IPC frame length: {len}"),
        ));
    }
    let mut payload = vec![0u8; len];
    reader.read_exact(&mut payload)?;
    serde_json::from_slice(&payload)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))
}

pub fn default_state_dir() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".to_string());
    PathBuf::from(home).join(".local").join("state").join("ret")
}

pub fn default_socket_path() -> PathBuf {
    default_state_dir().join("ret.sock")
}
