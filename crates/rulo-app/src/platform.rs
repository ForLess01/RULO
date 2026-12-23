#[cfg(target_os = "macos")]
use objc2::rc::Retained;
#[cfg(target_os = "macos")]
use objc2::{MainThreadMarker, MainThreadOnly};
#[cfg(target_os = "macos")]
use objc2_app_kit::{
    NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua,
    NSApplication, NSAutoresizingMaskOptions, NSBitmapImageFileType, NSBitmapImageRep, NSColor,
    NSPasteboard, NSPasteboardTypeFileURL, NSPasteboardTypePDF, NSPasteboardTypePNG,
    NSPasteboardTypeString, NSPasteboardTypeTIFF, NSView, NSVisualEffectBlendingMode,
    NSVisualEffectMaterial, NSVisualEffectState, NSVisualEffectView, NSWindow, NSWindowButton,
    NSWindowOrderingMode, NSWindowStyleMask, NSWindowTitleVisibility,
};
#[cfg(target_os = "macos")]
use objc2_foundation::{NSData, NSDictionary, NSURL};
#[cfg(all(target_os = "macos", not(feature = "wgpu-backend")))]
use objc2_quartz_core::CAMetalLayer;
#[cfg(any(target_os = "macos", target_os = "windows"))]
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use winit::window::Window;

#[cfg(target_os = "macos")]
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

/// Matches native chrome (macOS vibrancy and traffic lights, Windows title bar) to the theme.
pub fn set_window_appearance(window: &Window, light: bool) {
    #[cfg(target_os = "macos")]
    if let Some(ns_window) = ns_view_from_window(window).ok().and_then(|v| v.window()) {
        let name = unsafe {
            if light {
                NSAppearanceNameAqua
            } else {
                NSAppearanceNameDarkAqua
            }
        };
        ns_window.setAppearance(NSAppearance::appearanceNamed(name).as_deref());
    }
    #[cfg(not(target_os = "macos"))]
    window.set_theme(Some(if light {
        winit::window::Theme::Light
    } else {
        winit::window::Theme::Dark
    }));
}

/// Configures native OS window chrome (borderless transparent dark titlebar on macOS,
/// immersive DWM dark frame + rounded corners on Windows 11, clean dark surface on Linux).
pub fn configure_macos_window(window: &Window) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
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

        ns_window.setOpaque(false);
        ns_window.setBackgroundColor(Some(&NSColor::clearColor()));

        // Keep native macOS traffic lights active but hidden at rest (`alpha = 0.0`);
        // hovering the top-left corner fades them smoothly in (Arc / Ghostty style).
        for btn_kind in [
            NSWindowButton::CloseButton,
            NSWindowButton::MiniaturizeButton,
            NSWindowButton::ZoomButton,
        ] {
            if let Some(btn) = ns_window.standardWindowButton(btn_kind) {
                btn.setHidden(false);
                btn.setAlphaValue(0.0);
            }
        }

        // Mount a real hardware-accelerated behind-window NSVisualEffectView underneath
        // the transparent Metal view so the sidebar & unified toolbar get native macOS vibrancy.
        if let (Some(mtm), Some(superview)) = (MainThreadMarker::new(), unsafe { view.superview() })
        {
            let fx =
                NSVisualEffectView::initWithFrame(NSVisualEffectView::alloc(mtm), view.frame());
            fx.setMaterial(NSVisualEffectMaterial::Sidebar);
            fx.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
            fx.setState(NSVisualEffectState::FollowsWindowActiveState);
            fx.setAutoresizingMask(
                NSAutoresizingMaskOptions::ViewWidthSizable
                    | NSAutoresizingMaskOptions::ViewHeightSizable,
            );
            superview.addSubview_positioned_relativeTo(
                &fx,
                NSWindowOrderingMode::Below,
                Some(&view),
            );
        }

        Ok(())
    }

    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;

        window.set_theme(Some(winit::window::Theme::Dark));
        let handle = window
            .window_handle()
            .map_err(|e| format!("failed to get Win32 window handle: {e}"))?;
        if let RawWindowHandle::Win32(win32) = handle.as_raw() {
            let hwnd = win32.hwnd.get() as *mut std::ffi::c_void;
            // DWMWA_USE_IMMERSIVE_DARK_MODE (20)
            let dark_mode: i32 = 1;
            unsafe {
                let _ = DwmSetWindowAttribute(
                    hwnd,
                    20,
                    (&dark_mode as *const i32).cast(),
                    std::mem::size_of::<i32>() as u32,
                );
            }
            // DWMWA_WINDOW_CORNER_PREFERENCE (33) -> DWMWCP_ROUND (2)
            let round_corners: u32 = 2;
            unsafe {
                let _ = DwmSetWindowAttribute(
                    hwnd,
                    33,
                    (&round_corners as *const u32).cast(),
                    std::mem::size_of::<u32>() as u32,
                );
            }
            // DWMWA_CAPTION_COLOR (35) -> #0B0B0E (COLORREF is 0x00BBGGRR)
            let caption_color: u32 = 0x000E_0B0B;
            unsafe {
                let _ = DwmSetWindowAttribute(
                    hwnd,
                    35,
                    (&caption_color as *const u32).cast(),
                    std::mem::size_of::<u32>() as u32,
                );
            }
        }
        Ok(())
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        window.set_theme(Some(winit::window::Theme::Dark));
        Ok(())
    }
}

/// Sets the opacity of macOS native window buttons (close/minimize/zoom) for smooth hover reveal.
pub fn set_macos_traffic_lights_alpha(window: &Window, alpha: f64) {
    #[cfg(target_os = "macos")]
    {
        if let Ok(view) = ns_view_from_window(window) {
            if let Some(ns_window) = view.window() {
                let a = alpha.clamp(0.0, 1.0);
                for btn_kind in [
                    NSWindowButton::CloseButton,
                    NSWindowButton::MiniaturizeButton,
                    NSWindowButton::ZoomButton,
                ] {
                    if let Some(btn) = ns_window.standardWindowButton(btn_kind) {
                        btn.setAlphaValue(a);
                    }
                }
            }
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (window, alpha);
    }
}

/// Returns true when the live OS pointer sits inside the top-left macOS traffic-light reveal zone.
/// Queries AppKit directly so hovering over the native buttons themselves keeps them visible.
pub fn is_pointer_in_traffic_lights_zone(window: &Window, topbar_h: f32) -> bool {
    #[cfg(target_os = "macos")]
    {
        if let Ok(view) = ns_view_from_window(window) {
            if let Some(ns_window) = view.window() {
                let frame = ns_window.frame();
                let pt = ns_window.mouseLocationOutsideOfEventStream();
                let x = pt.x as f32;
                let y_from_top = (frame.size.height - pt.y) as f32;
                return (0.0..=82.0).contains(&x) && (0.0..=(topbar_h + 4.0)).contains(&y_from_top);
            }
        }
        false
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (window, topbar_h);
        false
    }
}

#[cfg(all(target_os = "macos", not(feature = "wgpu-backend")))]
pub fn attach_metal_layer(window: &Window, layer: &CAMetalLayer) -> Result<(), String> {
    let view = ns_view_from_window(window)?;
    view.setWantsLayer(true);
    view.setLayer(Some(layer));
    Ok(())
}

pub fn begin_window_drag(window: &Window) {
    #[cfg(target_os = "macos")]
    {
        if let Ok(view) = ns_view_from_window(window) {
            if let Some(ns_window) = view.window() {
                ns_window.setMovable(true);
                let _ = window.drag_window();
                ns_window.setMovable(false);
                return;
            }
        }
    }
    let _ = window.drag_window();
}

pub fn activate_app() {
    #[cfg(target_os = "macos")]
    {
        if let Some(mtm) = MainThreadMarker::new() {
            let app = NSApplication::sharedApplication(mtm);
            #[allow(deprecated)]
            app.activateIgnoringOtherApps(true);
        }
    }
}

pub fn is_app_frontmost() -> bool {
    #[cfg(target_os = "macos")]
    {
        if let Some(mtm) = MainThreadMarker::new() {
            let app = NSApplication::sharedApplication(mtm);
            return app.isActive();
        }
        false
    }
    #[cfg(not(target_os = "macos"))]
    {
        // On Linux and Windows, `WindowEvent::Focused` accurately tracks whether our window is active.
        true
    }
}

/// Content extracted from the OS clipboard with multimedia awareness.
#[derive(Debug, Clone)]
pub enum ClipboardPayload {
    /// One or more filesystem paths copied from Finder/Explorer/file manager.
    Files(Vec<PathBuf>),
    /// Raw clipboard image/media bytes (screenshots, copied images, PDFs) ready to materialize.
    Media { ext: &'static str, bytes: Vec<u8> },
    /// Plain UTF-8 text.
    Text(String),
}

/// Encodes raw RGBA8 pixel buffers (e.g. from `arboard::ImageData`) into PNG bytes in memory.
pub fn encode_rgba_to_png(width: u32, height: u32, rgba: &[u8]) -> Option<Vec<u8>> {
    if width == 0 || height == 0 || rgba.len() < (width as usize) * (height as usize) * 4 {
        return None;
    }
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().ok()?;
        writer.write_image_data(rgba).ok()?;
    }
    (!out.is_empty()).then_some(out)
}

/// Reads the OS clipboard with multimedia awareness (files, text, and screenshots/images).
pub fn read_clipboard_payload() -> Option<ClipboardPayload> {
    #[cfg(target_os = "macos")]
    {
        let pb = NSPasteboard::generalPasteboard();

        // 1. File URLs first (Finder puts both file-url AND bare filename string on pasteboard)
        if let Some(items) = pb.pasteboardItems() {
            let mut paths = Vec::new();
            for item in items.iter() {
                if let Some(url_str) = item.stringForType(unsafe { NSPasteboardTypeFileURL }) {
                    if let Some(url) = NSURL::URLWithString(&url_str) {
                        let resolved = url.filePathURL().unwrap_or(url);
                        if let Some(path_ns) = resolved.path() {
                            let p = PathBuf::from(path_ns.to_string());
                            if p.exists() {
                                paths.push(p);
                            }
                        }
                    }
                }
            }
            if !paths.is_empty() {
                return Some(ClipboardPayload::Files(paths));
            }
        }

        // 2. Plain text
        if let Some(text_ns) = pb.stringForType(unsafe { NSPasteboardTypeString }) {
            let s = text_ns.to_string();
            if !s.is_empty() {
                return Some(ClipboardPayload::Text(s));
            }
        }

        // 3. Raw PNG image (zero re-encoding fast path)
        if let Some(png_data) = pb.dataForType(unsafe { NSPasteboardTypePNG }) {
            let bytes = png_data.to_vec();
            if !bytes.is_empty() {
                return Some(ClipboardPayload::Media { ext: "png", bytes });
            }
        }

        // 4. TIFF image (macOS Preview / Safari / native clipboard screenshots) -> convert to PNG via AppKit
        // Raw TIFF bytes are handed over as-is; `materialize_clipboard_media` converts them to PNG
        // on a worker thread so the UI never blocks on the encode.
        if let Some(tiff_data) = pb.dataForType(unsafe { NSPasteboardTypeTIFF }) {
            let bytes = tiff_data.to_vec();
            if !bytes.is_empty() {
                return Some(ClipboardPayload::Media { ext: "tiff", bytes });
            }
        }

        // 5. Raw PDF payload
        if let Some(pdf_data) = pb.dataForType(unsafe { NSPasteboardTypePDF }) {
            let bytes = pdf_data.to_vec();
            if !bytes.is_empty() {
                return Some(ClipboardPayload::Media { ext: "pdf", bytes });
            }
        }
    }

    // Cross-platform clipboard path via arboard (primary on Linux & Windows 11, fallback on macOS).
    if let Ok(mut cb) = arboard::Clipboard::new() {
        if let Ok(text) = cb.get_text() {
            if !text.is_empty() {
                // On Linux file managers, copied files often appear as `file://` URI lists.
                let uri_paths: Vec<PathBuf> = text
                    .lines()
                    .filter_map(|line| {
                        let trimmed = line.trim();
                        let rest = trimmed.strip_prefix("file://")?;
                        let decoded = rest.replace("%20", " ");
                        let p = PathBuf::from(decoded);
                        p.exists().then_some(p)
                    })
                    .collect();
                if !uri_paths.is_empty()
                    && uri_paths.len() == text.lines().filter(|l| !l.trim().is_empty()).count()
                {
                    return Some(ClipboardPayload::Files(uri_paths));
                }
                return Some(ClipboardPayload::Text(text));
            }
        }
        if let Ok(img) = cb.get_image() {
            if let Some(bytes) =
                encode_rgba_to_png(img.width as u32, img.height as u32, img.bytes.as_ref())
            {
                return Some(ClipboardPayload::Media { ext: "png", bytes });
            }
        }
    }

    None
}

#[cfg(target_os = "macos")]
fn tiff_to_png(bytes: &[u8]) -> Option<Vec<u8>> {
    let tiff_data = NSData::with_bytes(bytes);
    let rep = NSBitmapImageRep::imageRepWithData(&tiff_data)?;
    let empty_props = NSDictionary::new();
    let png = unsafe {
        rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &empty_props)
    }?;
    let out = png.to_vec();
    (!out.is_empty()).then_some(out)
}

/// Converts (if needed) and saves clipboard media. Blocking: run it off the UI thread.
pub fn materialize_clipboard_media(ext: &str, bytes: &[u8]) -> Result<PathBuf, String> {
    #[cfg(target_os = "macos")]
    if ext == "tiff" {
        let png = tiff_to_png(bytes).ok_or_else(|| "failed to convert TIFF to PNG".to_string())?;
        return save_clipboard_media("png", &png);
    }
    save_clipboard_media(ext, bytes)
}

/// Saves clipboard image/media bytes into a private temp directory (`<temp>/rulo-clipboard`) with
/// content-hash deduplication and lazy cleanup of files older than 24 hours.
pub fn save_clipboard_media(ext: &str, bytes: &[u8]) -> Result<PathBuf, String> {
    if bytes.is_empty() {
        return Err("empty clipboard media".to_string());
    }
    let dir = std::env::temp_dir().join("rulo-clipboard");
    fs::create_dir_all(&dir).map_err(|e| format!("failed to create clipboard dir: {e}"))?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
    }

    // Content-addressed filename: identical screenshots reuse the existing file with 0 disk writes
    let mut hasher = DefaultHasher::new();
    bytes.hash(&mut hasher);
    let hash = hasher.finish();
    let path = dir.join(format!("clip-{hash:016x}.{ext}"));

    let already_exists = fs::metadata(&path)
        .map(|m| m.len() == bytes.len() as u64)
        .unwrap_or(false);
    if !already_exists {
        fs::write(&path, bytes).map_err(|e| format!("failed to write clipboard media: {e}"))?;
        cleanup_old_clipboard_files(&dir, Duration::from_secs(24 * 60 * 60));
    }
    Ok(path)
}

fn cleanup_old_clipboard_files(dir: &Path, max_age: Duration) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let all: Vec<_> = entries.flatten().collect();
    if all.len() <= 32 {
        return;
    }
    let now = SystemTime::now();
    for entry in all {
        if let Ok(meta) = entry.metadata() {
            if let Ok(modified) = meta.modified() {
                if now.duration_since(modified).unwrap_or_default() > max_age {
                    let _ = fs::remove_file(entry.path());
                }
            }
        }
    }
}

/// Formats filesystem paths for terminal / AI CLI paste (POSIX escaping on Unix,
/// double-quoting on Windows so PowerShell/cmd and AI CLIs parse them cleanly).
pub fn format_paths_for_paste(paths: &[PathBuf]) -> String {
    paths
        .iter()
        .map(|p| {
            let s = p.to_string_lossy();
            #[cfg(windows)]
            {
                escape_windows_path(&s)
            }
            #[cfg(not(windows))]
            {
                escape_posix_path(&s)
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(windows)]
fn escape_windows_path(raw: &str) -> String {
    if raw
        .chars()
        .any(|c| c.is_whitespace() || matches!(c, '&' | '(' | ')' | ';' | '\''))
    {
        format!("\"{}\"", raw.replace('"', "\\\""))
    } else {
        raw.to_string()
    }
}

#[cfg(not(windows))]
fn escape_posix_path(raw: &str) -> String {
    let needs_escape = raw.chars().any(|c| {
        matches!(
            c,
            ' ' | '\t'
                | '\''
                | '"'
                | '\\'
                | '('
                | ')'
                | '['
                | ']'
                | '{'
                | '}'
                | '&'
                | ';'
                | '|'
                | '<'
                | '>'
                | '$'
                | '`'
                | '*'
                | '?'
                | '!'
                | '#'
        )
    });
    if !needs_escape {
        return raw.to_string();
    }
    let mut out = String::with_capacity(raw.len() + 8);
    for c in raw.chars() {
        if matches!(
            c,
            ' ' | '\t'
                | '\''
                | '"'
                | '\\'
                | '('
                | ')'
                | '['
                | ']'
                | '{'
                | '}'
                | '&'
                | ';'
                | '|'
                | '<'
                | '>'
                | '$'
                | '`'
                | '*'
                | '?'
                | '!'
                | '#'
        ) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// True for an `https://` URL with no whitespace or control characters, the only kind
/// handed to the system opener.
pub fn is_openable_url(url: &str) -> bool {
    url.starts_with("https://") && !url.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// Opens the pane of System Settings with Remote Login. `false` where there is none.
pub fn open_sharing_settings() -> bool {
    cfg!(target_os = "macos")
        && std::process::Command::new("/usr/bin/open")
            .arg("x-apple.systempreferences:com.apple.Sharing-Settings.extension")
            .spawn()
            .is_ok()
}

/// Opens an `https://` URL in the system browser. Returns `false` when it was refused or the
/// opener could not be started.
pub fn open_url(url: &str) -> bool {
    use std::process::{Command, Stdio};
    if !is_openable_url(url) {
        return false;
    }
    #[cfg(target_os = "macos")]
    let mut cmd = Command::new("/usr/bin/open");
    #[cfg(target_os = "windows")]
    let mut cmd = {
        let mut c = Command::new("rundll32");
        c.arg("url.dll,FileProtocolHandler");
        c
    };
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let mut cmd = Command::new("xdg-open");
    cmd.arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_https_urls_reach_the_browser_opener() {
        assert!(is_openable_url("https://claude.ai/code?environment=e"));
        for bad in [
            "http://claude.ai",
            "file:///etc/passwd",
            "-a Calculator",
            "https://x y",
            "https://x\u{7}",
        ] {
            assert!(!is_openable_url(bad), "{bad:?}");
            assert!(
                !open_url(bad),
                "open_url must refuse {bad:?} before spawning"
            );
        }
    }

    #[test]
    fn formats_simple_and_spaced_paths_cleanly() {
        assert_eq!(
            format_paths_for_paste(&[PathBuf::from("/tmp/rulo-clipboard/clip-0123abcd.png")]),
            "/tmp/rulo-clipboard/clip-0123abcd.png"
        );
        #[cfg(not(windows))]
        assert_eq!(
            format_paths_for_paste(&[
                PathBuf::from("/Users/test/Desktop/Screenshot 2026 (1).png"),
                PathBuf::from("/tmp/a.png"),
            ]),
            r"/Users/test/Desktop/Screenshot\ 2026\ \(1\).png /tmp/a.png"
        );
    }

    #[test]
    fn saves_and_deduplicates_clipboard_media() {
        let sample = b"\x89PNG\r\n\x1a\nret-test-payload";
        let p1 = save_clipboard_media("png", sample).expect("first save");
        let p2 = save_clipboard_media("png", sample).expect("dedup save");
        assert_eq!(p1, p2);
        assert_eq!(fs::read(&p1).unwrap(), sample);
        let _ = fs::remove_file(&p1);
    }

    #[test]
    fn encodes_rgba_buffer_to_valid_png() {
        let rgba = [255u8, 0, 128, 255, 0, 255, 0, 255];
        let png_bytes = encode_rgba_to_png(2, 1, &rgba).expect("png encode");
        assert!(png_bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
    }
}
