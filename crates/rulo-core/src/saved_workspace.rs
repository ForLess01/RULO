//! The tabs, splits and chats kept on disk, so they come back when the daemon starts again after
//! an update, a crash or a reboot.

use crate::workspace::SplitNode;
use rulo_agents::AgentKind;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const VERSION: u32 = 1;
const MAX_FILE: u64 = 4 * 1024 * 1024;
/// A logout or an update ends the programs a moment before the daemon. Waiting for the workspace
/// to settle keeps that from being saved as if the user had closed everything.
const SETTLE: Duration = Duration::from_secs(3);
/// Programs may animate their titles, so those neither delay the rest nor are saved each time.
const TITLES_SETTLE: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedWorkspace {
    pub version: u32,
    pub active_tab: usize,
    pub tabs: Vec<SavedTab>,
    pub sessions: Vec<SavedSession>,
    #[serde(default)]
    pub space_projects: std::collections::BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedTab {
    pub id: String,
    pub space_id: String,
    pub root: SplitNode,
    pub focused_pane: String,
    pub zoomed: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedSession {
    pub pane_id: String,
    pub tab_id: String,
    pub title: String,
    pub cwd: PathBuf,
    #[serde(deserialize_with = "agent_or_shell")]
    pub agent: AgentKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat: Option<String>,
    #[serde(default)]
    pub archived: bool,
}

/// A tab with panes that the user closed.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClosedTab {
    /// Its place among the tabs.
    pub at: usize,
    /// As it was before, with the panes that stayed open.
    pub tab: SavedTab,
    /// Only the closed ones.
    pub sessions: Vec<SavedSession>,
}

/// An agent only a newer version knows opens as a shell, instead of losing every tab.
fn agent_or_shell<'de, D: serde::Deserializer<'de>>(from: D) -> Result<AgentKind, D::Error> {
    let name = serde_json::Value::deserialize(from)?;
    Ok(serde_json::from_value(name).unwrap_or(AgentKind::Shell))
}

impl SavedWorkspace {
    pub fn new(
        active_tab: usize,
        tabs: Vec<SavedTab>,
        sessions: Vec<SavedSession>,
        space_projects: &HashMap<String, String>,
    ) -> Self {
        Self {
            version: VERSION,
            active_tab,
            tabs,
            sessions,
            space_projects: space_projects.clone().into_iter().collect(),
        }
    }

    pub fn load(path: &Path) -> Option<Self> {
        if std::fs::metadata(path).ok()?.len() > MAX_FILE {
            return None;
        }
        let text = std::fs::read_to_string(path).ok()?;
        match serde_json::from_str::<Self>(&text) {
            Ok(saved) if saved.version == VERSION && saved.is_consistent() => Some(saved),
            Ok(_) => {
                tracing::warn!("ignoring a saved workspace this version cannot read");
                None
            }
            Err(err) => {
                tracing::warn!("ignoring an unreadable saved workspace: {err}");
                None
            }
        }
    }

    /// Every split points at a pane of its own tab, and no pane is in two places.
    fn is_consistent(&self) -> bool {
        let tab_of: HashMap<&str, &str> = self
            .sessions
            .iter()
            .map(|s| (s.pane_id.as_str(), s.tab_id.as_str()))
            .collect();
        let tab_ids: HashSet<&str> = self.tabs.iter().map(|t| t.id.as_str()).collect();
        let placed: Vec<(String, &str)> = self
            .tabs
            .iter()
            .flat_map(|t| t.root.pane_ids().into_iter().map(|p| (p, t.id.as_str())))
            .collect();
        !self.tabs.is_empty()
            && tab_of.len() == self.sessions.len()
            && tab_ids.len() == self.tabs.len()
            && placed.len() == self.sessions.len()
            && placed
                .iter()
                .all(|(pane, tab)| tab_of.get(pane.as_str()) == Some(tab))
            && self
                .tabs
                .iter()
                .all(|t| t.root.contains_leaf(&t.focused_pane))
    }
}

/// Writes the workspace when it changes, and only once it has stopped changing.
pub struct WorkspaceSaver {
    path: PathBuf,
    written: Option<String>,
    /// What was written, and what waits to be, without the titles.
    written_shape: Option<String>,
    pending: Option<(String, Instant)>,
}

impl WorkspaceSaver {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            written: None,
            written_shape: None,
            pending: None,
        }
    }

    /// The workspace saved by the previous daemon.
    pub fn load(&mut self) -> Option<SavedWorkspace> {
        SavedWorkspace::load(&self.path)
    }

    /// Takes the workspace as it is `now`. Returns whether it was written.
    pub fn observe(&mut self, workspace: &SavedWorkspace, now: Instant) -> bool {
        let Ok(body) = serde_json::to_string(workspace) else {
            return false;
        };
        if self.written.as_ref() == Some(&body) {
            self.pending = None;
            return false;
        }
        let mut untitled = workspace.clone();
        untitled.sessions.iter_mut().for_each(|s| s.title.clear());
        let Ok(shape) = serde_json::to_string(&untitled) else {
            return false;
        };
        let settle = if self.written_shape.as_ref() == Some(&shape) {
            TITLES_SETTLE
        } else {
            SETTLE
        };
        match &self.pending {
            Some((seen, since)) if *seen == shape => {
                if now.saturating_duration_since(*since) < settle {
                    return false;
                }
            }
            _ => {
                self.pending = Some((shape, now));
                return false;
            }
        }
        self.pending = None;
        match write_private(&self.path, &body) {
            Ok(()) => {
                self.written = Some(body);
                self.written_shape = Some(shape);
                true
            }
            Err(err) => {
                tracing::warn!("could not save the workspace: {err}");
                false
            }
        }
    }

    /// Nothing to bring back: the user closed everything, or turned this off.
    pub fn forget(&mut self) {
        self.written = None;
        self.written_shape = None;
        self.pending = None;
        let _ = std::fs::remove_file(&self.path);
    }

    /// Whether the last saved workspace had an agent in it.
    pub fn saved_an_agent(&self) -> bool {
        self.written
            .as_ref()
            .and_then(|body| serde_json::from_str::<SavedWorkspace>(body).ok())
            .is_some_and(|w| w.sessions.iter().any(|s| s.agent.is_ai_agent()))
    }
}

/// Keeps what the user closed, to reopen it also after closing everything or a restart.
pub struct ClosedSaver {
    path: PathBuf,
    written: String,
}

impl ClosedSaver {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            written: "[]".into(),
        }
    }

    pub fn load(&mut self) -> Vec<Vec<ClosedTab>> {
        let small = std::fs::metadata(&self.path).is_ok_and(|m| m.len() <= MAX_FILE);
        let text = small.then(|| std::fs::read_to_string(&self.path).ok());
        let Some(text) = text.flatten() else {
            return Vec::new();
        };
        let mut closed: Vec<Vec<ClosedTab>> = serde_json::from_str(&text).unwrap_or_else(|err| {
            tracing::warn!("ignoring an unreadable list of closed tabs: {err}");
            Vec::new()
        });
        let placed = |c: &ClosedTab| {
            c.sessions
                .iter()
                .all(|s| c.tab.root.contains_leaf(&s.pane_id))
        };
        closed.retain(|tabs| tabs.iter().all(placed));
        self.written = text;
        closed
    }

    pub fn save(&mut self, closed: &[Vec<ClosedTab>]) {
        let Ok(body) = serde_json::to_string(closed) else {
            return;
        };
        if self.written == body {
            return;
        }
        match write_private(&self.path, &body) {
            Ok(()) => self.written = body,
            Err(err) => tracing::warn!("could not save what was closed: {err}"),
        }
    }

    pub fn forget(&mut self) {
        self.written = "[]".into();
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Titles and folders are the user's business, so nobody else may read the file. It is replaced
/// in one step: a crash leaves either the old one or the new one.
fn write_private(path: &Path, body: &str) -> std::io::Result<()> {
    use std::io::Write;
    let tmp = path.with_extension("tmp");
    let _ = std::fs::remove_file(&tmp);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&tmp)?;
    file.write_all(body.as_bytes())?;
    file.sync_all()?;
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one_tab(title: &str) -> SavedWorkspace {
        SavedWorkspace::new(
            0,
            vec![SavedTab {
                id: "tab-2".into(),
                space_id: "space-3".into(),
                root: SplitNode::Leaf("pane-1".into()),
                focused_pane: "pane-1".into(),
                zoomed: false,
            }],
            vec![SavedSession {
                pane_id: "pane-1".into(),
                tab_id: "tab-2".into(),
                title: title.into(),
                cwd: "/work".into(),
                agent: AgentKind::Claude,
                chat: None,
                archived: false,
            }],
            &HashMap::new(),
        )
    }

    fn temp_file(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("rulo-{name}-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&path);
        path
    }

    #[test]
    fn a_workspace_is_written_once_it_settles_and_only_when_it_changes() {
        let path = temp_file("saver");
        let mut saver = WorkspaceSaver::new(path.clone());
        let start = Instant::now();
        let at = |secs| start + Duration::from_secs(secs);

        let in_folder = |title: &str, cwd: &str| {
            let mut w = one_tab(title);
            w.sessions[0].cwd = cwd.into();
            w
        };
        assert!(!saver.observe(&in_folder("a", "/a"), at(0)));
        assert!(!saver.observe(&in_folder("a", "/b"), at(2)));
        assert!(!saver.observe(&in_folder("b", "/b"), at(4)), "/b is 2s old");
        // The title changed on the way, and did not delay it.
        assert!(saver.observe(&in_folder("c", "/b"), at(5)));
        assert!(!saver.observe(&in_folder("c", "/b"), at(20)));
        assert_eq!(SavedWorkspace::load(&path).unwrap().sessions[0].title, "c");
        // A change that is taken back is not a change.
        assert!(!saver.observe(&in_folder("c", "/c"), at(21)));
        assert!(!saver.observe(&in_folder("c", "/b"), at(22)));
        assert!(!saver.observe(&in_folder("c", "/c"), at(25)));
        assert!(!saver.observe(&in_folder("c", "/b"), at(26)));
        // A title that never stops changing is saved now and then.
        let writes = (100..200)
            .filter(|secs| saver.observe(&in_folder(&secs.to_string(), "/b"), at(*secs)))
            .count();
        assert_eq!(writes, 3);
        assert!(saver.saved_an_agent());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        saver.forget();
        assert!(!path.exists());
    }

    #[test]
    fn a_damaged_or_inconsistent_file_is_ignored() {
        let path = temp_file("damaged");
        let load = |body: &str| {
            std::fs::write(&path, body).unwrap();
            SavedWorkspace::load(&path).is_some()
        };
        let json = |w: &SavedWorkspace| serde_json::to_string(w).unwrap();
        assert!(load(&json(&one_tab("ok"))));
        assert!(!load("{\"version\":1"));
        let newer = json(&one_tab("ok")).replace("\"claude\"", "\"agent_of_2030\"");
        assert!(load(&newer));
        assert_eq!(
            SavedWorkspace::load(&path).unwrap().sessions[0].agent,
            AgentKind::Shell
        );
        let broken = |change: &dyn Fn(&mut SavedWorkspace)| {
            let mut w = one_tab("x");
            change(&mut w);
            json(&w)
        };
        assert!(!load(&broken(&|w| w.version = 99)));
        assert!(!load(&broken(&|w| w.tabs[0].focused_pane = "gone".into())));
        assert!(!load(&broken(&|w| w.sessions[0].tab_id = "tab-9".into())));
        assert!(!load(&broken(&|w| w.sessions.push(w.sessions[0].clone()))));
        assert!(!load(&broken(&|w| w.tabs.clear())));
        let _ = std::fs::remove_file(&path);
    }
}
