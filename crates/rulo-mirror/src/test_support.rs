//! Builders for workspace views used by the unit tests.

use rulo_agents::{AgentKind, AgentStatus};
use rulo_core::ipc::{CompactCell, CompactPaneSnapshot, SessionView, TabView, WorkspaceView};
use rulo_core::terminal::CursorShapeKind;
use rulo_core::workspace::SplitNode;
use std::collections::HashMap;
use std::path::PathBuf;

pub const FG: u32 = 0xC8C8C8FF;
pub const BG: u32 = 0x101014FF;

pub fn snapshot(lines: &[&str], cols: usize) -> CompactPaneSnapshot {
    let mut cells = Vec::new();
    for line in lines {
        let mut row: Vec<CompactCell> = line.chars().map(|c| CompactCell(c, FG, BG, 0)).collect();
        row.resize(cols, CompactCell(' ', FG, BG, 0));
        cells.extend(row);
    }
    CompactPaneSnapshot {
        cols,
        rows: lines.len(),
        cells,
        cursor_col: 0,
        cursor_row: 0,
        cursor_visible: false,
        cursor_shape: CursorShapeKind::Block,
        display_offset: 0,
        title: String::new(),
        term_mode: 0,
        semantic_colors: false,
        hyperlinks: Vec::new(),
        blocks: Vec::new(),
        spare_rows: Vec::new(),
        filled_rows: 0,
        top_line: None,
        spare_skip: 0,
    }
}

pub fn session(pane: &str, agent: AgentKind, status: AgentStatus) -> SessionView {
    SessionView {
        pane_id: pane.into(),
        tab_id: format!("t-{pane}"),
        title: "zsh".into(),
        project: "RULO".into(),
        cwd: PathBuf::from("/tmp"),
        agent,
        status,
        status_detail: String::new(),
        turn_tokens: None,
        elapsed_secs: 0.0,
        archived: false,
        git_branch: None,
        git_added: 0,
        git_deleted: 0,
        rss_bytes: 0,
        cpu_percent: 0.0,
        background_tasks: 0,
        background_detail: String::new(),
        prompt: None,
        continues_after_limit: None,
        health: None,
        work: None,
    }
}

pub fn view_with(snap: CompactPaneSnapshot) -> WorkspaceView {
    let mut visible_panes = HashMap::new();
    visible_panes.insert("p1".to_string(), snap);
    WorkspaceView {
        protocol_version: 0,
        sessions: vec![
            session("p1", AgentKind::Claude, AgentStatus::Working),
            session("p2", AgentKind::Codex, AgentStatus::Blocked),
        ],
        tabs: vec![
            TabView {
                id: "t-p1".into(),
                space_id: String::new(),
                root: SplitNode::Leaf("p1".into()),
                focused_pane: "p1".into(),
                zoomed: false,
            },
            TabView {
                id: "t-p2".into(),
                space_id: String::new(),
                root: SplitNode::Leaf("p2".into()),
                focused_pane: "p2".into(),
                zoomed: false,
            },
        ],
        active_tab: 0,
        visible_panes,
        pane_gens: HashMap::new(),
        quotas: HashMap::new(),
        daemon_rss_bytes: 0,
        daemon_cpu_percent: 0.0,
        remote_controls: Vec::new(),
        mirror_clients: 0,
        mirrors: Vec::new(),
        supervision: 0,
        reopens: false,
        left_behind: 0,
        missing_agents: Vec::new(),
        tasks_seen: 0,
        conflicts: Vec::new(),
    }
}
