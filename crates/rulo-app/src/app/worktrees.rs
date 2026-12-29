//! Creating and removing worktrees when the user asks for it. Git runs off the UI thread.

use crate::context_menu::{RepoPlace, remove_worktree_entries};
use crate::*;
use rulo_core::git::resolve_git_repo_root;
use rulo_core::worktree::{self, Worktree};
use std::path::Path;

/// Time for the processes of the closed tabs to end before their folder goes away.
const CLOSE_GRACE: Duration = Duration::from_millis(800);

impl RuloApp {
    pub(crate) fn repo_place<'a>(&self, pane_id: &'a str) -> Option<RepoPlace<'a>> {
        let cwd = &self.view.session(pane_id)?.cwd;
        resolve_git_repo_root(cwd)?;
        Some(RepoPlace {
            pane_id,
            worktree: worktree::managed_root(cwd),
        })
    }

    fn in_background(&self, work: impl FnOnce() -> AppEvent + Send + 'static) {
        let proxy = self.proxy.clone();
        let spawned = thread::Builder::new()
            .name("rulo-worktree".to_string())
            .spawn(move || {
                let _ = proxy.send_event(work());
            });
        if let Err(err) = spawned {
            tracing::warn!("failed to spawn the worktree thread: {err}");
        }
    }

    pub(crate) fn create_worktree(&mut self, pane_id: &str) {
        let Some(cwd) = self.view.session(pane_id).map(|s| s.cwd.clone()) else {
            return;
        };
        self.show_toast(rulo_core::tr("Creating a worktree…", "Creando worktree…"));
        let pane_id = pane_id.to_owned();
        self.in_background(move || AppEvent::WorktreeCreated {
            pane_id,
            result: Worktree::create(&cwd),
        });
    }

    pub(crate) fn open_worktree(&mut self, pane_id: String, result: Result<Worktree, String>) {
        match result {
            Ok(tree) => {
                // New tabs join the project of the focused one.
                self.client.send(ClientRequest::FocusPane { pane_id });
                self.client.send(ClientRequest::SpawnTab {
                    setup: tree.setup(&self.config.worktree_setup),
                    cwd: Some(tree.path.clone()),
                    agent: None,
                    cols: 100,
                    rows: 32,
                });
                self.show_toast(if rulo_core::is_es() {
                    format!("{} está en la rama {}", tree.name(), tree.branch)
                } else {
                    format!("{} is on branch {}", tree.name(), tree.branch)
                });
            }
            Err(err) => self.show_toast(if rulo_core::is_es() {
                format!("Sin worktree: {err}")
            } else {
                format!("No worktree: {err}")
            }),
        }
    }

    pub(crate) fn ask_to_remove_worktree(&mut self, root: PathBuf) {
        self.show_context_menu(remove_worktree_entries(&root), None);
    }

    fn sessions_in(&self, root: &Path) -> Vec<&rulo_core::SessionView> {
        let inside = |cwd: &Path| std::fs::canonicalize(cwd).is_ok_and(|cwd| cwd.starts_with(root));
        let sessions = self.view.sessions.iter();
        sessions.filter(|s| inside(&s.cwd)).collect()
    }

    /// An agent that is in the middle of something keeps its folder.
    fn busy_in(&self, root: &Path) -> bool {
        self.sessions_in(root)
            .iter()
            .any(|s| matches!(s.status, AgentStatus::Working | AgentStatus::Blocked))
    }

    pub(crate) fn remove_worktree(&mut self, root: PathBuf) {
        self.in_background(move || AppEvent::WorktreeChecked {
            result: worktree::check_removable(&root),
            root,
        });
    }

    pub(crate) fn close_and_remove_worktree(&mut self, root: PathBuf, result: Result<(), String>) {
        if let Err(err) = result {
            self.show_toast(if rulo_core::is_es() {
                format!("No se eliminó: {err}")
            } else {
                format!("Not removed: {err}")
            });
            return;
        }
        if self.busy_in(&root) {
            self.show_toast(rulo_core::tr(
                "Not removed: something is still running in it",
                "No se eliminó: aún hay algo ejecutándose ahí",
            ));
            return;
        }
        // RULO quits with its last tab, before the folder is gone.
        if self.sessions_in(&root).len() == self.view.sessions.len() {
            self.client.send(ClientRequest::SpawnTab {
                cwd: worktree::main_folder(&root),
                agent: None,
                cols: 100,
                rows: 32,
                setup: None,
            });
        }
        let panes: Vec<String> = self
            .sessions_in(&root)
            .iter()
            .map(|s| s.pane_id.clone())
            .collect();
        for pane_id in panes {
            self.notifier.dismiss_pane(&pane_id);
            self.client.send(ClientRequest::ClosePane { pane_id });
        }
        self.in_background(move || {
            thread::sleep(CLOSE_GRACE);
            AppEvent::WorktreeRemoved {
                result: worktree::remove(&root),
                root,
            }
        });
    }

    pub(crate) fn finish_removing_worktree(&mut self, root: &Path, result: Result<(), String>) {
        let name = root.file_name().unwrap_or_default().to_string_lossy();
        self.show_toast(match result {
            Ok(()) => {
                if rulo_core::is_es() {
                    format!("Se eliminó {name}. Su rama sigue ahí")
                } else {
                    format!("Removed {name}. Its branch is still there")
                }
            }
            Err(err) => {
                if rulo_core::is_es() {
                    format!("No se eliminó: {err}")
                } else {
                    format!("Not removed: {err}")
                }
            }
        });
    }
}
