use crate::terminal::TerminalPane;
use ret_agents::{
    detect_agent_kind, extract_live_status_line, infer_agent_status, AgentKind, AgentStatus,
    PaneAgentSnapshot,
};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    pub fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && px <= self.x + self.w && py >= self.y && py <= self.y + self.h
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SplitDirection {
    /// Side-by-side panes (left | right), like the reference screenshot.
    Vertical,
    /// Stacked panes (top / bottom).
    Horizontal,
}

#[derive(Debug, Clone, Copy)]
pub struct SplitDivider {
    pub rect: Rect,
    pub direction: SplitDirection,
}

#[derive(Debug, Clone)]
pub enum SplitNode {
    Leaf(String),
    Split {
        direction: SplitDirection,
        ratio: f32,
        first: Box<SplitNode>,
        second: Box<SplitNode>,
    },
}

impl SplitNode {
    pub fn layout(&self, bounds: Rect, divider_px: f32) -> (Vec<(String, Rect)>, Vec<SplitDivider>) {
        let mut panes = Vec::new();
        let mut dividers = Vec::new();
        self.layout_inner(bounds, divider_px, &mut panes, &mut dividers);
        (panes, dividers)
    }

    fn layout_inner(
        &self,
        bounds: Rect,
        divider_px: f32,
        panes: &mut Vec<(String, Rect)>,
        dividers: &mut Vec<SplitDivider>,
    ) {
        match self {
            SplitNode::Leaf(id) => {
                panes.push((id.clone(), bounds));
            }
            SplitNode::Split {
                direction,
                ratio,
                first,
                second,
            } => {
                let r = ratio.clamp(0.15, 0.85);
                match direction {
                    SplitDirection::Vertical => {
                        let first_w = ((bounds.w - divider_px) * r).round().max(40.0);
                        let second_x = bounds.x + first_w + divider_px;
                        let second_w = (bounds.w - first_w - divider_px).max(40.0);
                        dividers.push(SplitDivider {
                            rect: Rect::new(bounds.x + first_w, bounds.y, divider_px, bounds.h),
                            direction: SplitDirection::Vertical,
                        });
                        first.layout_inner(
                            Rect::new(bounds.x, bounds.y, first_w, bounds.h),
                            divider_px,
                            panes,
                            dividers,
                        );
                        second.layout_inner(
                            Rect::new(second_x, bounds.y, second_w, bounds.h),
                            divider_px,
                            panes,
                            dividers,
                        );
                    }
                    SplitDirection::Horizontal => {
                        let first_h = ((bounds.h - divider_px) * r).round().max(40.0);
                        let second_y = bounds.y + first_h + divider_px;
                        let second_h = (bounds.h - first_h - divider_px).max(40.0);
                        dividers.push(SplitDivider {
                            rect: Rect::new(bounds.x, bounds.y + first_h, bounds.w, divider_px),
                            direction: SplitDirection::Horizontal,
                        });
                        first.layout_inner(
                            Rect::new(bounds.x, bounds.y, bounds.w, first_h),
                            divider_px,
                            panes,
                            dividers,
                        );
                        second.layout_inner(
                            Rect::new(bounds.x, second_y, bounds.w, second_h),
                            divider_px,
                            panes,
                            dividers,
                        );
                    }
                }
            }
        }
    }

    pub fn split_leaf(&mut self, target: &str, new_pane: String, direction: SplitDirection) -> bool {
        match self {
            SplitNode::Leaf(id) if id == target => {
                let existing = SplitNode::Leaf(id.clone());
                let added = SplitNode::Leaf(new_pane);
                *self = SplitNode::Split {
                    direction,
                    ratio: 0.5,
                    first: Box::new(existing),
                    second: Box::new(added),
                };
                true
            }
            SplitNode::Leaf(_) => false,
            SplitNode::Split { first, second, .. } => {
                first.split_leaf(target, new_pane.clone(), direction)
                    || second.split_leaf(target, new_pane, direction)
            }
        }
    }

    pub fn remove_leaf(&mut self, target: &str) -> RemoveResult {
        match self {
            SplitNode::Leaf(id) => {
                if id == target {
                    RemoveResult::RemovedSelf
                } else {
                    RemoveResult::NotFound
                }
            }
            SplitNode::Split { first, second, .. } => {
                match first.remove_leaf(target) {
                    RemoveResult::RemovedSelf => {
                        let sibling = (**second).clone();
                        *self = sibling;
                        return RemoveResult::RemovedDescendant;
                    }
                    RemoveResult::RemovedDescendant => return RemoveResult::RemovedDescendant,
                    RemoveResult::NotFound => {}
                }
                match second.remove_leaf(target) {
                    RemoveResult::RemovedSelf => {
                        let sibling = (**first).clone();
                        *self = sibling;
                        RemoveResult::RemovedDescendant
                    }
                    RemoveResult::RemovedDescendant => RemoveResult::RemovedDescendant,
                    RemoveResult::NotFound => RemoveResult::NotFound,
                }
            }
        }
    }

    pub fn first_leaf(&self) -> String {
        match self {
            SplitNode::Leaf(id) => id.clone(),
            SplitNode::Split { first, .. } => first.first_leaf(),
        }
    }

    pub fn pane_ids(&self) -> Vec<String> {
        let mut ids = Vec::new();
        self.collect_ids(&mut ids);
        ids
    }

    fn collect_ids(&self, out: &mut Vec<String>) {
        match self {
            SplitNode::Leaf(id) => out.push(id.clone()),
            SplitNode::Split { first, second, .. } => {
                first.collect_ids(out);
                second.collect_ids(out);
            }
        }
    }
}

pub enum RemoveResult {
    NotFound,
    RemovedSelf,
    RemovedDescendant,
}

#[derive(Debug, Clone)]
pub struct Tab {
    pub id: String,
    pub root: SplitNode,
    pub focused_pane: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionFilter {
    All,
    Waiting,
    Working,
}

pub struct SessionMeta {
    pub pane_id: String,
    pub tab_id: String,
    pub title: String,
    pub project: String,
    pub cwd: PathBuf,
    pub agent: AgentKind,
    pub status: AgentStatus,
    pub status_detail: String,
    pub created_at: Instant,
    pub last_activity: Instant,
    pub archived: bool,
    pub pane: Arc<TerminalPane>,
}

pub struct SessionGroup {
    pub project: String,
    pub pane_ids: Vec<String>,
}

pub struct Workspace {
    pub sessions: Vec<SessionMeta>,
    pub tabs: Vec<Tab>,
    pub active_tab: usize,
    pub sidebar_visible: bool,
    pub sidebar_width: f32,
    pub filter: SessionFilter,
    pub search_query: String,
    pub search_focused: bool,
    pub archived_expanded: bool,
    pub sound_enabled: bool,
    pub notifications_enabled: bool,
    pub sidebar_scroll: f32,
    next_id: u64,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl Workspace {
    pub fn new(wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        Self {
            sessions: Vec::new(),
            tabs: Vec::new(),
            active_tab: 0,
            sidebar_visible: true,
            sidebar_width: 260.0,
            filter: SessionFilter::All,
            search_query: String::new(),
            search_focused: false,
            archived_expanded: false,
            sound_enabled: true,
            notifications_enabled: true,
            sidebar_scroll: 0.0,
            next_id: 1,
            wake,
        }
    }

    fn alloc_id(&mut self, prefix: &str) -> String {
        let id = self.next_id;
        self.next_id += 1;
        format!("{prefix}-{id}")
    }

    pub fn spawn_tab(
        &mut self,
        cwd: PathBuf,
        agent_override: Option<AgentKind>,
        cols: usize,
        rows: usize,
    ) -> Result<String, String> {
        let pane_id = self.alloc_id("pane");
        let tab_id = self.alloc_id("tab");
        let cmd = agent_override.and_then(|a| a.launch_command());
        let pane = Arc::new(TerminalPane::spawn(
            cwd.clone(),
            cmd,
            cols,
            rows,
            Arc::clone(&self.wake),
        )?);

        let agent = agent_override.unwrap_or(AgentKind::Shell);
        let project = resolve_project_name(&cwd);
        let title = if agent.is_ai_agent() {
            agent.display_name().to_string()
        } else {
            project.clone()
        };
        let now = Instant::now();

        self.sessions.push(SessionMeta {
            pane_id: pane_id.clone(),
            tab_id: tab_id.clone(),
            title,
            project,
            cwd,
            agent,
            status: AgentStatus::Idle,
            status_detail: if agent.is_ai_agent() {
                "Starting...".to_string()
            } else {
                "Shell".to_string()
            },
            created_at: now,
            last_activity: now,
            archived: false,
            pane,
        });

        self.tabs.push(Tab {
            id: tab_id,
            root: SplitNode::Leaf(pane_id.clone()),
            focused_pane: pane_id.clone(),
        });
        self.active_tab = self.tabs.len() - 1;
        Ok(pane_id)
    }

    pub fn split_focused(
        &mut self,
        direction: SplitDirection,
        agent_override: Option<AgentKind>,
        cols: usize,
        rows: usize,
    ) -> Result<String, String> {
        let Some(tab) = self.tabs.get(self.active_tab) else {
            let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
            return self.spawn_tab(cwd, agent_override, cols, rows);
        };
        let target_pane = tab.focused_pane.clone();
        let tab_id = tab.id.clone();
        let cwd = self
            .session(&target_pane)
            .map(|s| s.cwd.clone())
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/")));

        let pane_id = self.alloc_id("pane");
        let cmd = agent_override.and_then(|a| a.launch_command());
        let pane = Arc::new(TerminalPane::spawn(
            cwd.clone(),
            cmd,
            cols,
            rows,
            Arc::clone(&self.wake),
        )?);

        let agent = agent_override.unwrap_or(AgentKind::Shell);
        let project = resolve_project_name(&cwd);
        let title = if agent.is_ai_agent() {
            agent.display_name().to_string()
        } else {
            project.clone()
        };
        let now = Instant::now();

        self.sessions.push(SessionMeta {
            pane_id: pane_id.clone(),
            tab_id,
            title,
            project,
            cwd,
            agent,
            status: AgentStatus::Idle,
            status_detail: if agent.is_ai_agent() {
                "Starting...".to_string()
            } else {
                "Shell".to_string()
            },
            created_at: now,
            last_activity: now,
            archived: false,
            pane,
        });

        if let Some(tab) = self.tabs.get_mut(self.active_tab) {
            tab.root.split_leaf(&target_pane, pane_id.clone(), direction);
            tab.focused_pane = pane_id.clone();
        }
        Ok(pane_id)
    }

    pub fn close_pane(&mut self, pane_id: &str) -> bool {
        self.sessions.retain(|s| s.pane_id != pane_id);

        let mut remove_tab_idx = None;
        for (idx, tab) in self.tabs.iter_mut().enumerate() {
            match tab.root.remove_leaf(pane_id) {
                RemoveResult::RemovedSelf => {
                    remove_tab_idx = Some(idx);
                    break;
                }
                RemoveResult::RemovedDescendant => {
                    if tab.focused_pane == pane_id {
                        tab.focused_pane = tab.root.first_leaf();
                    }
                    break;
                }
                RemoveResult::NotFound => {}
            }
        }

        if let Some(idx) = remove_tab_idx {
            self.tabs.remove(idx);
            if self.active_tab >= self.tabs.len() && !self.tabs.is_empty() {
                self.active_tab = self.tabs.len() - 1;
            }
        }

        self.tabs.is_empty()
    }

    pub fn archive_pane(&mut self, pane_id: &str) {
        if let Some(s) = self.sessions.iter_mut().find(|s| s.pane_id == pane_id) {
            s.archived = !s.archived;
        }
    }

    pub fn active_tab(&self) -> Option<&Tab> {
        self.tabs.get(self.active_tab)
    }

    pub fn focused_pane_id(&self) -> Option<&str> {
        self.active_tab().map(|t| t.focused_pane.as_str())
    }

    pub fn focused_session(&self) -> Option<&SessionMeta> {
        let id = self.focused_pane_id()?;
        self.session(id)
    }

    pub fn session(&self, pane_id: &str) -> Option<&SessionMeta> {
        self.sessions.iter().find(|s| s.pane_id == pane_id)
    }

    pub fn focus_pane(&mut self, pane_id: &str) -> bool {
        if let Some(s) = self.sessions.iter_mut().find(|s| s.pane_id == pane_id) {
            s.archived = false;
        }
        for (idx, tab) in self.tabs.iter_mut().enumerate() {
            if tab.root.pane_ids().iter().any(|id| id == pane_id) {
                self.active_tab = idx;
                tab.focused_pane = pane_id.to_string();
                return true;
            }
        }
        false
    }

    pub fn select_tab(&mut self, index: usize) {
        if index < self.tabs.len() {
            self.active_tab = index;
        }
    }

    pub fn cycle_focus_in_tab(&mut self, delta: isize) {
        let Some(tab) = self.tabs.get_mut(self.active_tab) else {
            return;
        };
        let ids = tab.root.pane_ids();
        if ids.len() <= 1 {
            return;
        }
        let cur = ids
            .iter()
            .position(|id| id == &tab.focused_pane)
            .unwrap_or(0) as isize;
        let next = (cur + delta).rem_euclid(ids.len() as isize) as usize;
        tab.focused_pane = ids[next].clone();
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

    pub fn grouped_sessions(&self) -> Vec<SessionGroup> {
        let query = self.search_query.trim().to_ascii_lowercase();
        let mut groups: BTreeMap<String, Vec<String>> = BTreeMap::new();

        for s in &self.sessions {
            if s.archived != self.archived_expanded {
                continue;
            }
            if !self.archived_expanded {
                match self.filter {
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

    /// Scans all sessions, updates live agent classification & status, and returns snapshots
    /// for `ret_agents::AgentMonitor`.
    pub fn refresh_agent_states(&mut self) -> Vec<PaneAgentSnapshot> {
        let mut snapshots = Vec::with_capacity(self.sessions.len());
        let active_window = Duration::from_millis(1800);

        for s in &mut self.sessions {
            let screen = s.pane.extract_screen_text();
            let raw_title = s.pane.title();
            let detected = detect_agent_kind(s.pane.command_hint(), &raw_title, &screen);
            if detected.is_ai_agent() {
                s.agent = detected;
            }

            let recently_active = s.pane.is_recently_active(active_window);
            if recently_active {
                s.last_activity = s.pane.last_output_instant();
            }

            let new_status = infer_agent_status(s.agent, &screen, recently_active, s.status);
            s.status = new_status;
            s.status_detail = extract_live_status_line(s.agent, new_status, &screen);

            if !raw_title.trim().is_empty()
                && raw_title.trim() != "zsh"
                && raw_title.trim() != "bash"
            {
                s.title = raw_title.trim().to_string();
            } else if s.agent.is_ai_agent() && s.title == s.project {
                s.title = s.agent.display_name().to_string();
            }

            snapshots.push(PaneAgentSnapshot {
                pane_id: s.pane_id.clone(),
                agent: s.agent,
                status: s.status,
                project: s.project.clone(),
                screen_text: screen,
                title: s.title.clone(),
            });
        }
        snapshots
    }

    pub fn tab_display_info(&self, tab: &Tab) -> (AgentKind, String, AgentStatus) {
        if let Some(s) = self.session(&tab.focused_pane) {
            return (s.agent, s.title.clone(), s.status);
        }
        (AgentKind::Shell, "Terminal".to_string(), AgentStatus::Idle)
    }
}

pub fn resolve_project_name(cwd: &Path) -> String {
    let mut cur = Some(cwd);
    while let Some(dir) = cur {
        if dir.join(".git").exists() {
            if let Some(name) = dir.file_name().and_then(|n| n.to_str()) {
                return name.to_string();
            }
        }
        cur = dir.parent();
    }
    cwd.file_name()
        .and_then(|n| n.to_str())
        .map(str::to_string)
        .unwrap_or_else(|| "home".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_tree_layouts_vertical_and_removes_cleanly() {
        let mut tree = SplitNode::Leaf("p1".to_string());
        assert!(tree.split_leaf("p1", "p2".to_string(), SplitDirection::Vertical));
        let (rects, dividers) = tree.layout(Rect::new(0.0, 0.0, 1001.0, 600.0), 1.0);
        assert_eq!(rects.len(), 2);
        assert_eq!(dividers.len(), 1);
        assert_eq!(rects[0].0, "p1");
        assert_eq!(rects[1].0, "p2");
        assert!((rects[0].1.w - 500.0).abs() < 1.5);
        assert!((rects[1].1.w - 500.0).abs() < 1.5);

        assert!(matches!(tree.remove_leaf("p1"), RemoveResult::RemovedDescendant));
        assert_eq!(tree.pane_ids(), vec!["p2"]);
    }
}
