use objc2::rc::Retained;
use objc2::MainThreadMarker;
use objc2_app_kit::{
    NSAppearance, NSAppearanceCustomization, NSAppearanceNameDarkAqua, NSApplication, NSColor,
    NSModalResponseOK, NSOpenPanel, NSView, NSWindow, NSWindowButton, NSWindowStyleMask,
    NSWindowTitleVisibility,
};
use objc2_foundation::{NSString, NSURL};
use objc2_quartz_core::CAMetalLayer;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::path::{Path, PathBuf};
use winit::window::Window;

pub fn ns_view_from_window(window: &Window) -> Result<Retained<NSView>, String> {
    let handle = window
        .window_handle()
        .map_err(|e| format!("failed to get window handle: {e}"))?;
    match handle.as_raw() {
        RawWindowHandle::AppKit(appkit) => {
            let ptr = appkit.ns_view.as_ptr().cast::<NSView>();
            let view = unsafe { Retained::retain(ptr) }
                .ok_or_else(|| "null NSView from AppKitWindowHandle".to_string())?;
            Ok(view)
        }
        _ => Err("not an AppKit window".to_string()),
    }
}

pub fn configure_macos_window(window: &Window) -> Result<(), String> {
    let view = ns_view_from_window(window)?;
    let Some(ns_window): Option<Retained<NSWindow>> = view.window() else {
        return Err("NSView has no attached NSWindow".to_string());
    };

    let mask = ns_window.styleMask() | NSWindowStyleMask::FullSizeContentView;
    ns_window.setStyleMask(mask);
    ns_window.setTitlebarAppearsTransparent(true);
    ns_window.setTitleVisibility(NSWindowTitleVisibility::Hidden);
    ns_window.setMovableByWindowBackground(false);
    // Disable implicit AppKit titlebar dragging so dragging horizontal tabs in y=0..38
    // never hijacks the drag to move the whole window; empty titlebar space uses begin_window_drag().
    ns_window.setMovable(false);

    if let Some(dark) = unsafe { NSAppearance::appearanceNamed(NSAppearanceNameDarkAqua) } {
        ns_window.setAppearance(Some(&dark));
    }

    let bg = NSColor::colorWithSRGBRed_green_blue_alpha(0.043, 0.043, 0.055, 1.0);
    ns_window.setBackgroundColor(Some(&bg));

    // Hide macOS traffic lights (Ghostty-style clean borderless chrome)
    for btn_kind in [
        NSWindowButton::CloseButton,
        NSWindowButton::MiniaturizeButton,
        NSWindowButton::ZoomButton,
    ] {
        if let Some(btn) = ns_window.standardWindowButton(btn_kind) {
            btn.setHidden(true);
        }
    }

    Ok(())
}

pub fn attach_metal_layer(window: &Window, layer: &CAMetalLayer) -> Result<(), String> {
    let view = ns_view_from_window(window)?;
    view.setWantsLayer(true);
    view.setLayer(Some(layer));
    Ok(())
}

pub fn begin_window_drag(window: &Window) {
    if let Ok(view) = ns_view_from_window(window) {
        if let Some(ns_window) = view.window() {
            ns_window.setMovable(true);
            let _ = window.drag_window();
            ns_window.setMovable(false);
            return;
        }
    }
    let _ = window.drag_window();
}

pub fn activate_app() {
    if let Some(mtm) = MainThreadMarker::new() {
        let app = NSApplication::sharedApplication(mtm);
        #[allow(deprecated)]
        app.activateIgnoringOtherApps(true);
    }
}

pub fn is_app_frontmost() -> bool {
    if let Some(mtm) = MainThreadMarker::new() {
        let app = NSApplication::sharedApplication(mtm);
        return app.isActive();
    }
    false
}

/// Opens a native macOS folder picker (supports creating new folders) for `⌘N` New Project.
pub fn pick_project_directory(initial_dir: Option<&Path>) -> Option<PathBuf> {
    let mtm = MainThreadMarker::new()?;
    let panel = NSOpenPanel::openPanel(mtm);
    panel.setCanChooseFiles(false);
    panel.setCanChooseDirectories(true);
    panel.setAllowsMultipleSelection(false);
    panel.setCanCreateDirectories(true);
    panel.setTitle(Some(&NSString::from_str("Open or Create Project Folder")));
    panel.setPrompt(Some(&NSString::from_str("Open Project")));

    if let Some(dir) = initial_dir {
        if dir.is_dir() {
            let url = NSURL::fileURLWithPath_isDirectory(
                &NSString::from_str(&dir.to_string_lossy()),
                true,
            );
            panel.setDirectoryURL(Some(&url));
        }
    }

    let resp = panel.runModal();
    if resp == NSModalResponseOK {
        let url = panel.URL()?;
        let path_str = url.path()?.to_string();
        if !path_str.is_empty() {
            return Some(PathBuf::from(path_str));
        }
    }
    None
}
