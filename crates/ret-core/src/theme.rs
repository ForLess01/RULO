use alacritty_terminal::vte::ansi::{Color, NamedColor};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rgba {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Rgba {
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
}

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
            border: Rgba::from_hex(0x1F1F26),
            divider: Rgba::from_hex(0x1D1D24),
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
            text_muted: Rgba::from_hex(0x71717A),
            text_dim: Rgba::from_hex(0x52525B),

            status_done: Rgba::from_hex(0x4ADE80),
            status_working: Rgba::from_hex(0xA1A1AA),
            status_waiting: Rgba::from_hex(0xF59E0B),
            status_failed: Rgba::from_hex(0xF87171),
            accent_orange: Rgba::from_hex(0xD97757),
            cursor_bg: Rgba::from_hex(0xC8C093),
            cursor_fg: Rgba::from_hex(0x1F1F28),
            selection_bg: Rgba::from_hex(0x2D4F67).with_alpha(0.55),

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

    fn resolve_indexed(&self, idx: u8) -> Rgba {
        if idx < 16 {
            return self.ansi[idx as usize];
        }
        if idx < 232 {
            let v = idx - 16;
            let r = v / 36;
            let g = (v % 36) / 6;
            let b = v % 6;
            let to_f = |c: u8| if c == 0 { 0.0 } else { (55.0 + 40.0 * c as f32) / 255.0 };
            return Rgba::new(to_f(r), to_f(g), to_f(b), 1.0);
        }
        let gray = (8.0 + 10.0 * (idx - 232) as f32) / 255.0;
        Rgba::new(gray, gray, gray, 1.0)
    }
}
