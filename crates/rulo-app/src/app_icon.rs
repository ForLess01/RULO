//! App-icon variants (colour and style versions of the original RULO artwork).
//!
//! On macOS a variant is applied directly to the running app's Dock tile
//! (`NSApplication.applicationIconImage`) in memory. We intentionally avoid mutating the
//! signed `.app` bundle on disk (`NSWorkspace setIcon:forFile:` writes `Icon\r` and
//! `com.apple.FinderInfo`, which invalidates `codesign --verify` and causes macOS
//! `usernoted`/TCC to distrust notification permissions). Any legacy `Icon\r` left over
//! from an older build is cleared once on startup so the bundle signature stays intact.

use resvg::tiny_skia::{Pixmap, Transform};
use resvg::usvg::{Options, Tree};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IconKind {
    /// Original artwork.
    Original,
    /// Same gradient rendering, different palette.
    Colour,
    /// Different rendering style (flat, line, light, glow).
    Style,
}

pub struct AppIconVariant {
    pub name: &'static str,
    pub label: &'static str,
    /// Only inspected by tests today; kept for variant grouping.
    #[allow(dead_code)]
    pub kind: IconKind,
    pub svg: &'static str,
}

macro_rules! variant {
    ($name:literal, $label:literal, $kind:expr) => {
        AppIconVariant {
            name: $name,
            label: $label,
            kind: $kind,
            svg: include_str!(concat!("../assets/app-icons/", $name, ".svg")),
        }
    };
}

pub static VARIANTS: [AppIconVariant; 9] = [
    variant!("classic", "Classic", IconKind::Original),
    variant!("ocean", "Ocean", IconKind::Colour),
    variant!("sunset", "Sunset", IconKind::Colour),
    variant!("forest", "Forest", IconKind::Colour),
    variant!("rose", "Rose", IconKind::Colour),
    variant!("flat", "Flat", IconKind::Style),
    variant!("line", "Line", IconKind::Style),
    variant!("paper", "Paper", IconKind::Style),
    variant!("neon", "Neon", IconKind::Style),
];

/// Variant for `name`; unknown names resolve to the original "classic" artwork.
pub fn variant_by_name(name: &str) -> &'static AppIconVariant {
    let canon = rulo_core::canonical_app_icon(name).unwrap_or(rulo_core::DEFAULT_APP_ICON);
    VARIANTS
        .iter()
        .find(|v| v.name == canon)
        .unwrap_or(&VARIANTS[0])
}

/// Scale factor that places our `624/640` SVG tile inside Apple's macOS HIG `824/1024`
/// rounded-square safe area (100 px transparent margin on every side of a 1024 px icon).
const MACOS_DOCK_SVG_SCALE: f32 = (824.0 / 1024.0) / (624.0 / 640.0);

/// Rasterizes an SVG full-bleed into a square premultiplied-RGBA pixmap of `size` px.
#[cfg(test)]
pub fn rasterize(svg: &str, size: u32) -> Option<Pixmap> {
    rasterize_scaled(svg, size, 1.0)
}

/// Rasterizes an SVG centered with Apple's macOS Big Sur+ Dock/Finder safe-area inset
/// (824×824 tile inside a 1024×1024 canvas) so the icon matches native Dock proportions.
pub fn rasterize_for_dock(svg: &str, size: u32) -> Option<Pixmap> {
    rasterize_scaled(svg, size, MACOS_DOCK_SVG_SCALE)
}

fn rasterize_scaled(svg: &str, size: u32, fill_fraction: f32) -> Option<Pixmap> {
    let tree = Tree::from_str(svg, &Options::default()).ok()?;
    let sz = tree.size();
    if sz.width() <= 0.0 || sz.height() <= 0.0 {
        return None;
    }
    let mut pixmap = Pixmap::new(size, size)?;
    let base_scale = (size as f32 / sz.width()).min(size as f32 / sz.height());
    let scale = base_scale * fill_fraction;
    let dx = (size as f32 - sz.width() * scale) * 0.5;
    let dy = (size as f32 - sz.height() * scale) * 0.5;
    resvg::render(
        &tree,
        Transform::from_scale(scale, scale).post_translate(dx, dy),
        &mut pixmap.as_mut(),
    );
    Some(pixmap)
}

/// Finder stores a folder's custom icon in this file at the bundle root.
const CUSTOM_ICON_FILE: &str = "Icon\r";

/// Applies `name` to the running app's Dock tile in memory (macOS only; no-op elsewhere) and
/// clears any legacy `Icon\r` file on the `.app` bundle so the code signature remains sealed
/// for macOS `UNUserNotificationCenter`.
pub fn apply_app_icon(name: &str) {
    apply_dock_icon(name);
    #[cfg(target_os = "macos")]
    {
        let Some(bundle) = running_app_bundle() else {
            return;
        };
        if bundle.join(CUSTOM_ICON_FILE).exists() {
            let spawned = std::thread::Builder::new()
                .name("rulo-app-icon-clean".to_string())
                .spawn(move || {
                    let _ = clear_legacy_bundle_icon(&bundle);
                });
            if let Err(err) = spawned {
                tracing::warn!("failed to spawn app icon cleanup thread: {err}");
            }
        }
    }
}

#[cfg(target_os = "macos")]
fn running_app_bundle() -> Option<std::path::PathBuf> {
    let path = objc2_foundation::NSBundle::mainBundle()
        .bundlePath()
        .to_string();
    path.ends_with(".app").then(|| path.into())
}

/// Removes a legacy custom Finder icon (`Icon\r` + FinderInfo) from `bundle` if present,
/// restoring a clean signed `.app` bundle without touching sealed contents.
#[cfg(target_os = "macos")]
pub fn clear_legacy_bundle_icon(bundle: &std::path::Path) -> bool {
    if !bundle.join(CUSTOM_ICON_FILE).exists() {
        return false;
    }
    use objc2_app_kit::{NSWorkspace, NSWorkspaceIconCreationOptions};
    use objc2_foundation::NSString;

    let path = NSString::from_str(&bundle.to_string_lossy());
    NSWorkspace::sharedWorkspace().setIcon_forFile_options(
        None,
        &path,
        NSWorkspaceIconCreationOptions(0),
    )
}

/// Sets the Dock icon of the running app (macOS only; no-op elsewhere). "classic" restores the
/// bundle icon.
fn apply_dock_icon(name: &str) {
    #[cfg(target_os = "macos")]
    {
        use objc2::MainThreadMarker;
        use objc2_app_kit::NSApplication;

        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        let app = NSApplication::sharedApplication(mtm);
        let variant = variant_by_name(name);
        if variant.name == rulo_core::DEFAULT_APP_ICON {
            unsafe { app.setApplicationIconImage(None) };
            return;
        }
        let Some(image) = dock_image(variant.svg) else {
            tracing::warn!("failed to rasterize app icon {}", variant.name);
            return;
        };
        unsafe { app.setApplicationIconImage(Some(&image)) };
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = name;
    }
}

/// Side of the Dock icon in points; it is drawn at twice as many pixels. The Dock never shows
/// icons above 128 pt, and AppKit keeps a decoded copy whose size grows with this one.
#[cfg(target_os = "macos")]
const DOCK_ICON_PT: u32 = 256;

#[cfg(target_os = "macos")]
fn dock_image(svg: &str) -> Option<objc2::rc::Retained<objc2_app_kit::NSImage>> {
    use objc2::AnyThread;
    use objc2_app_kit::NSImage;
    use objc2_foundation::{NSData, NSSize};

    let png = rasterize_for_dock(svg, DOCK_ICON_PT * 2)?
        .encode_png()
        .ok()?;
    let image = NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(&png))?;
    image.setSize(NSSize::new(DOCK_ICON_PT as f64, DOCK_ICON_PT as f64));
    Some(image)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn the_dock_icon_is_a_retina_image_of_its_real_size() {
        let image = dock_image(VARIANTS[1].svg).expect("dock icon");
        assert_eq!(image.size().width, 256.0);
        assert_eq!(image.representations().objectAtIndex(0).pixelsWide(), 512);
    }

    #[test]
    fn variant_names_match_the_core_registry_in_order() {
        let names: Vec<_> = VARIANTS.iter().map(|v| v.name).collect();
        assert_eq!(names, rulo_core::APP_ICON_NAMES.to_vec());
    }

    #[test]
    fn has_at_least_four_colour_and_three_style_variants() {
        let n = |k| VARIANTS.iter().filter(|v| v.kind == k).count();
        assert!(n(IconKind::Colour) >= 4);
        assert!(n(IconKind::Style) >= 3);
        assert_eq!(n(IconKind::Original), 1);
    }

    #[test]
    fn every_variant_parses_and_rasterizes_to_a_non_empty_image() {
        for v in &VARIANTS {
            let px = rasterize(v.svg, 128).unwrap_or_else(|| panic!("{} failed", v.name));
            let opaque = px.data().chunks_exact(4).filter(|p| p[3] > 0).count();
            assert!(opaque > 128 * 128 / 4, "{} nearly empty ({opaque})", v.name);
        }
    }

    #[test]
    fn variants_are_visually_distinct() {
        let render = |v: &AppIconVariant| rasterize(v.svg, 64).unwrap().data().to_vec();
        let classic = render(&VARIANTS[0]);
        for v in &VARIANTS[1..] {
            assert_ne!(render(v), classic, "{} equals classic", v.name);
        }
    }

    #[test]
    fn classic_is_the_original_artwork_and_unknown_names_fall_back_to_it() {
        let original = include_str!("../../../assets/RULO-01-Clasico.svg");
        assert_eq!(VARIANTS[0].svg, original);
        assert_eq!(variant_by_name("nope").name, "classic");
        assert_eq!(variant_by_name("NEON").name, "neon");
    }

    #[test]
    fn non_classic_variants_keep_the_mascot_path() {
        let path_of = |s: &str| {
            let a = s.find("<path d=\"").unwrap();
            s[a..].split('"').nth(1).unwrap().to_string()
        };
        let base = path_of(VARIANTS[0].svg);
        for v in &VARIANTS[1..] {
            assert_eq!(
                path_of(v.svg),
                base,
                "{} changed the character shape",
                v.name
            );
        }
    }

    #[test]
    fn dock_rasterization_applies_macos_hig_safe_area_margin() {
        let size = 256u32;
        for v in &VARIANTS {
            let px = rasterize_for_dock(v.svg, size).unwrap_or_else(|| panic!("{} failed", v.name));
            let data = px.data();
            let (mut min_x, mut min_y) = (size, size);
            let (mut max_x, mut max_y) = (0u32, 0u32);
            for y in 0..size {
                for x in 0..size {
                    let a = data[((y * size + x) * 4 + 3) as usize];
                    if a > 12 {
                        min_x = min_x.min(x);
                        max_x = max_x.max(x);
                        min_y = min_y.min(y);
                        max_y = max_y.max(y);
                    }
                }
            }
            let bw = max_x - min_x + 1;
            let bh = max_y - min_y + 1;
            let frac_w = bw as f32 / size as f32;
            let frac_h = bh as f32 / size as f32;
            // Apple HIG 824/1024 = 0.805 (~10% transparent padding per side; neon glow adds ~1-2%).
            assert!(
                (0.78..=0.84).contains(&frac_w) && (0.78..=0.84).contains(&frac_h),
                "{}: dock bbox {}x{} ({:.1}%x{:.1}%) outside macOS HIG safe area",
                v.name,
                bw,
                bh,
                frac_w * 100.0,
                frac_h * 100.0
            );
            assert!(
                min_x >= 20 && min_y >= 20,
                "{}: top-left margin too small",
                v.name
            );
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn legacy_bundle_icon_cleanup_removes_stale_custom_icon_and_is_noop_when_clean() {
        use objc2::AnyThread;
        use objc2_app_kit::{NSImage, NSWorkspace, NSWorkspaceIconCreationOptions};
        use objc2_foundation::{NSData, NSString};

        let dir = std::env::temp_dir().join(format!("rulo-icon-test-{}", std::process::id()));
        let bundle = dir.join("RULO.app");
        std::fs::create_dir_all(bundle.join("Contents")).unwrap();
        let custom = bundle.join(CUSTOM_ICON_FILE);

        assert!(!clear_legacy_bundle_icon(&bundle));

        // Simulate a legacy custom Finder icon written by an older RULO version.
        let png = rasterize_for_dock(VARIANTS[1].svg, 128)
            .and_then(|p| p.encode_png().ok())
            .unwrap();
        let data = NSData::with_bytes(&png);
        let img = NSImage::initWithData(NSImage::alloc(), &data);
        let path = NSString::from_str(&bundle.to_string_lossy());
        assert!(NSWorkspace::sharedWorkspace().setIcon_forFile_options(
            img.as_deref(),
            &path,
            NSWorkspaceIconCreationOptions(0),
        ));
        assert!(custom.exists());

        assert!(clear_legacy_bundle_icon(&bundle));
        assert!(!custom.exists(), "stale Icon\\r must be removed");
        assert!(!clear_legacy_bundle_icon(&bundle));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
