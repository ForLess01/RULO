//! Right-click behaviour, menu contents and the state of the open menu. Everything here is pure;
//! `ui/menu_view.rs` draws it and `app/menu_input.rs` feeds it pointer and keyboard input.

use crate::command::Command;
use crate::icons::{IconId, LineIcon};
use crate::input::KeybindTable;
use crate::panel::Page;
use rulo_agents::AgentKind;
use rulo_core::{Rect, RightClickAction, SplitDirection, is_es, tr};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// What a right-click on a terminal pane does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RightClickBehavior {
    /// Send the click to the pane's app (mouse reporting is on).
    ForwardToTui,
    ShowMenu,
    Paste,
    SelectWord,
}

/// Maps the setting, the pane's mouse-reporting state and Shift to a behaviour. A pane whose app
/// captures the mouse keeps receiving right-clicks unless Shift is held (the same escape hatch
/// used for left-click selection).
pub fn right_click_behavior(
    action: RightClickAction,
    mouse_reporting: bool,
    shift: bool,
) -> RightClickBehavior {
    if mouse_reporting && !shift {
        return RightClickBehavior::ForwardToTui;
    }
    match action {
        RightClickAction::Menu => RightClickBehavior::ShowMenu,
        RightClickAction::Paste => RightClickBehavior::Paste,
        RightClickAction::Select => RightClickBehavior::SelectWord,
    }
}

/// A link or path found under the right-click position.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContextLink {
    Url(String),
    Path(PathBuf),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContextEntry {
    Item {
        label: String,
        command: Command,
        enabled: bool,
        icon: Option<IconId>,
        /// The current value in a list of choices.
        checked: bool,
        /// The user's key binding for `command`, filled in when the menu opens.
        shortcut: Option<String>,
        /// Ends processes; drawn in the failure colour.
        danger: bool,
    },
    Separator,
    /// The entries after it go in a new column to the right.
    ColumnBreak,
}

fn item(label: impl Into<String>, icon: IconId, command: Command) -> ContextEntry {
    ContextEntry::Item {
        label: label.into(),
        command,
        enabled: true,
        icon: Some(icon),
        checked: false,
        shortcut: None,
        danger: false,
    }
}

fn danger(label: &str, icon: IconId, command: Command) -> ContextEntry {
    ContextEntry::Item {
        label: label.to_string(),
        command,
        enabled: true,
        icon: Some(icon),
        checked: false,
        shortcut: None,
        danger: true,
    }
}

fn copy_text(label: &str, text: String, toast: &'static str) -> ContextEntry {
    item(label, IconId::Copy, Command::CopyText { text, toast })
}

/// What to do about a new version of RULO. A Homebrew installation updates through `brew`.
pub fn update_menu_entries(version: &str, homebrew: bool) -> Vec<ContextEntry> {
    let label = if homebrew {
        tr("What's New", "Novedades")
    } else {
        tr("Open Download Page", "Abrir página de descarga")
    };
    let mut v = vec![item(
        label,
        IconId::OpenExternal,
        Command::OpenTarget(crate::update::release_url(version)),
    )];
    if homebrew {
        v.push(copy_text(
            tr("Copy Homebrew Command", "Copiar comando de Homebrew"),
            crate::update::BREW_COMMAND.to_string(),
            tr(
                "Copied. Run it, then reopen RULO",
                "Copiado. Ejecútalo y vuelve a abrir RULO",
            ),
        ));
    }
    v.push(ContextEntry::Separator);
    v.push(item(
        tr("Skip This Version", "Omitir esta versión"),
        IconId::Close,
        Command::SkipUpdate,
    ));
    v
}

/// Menu for a terminal pane. Link/path entries come first when the click hit one.
pub fn pane_menu_entries(link: Option<&ContextLink>, has_selection: bool) -> Vec<ContextEntry> {
    let mut v = Vec::new();
    match link {
        Some(ContextLink::Url(url)) => {
            v.push(item(
                tr("Open Link", "Abrir enlace"),
                IconId::OpenExternal,
                Command::OpenTarget(url.clone()),
            ));
            v.push(copy_text(
                tr("Copy Link", "Copiar enlace"),
                url.clone(),
                tr("Copied link", "Enlace copiado"),
            ));
            v.push(ContextEntry::Separator);
        }
        Some(ContextLink::Path(path)) => {
            v.push(item(
                tr("Open Path", "Abrir ruta"),
                IconId::OpenExternal,
                Command::OpenPath(path.clone()),
            ));
            v.push(copy_text(
                tr("Copy Path", "Copiar ruta"),
                path.display().to_string(),
                tr("Copied path", "Ruta copiada"),
            ));
            v.push(ContextEntry::Separator);
        }
        None => {}
    }
    let mut copy = item(tr("Copy", "Copiar"), IconId::Copy, Command::CopySelection);
    if let ContextEntry::Item { enabled, .. } = &mut copy {
        *enabled = has_selection;
    }
    v.push(copy);
    v.push(item(
        tr("Paste", "Pegar"),
        IconId::Paste,
        Command::PasteClipboard,
    ));
    v.push(item(
        tr("Select All", "Seleccionar todo"),
        IconId::SelectAll,
        Command::SelectAll,
    ));
    v.push(item(
        tr("Clear", "Limpiar"),
        IconId::Eraser,
        Command::ClearTerminal,
    ));
    v.push(ContextEntry::Separator);
    v.push(item(
        tr("Split Right", "Dividir a la derecha"),
        IconId::SplitVert,
        Command::SplitVertical,
    ));
    v.push(item(
        tr("Split Down", "Dividir hacia abajo"),
        IconId::SplitHoriz,
        Command::SplitHorizontal,
    ));
    v.push(ContextEntry::Separator);
    v.push(danger(
        tr("Close Pane", "Cerrar panel"),
        IconId::Close,
        Command::ClosePane,
    ));
    v
}

/// Menu for a sidebar session row: the actions the row already offers (click to focus,
/// archive button / Alt-click, and closing the session's pane).
///
/// `continues` says whether an agent stopped at its usage limit goes on when it resets.
pub fn session_menu_entries(
    pane_id: &str,
    archived: bool,
    continues: Option<bool>,
) -> Vec<ContextEntry> {
    let archive_label = if archived {
        tr("Unarchive Session", "Desarchivar sesión")
    } else {
        tr("Archive Session", "Archivar sesión")
    };
    let mut v = vec![
        item(
            tr("Focus Session", "Enfocar sesión"),
            IconId::PromptChevron,
            Command::FocusSession(pane_id.to_string()),
        ),
        item(
            tr("Review Changes", "Revisar cambios"),
            IconId::Line(LineIcon::CheckCircle),
            Command::ReviewSession(pane_id.to_string()),
        ),
        item(
            tr("Supervise", "Supervisar"),
            IconId::Line(LineIcon::Gauge),
            Command::Supervise {
                page: Page::Session,
                pane_id: pane_id.to_string(),
            },
        ),
        item(
            archive_label,
            IconId::Archive,
            Command::ArchiveSession(pane_id.to_string()),
        ),
        ContextEntry::Separator,
        danger(
            tr("Close Session", "Cerrar sesión"),
            IconId::Close,
            Command::CloseSession(pane_id.to_string()),
        ),
    ];
    if let Some(continues) = continues {
        let label = if continues {
            tr(
                "Do Not Continue at the Reset",
                "No continuar al restablecerse",
            )
        } else {
            tr(
                "Continue When the Limit Resets",
                "Continuar al restablecerse el límite",
            )
        };
        v.insert(
            1,
            item(
                label,
                IconId::Line(LineIcon::Timer),
                Command::ContinueAfterLimit {
                    pane_id: pane_id.to_string(),
                    on: !continues,
                },
            ),
        );
    }
    v
}

/// Menu for a sidebar project header: spawn a tab in the project, terminate all running
/// child processes across every tab/chat in the project (`killall`), or close the project
/// (every tab and process tree belonging to it).
pub fn project_menu_entries(space_id: &str, repo: Option<RepoPlace<'_>>) -> Vec<ContextEntry> {
    let mut v = vec![
        item(
            tr("New Tab", "Nueva pestaña"),
            IconId::NewSession,
            Command::NewTabInProject(space_id.to_string()),
        ),
        ContextEntry::Separator,
        danger(
            tr("Kill All Processes", "Detener todos los procesos"),
            IconId::Power,
            Command::KillProjectProcesses(space_id.to_string()),
        ),
        danger(
            tr("Close Project", "Cerrar proyecto"),
            IconId::Close,
            Command::CloseProject(space_id.to_string()),
        ),
    ];
    if let Some(repo) = repo {
        repo.add_entries(&mut v);
    }
    v
}

/// Where a session is, for the actions that need a Git repository.
pub struct RepoPlace<'a> {
    pub pane_id: &'a str,
    /// Folder of the worktree the session is in, if RULO created it.
    pub worktree: Option<std::path::PathBuf>,
}

impl RepoPlace<'_> {
    /// Offers a new worktree under "New Tab", and to remove this one at the end.
    fn add_entries(self, entries: &mut Vec<ContextEntry>) {
        entries.insert(
            1,
            item(
                tr("New Worktree Tab", "Nueva pestaña de worktree"),
                IconId::GitBranch,
                Command::NewWorktree(self.pane_id.to_string()),
            ),
        );
        if let Some(root) = self.worktree {
            entries.push(danger(
                tr("Remove Worktree…", "Eliminar worktree…"),
                IconId::Line(LineIcon::Eraser),
                Command::AskRemoveWorktree(root),
            ));
        }
    }
}

/// Asked before a worktree goes away, because the files git ignores in it cannot come back.
pub fn remove_worktree_entries(root: &Path) -> Vec<ContextEntry> {
    let name = root.file_name().unwrap_or_default().to_string_lossy();
    let delete_label = if is_es() {
        format!("Cerrar sus pestañas y eliminar {name}, incluidos archivos ignorados")
    } else {
        format!("Close Its Tabs and Delete {name}, Ignored Files Too")
    };
    vec![
        // This one is under the pointer, so that a double click does not delete anything.
        copy_text(
            tr("Copy Path", "Copiar ruta"),
            root.display().to_string(),
            tr("Copied path", "Ruta copiada"),
        ),
        ContextEntry::Separator,
        danger(
            &delete_label,
            IconId::Line(LineIcon::Eraser),
            Command::RemoveWorktree(root.to_owned()),
        ),
    ]
}

/// Menu for a top-bar tab. The tab is named by id: its index can change while the menu is open.
pub fn tab_menu_entries(
    tab_id: &str,
    space_id: &str,
    pane_id: &str,
    cwd: Option<&Path>,
    repo: Option<RepoPlace<'_>>,
) -> Vec<ContextEntry> {
    let mut v = vec![item(
        tr("New Tab", "Nueva pestaña"),
        IconId::NewSession,
        Command::NewTabInProject(space_id.to_string()),
    )];
    v.push(item(
        tr("Review Changes", "Revisar cambios"),
        IconId::Line(LineIcon::CheckCircle),
        Command::ReviewSession(pane_id.to_string()),
    ));
    if let Some(cwd) = cwd {
        v.push(copy_text(
            tr("Copy Path", "Copiar ruta"),
            cwd.display().to_string(),
            tr("Copied path", "Ruta copiada"),
        ));
    }
    v.push(ContextEntry::Separator);
    v.push(danger(
        tr("Close Tab", "Cerrar pestaña"),
        IconId::Close,
        Command::CloseTabById(tab_id.to_string()),
    ));
    if let Some(repo) = repo {
        repo.add_entries(&mut v);
    }
    v
}

/// Menu for an agent's quota ring, which launches that agent.
pub fn agent_menu_entries(agent: AgentKind) -> Vec<ContextEntry> {
    let split = |direction| Command::SplitPane {
        direction,
        agent: Some(agent),
    };
    let new_tab_label = if is_es() {
        format!("Nueva pestaña de {}", agent.display_name())
    } else {
        format!("New {} Tab", agent.display_name())
    };
    vec![
        item(
            new_tab_label,
            IconId::from_agent(agent),
            Command::SpawnTab { agent: Some(agent) },
        ),
        ContextEntry::Separator,
        item(
            tr("Split Right", "Dividir a la derecha"),
            IconId::SplitVert,
            split(SplitDirection::Vertical),
        ),
        item(
            tr("Split Down", "Dividir hacia abajo"),
            IconId::SplitHoriz,
            split(SplitDirection::Horizontal),
        ),
    ]
}

/// Full name of a sound preset, as shown in Settings.
pub fn sound_label(preset: &str) -> &str {
    let is = |name: &str| preset.eq_ignore_ascii_case(name);
    if is("default") {
        tr("Default", "Por defecto")
    } else if is("none") {
        tr("Muted", "Silenciado")
    } else if is("RULO-Agy") {
        AgentKind::Agy.display_name()
    } else {
        preset.strip_prefix("RULO-").unwrap_or(preset)
    }
}

/// Sounds an agent can finish with: RULO's own on the left, the system's on the right.
pub fn sound_menu_entries(agent: AgentKind, current: &str) -> Vec<ContextEntry> {
    let choice = |preset: &'static str| ContextEntry::Item {
        label: sound_label(preset).to_string(),
        command: Command::SetAgentSound { agent, preset },
        enabled: true,
        icon: None,
        checked: preset.eq_ignore_ascii_case(current),
        shortcut: None,
        danger: false,
    };
    let (own, system): (Vec<&str>, Vec<&str>) = rulo_notify::AVAILABLE_SOUND_PRESETS
        .iter()
        .filter(|p| !matches!(**p, "default" | "none"))
        .partition(|p| p.starts_with("RULO-"));
    let mut out = vec![choice("default"), choice("none"), ContextEntry::Separator];
    out.extend(own.into_iter().map(choice));
    out.push(ContextEntry::ColumnBreak);
    out.extend(system.into_iter().map(choice));
    out
}

/// Distance the menu keeps from the window edges.
const WINDOW_MARGIN: f32 = 6.0;

/// Where a menu of `size` opened at `at` goes: right and below the pointer, flipped to the other
/// side when it would leave the window.
pub fn place(at: (f32, f32), size: (f32, f32), window: (f32, f32)) -> Rect {
    let axis = |at: f32, len: f32, limit: f32| {
        let start = if at + len > limit - WINDOW_MARGIN {
            at - len
        } else {
            at
        };
        start
            .min(limit - WINDOW_MARGIN - len)
            .max(WINDOW_MARGIN)
            .round()
    };
    Rect::new(
        axis(at.0, size.0, window.0),
        axis(at.1, size.1, window.1),
        size.0,
        size.1,
    )
}

/// The open right-click menu.
#[derive(Debug, Clone)]
pub struct ContextMenu {
    pub entries: Vec<ContextEntry>,
    /// Pointer position the menu was opened at.
    pub at: (f32, f32),
    pub highlighted: Option<usize>,
    /// Pane the commands act on when they target the focused pane.
    pub pane: Option<String>,
    opened: Instant,
}

impl ContextMenu {
    pub fn new(
        mut entries: Vec<ContextEntry>,
        at: (f32, f32),
        pane: Option<String>,
        keybinds: &KeybindTable,
        now: Instant,
    ) -> Self {
        for entry in &mut entries {
            if let ContextEntry::Item {
                command, shortcut, ..
            } = entry
            {
                *shortcut = keybinds.shortcut_label(command);
            }
        }
        Self {
            entries,
            at,
            highlighted: None,
            pane,
            opened: now,
        }
    }

    /// Command of entry `idx`; `None` for separators and disabled items.
    pub fn command(&self, idx: usize) -> Option<&Command> {
        match self.entries.get(idx) {
            Some(ContextEntry::Item {
                command,
                enabled: true,
                ..
            }) => Some(command),
            _ => None,
        }
    }

    /// Highlights the entry under the pointer. Returns whether anything changed.
    pub fn hover(&mut self, idx: Option<usize>) -> bool {
        let next = idx.filter(|i| self.command(*i).is_some());
        std::mem::replace(&mut self.highlighted, next) != next
    }

    /// Moves the highlight to the next (or previous) enabled item, wrapping around.
    pub fn step(&mut self, forward: bool) {
        let n = self.entries.len();
        let start = match (self.highlighted, forward) {
            (Some(i), _) => i,
            (None, true) => n.saturating_sub(1),
            (None, false) => 0,
        };
        self.highlighted = (1..=n)
            .map(|d| (start + if forward { d } else { n - d }) % n)
            .find(|i| self.command(*i).is_some());
    }

    /// Whether releasing the right button at `pointer` picks the highlighted item, as in a
    /// press-drag-release; a plain right-click leaves the menu open.
    pub fn release_selects(&self, pointer: (f32, f32), now: Instant) -> bool {
        let moved = (pointer.0 - self.at.0).hypot(pointer.1 - self.at.1);
        moved > 8.0 && now.duration_since(self.opened) > Duration::from_millis(200)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sound_menu_marks_the_current_sound_and_names_them_in_full() {
        let e = sound_menu_entries(AgentKind::Claude, "rulo-sonar");
        let names = labels(&e);
        assert_eq!(names.len(), rulo_notify::AVAILABLE_SOUND_PRESETS.len());
        assert_eq!(&names[..3], ["Default", "Muted", "Antigravity"]);
        let checked: Vec<&str> = e
            .iter()
            .filter_map(|e| match e {
                ContextEntry::Item {
                    label,
                    checked: true,
                    ..
                } => Some(label.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(checked, ["Sonar"]);
        assert!(e.iter().any(|e| matches!(
            e,
            ContextEntry::Item { command: Command::SetAgentSound { agent: AgentKind::Claude, preset: "none" }, label, .. }
                if label == "Muted"
        )));
    }

    fn labels(entries: &[ContextEntry]) -> Vec<&str> {
        entries
            .iter()
            .filter_map(|e| match e {
                ContextEntry::Item { label, .. } => Some(label.as_str()),
                ContextEntry::Separator | ContextEntry::ColumnBreak => None,
            })
            .collect()
    }

    #[test]
    fn tui_with_mouse_reporting_keeps_receiving_right_clicks_for_every_setting() {
        for a in [
            RightClickAction::Menu,
            RightClickAction::Paste,
            RightClickAction::Select,
        ] {
            assert_eq!(
                right_click_behavior(a, true, false),
                RightClickBehavior::ForwardToTui
            );
        }
    }

    #[test]
    fn shift_overrides_mouse_reporting_and_uses_the_configured_action() {
        assert_eq!(
            right_click_behavior(RightClickAction::Menu, true, true),
            RightClickBehavior::ShowMenu
        );
        assert_eq!(
            right_click_behavior(RightClickAction::Paste, true, true),
            RightClickBehavior::Paste
        );
    }

    #[test]
    fn without_mouse_reporting_the_setting_decides() {
        assert_eq!(
            right_click_behavior(RightClickAction::Menu, false, false),
            RightClickBehavior::ShowMenu
        );
        assert_eq!(
            right_click_behavior(RightClickAction::Paste, false, false),
            RightClickBehavior::Paste
        );
        assert_eq!(
            right_click_behavior(RightClickAction::Select, false, true),
            RightClickBehavior::SelectWord
        );
    }

    #[test]
    fn only_a_homebrew_installation_offers_the_brew_command() {
        assert_eq!(
            labels(&update_menu_entries("0.3.0", true)),
            ["What's New", "Copy Homebrew Command", "Skip This Version"]
        );
        assert_eq!(
            labels(&update_menu_entries("0.3.0", false)),
            ["Open Download Page", "Skip This Version"]
        );
    }

    #[test]
    fn pane_menu_has_the_required_items_in_order() {
        let e = pane_menu_entries(None, true);
        assert_eq!(
            labels(&e),
            [
                "Copy",
                "Paste",
                "Select All",
                "Clear",
                "Split Right",
                "Split Down",
                "Close Pane"
            ]
        );
    }

    #[test]
    fn copy_is_disabled_without_a_selection() {
        let e = pane_menu_entries(None, false);
        assert!(matches!(
            &e[0],
            ContextEntry::Item { label, enabled: false, .. } if label == "Copy"
        ));
    }

    #[test]
    fn url_click_adds_open_and_copy_link_first() {
        let link = ContextLink::Url("https://example.com".into());
        let e = pane_menu_entries(Some(&link), false);
        assert_eq!(&labels(&e)[..3], ["Open Link", "Copy Link", "Copy"]);
        assert!(
            matches!(&e[0], ContextEntry::Item { command: Command::OpenTarget(u), .. } if u == "https://example.com")
        );
    }

    #[test]
    fn path_click_adds_open_and_copy_path_first() {
        let link = ContextLink::Path(PathBuf::from("/tmp/a.rs"));
        let e = pane_menu_entries(Some(&link), true);
        assert_eq!(&labels(&e)[..2], ["Open Path", "Copy Path"]);
        assert!(matches!(
            &e[1],
            ContextEntry::Item { command: Command::CopyText { text, .. }, .. } if text == "/tmp/a.rs"
        ));
    }

    #[test]
    fn session_menu_targets_the_clicked_row() {
        let e = session_menu_entries("p7", false, None);
        assert_eq!(
            labels(&e),
            [
                "Focus Session",
                "Review Changes",
                "Supervise",
                "Archive Session",
                "Close Session"
            ]
        );
        assert!(
            matches!(&e[0], ContextEntry::Item { command: Command::FocusSession(id), .. } if id == "p7")
        );
    }

    #[test]
    fn a_session_at_its_limit_offers_the_opposite_of_what_it_will_do() {
        for (continues, label) in [
            (false, "Continue When the Limit Resets"),
            (true, "Do Not Continue at the Reset"),
        ] {
            let e = session_menu_entries("p7", false, Some(continues));
            assert_eq!(labels(&e)[1], label);
            assert!(matches!(
                &e[1],
                ContextEntry::Item { command: Command::ContinueAfterLimit { pane_id, on }, .. }
                    if pane_id == "p7" && *on != continues
            ));
        }
    }

    #[test]
    fn project_menu_targets_the_clicked_project() {
        let e = project_menu_entries("space-2", None);
        assert_eq!(
            labels(&e),
            ["New Tab", "Kill All Processes", "Close Project"]
        );
        assert!(matches!(
            &e[0],
            ContextEntry::Item { command: Command::NewTabInProject(id), .. } if id == "space-2"
        ));
        assert!(matches!(
            &e[2],
            ContextEntry::Item { command: Command::KillProjectProcesses(id), .. } if id == "space-2"
        ));
        assert!(matches!(
            &e[3],
            ContextEntry::Item { command: Command::CloseProject(id), .. } if id == "space-2"
        ));
    }

    #[test]
    fn an_archived_session_offers_to_come_back() {
        let e = session_menu_entries("p7", true, None);
        assert_eq!(labels(&e)[3], "Unarchive Session");
    }

    #[test]
    fn tab_menu_targets_the_tab_by_id() {
        let e = tab_menu_entries("t3", "space-2", "p7", Some(Path::new("/work/api")), None);
        assert_eq!(
            labels(&e),
            ["New Tab", "Review Changes", "Copy Path", "Close Tab"]
        );
        assert!(matches!(
            e.last(),
            Some(ContextEntry::Item { command: Command::CloseTabById(id), .. }) if id == "t3"
        ));
        assert!(matches!(
            &e[1],
            ContextEntry::Item { command: Command::ReviewSession(id), .. } if id == "p7"
        ));
        assert_eq!(
            labels(&tab_menu_entries("t3", "space-2", "p7", None, None)),
            ["New Tab", "Review Changes", "Close Tab"]
        );
    }

    #[test]
    fn worktrees_are_offered_in_a_repository_and_removed_only_after_asking() {
        let place = |worktree: Option<&str>| {
            Some(RepoPlace {
                pane_id: "p7",
                worktree: worktree.map(Into::into),
            })
        };
        let e = project_menu_entries("s", place(None));
        assert_eq!(labels(&e)[..2], ["New Tab", "New Worktree Tab"]);
        assert!(!labels(&e).contains(&"Remove Worktree…"));
        let e = tab_menu_entries("t", "s", "p7", None, place(Some("/w/app-1")));
        assert_eq!(labels(&e).last(), Some(&"Remove Worktree…"));
        assert!(matches!(
            e.last(),
            Some(ContextEntry::Item { command: Command::AskRemoveWorktree(root), .. })
                if root == Path::new("/w/app-1")
        ));
        let asked = remove_worktree_entries(Path::new("/w/app-1"));
        assert_eq!(labels(&asked)[0], "Copy Path");
        assert!(labels(&asked)[1].contains("app-1, Ignored Files Too"));
    }

    #[test]
    fn agent_menu_launches_that_agent() {
        let e = agent_menu_entries(AgentKind::Codex);
        assert_eq!(labels(&e), ["New Codex Tab", "Split Right", "Split Down"]);
        assert!(e.iter().all(|e| match e {
            ContextEntry::Item { command, .. } => matches!(
                command,
                Command::SpawnTab {
                    agent: Some(AgentKind::Codex)
                } | Command::SplitPane {
                    agent: Some(AgentKind::Codex),
                    ..
                }
            ),
            ContextEntry::Separator | ContextEntry::ColumnBreak => true,
        }));
    }

    #[test]
    fn only_actions_that_end_processes_are_marked() {
        let menus = [
            pane_menu_entries(None, true),
            session_menu_entries("p", false, None),
            project_menu_entries("s", None),
            tab_menu_entries("t", "s", "p", None, None),
            agent_menu_entries(AgentKind::Claude),
        ];
        let marked: Vec<&str> = menus
            .iter()
            .flatten()
            .filter_map(|e| match e {
                ContextEntry::Item {
                    label,
                    danger: true,
                    ..
                } => Some(label.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(
            marked,
            [
                "Close Pane",
                "Close Session",
                "Kill All Processes",
                "Close Project",
                "Close Tab"
            ]
        );
    }

    fn menu(has_selection: bool, binds: &[&str]) -> ContextMenu {
        let binds: Vec<String> = binds.iter().map(|b| b.to_string()).collect();
        ContextMenu::new(
            pane_menu_entries(None, has_selection),
            (100.0, 100.0),
            Some("p1".into()),
            &KeybindTable::from_config(&binds),
            Instant::now(),
        )
    }

    #[test]
    fn shortcuts_come_from_the_users_key_bindings() {
        let shortcut_of = |m: &ContextMenu, name: &str| {
            m.entries.iter().find_map(|e| match e {
                ContextEntry::Item {
                    label, shortcut, ..
                } if label == name => shortcut.clone(),
                _ => None,
            })
        };
        let m = menu(true, &["super+shift+k=clear_terminal"]);
        assert_eq!(
            shortcut_of(&m, "Clear"),
            Some(crate::input::format_trigger_display("super+shift+k"))
        );
        assert_eq!(shortcut_of(&m, "Paste"), None);
    }

    #[test]
    fn arrow_keys_skip_separators_and_disabled_items_and_wrap() {
        let mut m = menu(false, &[]);
        let last = m.entries.len() - 1;
        m.step(true);
        assert_eq!(m.highlighted, Some(1), "Copy is disabled");
        m.step(false);
        assert_eq!(m.highlighted, Some(last));
        m.step(true);
        assert_eq!(m.highlighted, Some(1));
        for _ in 0..3 {
            m.step(true);
        }
        assert_eq!(
            m.command(m.highlighted.unwrap()),
            Some(&Command::SplitVertical)
        );
        assert!(!m.hover(Some(4)) || m.highlighted.is_none(), "separator");
        m.hover(Some(0));
        assert_eq!(m.highlighted, None, "disabled items do not light up");
    }

    #[test]
    fn a_menu_stays_inside_the_window() {
        let window = (800.0, 600.0);
        let size = (200.0, 260.0);
        assert_eq!(place((100.0, 100.0), size, window).x, 100.0);
        for at in [(790.0, 590.0), (0.0, 0.0), (700.0, 300.0), (400.0, 595.0)] {
            let r = place(at, size, window);
            assert!(r.x >= 0.0 && r.x + r.w <= window.0, "{at:?}: {r:?}");
            assert!(r.y >= 0.0 && r.y + r.h <= window.1, "{at:?}: {r:?}");
        }
    }

    #[test]
    fn only_a_press_drag_release_picks_on_release() {
        let m = menu(true, &[]);
        let later = m.opened + Duration::from_millis(400);
        assert!(!m.release_selects((101.0, 102.0), later), "plain click");
        assert!(
            !m.release_selects((140.0, 140.0), m.opened + Duration::from_millis(60)),
            "quick click while moving"
        );
        assert!(m.release_selects((140.0, 140.0), later));
    }
}
