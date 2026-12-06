use objc2::rc::Retained;
use objc2::MainThreadMarker;
use objc2_app_kit::{
    NSAppearance, NSAppearanceCustomization, NSAppearanceNameDarkAqua, NSApplication,
    NSBitmapImageFileType, NSBitmapImageRep, NSColor, NSModalResponseOK, NSOpenPanel,
    NSPasteboard, NSPasteboardTypeFileURL, NSPasteboardTypePDF, NSPasteboardTypePNG,
    NSPasteboardTypeString, NSPasteboardTypeTIFF, NSView, NSWindow, NSWindowButton,
    NSWindowStyleMask, NSWindowTitleVisibility,
};
use objc2_foundation::{NSDictionary, NSString, NSURL};
use objc2_quartz_core::CAMetalLayer;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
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

/// Content extracted from the native macOS general pasteboard (`NSPasteboard`).
#[derive(Debug, Clone)]
pub enum ClipboardPayload {
    /// One or more filesystem paths copied from Finder or another app (`public.file-url`).
    Files(Vec<PathBuf>),
    /// Raw clipboard image/media bytes (screenshots, copied images, PDFs) ready to materialize.
    Media { ext: &'static str, bytes: Vec<u8> },
    /// Plain UTF-8 text.
    Text(String),
}

/// Reads the macOS general pasteboard with multimedia awareness:
/// 1. File URLs (Finder Cmd+C on images/PDFs/files -> real POSIX paths, not bare filenames)
/// 2. Plain UTF-8 text (preserves text when apps like spreadsheets also attach TIFF previews)
/// 3. PNG / TIFF clipboard images (screenshots via Cmd+Ctrl+Shift+4, Copy Image, CleanShot, etc.)
/// 4. PDF clipboard data
pub fn read_clipboard_payload() -> Option<ClipboardPayload> {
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
    if let Some(tiff_data) = pb.dataForType(unsafe { NSPasteboardTypeTIFF }) {
        if let Some(rep) = NSBitmapImageRep::imageRepWithData(&tiff_data) {
            let empty_props = NSDictionary::new();
            if let Some(png_data) =
                unsafe { rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &empty_props) }
            {
                let bytes = png_data.to_vec();
                if !bytes.is_empty() {
                    return Some(ClipboardPayload::Media { ext: "png", bytes });
                }
            }
        }
    }

    // 5. Raw PDF payload
    if let Some(pdf_data) = pb.dataForType(unsafe { NSPasteboardTypePDF }) {
        let bytes = pdf_data.to_vec();
        if !bytes.is_empty() {
            return Some(ClipboardPayload::Media { ext: "pdf", bytes });
        }
    }

    // 6. Fallback to arboard text
    if let Ok(mut cb) = arboard::Clipboard::new() {
        if let Ok(text) = cb.get_text() {
            if !text.is_empty() {
                return Some(ClipboardPayload::Text(text));
            }
        }
    }

    None
}

/// Saves clipboard image/media bytes into a private temp directory (`/tmp/ret-clipboard`) with
/// content-hash deduplication and lazy cleanup of files older than 24 hours.
pub fn save_clipboard_media(ext: &str, bytes: &[u8]) -> Result<PathBuf, String> {
    if bytes.is_empty() {
        return Err("empty clipboard media".to_string());
    }
    let dir = PathBuf::from("/tmp/ret-clipboard");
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

/// Formats filesystem paths for terminal / AI CLI paste (matching macOS Terminal/Ghostty/Warp
/// drag-and-drop escaping so both shells and AI CLIs like OpenCode & Claude Code parse them cleanly).
pub fn format_paths_for_paste(paths: &[PathBuf]) -> String {
    paths
        .iter()
        .map(|p| escape_posix_path(&p.to_string_lossy()))
        .collect::<Vec<_>>()
        .join(" ")
}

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_simple_and_spaced_paths_cleanly() {
        assert_eq!(
            format_paths_for_paste(&[PathBuf::from("/tmp/ret-clipboard/clip-0123abcd.png")]),
            "/tmp/ret-clipboard/clip-0123abcd.png"
        );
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
}
