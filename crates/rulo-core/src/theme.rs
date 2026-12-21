use alacritty_terminal::vte::ansi::{Color, NamedColor};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rgba {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Rgba {
    /// Fully transparent (used for "no border" / "no fill").
    pub const TRANSPARENT: Rgba = Rgba::new(0.0, 0.0, 0.0, 0.0);

    pub const fn new(r: f32, g: f32, b: f32, a: f32) -> Self {
        Self { r, g, b, a }
    }

    pub const fn from_hex(hex: u32) -> Self {
        let r = ((hex >> 16) & 0xFF) as f32 / 255.0;
        let g = ((hex >> 8) & 0xFF) as f32 / 255.0;
        let b = (hex & 0xFF) as f32 / 255.0;
        Self { r, g, b, a: 1.0 }
    }

    pub const fn with_alpha(self, a: f32) -> Self {
        Self { a, ..self }
    }

    pub const fn to_array(self) -> [f32; 4] {
        [self.r, self.g, self.b, self.a]
    }

    /// Linear blend in sRGB space: `t = 0` is `self`, `t = 1` is `other`. Alpha comes from `self`.
    pub fn mix(self, other: Rgba, t: f32) -> Rgba {
        let t = t.clamp(0.0, 1.0);
        Rgba::new(
            self.r + (other.r - self.r) * t,
            self.g + (other.g - self.g) * t,
            self.b + (other.b - self.b) * t,
            self.a,
        )
    }

    /// WCAG relative luminance, ignoring alpha.
    fn luminance(self) -> f32 {
        let lin = |c: f32| {
            if c <= 0.03928 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * lin(self.r) + 0.7152 * lin(self.g) + 0.0722 * lin(self.b)
    }

    /// WCAG contrast ratio (1.0..=21.0), treating both colours as opaque.
    pub fn contrast(self, other: Rgba) -> f32 {
        let (a, b) = (self.luminance(), other.luminance());
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    /// `self`, moved toward `ink` only as far as text on `surface` needs to be readable.
    pub fn readable_on(self, surface: Rgba, ink: Rgba) -> Rgba {
        (0..=50)
            .map(|step| self.mix(ink, step as f32 / 50.0))
            .find(|c| c.contrast(surface) >= MIN_TEXT_CONTRAST)
            .unwrap_or(ink.with_alpha(self.a))
    }
}

/// WCAG AA ratio for body text; every text level and status colour meets it on the sidebar.
pub const MIN_TEXT_CONTRAST: f32 = 4.5;

/// UI + Terminal color palette tuned to the reference screenshot & Kanagawa Wave.
#[derive(Debug, Clone)]
pub struct Theme {
    // Chrome & Surfaces
    pub window_bg: Rgba,
    pub topbar_bg: Rgba,
    pub sidebar_bg: Rgba,
    pub terminal_bg: Rgba,
    pub terminal_fg: Rgba,
    pub border: Rgba,
    pub divider: Rgba,
    pub segment_track_bg: Rgba,
    pub pill_active_border: Rgba,
    pub row_selected_border: Rgba,
    pub rail_tile_bg: Rgba,
    pub rail_tile_border: Rgba,
    pub rail_badge_bg: Rgba,
    pub pill_bg: Rgba,
    pub pill_active_bg: Rgba,
    pub pill_hover_bg: Rgba,
    pub input_bg: Rgba,
    pub tab_active_bg: Rgba,
    pub tab_inactive_bg: Rgba,
    pub row_selected_bg: Rgba,
    pub row_hover_bg: Rgba,

    // Typography
    pub text_primary: Rgba,
    pub text_secondary: Rgba,
    pub text_muted: Rgba,
    pub text_dim: Rgba,

    // Status Accents
    pub status_done: Rgba,
    pub status_working: Rgba,
    pub status_waiting: Rgba,
    pub status_failed: Rgba,
    pub accent_orange: Rgba,
    pub cursor_bg: Rgba,
    pub cursor_fg: Rgba,
    pub selection_bg: Rgba,
    /// Neutral grey background track of the Orbital quota arcs.
    pub quota_track: Rgba,

    // Overlays, cards, dock and control colours
    /// Top-bar tab accent for non-AI (shell) tabs.
    pub tab_shell_accent: Rgba,
    /// Top-bar tab background on hover.
    pub tab_hover_bg: Rgba,
    /// Top-bar tab background at rest.
    pub tab_idle_bg: Rgba,
    /// Active top-bar tab border when the tab has no alert status.
    pub tab_neutral_border: Rgba,
    /// Hyperlink underline and directory badge foreground.
    pub link_blue: Rgba,
    /// Deferred tooltip background (drawn at 0.98 alpha).
    pub tooltip_bg: Rgba,
    /// Deferred tooltip border.
    pub tooltip_border: Rgba,
    /// Path-preview card background.
    pub card_bg: Rgba,
    /// Path-preview card border.
    pub card_border: Rgba,
    /// Path-preview directory badge background.
    pub badge_dir_bg: Rgba,
    /// Path-preview binary badge background.
    pub badge_binary_bg: Rgba,
    /// Path-preview binary badge foreground.
    pub badge_binary_fg: Rgba,
    /// Path-preview file badge background.
    pub badge_file_bg: Rgba,
    /// Path-preview code/listing area background.
    pub code_bg: Rgba,
    /// Path-preview hairline above the code area.
    pub code_divider: Rgba,
    /// Path-preview line-number gutter divider.
    pub code_gutter_divider: Rgba,
    /// Path-preview directory entry text.
    pub dir_entry_text: Rgba,
    /// Toast and menu item background.
    pub overlay_item_bg: Rgba,
    /// Modal dialog background.
    pub dialog_bg: Rgba,
    /// Modal dialog border.
    pub dialog_border: Rgba,
    /// Border of active segmented/pill controls.
    pub control_active_border: Rgba,
    /// Text drawn on an accent-coloured button.
    pub text_on_accent: Rgba,
    /// Toggle switch track when off.
    pub toggle_off_bg: Rgba,
    /// Toggle switch knob.
    pub toggle_knob: Rgba,
    /// Top-bar git branch chip background.
    pub branch_chip_bg: Rgba,
    /// Branch chip border and focused dock hairline.
    pub branch_chip_border: Rgba,
    /// Top-bar git branch chip text.
    pub branch_chip_text: Rgba,
    /// Warp dock surface background.
    pub dock_bg: Rgba,
    /// Warp dock context chip background.
    pub dock_chip_bg: Rgba,
    /// Warp dock context chip border.
    pub dock_chip_border: Rgba,
    /// Elevation shadow behind cards.
    pub card_shadow: Rgba,
    /// Full-window scrim behind modal dialogs.
    pub modal_scrim: Rgba,

    // ANSI 16 palette (Kanagawa Wave)
    pub ansi: [Rgba; 16],
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            // Exact deep obsidian surfaces matching the reference UI
            window_bg: Rgba::from_hex(0x0B0B0E),
            topbar_bg: Rgba::from_hex(0x111114),
            sidebar_bg: Rgba::from_hex(0x111114),
            terminal_bg: Rgba::from_hex(0x0B0B0E),
            terminal_fg: Rgba::from_hex(0xDCD7BA), // Kanagawa fujiWhite
            border: Rgba::from_hex(0x1E1E24),
            divider: Rgba::from_hex(0x1C1C22),
            segment_track_bg: Rgba::from_hex(0x141419),
            pill_active_border: Rgba::from_hex(0x32323E),
            row_selected_border: Rgba::from_hex(0x2E2E3B),
            rail_tile_bg: Rgba::from_hex(0x14141C),
            rail_tile_border: Rgba::from_hex(0x232330),
            rail_badge_bg: Rgba::from_hex(0x0E0E14),
            pill_bg: Rgba::from_hex(0x18181D),
            pill_active_bg: Rgba::from_hex(0x272730),
            pill_hover_bg: Rgba::from_hex(0x202028),
            input_bg: Rgba::from_hex(0x16161B),
            tab_active_bg: Rgba::from_hex(0x191920),
            tab_inactive_bg: Rgba::from_hex(0x111114),
            row_selected_bg: Rgba::from_hex(0x1C1C23),
            row_hover_bg: Rgba::from_hex(0x16161C),

            text_primary: Rgba::from_hex(0xECECF1),
            text_secondary: Rgba::from_hex(0xA1A1AA),
            text_muted: Rgba::from_hex(0x8A8A94),
            text_dim: Rgba::from_hex(0x7C7C86),

            status_done: Rgba::from_hex(0x4ADE80),
            status_working: Rgba::from_hex(0xA1A1AA),
            status_waiting: Rgba::from_hex(0xF59E0B),
            status_failed: Rgba::from_hex(0xF87171),
            accent_orange: Rgba::from_hex(0xD97757),
            cursor_bg: Rgba::from_hex(0xC8C093),
            cursor_fg: Rgba::from_hex(0x1F1F28),
            selection_bg: Rgba::from_hex(0x2D4F67).with_alpha(0.55),
            quota_track: Rgba::from_hex(0x2E2E38),

            tab_shell_accent: Rgba::from_hex(0x4A4A5E),
            tab_hover_bg: Rgba::from_hex(0x16161F),
            tab_idle_bg: Rgba::from_hex(0x111118),
            tab_neutral_border: Rgba::from_hex(0x2D2D3C),
            link_blue: Rgba::from_hex(0x60A5FA),
            tooltip_bg: Rgba::from_hex(0x181820),
            tooltip_border: Rgba::from_hex(0x323240),
            card_bg: Rgba::from_hex(0x14141B),
            card_border: Rgba::from_hex(0x313140),
            badge_dir_bg: Rgba::from_hex(0x1D2B3A),
            badge_binary_bg: Rgba::from_hex(0x2B2335),
            badge_binary_fg: Rgba::from_hex(0xC084FC),
            badge_file_bg: Rgba::from_hex(0x2B2118),
            code_bg: Rgba::from_hex(0x0D0D13),
            code_divider: Rgba::from_hex(0x242430),
            code_gutter_divider: Rgba::from_hex(0x1C1C26),
            dir_entry_text: Rgba::from_hex(0x93C5FD),
            overlay_item_bg: Rgba::from_hex(0x181822),
            dialog_bg: Rgba::from_hex(0x14141A),
            dialog_border: Rgba::from_hex(0x2B2B36),
            control_active_border: Rgba::from_hex(0x363646),
            text_on_accent: Rgba::from_hex(0x0B0B0E),
            toggle_off_bg: Rgba::from_hex(0x23232D),
            toggle_knob: Rgba::from_hex(0xF4F4F6),
            branch_chip_bg: Rgba::from_hex(0x20202A),
            branch_chip_border: Rgba::from_hex(0x2D2D3A),
            branch_chip_text: Rgba::from_hex(0x9BA3BE),
            dock_bg: Rgba::from_hex(0x101015),
            dock_chip_bg: Rgba::from_hex(0x1B1B23),
            dock_chip_border: Rgba::from_hex(0x272733),
            card_shadow: Rgba::new(0.0, 0.0, 0.0, 0.42),
            modal_scrim: Rgba::new(0.0, 0.0, 0.0, 0.62),

            // Kanagawa Wave ANSI 16 colors
            ansi: [
                Rgba::from_hex(0x090618), // 0 Black
                Rgba::from_hex(0xC34043), // 1 Red
                Rgba::from_hex(0x76946A), // 2 Green
                Rgba::from_hex(0xC0A36E), // 3 Yellow
                Rgba::from_hex(0x7E9CD8), // 4 Blue
                Rgba::from_hex(0x957FB8), // 5 Magenta
                Rgba::from_hex(0x6A9589), // 6 Cyan
                Rgba::from_hex(0xC8C093), // 7 White
                Rgba::from_hex(0x727169), // 8 Bright Black
                Rgba::from_hex(0xE82424), // 9 Bright Red
                Rgba::from_hex(0x98BB6C), // 10 Bright Green
                Rgba::from_hex(0xE6C384), // 11 Bright Yellow
                Rgba::from_hex(0x7FB4CA), // 12 Bright Blue
                Rgba::from_hex(0x938AA9), // 13 Bright Magenta
                Rgba::from_hex(0x7AA89F), // 14 Bright Cyan
                Rgba::from_hex(0xDCD7BA), // 15 Bright White
            ],
        }
    }
}

impl Theme {
    pub fn is_light(&self) -> bool {
        self.window_bg.luminance() > 0.4
    }

    /// Translucent fill or hairline that lifts a surface: white over dark themes, black over
    /// light ones.
    pub fn overlay(&self, alpha: f32) -> Rgba {
        if self.is_light() {
            Rgba::new(0.0, 0.0, 0.0, alpha * 0.7)
        } else {
            Rgba::new(1.0, 1.0, 1.0, alpha)
        }
    }

    /// Brand colour for a non-text mark, or plain ink when it would vanish into the background
    /// (a white logo colour on a light theme).
    pub fn visible_mark(&self, brand: Rgba) -> Rgba {
        if brand.contrast(self.window_bg) < 1.6 {
            self.text_secondary.with_alpha(brand.a)
        } else {
            brand
        }
    }

    /// Translucent black fill for shadows and recessed tracks and fields, lighter on light themes.
    pub fn well(&self, alpha: f32) -> Rgba {
        let k = if self.is_light() { 0.3 } else { 1.0 };
        Rgba::new(0.0, 0.0, 0.0, alpha * k)
    }

    pub fn resolve_color(&self, color: Color, is_fg: bool) -> Rgba {
        match color {
            Color::Spec(rgb) => Rgba::new(
                rgb.r as f32 / 255.0,
                rgb.g as f32 / 255.0,
                rgb.b as f32 / 255.0,
                1.0,
            ),
            Color::Named(named) => self.resolve_named(named, is_fg),
            Color::Indexed(idx) => self.resolve_indexed(idx),
        }
    }

    fn resolve_named(&self, named: NamedColor, _is_fg: bool) -> Rgba {
        match named {
            NamedColor::Black | NamedColor::DimBlack => self.ansi[0],
            NamedColor::Red | NamedColor::DimRed => self.ansi[1],
            NamedColor::Green | NamedColor::DimGreen => self.ansi[2],
            NamedColor::Yellow | NamedColor::DimYellow => self.ansi[3],
            NamedColor::Blue | NamedColor::DimBlue => self.ansi[4],
            NamedColor::Magenta | NamedColor::DimMagenta => self.ansi[5],
            NamedColor::Cyan | NamedColor::DimCyan => self.ansi[6],
            NamedColor::White | NamedColor::DimWhite => self.ansi[7],
            NamedColor::BrightBlack => self.ansi[8],
            NamedColor::BrightRed => self.ansi[9],
            NamedColor::BrightGreen => self.ansi[10],
            NamedColor::BrightYellow => self.ansi[11],
            NamedColor::BrightBlue => self.ansi[12],
            NamedColor::BrightMagenta => self.ansi[13],
            NamedColor::BrightCyan => self.ansi[14],
            NamedColor::BrightWhite => self.ansi[15],
            NamedColor::Foreground | NamedColor::BrightForeground | NamedColor::DimForeground => {
                self.terminal_fg
            }
            NamedColor::Background => self.terminal_bg,
            NamedColor::Cursor => self.cursor_bg,
        }
    }

    /// Resolves xterm 256-color palette indices `16..=255` (the 6x6x6 RGB cube and 24-step
    /// grayscale ramp), which are theme-independent fixed colors.
    pub fn resolve_indexed_256(idx: u8) -> Rgba {
        if idx < 232 {
            let v = idx.saturating_sub(16);
            let r = v / 36;
            let g = (v % 36) / 6;
            let b = v % 6;
            let to_f = |c: u8| {
                if c == 0 {
                    0.0
                } else {
                    (55.0 + 40.0 * c as f32) / 255.0
                }
            };
            return Rgba::new(to_f(r), to_f(g), to_f(b), 1.0);
        }
        let gray = (8.0 + 10.0 * (idx - 232) as f32) / 255.0;
        Rgba::new(gray, gray, gray, 1.0)
    }

    fn resolve_indexed(&self, idx: u8) -> Rgba {
        if idx < 16 {
            return self.ansi[idx as usize];
        }
        Self::resolve_indexed_256(idx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lin(c: f32) -> f32 {
        if c <= 0.03928 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    }

    fn luminance(c: Rgba) -> f32 {
        0.2126 * lin(c.r) + 0.7152 * lin(c.g) + 0.0722 * lin(c.b)
    }

    fn contrast(a: Rgba, b: Rgba) -> f32 {
        let (la, lb) = (luminance(a), luminance(b));
        (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
    }

    fn hex(c: Rgba) -> u32 {
        let q = |v: f32| (v * 255.0).round() as u32;
        (q(c.r) << 16) | (q(c.g) << 8) | q(c.b)
    }

    #[test]
    fn muted_text_meets_wcag_aa_on_sidebar_background() {
        let t = Theme::default();
        let ratio = contrast(t.text_muted, t.sidebar_bg);
        assert!(ratio >= 4.5, "text_muted contrast {ratio:.2} < 4.5");
    }

    #[test]
    fn primary_and_secondary_text_keep_their_contrast() {
        let t = Theme::default();
        assert!(contrast(t.text_primary, t.sidebar_bg) >= 7.0);
        assert!(contrast(t.text_secondary, t.sidebar_bg) >= 4.5);
    }

    #[test]
    fn border_and_divider_match_the_reference_spec() {
        let t = Theme::default();
        assert_eq!(hex(t.border), 0x1e1e24);
        assert_eq!(hex(t.divider), 0x1c1c22);
        assert_eq!(hex(t.sidebar_bg), 0x111114);
    }

    #[test]
    fn sidebar_chrome_colours_are_named_theme_fields() {
        let t = Theme::default();
        assert_eq!(hex(t.segment_track_bg), 0x141419);
        assert_eq!(hex(t.pill_active_border), 0x32323E);
        assert_eq!(hex(t.row_selected_border), 0x2E2E3B);
        assert_eq!(hex(t.rail_tile_bg), 0x14141C);
        assert_eq!(hex(t.rail_tile_border), 0x232330);
        assert_eq!(hex(t.rail_badge_bg), 0x0E0E14);
    }

    #[test]
    fn extracted_ui_colours_keep_their_original_values() {
        let t = Theme::default();
        assert_eq!(t.tab_shell_accent, Rgba::from_hex(0x4A4A5E));
        assert_eq!(t.tooltip_bg, Rgba::from_hex(0x181820));
        assert_eq!(t.dock_bg, Rgba::from_hex(0x101015));
        assert_eq!(t.link_blue, Rgba::from_hex(0x60A5FA));
        assert_eq!(t.card_shadow, Rgba::new(0.0, 0.0, 0.0, 0.42));
        assert_eq!(t.modal_scrim, Rgba::new(0.0, 0.0, 0.0, 0.62));
        assert_eq!(Rgba::TRANSPARENT, Rgba::new(0.0, 0.0, 0.0, 0.0));
        // existing fields reused for identical literals stay untouched
        assert_eq!(t.status_done, Rgba::from_hex(0x4ADE80));
        assert_eq!(t.status_failed, Rgba::from_hex(0xF87171));
    }
}
