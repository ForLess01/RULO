//! System Liquid Glass (`NSGlassEffectView`, macOS 26) under the floating elements.
//!
//! The glass can only blur what sits below it, so each floating element gets its own view on top
//! of the window's Metal view: the glass, and inside it a small Metal layer with the element's
//! contents. On older systems [`GlassHost::new`] returns `None` and everything stays in one layer.

use crate::renderer::{DrawList, GlassPanel};
use crate::syntax::is_light_surface;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, ProtocolObject};
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua,
    NSAutoresizingMaskOptions, NSColor, NSGlassEffectView, NSGlassEffectViewStyle, NSView,
    NSWindowOrderingMode,
};
use objc2_foundation::{NSObjectProtocol, NSPoint, NSRect, NSSize};
use objc2_metal::{MTLDevice, MTLPixelFormat, MTLViewport};
use objc2_quartz_core::CAMetalLayer;
use rulo_core::Rgba;
use rulo_core::config::GlassConfig;
use std::hash::{DefaultHasher, Hasher};

/// Light themes keep this much of their own colour in the glass and over it: light glass turns a
/// muddy grey over the Settings scrim. Dark glass is left bare, since the theme's near-black would
/// hide it; its text is brightened instead (see `Theme::on_glass`).
const LIGHT_TINT_ALPHA: f32 = 0.78;
const LIGHT_VEIL_ALPHA: f32 = 0.56;

define_class!(
    /// Holds the glass views and lets every click reach the window's view underneath.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "RuloGlassContainer"]
    #[ivars = ()]
    struct GlassContainer;

    unsafe impl NSObjectProtocol for GlassContainer {}

    impl GlassContainer {
        #[unsafe(method(hitTest:))]
        fn hit_test(&self, _point: NSPoint) -> *mut NSView {
            std::ptr::null_mut()
        }
    }
);

impl GlassContainer {
    fn new(mtm: MainThreadMarker, frame: NSRect) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(());
        unsafe { msg_send![super(this), initWithFrame: frame] }
    }
}

/// A panel's rectangle in whole physical pixels, from the window's top-left corner.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct PixelRect {
    x: i64,
    y: i64,
    w: i64,
    h: i64,
}

impl PixelRect {
    fn covering(panel: &GlassPanel, scale: f32) -> Self {
        let r = panel.rect;
        let (x, y) = ((r.x * scale).floor() as i64, (r.y * scale).floor() as i64);
        Self {
            x,
            y,
            w: (((r.x + r.w) * scale).ceil() as i64 - x).max(1),
            h: (((r.y + r.h) * scale).ceil() as i64 - y).max(1),
        }
    }
}

struct Slot {
    glass: Retained<NSGlassEffectView>,
    layer: Retained<CAMetalLayer>,
    /// Geometry and tint the views were last given.
    placed: Option<(PixelRect, f32, Rgba, i64)>,
    /// Hash of the contents on screen.
    drawn: Option<u64>,
}

pub(crate) struct GlassHost {
    backdrop: Retained<NSGlassEffectView>,
    style: NSGlassEffectViewStyle,
    device: Retained<ProtocolObject<dyn MTLDevice>>,
    container: Retained<GlassContainer>,
    slots: Vec<Slot>,
}

impl GlassHost {
    /// `None` when this system has no Liquid Glass.
    pub(crate) fn new(
        window_view: &NSView,
        device: Retained<ProtocolObject<dyn MTLDevice>>,
        config: GlassConfig,
    ) -> Option<Self> {
        AnyClass::get(c"NSGlassEffectView")?;
        let mtm = MainThreadMarker::new()?;
        let parent = unsafe { window_view.superview() }?;
        let style = if config.clear {
            NSGlassEffectViewStyle::Clear
        } else {
            NSGlassEffectViewStyle::Regular
        };
        let appearance = config.light.and_then(|light| {
            NSAppearance::appearanceNamed(unsafe {
                if light {
                    NSAppearanceNameAqua
                } else {
                    NSAppearanceNameDarkAqua
                }
            })
        });
        // Keep the PTY and window controls on the original Metal view. Only the
        // translucent chrome reveals this material over the existing vibrancy.
        let backdrop =
            NSGlassEffectView::initWithFrame(NSGlassEffectView::alloc(mtm), window_view.frame());
        backdrop.setStyle(style);
        backdrop.setAppearance(appearance.as_deref());
        backdrop.setCornerRadius(0.0);
        backdrop.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewWidthSizable
                | NSAutoresizingMaskOptions::ViewHeightSizable,
        );
        parent.addSubview_positioned_relativeTo(
            &backdrop,
            NSWindowOrderingMode::Below,
            Some(window_view),
        );
        let container = GlassContainer::new(mtm, window_view.frame());
        container.setAppearance(appearance.as_deref());
        container.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewWidthSizable
                | NSAutoresizingMaskOptions::ViewHeightSizable,
        );
        parent.addSubview_positioned_relativeTo(
            &container,
            NSWindowOrderingMode::Above,
            Some(window_view),
        );
        Some(Self {
            backdrop,
            style,
            device,
            container,
            slots: Vec::new(),
        })
    }

    /// Draws every panel's contents again on the next frame.
    pub(crate) fn invalidate(&mut self) {
        for slot in &mut self.slots {
            slot.drawn = None;
        }
    }

    pub(crate) fn has_slots(&self) -> bool {
        !self.slots.is_empty()
    }

    /// Adds, moves and removes the glass views so they match `panels`.
    pub(crate) fn place(&mut self, panels: &[GlassPanel], scale: f32) {
        for gone in self.slots.drain(panels.len().min(self.slots.len())..) {
            gone.glass.removeFromSuperview();
        }
        while self.slots.len() < panels.len() {
            let slot = self.new_slot();
            self.container.addSubview(&slot.glass);
            self.slots.push(slot);
        }
        let window_h = self.container.frame().size.height;
        let s = scale as f64;
        for (slot, panel) in self.slots.iter_mut().zip(panels) {
            let px = PixelRect::covering(panel, scale);
            let next = (px, panel.radius, panel.tint, (window_h * s).round() as i64);
            if slot.placed == Some(next) {
                continue;
            }
            let size = NSSize::new(px.w as f64 / s, px.h as f64 / s);
            // AppKit counts from the bottom edge.
            let origin = NSPoint::new(px.x as f64 / s, window_h - px.y as f64 / s - size.height);
            slot.glass.setFrame(NSRect::new(origin, size));
            slot.glass.setCornerRadius(panel.radius as f64);
            let t = panel.tint;
            let tint = is_light_surface(t).then(|| {
                NSColor::colorWithSRGBRed_green_blue_alpha(
                    t.r as f64,
                    t.g as f64,
                    t.b as f64,
                    LIGHT_TINT_ALPHA as f64,
                )
            });
            slot.glass.setTintColor(tint.as_deref());
            slot.layer.setCornerRadius(panel.radius as f64);
            slot.layer.setMasksToBounds(true);
            slot.layer.setContentsScale(s);
            slot.layer
                .setDrawableSize(NSSize::new(px.w as f64, px.h as f64));
            if slot
                .placed
                .is_none_or(|(old, _, tint, _)| old != px || tint != panel.tint)
            {
                slot.drawn = None;
            }
            slot.placed = Some(next);
        }
    }

    fn new_slot(&self) -> Slot {
        let mtm = self.container.mtm();
        let layer = CAMetalLayer::new();
        layer.setDevice(Some(&self.device));
        layer.setPixelFormat(MTLPixelFormat::BGRA8Unorm);
        layer.setFramebufferOnly(true);
        layer.setOpaque(false);
        layer.setMaximumDrawableCount(2);
        // The contents must appear and move in the same screen update as the glass around them.
        layer.setPresentsWithTransaction(true);
        let content = NSView::initWithFrame(NSView::alloc(mtm), NSRect::ZERO);
        content.setLayer(Some(&layer));
        content.setWantsLayer(true);
        let glass = NSGlassEffectView::initWithFrame(NSGlassEffectView::alloc(mtm), NSRect::ZERO);
        glass.setStyle(self.style);
        glass.setContentView(Some(&content));
        Slot {
            glass,
            layer,
            placed: None,
            drawn: None,
        }
    }

    /// The layer of panel `i` and where the window lies on it, or `None` when its contents are
    /// already on screen.
    pub(crate) fn target(
        &self,
        i: usize,
        contents: u64,
        window_px: (f64, f64),
    ) -> Option<(&CAMetalLayer, MTLViewport)> {
        let slot = self.slots.get(i)?;
        let (px, ..) = slot.placed?;
        (slot.drawn != Some(contents)).then(|| {
            let viewport = MTLViewport {
                originX: -px.x as f64,
                originY: -px.y as f64,
                width: window_px.0,
                height: window_px.1,
                znear: 0.0,
                zfar: 1.0,
            };
            (&*slot.layer, viewport)
        })
    }

    pub(crate) fn mark_drawn(&mut self, i: usize, contents: u64) {
        if let Some(slot) = self.slots.get_mut(i) {
            slot.drawn = Some(contents);
        }
    }
}

impl Drop for GlassHost {
    fn drop(&mut self) {
        self.backdrop.removeFromSuperview();
        self.container.removeFromSuperview();
    }
}

/// What the contents of a panel are drawn on, over its glass (premultiplied).
pub(crate) fn veil(panel: &GlassPanel, config: GlassConfig) -> Rgba {
    let t = panel.tint;
    let light = is_light_surface(t);
    let mixed = config.light.is_some_and(|tone| tone != light);
    let a = match (mixed, light, config.level) {
        (true, _, 1) => 0.90,
        (true, _, 2) => 0.82,
        (true, _, _) => 0.74,
        (_, true, 1) => 0.72,
        (_, true, 2) => LIGHT_VEIL_ALPHA,
        (_, true, _) => 0.42,
        (_, false, 1) => 0.42,
        (_, false, _) if config.clear => 0.24,
        _ => 0.0,
    };
    Rgba::new(t.r * a, t.g * a, t.b * a, a)
}

/// Identifies what panel `i` draws. A terminal printing under a still menu leaves it unchanged.
pub(crate) fn contents_hash(dl: &DrawList, i: usize, preview_key: u64) -> u64 {
    let mut h = DefaultHasher::new();
    h.write_u64(preview_key);
    for op in dl.panel_ops(i) {
        h.write_u8(op.kind as u8);
        h.write(dl.op_bytes(op));
    }
    h.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rulo_core::Rect;

    fn list(terminal_x: f32, menu_x: f32) -> DrawList {
        let mut dl = DrawList::new();
        let quad = |dl: &mut DrawList, x: f32| {
            dl.rect(Rect::new(x, 0.0, 10.0, 10.0), Rgba::TRANSPARENT, None);
        };
        quad(&mut dl, terminal_x);
        if terminal_x > 1.0 {
            quad(&mut dl, 0.0);
        }
        dl.begin_panel(Rect::new(10.3, 20.0, 50.2, 40.0), 9.0, Rgba::TRANSPARENT);
        dl.begin_panel_content();
        quad(&mut dl, menu_x);
        dl
    }

    #[test]
    fn a_panel_covers_whole_physical_pixels() {
        let px = PixelRect::covering(&list(0.0, 0.0).panels[0], 2.0);
        assert_eq!((px.x, px.y, px.w, px.h), (20, 40, 101, 80));
    }

    #[test]
    fn dark_glass_is_bare_and_light_glass_keeps_the_theme_colour() {
        let mut panel = list(0.0, 0.0).panels[0];
        panel.tint = Rgba::new(0.04, 0.05, 0.1, 1.0);
        let cfg = GlassConfig::default();
        assert_eq!(veil(&panel, cfg), Rgba::TRANSPARENT);
        assert!(
            veil(
                &panel,
                GlassConfig {
                    light: Some(true),
                    ..cfg
                }
            )
            .a > 0.7
        );
        panel.tint = Rgba::new(0.9, 1.0, 0.8, 1.0);
        let a = LIGHT_VEIL_ALPHA;
        assert_eq!(veil(&panel, cfg), Rgba::new(0.9 * a, a, 0.8 * a, a));
    }

    #[test]
    fn only_a_change_inside_the_panel_draws_it_again() {
        let hash = |dl: &DrawList| contents_hash(dl, 0, 0);
        assert_eq!(hash(&list(0.0, 5.0)), hash(&list(2.0, 5.0)));
        assert_ne!(hash(&list(0.0, 5.0)), hash(&list(0.0, 6.0)));
        assert_ne!(hash(&list(0.0, 5.0)), contents_hash(&list(0.0, 5.0), 0, 7));
    }
}
