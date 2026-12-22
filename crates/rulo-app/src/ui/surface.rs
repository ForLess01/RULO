//! The one surface every floating element sits on: menus, tooltips, popovers, toasts, dialogs.

use super::*;

/// Corner radius of small surfaces (menus, tooltips, toasts).
pub(crate) const SURFACE_RADIUS: f32 = 9.0;
/// Corner radius of large surfaces (previews, palettes, dialogs).
pub(crate) const SHEET_RADIUS: f32 = 12.0;

/// Draws the themed background of a floating element: opaque, with a hairline border and a
/// short shadow that lifts it off terminal text.
pub(crate) fn popover_surface(dl: &mut DrawList, theme: &Theme, rect: Rect, radius: f32) {
    for (grow, drop, alpha) in [
        (5.0, 5.0, 0.05),
        (3.5, 4.0, 0.06),
        (2.0, 2.5, 0.08),
        (0.5, 1.0, 0.14),
    ] {
        dl.rounded_rect(
            Rect::new(
                rect.x - grow,
                rect.y - grow + drop,
                rect.w + grow * 2.0,
                rect.h + grow * 2.0,
            ),
            radius + grow,
            theme.well(alpha),
            Rgba::TRANSPARENT,
            0.0,
            None,
        );
    }
    dl.rounded_rect(rect, radius, theme.card_bg, theme.card_border, 1.0, None);
}
