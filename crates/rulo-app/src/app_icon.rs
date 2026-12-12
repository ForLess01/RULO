//! App-icon variants (colour and style versions of the original RULO artwork) and the runtime
//! Dock icon switch. The Finder/bundle icon is not touched: changing it would modify the signed
//! app bundle, so only the running app's Dock icon follows the setting.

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

/// Rasterizes an SVG into a square premultiplied-RGBA pixmap of `size` px.
pub fn rasterize(svg: &str, size: u32) -> Option<Pixmap> {
    let tree = Tree::from_str(svg, &Options::default()).ok()?;
    let sz = tree.size();
    if sz.width() <= 0.0 || sz.height() <= 0.0 {
        return None;
    }
    let mut pixmap = Pixmap::new(size, size)?;
    let scale = (size as f32 / sz.width()).min(size as f32 / sz.height());
    resvg::render(&tree, Transform::from_scale(scale, scale), &mut pixmap.as_mut());
    Some(pixmap)
}

/// Sets the Dock icon of the running app (macOS only; no-op elsewhere). "classic" restores the
/// bundle icon.
pub fn apply_dock_icon(name: &str) {
    #[cfg(target_os = "macos")]
    {
        use objc2::{AnyThread, MainThreadMarker};
        use objc2_app_kit::{NSApplication, NSImage};
        use objc2_foundation::NSData;

        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        let app = NSApplication::sharedApplication(mtm);
        let variant = variant_by_name(name);
        if variant.name == rulo_core::DEFAULT_APP_ICON {
            unsafe { app.setApplicationIconImage(None) };
            return;
        }
        let Some(png) = rasterize(variant.svg, 512).and_then(|p| p.encode_png().ok()) else {
            tracing::warn!("failed to rasterize app icon {}", variant.name);
            return;
        };
        let data = NSData::with_bytes(&png);
        let image = NSImage::initWithData(NSImage::alloc(), &data);
        unsafe { app.setApplicationIconImage(image.as_deref()) };
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = name;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
            assert_eq!(path_of(v.svg), base, "{} changed the character shape", v.name);
        }
    }
}
