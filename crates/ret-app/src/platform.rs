use objc2::rc::Retained;
use objc2::MainThreadMarker;
use objc2_app_kit::{
    NSAppearance, NSAppearanceCustomization, NSAppearanceNameDarkAqua, NSApplication, NSColor,
    NSView, NSWindow, NSWindowStyleMask, NSWindowTitleVisibility,
};
use objc2_quartz_core::CAMetalLayer;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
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

    if let Some(dark) = unsafe { NSAppearance::appearanceNamed(NSAppearanceNameDarkAqua) } {
        ns_window.setAppearance(Some(&dark));
    }

    let bg = NSColor::colorWithSRGBRed_green_blue_alpha(0.043, 0.043, 0.055, 1.0);
    ns_window.setBackgroundColor(Some(&bg));

    Ok(())
}

pub fn attach_metal_layer(window: &Window, layer: &CAMetalLayer) -> Result<(), String> {
    let view = ns_view_from_window(window)?;
    view.setWantsLayer(true);
    view.setLayer(Some(layer));
    Ok(())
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
