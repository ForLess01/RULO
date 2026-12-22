//! The one surface every floating element sits on: menus, tooltips, popovers, toasts, dialogs.

use super::*;

/// Corner radius of small surfaces (menus, tooltips, toasts).
pub(crate) const SURFACE_RADIUS: f32 = 12.0;
/// Corner radius of large surfaces (previews, palettes, dialogs).
pub(crate) const SHEET_RADIUS: f32 = 18.0;

/// Outline of the control the keyboard is on, readable on `surface`.
pub(super) fn focus_outline(dl: &mut DrawList, theme: &Theme, rect: Rect, surface: Rgba) {
    let line = theme.accent_orange.readable_on(surface, theme.text_primary);
    dl.rounded_rect(rect, 6.5, Rgba::TRANSPARENT, line, 1.5, None);
}

/// Starts a floating element; what is drawn next is its contents. macOS 26 puts system Liquid
/// Glass under it. Elsewhere it is opaque, matching the main window background, with a hairline
/// border and a short shadow that lifts it off terminal text. Returns the theme for the contents.
#[must_use = "draw the contents with the returned theme"]
pub(crate) fn popover_surface(dl: &mut DrawList, theme: &Theme, rect: Rect, radius: f32) -> Theme {
    dl.begin_panel(rect, radius, theme.terminal_bg);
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
    dl.rounded_rect(
        rect,
        radius,
        theme.terminal_bg,
        theme.card_border,
        1.0,
        None,
    );
    dl.begin_panel_content();
    theme.on_glass()
}
