#[cfg(target_os = "macos")]
use crate::command::Command;
use crate::input::KeybindTable;
#[cfg(target_os = "macos")]
use objc2::rc::Retained;
#[cfg(target_os = "macos")]
use objc2::runtime::AnyObject;
#[cfg(target_os = "macos")]
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
#[cfg(target_os = "macos")]
use objc2_app_kit::{NSApplication, NSEventModifierFlags, NSMenu, NSMenuItem};
#[cfg(target_os = "macos")]
use objc2_foundation::{NSObject, NSObjectProtocol, NSString};
#[cfg(target_os = "macos")]
use parking_lot::Mutex;
use rulo_agents::AgentKind;
use std::sync::Arc;
#[cfg(target_os = "macos")]
use std::sync::OnceLock;

#[derive(Debug, Clone, Copy)]
pub enum MenuAction {
    OpenSettings,
    ReloadConfig,
    TestNotification,
    CheckForUpdates,
    NewSession,
    SplitVertical,
    SplitHorizontal,
    ToggleZoomPane,
    EqualizeSplits,
    CyclePanePrev,
    CyclePaneNext,
    PrevTab,
    NextTab,
    ClosePane,
    CloseTab,
    ReopenClosed,
    JumpWaitingAgent,
    LaunchAgent(AgentKind),
    CopySelection,
    PasteClipboard,
    FocusSearch,
    ClearTerminal,
    ToggleSidebar,
    ToggleSupervisor,
    ToggleFullscreen,
    FontSizeIncrease,
    FontSizeDecrease,
    FontSizeReset,
}

#[cfg(target_os = "macos")]
mod macos_menu {
    use super::*;

    fn menu_callback_slot() -> &'static Mutex<Option<Arc<dyn Fn(MenuAction) + Send + Sync>>> {
        static SLOT: OnceLock<Mutex<Option<Arc<dyn Fn(MenuAction) + Send + Sync>>>> =
            OnceLock::new();
        SLOT.get_or_init(|| Mutex::new(None))
    }

    fn dispatch(action: MenuAction) {
        if let Some(cb) = menu_callback_slot().lock().clone() {
            cb(action);
        }
    }

    define_class!(
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[name = "RuloMenuTarget"]
        #[ivars = ()]
        pub struct RuloMenuTarget;

        unsafe impl NSObjectProtocol for RuloMenuTarget {}

        impl RuloMenuTarget {
            #[unsafe(method(openSettings:))]
            fn open_settings(&self, _sender: Option<&AnyObject>) {
                dispatch(MenuAction::OpenSettings);
            }

            #[unsafe(method(reloadConfig:))]
            fn reload_config(&self, _sender: Option<&AnyObject>) {
                dispatch(MenuAction::ReloadConfig);
            }

            #[unsafe(method(testNotification:))]
            fn test_notification(&self, _sender: Option<&AnyObject>) {
                dispatch(MenuAction::TestNotification);
            }

            #[unsafe(method(checkForUpdates:))]
            fn check_for_updates(&self, _sender: Option<&AnyObject>) {
                dispatch(MenuAction::CheckForUpdates);
            }

            #[unsafe(method(newSession:))]
            fn new_session(&self, _sender: Option<&AnyObject>) {
                dispatch(MenuAction::NewSession);
            }

            #[unsafe(method(splitVertical:))]
            fn split_vertical(&self, _sender: Option<&AnyObject>) {
                dispatch(MenuAction::SplitVertical);
            }

            #[unsafe(method(splitHorizontal:))]
            fn split_horizontal(&self, _sender: Option<&AnyObject>) {
                dispatch(MenuAction::SplitHorizontal);
            }

            #[unsafe(method(toggleZoomPane:))]
            fn toggle_zoom_pane(&self, _sender: Option<&AnyObject>) {
                dispatch(MenuAction::ToggleZoomPane);
            }

            #[unsafe(method(equalizeSplits:))]
            fn equalize_splits(&self, _sender: Option<&AnyObject>) {
                dispatch(MenuAction::EqualizeSplits);
            }

            #[unsafe(method(cyclePanePrev:))]
            fn cycle_pane_prev(&self, _sender: Option<&AnyObject>) {
                dispatch(MenuAction::CyclePanePrev);
            }

            #[unsafe(method(cyclePaneNext:))]
            fn cycle_pane_next(&self, _sender: Option<&AnyObject>) {
                dispatch(MenuAction::CyclePaneNext);
            }

            #[unsafe(method(prevTab:))]
            fn prev_tab(&self, _sender: Option<&AnyObject>) {
                dispatch(MenuAction::PrevTab);
            }

            #[unsafe(method(nextTab:))]
            fn next_tab(&self, _sender: Option<&AnyObject>) {
                dispatch(MenuAction::NextTab);
            }

            #[unsafe(method(closePane:))]
            fn close_pane(&self, _sender: Option<&AnyObject>) {
                dispatch(MenuAction::ClosePane);
            }

            #[unsafe(method(closeTab:))]
            fn close_tab(&self, _sender: Option<&AnyObject>) {
                dispatch(MenuAction::CloseTab);
            }

            #[unsafe(method(reopenClosed:))]
            fn reopen_closed(&self, _sender: Option<&AnyObject>) {
                dispatch(MenuAction::ReopenClosed);
            }

            #[unsafe(method(jumpWaitingAgent:))]
            fn jump_waiting_agent(&self, _sender: Option<&AnyObject>) {
                dispatch(MenuAction::JumpWaitingAgent);
            }

            #[unsafe(method(launchClaude:))]
            fn launch_claude(&self, _sender: Option<&AnyObject>) {
                dispatch(MenuAction::LaunchAgent(AgentKind::Claude));
            }

            #[unsafe(method(launchCodex:))]
            fn launch_codex(&self, _sender: Option<&AnyObject>) {
                dispatch(MenuAction::LaunchAgent(AgentKind::Codex));
            }

            #[unsafe(method(launchAntigravity:))]
            fn launch_antigravity(&self, _sender: Option<&AnyObject>) {
                dispatch(MenuAction::LaunchAgent(AgentKind::Agy));
            }

            #[unsafe(method(launchOpenCode:))]
            fn launch_opencode(&self, _sender: Option<&AnyObject>) {
                dispatch(MenuAction::LaunchAgent(AgentKind::OpenCode));
            }

            #[unsafe(method(copySelection:))]
            fn copy_selection(&self, _sender: Option<&AnyObject>) {
                dispatch(MenuAction::CopySelection);
            }

            #[unsafe(method(pasteClipboard:))]
            fn paste_clipboard(&self, _sender: Option<&AnyObject>) {
                dispatch(MenuAction::PasteClipboard);
            }

            #[unsafe(method(focusSearch:))]
            fn focus_search(&self, _sender: Option<&AnyObject>) {
                dispatch(MenuAction::FocusSearch);
            }

            #[unsafe(method(clearTerminal:))]
            fn clear_terminal(&self, _sender: Option<&AnyObject>) {
                dispatch(MenuAction::ClearTerminal);
            }

            #[unsafe(method(toggleSidebar:))]
            fn toggle_sidebar(&self, _sender: Option<&AnyObject>) {
                dispatch(MenuAction::ToggleSidebar);
            }

            #[unsafe(method(toggleSupervisor:))]
            fn toggle_supervisor(&self, _sender: Option<&AnyObject>) {
                dispatch(MenuAction::ToggleSupervisor);
            }

            #[unsafe(method(toggleFullscreen:))]
            fn toggle_fullscreen(&self, _sender: Option<&AnyObject>) {
                dispatch(MenuAction::ToggleFullscreen);
            }

            #[unsafe(method(fontSizeUp:))]
            fn font_size_up(&self, _sender: Option<&AnyObject>) {
                dispatch(MenuAction::FontSizeIncrease);
            }

            #[unsafe(method(fontSizeDown:))]
            fn font_size_down(&self, _sender: Option<&AnyObject>) {
                dispatch(MenuAction::FontSizeDecrease);
            }

            #[unsafe(method(fontSizeReset:))]
            fn font_size_reset(&self, _sender: Option<&AnyObject>) {
                dispatch(MenuAction::FontSizeReset);
            }
        }
    );

    impl RuloMenuTarget {
        fn new(mtm: MainThreadMarker) -> Retained<Self> {
            let this = mtm.alloc::<Self>().set_ivars(());
            unsafe { msg_send![super(this), init] }
        }
    }

    pub struct NativeMenuBar {
        _target: Retained<RuloMenuTarget>,
    }

    impl NativeMenuBar {
        pub fn install(
            callback: Arc<dyn Fn(MenuAction) + Send + Sync>,
            keybinds: &KeybindTable,
        ) -> Option<Self> {
            *menu_callback_slot().lock() = Some(callback);
            let mtm = MainThreadMarker::new()?;
            let app = NSApplication::sharedApplication(mtm);
            let target = RuloMenuTarget::new(mtm);

            let main_menu = NSMenu::new(mtm);

            // 1. RULO Application Menu
            let app_menu = NSMenu::initWithTitle(mtm.alloc(), &NSString::from_str("RULO"));
            add_item(
                mtm,
                &app_menu,
                &target,
                "Check for Updates…",
                sel!(checkForUpdates:),
                "",
                NSEventModifierFlags::empty(),
            );
            add_bound(
                mtm,
                &app_menu,
                &target,
                "Settings…",
                sel!(openSettings:),
                Command::OpenSettings,
                keybinds,
            );
            add_bound(
                mtm,
                &app_menu,
                &target,
                "Reload Configuration",
                sel!(reloadConfig:),
                Command::ReloadConfig,
                keybinds,
            );
            add_bound(
                mtm,
                &app_menu,
                &target,
                "Send Test Notification",
                sel!(testNotification:),
                Command::TestNotification,
                keybinds,
            );
            app_menu.addItem(&NSMenuItem::separatorItem(mtm));

            let hide_item = unsafe {
                NSMenuItem::initWithTitle_action_keyEquivalent(
                    mtm.alloc(),
                    &NSString::from_str("Hide RULO"),
                    Some(sel!(hide:)),
                    &NSString::from_str("h"),
                )
            };
            hide_item.setKeyEquivalentModifierMask(NSEventModifierFlags::Command);
            app_menu.addItem(&hide_item);

            let quit_item = unsafe {
                NSMenuItem::initWithTitle_action_keyEquivalent(
                    mtm.alloc(),
                    &NSString::from_str("Quit RULO"),
                    Some(sel!(terminate:)),
                    &NSString::from_str("q"),
                )
            };
            quit_item.setKeyEquivalentModifierMask(NSEventModifierFlags::Command);
            app_menu.addItem(&quit_item);
            attach_submenu(mtm, &main_menu, "RULO", &app_menu);

            // 2. Panes & Sessions Menu (Ghostty / Warp style)
            let session_menu = NSMenu::initWithTitle(mtm.alloc(), &NSString::from_str("Panes"));
            add_bound(
                mtm,
                &session_menu,
                &target,
                "New Session Tab",
                sel!(newSession:),
                Command::NewSession,
                keybinds,
            );
            add_bound(
                mtm,
                &session_menu,
                &target,
                "Split Right (Vertical)",
                sel!(splitVertical:),
                Command::SplitVertical,
                keybinds,
            );
            add_bound(
                mtm,
                &session_menu,
                &target,
                "Split Down (Horizontal)",
                sel!(splitHorizontal:),
                Command::SplitHorizontal,
                keybinds,
            );
            session_menu.addItem(&NSMenuItem::separatorItem(mtm));
            add_bound(
                mtm,
                &session_menu,
                &target,
                "Zoom / Unzoom Pane",
                sel!(toggleZoomPane:),
                Command::ToggleZoomPane,
                keybinds,
            );
            add_bound(
                mtm,
                &session_menu,
                &target,
                "Equalize Splits",
                sel!(equalizeSplits:),
                Command::EqualizeSplits,
                keybinds,
            );
            add_bound(
                mtm,
                &session_menu,
                &target,
                "Previous Split Pane",
                sel!(cyclePanePrev:),
                Command::CyclePanePrev,
                keybinds,
            );
            add_bound(
                mtm,
                &session_menu,
                &target,
                "Next Split Pane",
                sel!(cyclePaneNext:),
                Command::CyclePaneNext,
                keybinds,
            );
            add_bound(
                mtm,
                &session_menu,
                &target,
                "Previous Tab",
                sel!(prevTab:),
                Command::PrevTab,
                keybinds,
            );
            add_bound(
                mtm,
                &session_menu,
                &target,
                "Next Tab",
                sel!(nextTab:),
                Command::NextTab,
                keybinds,
            );
            session_menu.addItem(&NSMenuItem::separatorItem(mtm));
            add_bound(
                mtm,
                &session_menu,
                &target,
                "Jump to Waiting Agent",
                sel!(jumpWaitingAgent:),
                Command::JumpWaitingAgent,
                keybinds,
            );
            add_item(
                mtm,
                &session_menu,
                &target,
                "Launch Claude Code",
                sel!(launchClaude:),
                "",
                NSEventModifierFlags::empty(),
            );
            add_item(
                mtm,
                &session_menu,
                &target,
                "Launch Codex",
                sel!(launchCodex:),
                "",
                NSEventModifierFlags::empty(),
            );
            add_item(
                mtm,
                &session_menu,
                &target,
                "Launch Antigravity",
                sel!(launchAntigravity:),
                "",
                NSEventModifierFlags::empty(),
            );
            add_item(
                mtm,
                &session_menu,
                &target,
                "Launch OpenCode",
                sel!(launchOpenCode:),
                "",
                NSEventModifierFlags::empty(),
            );
            session_menu.addItem(&NSMenuItem::separatorItem(mtm));
            add_bound(
                mtm,
                &session_menu,
                &target,
                "Close Pane",
                sel!(closePane:),
                Command::ClosePane,
                keybinds,
            );
            add_bound(
                mtm,
                &session_menu,
                &target,
                "Close Tab",
                sel!(closeTab:),
                Command::CloseTab,
                keybinds,
            );
            add_bound(
                mtm,
                &session_menu,
                &target,
                "Reopen Closed",
                sel!(reopenClosed:),
                Command::ReopenClosed,
                keybinds,
            );
            attach_submenu(mtm, &main_menu, "Panes", &session_menu);

            // 3. Edit Menu
            let edit_menu = NSMenu::initWithTitle(mtm.alloc(), &NSString::from_str("Edit"));
            add_bound(
                mtm,
                &edit_menu,
                &target,
                "Copy",
                sel!(copySelection:),
                Command::CopySelection,
                keybinds,
            );
            add_bound(
                mtm,
                &edit_menu,
                &target,
                "Paste",
                sel!(pasteClipboard:),
                Command::PasteClipboard,
                keybinds,
            );
            add_bound(
                mtm,
                &edit_menu,
                &target,
                "Find Agents",
                sel!(focusSearch:),
                Command::FocusSearch,
                keybinds,
            );
            add_bound(
                mtm,
                &edit_menu,
                &target,
                "Clear Terminal",
                sel!(clearTerminal:),
                Command::ClearTerminal,
                keybinds,
            );
            attach_submenu(mtm, &main_menu, "Edit", &edit_menu);

            // 4. View Menu
            let view_menu = NSMenu::initWithTitle(mtm.alloc(), &NSString::from_str("View"));
            add_bound(
                mtm,
                &view_menu,
                &target,
                "Toggle Sidebar",
                sel!(toggleSidebar:),
                Command::ToggleSidebar,
                keybinds,
            );
            add_bound(
                mtm,
                &view_menu,
                &target,
                "Supervisor",
                sel!(toggleSupervisor:),
                Command::ToggleSupervisor,
                keybinds,
            );
            add_bound(
                mtm,
                &view_menu,
                &target,
                "Toggle Fullscreen",
                sel!(toggleFullscreen:),
                Command::ToggleFullscreen,
                keybinds,
            );
            view_menu.addItem(&NSMenuItem::separatorItem(mtm));
            add_bound(
                mtm,
                &view_menu,
                &target,
                "Increase Font Size",
                sel!(fontSizeUp:),
                Command::FontSizeIncrease,
                keybinds,
            );
            add_bound(
                mtm,
                &view_menu,
                &target,
                "Decrease Font Size",
                sel!(fontSizeDown:),
                Command::FontSizeDecrease,
                keybinds,
            );
            add_bound(
                mtm,
                &view_menu,
                &target,
                "Reset Font Size",
                sel!(fontSizeReset:),
                Command::FontSizeReset,
                keybinds,
            );
            attach_submenu(mtm, &main_menu, "View", &view_menu);

            app.setMainMenu(Some(&main_menu));
            Some(Self { _target: target })
        }
    }

    fn attach_submenu(mtm: MainThreadMarker, bar: &NSMenu, title: &str, submenu: &NSMenu) {
        let item = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                mtm.alloc(),
                &NSString::from_str(title),
                None,
                &NSString::from_str(""),
            )
        };
        item.setSubmenu(Some(submenu));
        bar.addItem(&item);
    }

    /// Adds one item per key equivalent bound to `shortcut` in the effective keybind table (so
    /// rebinding in config moves the AppKit accelerator too). Unbound shortcuts get a plain item.
    fn add_bound(
        mtm: MainThreadMarker,
        menu: &NSMenu,
        target: &RuloMenuTarget,
        title: &str,
        action: objc2::runtime::Sel,
        shortcut: Command,
        keybinds: &KeybindTable,
    ) {
        let accels = keybinds.accelerators_for(&shortcut);
        if accels.is_empty() {
            add_item(
                mtm,
                menu,
                target,
                title,
                action,
                "",
                NSEventModifierFlags::empty(),
            );
        }
        for a in accels {
            let mut mods = NSEventModifierFlags::empty();
            if a.super_key {
                mods |= NSEventModifierFlags::Command;
            }
            if a.ctrl {
                mods |= NSEventModifierFlags::Control;
            }
            if a.alt {
                mods |= NSEventModifierFlags::Option;
            }
            if a.shift {
                mods |= NSEventModifierFlags::Shift;
            }
            add_item(mtm, menu, target, title, action, &a.key, mods);
        }
    }

    fn add_item(
        mtm: MainThreadMarker,
        menu: &NSMenu,
        target: &RuloMenuTarget,
        title: &str,
        action: objc2::runtime::Sel,
        key_eq: &str,
        mods: NSEventModifierFlags,
    ) {
        let item = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                mtm.alloc(),
                &NSString::from_str(title),
                Some(action),
                &NSString::from_str(key_eq),
            )
        };
        if !key_eq.is_empty() {
            item.setKeyEquivalentModifierMask(mods);
        }
        unsafe { item.setTarget(Some(target)) };
        menu.addItem(&item);
    }
}

#[cfg(target_os = "macos")]
pub use macos_menu::NativeMenuBar;

#[cfg(not(target_os = "macos"))]
pub struct NativeMenuBar;

#[cfg(not(target_os = "macos"))]
impl NativeMenuBar {
    pub fn install(
        _callback: Arc<dyn Fn(MenuAction) + Send + Sync>,
        _keybinds: &KeybindTable,
    ) -> Option<Self> {
        None
    }
}
