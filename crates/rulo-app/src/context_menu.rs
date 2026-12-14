//! Right-click behaviour and the native context menu. The decision logic and menu content are
//! pure (unit tested); only [`popup`] touches AppKit.

use crate::command::Command;
use rulo_core::RightClickAction;
use std::path::PathBuf;
use std::sync::Arc;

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
    },
    Separator,
}

fn item(label: &str, command: Command, enabled: bool) -> ContextEntry {
    ContextEntry::Item {
        label: label.to_string(),
        command,
        enabled,
    }
}

/// Menu for a terminal pane. Link/path entries come first when the click hit one.
pub fn pane_menu_entries(link: Option<&ContextLink>, has_selection: bool) -> Vec<ContextEntry> {
    let mut v = Vec::new();
    match link {
        Some(ContextLink::Url(url)) => {
            v.push(item("Open Link", Command::OpenTarget(url.clone()), true));
            v.push(item(
                "Copy Link",
                Command::CopyText {
                    text: url.clone(),
                    toast: "Copied link",
                },
                true,
            ));
            v.push(ContextEntry::Separator);
        }
        Some(ContextLink::Path(path)) => {
            v.push(item("Open Path", Command::OpenPath(path.clone()), true));
            v.push(item(
                "Copy Path",
                Command::CopyText {
                    text: path.display().to_string(),
                    toast: "Copied path",
                },
                true,
            ));
            v.push(ContextEntry::Separator);
        }
        None => {}
    }
    v.push(item("Copy", Command::CopySelection, has_selection));
    v.push(item("Paste", Command::PasteClipboard, true));
    v.push(item("Select All", Command::SelectAll, true));
    v.push(ContextEntry::Separator);
    v.push(item("Clear", Command::ClearTerminal, true));
    v.push(ContextEntry::Separator);
    v.push(item("Split Right", Command::SplitVertical, true));
    v.push(item("Split Down", Command::SplitHorizontal, true));
    v.push(ContextEntry::Separator);
    v.push(item("Close Pane", Command::ClosePane, true));
    v
}

/// Menu for a sidebar session row: the actions the row already offers (click to focus,
/// archive button / Alt-click, and closing the session's pane).
pub fn session_menu_entries(pane_id: &str) -> Vec<ContextEntry> {
    vec![
        item(
            "Focus Session",
            Command::FocusSession(pane_id.to_string()),
            true,
        ),
        item(
            "Archive Session",
            Command::ArchiveSession(pane_id.to_string()),
            true,
        ),
        ContextEntry::Separator,
        item(
            "Close Session",
            Command::CloseSession(pane_id.to_string()),
            true,
        ),
    ]
}

/// Menu for a sidebar project header: spawn a tab in the project, terminate all running
/// child processes across every tab/chat in the project (`killall`), or close the project
/// (every tab and process tree belonging to it).
pub fn project_menu_entries(space_id: &str) -> Vec<ContextEntry> {
    vec![
        item(
            "New Tab",
            Command::NewTabInProject(space_id.to_string()),
            true,
        ),
        ContextEntry::Separator,
        item(
            "Kill All Processes",
            Command::KillProjectProcesses(space_id.to_string()),
            true,
        ),
        ContextEntry::Separator,
        item(
            "Close Project",
            Command::CloseProject(space_id.to_string()),
            true,
        ),
    ]
}

/// Shows the menu at the mouse position and reports the chosen command through `on_select`.
/// The popup is scheduled on the main queue so AppKit's nested tracking loop never runs inside
/// winit's event callback (winit panics on re-entrant event handling). No-op off macOS.
pub fn popup(entries: Vec<ContextEntry>, on_select: Arc<dyn Fn(Command) + Send + Sync>) {
    #[cfg(target_os = "macos")]
    macos::popup(entries, on_select);
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (entries, on_select);
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use super::*;
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
    use objc2_app_kit::{NSEvent, NSMenu, NSMenuItem};
    use objc2_foundation::{NSObject, NSObjectProtocol, NSString};
    use parking_lot::Mutex;
    use std::ffi::c_void;

    type Callback = Arc<dyn Fn(Command) + Send + Sync>;

    static ACTIONS: Mutex<Vec<Command>> = Mutex::new(Vec::new());
    static CALLBACK: Mutex<Option<Callback>> = Mutex::new(None);

    define_class!(
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[name = "RuloContextMenuTarget"]
        #[ivars = ()]
        struct ContextTarget;

        unsafe impl NSObjectProtocol for ContextTarget {}

        impl ContextTarget {
            #[unsafe(method(contextItem:))]
            fn context_item(&self, sender: Option<&AnyObject>) {
                let Some(sender) = sender else { return };
                let tag: isize = unsafe { msg_send![sender, tag] };
                let command = usize::try_from(tag)
                    .ok()
                    .and_then(|i| ACTIONS.lock().get(i).cloned());
                let cb = CALLBACK.lock().clone();
                if let (Some(command), Some(cb)) = (command, cb) {
                    cb(command);
                }
            }
        }
    );

    impl ContextTarget {
        fn new(mtm: MainThreadMarker) -> Retained<Self> {
            let this = mtm.alloc::<Self>().set_ivars(());
            unsafe { msg_send![super(this), init] }
        }
    }

    unsafe extern "C" {
        static _dispatch_main_q: c_void;
        fn dispatch_async_f(
            queue: *const c_void,
            context: *mut c_void,
            work: extern "C" fn(*mut c_void),
        );
    }

    extern "C" fn run_boxed(ctx: *mut c_void) {
        // SAFETY: `ctx` is the `Box<Box<dyn FnOnce()>>` leaked by `on_main_queue`; it runs once.
        let f = unsafe { Box::from_raw(ctx as *mut Box<dyn FnOnce()>) };
        f();
    }

    fn on_main_queue(f: impl FnOnce() + 'static) {
        let boxed: Box<Box<dyn FnOnce()>> = Box::new(Box::new(f));
        // SAFETY: the main queue outlives the process; `run_boxed` reclaims the box exactly once.
        unsafe {
            dispatch_async_f(
                &raw const _dispatch_main_q,
                Box::into_raw(boxed) as *mut c_void,
                run_boxed,
            )
        };
    }

    pub(super) fn popup(entries: Vec<ContextEntry>, on_select: Callback) {
        on_main_queue(move || {
            let Some(mtm) = MainThreadMarker::new() else {
                return;
            };
            let target = ContextTarget::new(mtm);
            let menu = NSMenu::initWithTitle(mtm.alloc(), &NSString::from_str(""));
            menu.setAutoenablesItems(false);
            let mut actions = Vec::new();
            for entry in entries {
                match entry {
                    ContextEntry::Separator => menu.addItem(&NSMenuItem::separatorItem(mtm)),
                    ContextEntry::Item {
                        label,
                        command,
                        enabled,
                    } => {
                        let it = unsafe {
                            NSMenuItem::initWithTitle_action_keyEquivalent(
                                mtm.alloc(),
                                &NSString::from_str(&label),
                                Some(sel!(contextItem:)),
                                &NSString::from_str(""),
                            )
                        };
                        it.setTag(actions.len() as isize);
                        it.setEnabled(enabled);
                        unsafe { it.setTarget(Some(&target)) };
                        actions.push(command);
                        menu.addItem(&it);
                    }
                }
            }
            *ACTIONS.lock() = actions;
            *CALLBACK.lock() = Some(on_select);
            // Screen coordinates (no view): the menu opens at the current cursor position.
            let at = NSEvent::mouseLocation();
            menu.popUpMenuPositioningItem_atLocation_inView(None, at, None);
            ACTIONS.lock().clear();
            *CALLBACK.lock() = None;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(entries: &[ContextEntry]) -> Vec<&str> {
        entries
            .iter()
            .filter_map(|e| match e {
                ContextEntry::Item { label, .. } => Some(label.as_str()),
                ContextEntry::Separator => None,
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
        let e = session_menu_entries("p7");
        assert_eq!(
            labels(&e),
            ["Focus Session", "Archive Session", "Close Session"]
        );
        assert!(
            matches!(&e[0], ContextEntry::Item { command: Command::FocusSession(id), .. } if id == "p7")
        );
    }

    #[test]
    fn project_menu_targets_the_clicked_project() {
        let e = project_menu_entries("space-2");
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
            &e[4],
            ContextEntry::Item { command: Command::CloseProject(id), .. } if id == "space-2"
        ));
    }
}
