//! Built-in theme registry. Every theme is a complete [`Theme`]: UI chrome, status accents,
//! terminal fg/bg/cursor/selection and the ANSI 16 palette. Non-default themes are derived from
//! a compact [`Palette`] so the ~80 chrome colours stay consistent; the default theme keeps its
//! hand-tuned values from [`Theme::default`].

use crate::theme::{MIN_TEXT_CONTRAST, Rgba, Theme};

/// Stable name of the default theme (the original RULO palette).
pub const DEFAULT_THEME: &str = "rulo-dark";

/// Registry entry shown in Settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThemeInfo {
    /// Stable identifier persisted as `theme = <name>`.
    pub name: &'static str,
    /// Human readable label.
    pub label: &'static str,
    pub light: bool,
}

struct Palette {
    info: ThemeInfo,
    bg: u32,
    fg: u32,
    accent: u32,
    cursor: u32,
    selection: u32,
    ansi: [u32; 16],
}

const fn info(name: &'static str, label: &'static str, light: bool) -> ThemeInfo {
    ThemeInfo { name, label, light }
}

const DEFAULT_INFO: ThemeInfo = info(DEFAULT_THEME, "RULO Dark", false);

const PALETTES: &[Palette] = &[
    Palette {
        info: info("midnight", "Midnight", false),
        bg: 0x0A0E1A,
        fg: 0xD6DEF0,
        accent: 0x5B8CFF,
        cursor: 0x7AA2FF,
        selection: 0x23366B,
        ansi: [
            0x1A2033, 0xF0626F, 0x5FD38D, 0xE5C07B, 0x5B8CFF, 0xB48EF0, 0x4FC3D9, 0xC5CEE3,
            0x4A5578, 0xFF7A85, 0x7FE5A5, 0xF5D78E, 0x7FA6FF, 0xC8A6FF, 0x70D8EC, 0xEEF2FB,
        ],
    },
    Palette {
        info: info("arctic", "Arctic", false),
        bg: 0x2E3440,
        fg: 0xE5E9F0,
        accent: 0x88C0D0,
        cursor: 0xD8DEE9,
        selection: 0x434C5E,
        ansi: [
            0x3B4252, 0xBF616A, 0xA3BE8C, 0xEBCB8B, 0x81A1C1, 0xB48EAD, 0x88C0D0, 0xE5E9F0,
            0x4C566A, 0xD0737C, 0xB5D19E, 0xF2D79C, 0x93B3D3, 0xC4A0BD, 0x8FBCBB, 0xECEFF4,
        ],
    },
    Palette {
        info: info("solar-dark", "Solar Dark", false),
        bg: 0x002B36,
        fg: 0xA8B8BA,
        accent: 0xB58900,
        cursor: 0x93A1A1,
        selection: 0x0A4452,
        ansi: [
            0x073642, 0xDC322F, 0x859900, 0xB58900, 0x268BD2, 0xD33682, 0x2AA198, 0xEEE8D5,
            0x586E75, 0xE65A4F, 0xA1B500, 0xD9A21B, 0x4BA3E3, 0xE0609F, 0x3DC4B8, 0xFDF6E3,
        ],
    },
    Palette {
        info: info("ember", "Ember", false),
        bg: 0x282828,
        fg: 0xEBDBB2,
        accent: 0xFE8019,
        cursor: 0xEBDBB2,
        selection: 0x504945,
        ansi: [
            0x3C3836, 0xCC241D, 0x98971A, 0xD79921, 0x458588, 0xB16286, 0x689D6A, 0xA89984,
            0x7C6F64, 0xFB4934, 0xB8BB26, 0xFABD2F, 0x83A598, 0xD3869B, 0x8EC07C, 0xEBDBB2,
        ],
    },
    Palette {
        info: info("vampire", "Vampire", false),
        bg: 0x21222C,
        fg: 0xF8F8F2,
        accent: 0xFF79C6,
        cursor: 0xF8F8F2,
        selection: 0x44475A,
        ansi: [
            0x2D2F3D, 0xFF5555, 0x50FA7B, 0xF1FA8C, 0xBD93F9, 0xFF79C6, 0x8BE9FD, 0xBFBFBF,
            0x6272A4, 0xFF6E6E, 0x69FF94, 0xFFFFA5, 0xD6ACFF, 0xFF92DF, 0xA4FFFF, 0xFFFFFF,
        ],
    },
    Palette {
        info: info("neon-city", "Neon City", false),
        bg: 0x1A1B26,
        fg: 0xC0CAF5,
        accent: 0x7AA2F7,
        cursor: 0xC0CAF5,
        selection: 0x33467C,
        ansi: [
            0x15161E, 0xF7768E, 0x9ECE6A, 0xE0AF68, 0x7AA2F7, 0xBB9AF7, 0x7DCFFF, 0xA9B1D6,
            0x414868, 0xFF899D, 0xB4E37C, 0xF0C080, 0x8DB4FF, 0xCDB0FF, 0x9BDCFF, 0xC0CAF5,
        ],
    },
    Palette {
        info: info("mocha", "Mocha", false),
        bg: 0x1E1E2E,
        fg: 0xCDD6F4,
        accent: 0xCBA6F7,
        cursor: 0xF5E0DC,
        selection: 0x45475A,
        ansi: [
            0x45475A, 0xF38BA8, 0xA6E3A1, 0xF9E2AF, 0x89B4FA, 0xF5C2E7, 0x94E2D5, 0xBAC2DE,
            0x585B70, 0xF38BA8, 0xA6E3A1, 0xF9E2AF, 0x89B4FA, 0xF5C2E7, 0x94E2D5, 0xCDD6F4,
        ],
    },
    Palette {
        info: info("graphite", "Graphite", false),
        bg: 0x282C34,
        fg: 0xABB2BF,
        accent: 0x61AFEF,
        cursor: 0x528BFF,
        selection: 0x3E4451,
        ansi: [
            0x3F4451, 0xE06C75, 0x98C379, 0xE5C07B, 0x61AFEF, 0xC678DD, 0x56B6C2, 0xABB2BF,
            0x5C6370, 0xEF7F88, 0xA9D48A, 0xF0D08C, 0x74BFFF, 0xD68AEB, 0x6AC6D2, 0xD7DAE0,
        ],
    },
    Palette {
        info: info("rosewood", "Rosewood", false),
        bg: 0x191724,
        fg: 0xE0DEF4,
        accent: 0xEBBCBA,
        cursor: 0xE0DEF4,
        selection: 0x403D52,
        ansi: [
            0x26233A, 0xEB6F92, 0x8FBF8A, 0xF6C177, 0x5B9DB8, 0xC4A7E7, 0xEBBCBA, 0xE0DEF4,
            0x6E6A86, 0xF08AA8, 0xA8DBA3, 0xF9D28E, 0x7CB9D2, 0xD6BDF0, 0xF2CFCD, 0xFFFFFF,
        ],
    },
    Palette {
        info: info("daylight", "Daylight", true),
        bg: 0xFAFAFA,
        fg: 0x24292F,
        accent: 0x0969DA,
        cursor: 0x0969DA,
        selection: 0xB6D6FB,
        ansi: [
            0x24292F, 0xCF222E, 0x1A7F37, 0x9A6700, 0x0969DA, 0x8250DF, 0x1B7C83, 0x6E7781,
            0x57606A, 0xA40E26, 0x2DA44E, 0xBF8700, 0x218BFF, 0xA475F9, 0x3192AA, 0x8C959F,
        ],
    },
    Palette {
        info: info("paper", "Paper", true),
        bg: 0xFDF6E3,
        fg: 0x3B4B52,
        accent: 0x946C00,
        cursor: 0x586E75,
        selection: 0xE3DCC4,
        ansi: [
            0x073642, 0xDC322F, 0x859900, 0xB58900, 0x268BD2, 0xD33682, 0x2AA198, 0xEEE8D5,
            0x657B83, 0xCB4B16, 0x728400, 0xA07800, 0x1F78B8, 0x6C71C4, 0x1F8F87, 0x93A1A1,
        ],
    },
];

/// All built-in themes in display order (default first).
pub fn theme_infos() -> Vec<ThemeInfo> {
    let mut v = Vec::with_capacity(PALETTES.len() + 1);
    v.push(DEFAULT_INFO);
    v.extend(PALETTES.iter().map(|p| p.info));
    v
}

/// Canonical registry name for `raw` (case-insensitive, `_`/space treated as `-`), or `None`.
pub fn canonical_theme_name(raw: &str) -> Option<&'static str> {
    let norm = raw.trim().to_ascii_lowercase().replace(['_', ' '], "-");
    if norm == DEFAULT_THEME {
        return Some(DEFAULT_THEME);
    }
    PALETTES
        .iter()
        .find(|p| p.info.name == norm)
        .map(|p| p.info.name)
}

/// Builds the named theme; an unknown name falls back to the default theme (never fails).
pub fn theme_by_name(name: &str) -> Theme {
    match canonical_theme_name(name).and_then(|n| PALETTES.iter().find(|p| p.info.name == n)) {
        Some(p) => build(p),
        None => Theme::default(),
    }
}

fn build(p: &Palette) -> Theme {
    let light = p.info.light;
    let bg = Rgba::from_hex(p.bg);
    let fg = Rgba::from_hex(p.fg);
    let accent = Rgba::from_hex(p.accent);
    let ansi: [Rgba; 16] = std::array::from_fn(|i| Rgba::from_hex(p.ansi[i]));
    // Surface ramp: blend the background toward the foreground so elevation works in both
    // dark (lighter) and light (darker) themes.
    let s = |k: f32| bg.mix(fg, k);
    let tint = |c: Rgba, k: f32| bg.mix(c, k);
    let sidebar_bg = s(0.035);
    // The faintest text level is the first step of the ramp that is still readable; the levels
    // above it split the remaining distance to the foreground so the hierarchy survives.
    let dim = (36..100)
        .map(|k| k as f32 / 100.0)
        .find(|&k| s(k).contrast(sidebar_bg) >= MIN_TEXT_CONTRAST)
        .unwrap_or(1.0);
    let level = |base: f32, share: f32| s(base.max(dim + (1.0 - dim) * share));
    let status = |c: Rgba| c.readable_on(sidebar_bg, fg);
    let (shadow, scrim) = if light { (0.20, 0.38) } else { (0.42, 0.62) };

    Theme {
        window_bg: bg,
        topbar_bg: s(0.035),
        sidebar_bg,
        terminal_bg: bg,
        terminal_fg: fg,
        border: s(0.10),
        divider: s(0.08),
        segment_track_bg: s(0.05),
        pill_active_border: s(0.20),
        row_selected_border: s(0.17),
        rail_tile_bg: s(0.06),
        rail_tile_border: s(0.12),
        rail_badge_bg: s(0.02),
        pill_bg: s(0.07),
        pill_active_bg: s(0.13),
        pill_hover_bg: s(0.10),
        input_bg: s(0.055),
        tab_active_bg: s(0.08),
        tab_inactive_bg: s(0.035),
        row_selected_bg: s(0.09),
        row_hover_bg: s(0.06),

        text_primary: fg,
        text_secondary: level(0.70, 0.66),
        text_muted: level(0.58, 0.33),
        text_dim: s(dim),

        status_done: status(ansi[10]),
        status_working: level(0.70, 0.66),
        status_waiting: status(ansi[11]),
        status_failed: status(ansi[9]),
        accent_orange: accent,
        cursor_bg: Rgba::from_hex(p.cursor),
        cursor_fg: bg,
        selection_bg: Rgba::from_hex(p.selection).with_alpha(if light { 0.70 } else { 0.55 }),
        quota_track: s(0.14),

        tab_shell_accent: s(0.30),
        tab_hover_bg: s(0.06),
        tab_idle_bg: s(0.03),
        tab_neutral_border: s(0.16),
        link_blue: ansi[12],
        tooltip_bg: s(0.07),
        tooltip_border: s(0.18),
        card_bg: s(0.05),
        card_border: s(0.17),
        badge_dir_bg: tint(ansi[4], 0.20),
        badge_binary_bg: tint(ansi[5], 0.20),
        badge_binary_fg: ansi[13],
        badge_file_bg: tint(ansi[3], 0.18),
        code_bg: s(0.015),
        code_divider: s(0.12),
        code_gutter_divider: s(0.09),
        dir_entry_text: ansi[12],
        overlay_item_bg: s(0.07),
        dialog_bg: s(0.05),
        dialog_border: s(0.15),
        control_active_border: s(0.22),
        text_on_accent: bg,
        toggle_off_bg: s(0.12),
        toggle_knob: if light {
            Rgba::from_hex(0xFFFFFF)
        } else {
            Rgba::from_hex(0xF4F4F6)
        },
        branch_chip_bg: s(0.08),
        branch_chip_border: s(0.15),
        branch_chip_text: bg.mix(fg, 0.62),
        dock_bg: s(0.03),
        dock_chip_bg: s(0.08),
        dock_chip_border: s(0.14),
        card_shadow: Rgba::new(0.0, 0.0, 0.0, shadow),
        modal_scrim: Rgba::new(0.0, 0.0, 0.0, scrim),

        ansi,
    }
}

/// Blends the terminal background toward `accent` by `amount` (0.0 = untouched).
pub fn tint_terminal_background(theme: &mut Theme, accent: Rgba, amount: f32) {
    if amount > 0.0 {
        theme.terminal_bg = theme.terminal_bg.mix(accent, amount);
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

    #[test]
    fn registry_has_at_least_ten_unique_themes_with_default_first() {
        let infos = theme_infos();
        assert!(infos.len() >= 10, "only {} themes", infos.len());
        assert_eq!(infos[0].name, DEFAULT_THEME);
        let mut names: Vec<_> = infos.iter().map(|i| i.name).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), infos.len(), "duplicate theme names");
        assert!(infos.iter().any(|i| i.light), "needs a light theme");
    }

    #[test]
    fn default_theme_name_resolves_to_the_unchanged_default_palette() {
        let t = theme_by_name(DEFAULT_THEME);
        let d = Theme::default();
        assert_eq!(t.sidebar_bg, d.sidebar_bg);
        assert_eq!(t.ansi, d.ansi);
        assert_eq!(t.accent_orange, d.accent_orange);
    }

    #[test]
    fn unknown_theme_name_falls_back_to_the_default_theme() {
        assert_eq!(canonical_theme_name("no-such-theme"), None);
        let t = theme_by_name("no-such-theme");
        assert_eq!(t.window_bg, Theme::default().window_bg);
    }

    #[test]
    fn theme_names_are_matched_case_insensitively() {
        assert_eq!(canonical_theme_name(" Neon_City "), Some("neon-city"));
    }

    #[test]
    fn primary_text_meets_wcag_aa_in_every_theme() {
        for info in theme_infos() {
            let t = theme_by_name(info.name);
            for (what, bg) in [("sidebar", t.sidebar_bg), ("terminal", t.terminal_bg)] {
                let r = contrast(t.text_primary, bg);
                assert!(r >= 4.5, "{} text_primary on {what}: {r:.2}", info.name);
            }
            let r = contrast(t.terminal_fg, t.terminal_bg);
            assert!(r >= 4.5, "{} terminal_fg: {r:.2}", info.name);
            let r = contrast(t.text_on_accent, t.accent_orange);
            assert!(r >= 3.0, "{} text_on_accent: {r:.2}", info.name);
        }
    }

    #[test]
    fn supporting_and_status_text_meet_wcag_aa_in_every_theme() {
        let mut failures = Vec::new();
        for info in theme_infos() {
            let t = theme_by_name(info.name);
            for (what, c) in [
                ("text_secondary", t.text_secondary),
                ("text_muted", t.text_muted),
                ("text_dim", t.text_dim),
                ("status_done", t.status_done),
                ("status_waiting", t.status_waiting),
                ("status_failed", t.status_failed),
            ] {
                let r = contrast(c, t.sidebar_bg);
                if r < 4.5 {
                    failures.push(format!("{} {what} {r:.2}", info.name));
                }
            }
        }
        assert!(failures.is_empty(), "below 4.5:1: {failures:#?}");
    }

    #[test]
    fn text_levels_stay_ordered_by_contrast_in_every_theme() {
        for info in theme_infos() {
            let t = theme_by_name(info.name);
            let r = |c| contrast(c, t.sidebar_bg);
            assert!(
                r(t.text_primary) > r(t.text_secondary)
                    && r(t.text_secondary) > r(t.text_muted)
                    && r(t.text_muted) > r(t.text_dim),
                "{}",
                info.name
            );
        }
    }

    #[test]
    fn overlays_contrast_with_the_surface_they_lift() {
        for info in theme_infos() {
            let t = theme_by_name(info.name);
            assert_eq!(t.is_light(), info.light, "{}", info.name);
            let o = t.overlay(0.11);
            let lifted = t.sidebar_bg.mix(o, o.a);
            assert!(contrast(lifted, t.sidebar_bg) > 1.1, "{}", info.name);
            let white = Rgba::from_hex(0xFFFFFF);
            assert!(contrast(t.visible_mark(white), t.window_bg) > 3.0);
        }
    }

    #[test]
    fn every_theme_differs_from_the_default_and_has_distinct_ansi() {
        let d = Theme::default();
        for info in theme_infos().into_iter().skip(1) {
            let t = theme_by_name(info.name);
            assert_ne!(t.window_bg, d.window_bg, "{}", info.name);
            assert_ne!(t.ansi[1], t.ansi[2], "{}", info.name);
        }
    }

    #[test]
    fn tint_blends_terminal_background_and_zero_is_a_no_op() {
        let mut t = Theme::default();
        let orig = t.terminal_bg;
        tint_terminal_background(&mut t, Rgba::from_hex(0xFF0000), 0.0);
        assert_eq!(t.terminal_bg, orig);
        tint_terminal_background(&mut t, Rgba::from_hex(0xFF0000), 0.1);
        assert!(t.terminal_bg.r > orig.r);
    }
}
