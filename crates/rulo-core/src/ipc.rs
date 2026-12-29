use crate::terminal::{CellFlags, RenderCell, TerminalRenderSnapshot};
use crate::theme::{Rgba, Theme};
use crate::workspace::{
    NavDirection, Rect, SessionFilter, SessionGroup, SplitDirection, SplitNode,
};
use crate::worktree::TabSetup;
use alacritty_terminal::term::TermMode;
use alacritty_terminal::vte::ansi::{Color, NamedColor};
use rulo_agents::{AgentKind, AgentNotificationEvent, AgentQuota, AgentStatus, PendingPrompt};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::io::{self, Read, Write};
use std::path::PathBuf;

pub const IPC_PROTOCOL_VERSION: u32 = 7;

pub fn pack_rgba(c: Rgba) -> u32 {
    let r = (c.r.clamp(0.0, 1.0) * 255.0).round() as u32;
    let g = (c.g.clamp(0.0, 1.0) * 255.0).round() as u32;
    let b = (c.b.clamp(0.0, 1.0) * 255.0).round() as u32;
    let a = (c.a.clamp(0.0, 1.0) * 255.0).round() as u32;
    (r << 24) | (g << 16) | (b << 8) | a
}

pub fn unpack_rgba(v: u32) -> Rgba {
    Rgba {
        r: ((v >> 24) & 0xFF) as f32 / 255.0,
        g: ((v >> 16) & 0xFF) as f32 / 255.0,
        b: ((v >> 8) & 0xFF) as f32 / 255.0,
        a: (v & 0xFF) as f32 / 255.0,
    }
}

/// Packed semantic color tags (alpha byte == `0x00`) stored in `CompactCell` when
/// `CompactPaneSnapshot::semantic_colors` is `true`. Concrete terminal colors (TrueColor and
/// xterm 16..255) always pack alpha `0xFF`, so semantic tags never collide with real RGB colors.
pub const CELL_COLOR_DEFAULT_BG: u32 = 0x0000_0000;
pub const CELL_COLOR_DEFAULT_FG: u32 = 0x0000_0100;
pub const CELL_COLOR_CURSOR: u32 = 0x0000_0200;
const CELL_COLOR_ANSI_BASE: u32 = 16;
const CELL_COLOR_DIM_BIT: u32 = 1 << 16;

/// Theme-relative terminal color decoded from a semantic `CompactCell` color slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SemanticCellColor {
    DefaultBg,
    DefaultFg,
    Cursor,
    Ansi(u8),
}

#[inline]
pub const fn pack_ansi_color(idx: u8) -> u32 {
    (CELL_COLOR_ANSI_BASE + (idx & 0x0F) as u32) << 8
}

#[inline]
pub const fn is_semantic_color(packed: u32) -> bool {
    (packed & 0xFF) == 0
}

#[inline]
pub const fn decode_semantic_color(packed: u32) -> Option<(SemanticCellColor, bool)> {
    if !is_semantic_color(packed) {
        return None;
    }
    let dim = (packed & CELL_COLOR_DIM_BIT) != 0;
    let tag = (packed >> 8) & 0xFF;
    let kind = match tag {
        0 => SemanticCellColor::DefaultBg,
        1 => SemanticCellColor::DefaultFg,
        2 => SemanticCellColor::Cursor,
        16..=31 => SemanticCellColor::Ansi((tag - 16) as u8),
        _ => return None,
    };
    Some((kind, dim))
}

/// Packs an `alacritty_terminal` color into a `CompactCell` `u32`: theme-dependent colors
/// (default fg/bg, cursor, ANSI 0..15) become semantic tags (`alpha == 0x00`), while fixed
/// TrueColor and 256-palette indices `16..=255` become concrete `0xRRGGBBFF`.
pub fn pack_terminal_color(color: Color) -> u32 {
    match color {
        Color::Spec(rgb) => pack_rgba(Rgba::new(
            rgb.r as f32 / 255.0,
            rgb.g as f32 / 255.0,
            rgb.b as f32 / 255.0,
            1.0,
        )),
        Color::Indexed(idx) if idx < 16 => pack_ansi_color(idx),
        Color::Indexed(idx) => pack_rgba(Theme::resolve_indexed_256(idx)),
        Color::Named(named) => match named {
            NamedColor::Black | NamedColor::DimBlack => pack_ansi_color(0),
            NamedColor::Red | NamedColor::DimRed => pack_ansi_color(1),
            NamedColor::Green | NamedColor::DimGreen => pack_ansi_color(2),
            NamedColor::Yellow | NamedColor::DimYellow => pack_ansi_color(3),
            NamedColor::Blue | NamedColor::DimBlue => pack_ansi_color(4),
            NamedColor::Magenta | NamedColor::DimMagenta => pack_ansi_color(5),
            NamedColor::Cyan | NamedColor::DimCyan => pack_ansi_color(6),
            NamedColor::White | NamedColor::DimWhite => pack_ansi_color(7),
            NamedColor::BrightBlack => pack_ansi_color(8),
            NamedColor::BrightRed => pack_ansi_color(9),
            NamedColor::BrightGreen => pack_ansi_color(10),
            NamedColor::BrightYellow => pack_ansi_color(11),
            NamedColor::BrightBlue => pack_ansi_color(12),
            NamedColor::BrightMagenta => pack_ansi_color(13),
            NamedColor::BrightCyan => pack_ansi_color(14),
            NamedColor::BrightWhite => pack_ansi_color(15),
            NamedColor::Foreground | NamedColor::BrightForeground | NamedColor::DimForeground => {
                CELL_COLOR_DEFAULT_FG
            }
            NamedColor::Background => CELL_COLOR_DEFAULT_BG,
            NamedColor::Cursor => CELL_COLOR_CURSOR,
        },
    }
}

/// Applies the SGR `DIM` attribute to a packed `CompactCell` color: semantic colors carry the
/// dim bit so each theme blends them cleanly toward its own background, while concrete RGB
/// colors are attenuated immediately.
pub fn dim_packed_color(packed: u32) -> u32 {
    if is_semantic_color(packed) {
        packed | CELL_COLOR_DIM_BIT
    } else {
        let c = unpack_rgba(packed);
        pack_rgba(Rgba::new(c.r * 0.65, c.g * 0.65, c.b * 0.65, c.a))
    }
}

struct LegacyDefaultPalette {
    terminal_bg: u32,
    terminal_fg: u32,
    dim_fg: u32,
    cursor_bg: u32,
    ansi: [u32; 16],
}

fn legacy_default_palette() -> &'static LegacyDefaultPalette {
    static PALETTE: std::sync::OnceLock<LegacyDefaultPalette> = std::sync::OnceLock::new();
    PALETTE.get_or_init(|| {
        let d = Theme::default();
        let dim_fg = Rgba::new(
            d.terminal_fg.r * 0.65,
            d.terminal_fg.g * 0.65,
            d.terminal_fg.b * 0.65,
            d.terminal_fg.a,
        );
        LegacyDefaultPalette {
            terminal_bg: pack_rgba(d.terminal_bg),
            terminal_fg: pack_rgba(d.terminal_fg),
            dim_fg: pack_rgba(dim_fg),
            cursor_bg: pack_rgba(d.cursor_bg),
            ansi: std::array::from_fn(|i| pack_rgba(d.ansi[i])),
        }
    })
}

/// Whether a packed cell background represents the terminal's default background (no explicit
/// cell-background quad should be painted, and Warp bottom-anchoring treats blank cells on this
/// row as empty).
#[inline]
pub fn is_default_cell_bg(packed: u32, semantic_colors: bool, theme_bg_packed: u32) -> bool {
    if semantic_colors {
        packed == CELL_COLOR_DEFAULT_BG
    } else {
        packed == theme_bg_packed || packed == legacy_default_palette().terminal_bg
    }
}

/// Resolves a packed `CompactCell` foreground or background color against `theme`.
///
/// When `semantic_colors` is `true`, semantic tags (`alpha == 0`) resolve directly from `theme`.
/// When `false` (a snapshot from an older running daemon that always baked `Theme::default()`),
/// the stock default fg/bg/dim/cursor/ANSI-16 colors are remapped onto `theme` so non-default
/// themes and light themes render accurately without requiring a daemon restart.
#[inline]
pub fn resolve_cell_color(packed: u32, semantic_colors: bool, theme: &Theme) -> Rgba {
    if semantic_colors {
        if let Some((kind, dim)) = decode_semantic_color(packed) {
            let base = match kind {
                SemanticCellColor::DefaultBg => theme.terminal_bg,
                SemanticCellColor::DefaultFg => theme.terminal_fg,
                SemanticCellColor::Cursor => theme.cursor_bg,
                SemanticCellColor::Ansi(idx) => theme.ansi[(idx & 0x0F) as usize],
            };
            return if dim {
                base.mix(theme.terminal_bg, 0.35)
            } else {
                base
            };
        }
        return unpack_rgba(packed);
    }

    let legacy = legacy_default_palette();
    if packed == legacy.terminal_bg {
        return theme.terminal_bg;
    }
    if packed == legacy.terminal_fg {
        return theme.terminal_fg;
    }
    if packed == legacy.dim_fg {
        return theme.terminal_fg.mix(theme.terminal_bg, 0.35);
    }
    if packed == legacy.cursor_bg {
        return theme.cursor_bg;
    }
    for (i, &c) in legacy.ansi.iter().enumerate() {
        if packed == c {
            return theme.ansi[i];
        }
    }
    unpack_rgba(packed)
}

pub const CELL_FLAG_WRAPLINE: u8 = 1 << 6;

pub fn pack_flags(f: CellFlags) -> u8 {
    let mut b = 0u8;
    if f.bold {
        b |= 1 << 0;
    }
    if f.italic {
        b |= 1 << 1;
    }
    if f.underline {
        b |= 1 << 2;
    }
    if f.dim {
        b |= 1 << 3;
    }
    if f.wide {
        b |= 1 << 4;
    }
    if f.wide_spacer {
        b |= 1 << 5;
    }
    if f.wrapline {
        b |= CELL_FLAG_WRAPLINE;
    }
    b
}

pub fn unpack_flags(b: u8) -> CellFlags {
    CellFlags {
        bold: (b & (1 << 0)) != 0,
        italic: (b & (1 << 1)) != 0,
        underline: (b & (1 << 2)) != 0,
        dim: (b & (1 << 3)) != 0,
        wide: (b & (1 << 4)) != 0,
        wide_spacer: (b & (1 << 5)) != 0,
        wrapline: (b & CELL_FLAG_WRAPLINE) != 0,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompactCell(pub char, pub u32, pub u32, pub u8);

/// Hard cap on decoded cells per snapshot (matches the max clamped terminal size).
pub const MAX_SNAPSHOT_CELLS: usize = crate::terminal::MAX_COLS * crate::terminal::MAX_ROWS;
/// Hard cap on OSC 8 hyperlink spans carried per snapshot.
pub const MAX_SNAPSHOT_HYPERLINKS: usize = 1024;
/// Hard cap on a single OSC 8 hyperlink URI length in bytes.
pub const MAX_HYPERLINK_URI_BYTES: usize = 4096;
/// Hard cap on a single OSC 8 hyperlink `id` length in bytes.
pub const MAX_HYPERLINK_ID_BYTES: usize = 128;
/// Hard cap on command execution blocks carried per snapshot.
pub const MAX_SNAPSHOT_BLOCKS: usize = 64;

/// Run-merged OSC 8 hyperlink span on a visible terminal row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompactHyperlinkSpan {
    pub row: usize,
    pub col_start: usize,
    pub col_end: usize,
    pub uri: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}

/// Visible Warp-style command execution block projected onto viewport rows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompactCommandBlock {
    pub id: u64,
    /// First visible viewport row (`0..rows`) occupied by this block.
    pub row_start: usize,
    /// Inclusive last visible viewport row (`row_start..rows`) occupied by this block.
    pub row_end: usize,
    /// First visible viewport row containing command output (if visible in viewport).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_row_start: Option<usize>,
    /// True when the block began above the current viewport.
    #[serde(default)]
    pub top_clipped: bool,
    /// True when the block continues below the current viewport.
    #[serde(default)]
    pub bottom_clipped: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub command: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub cwd: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(default)]
    pub running: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
}

mod rle_cells {
    use super::CompactCell;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    #[derive(Serialize, Deserialize)]
    struct CellRun(u32, char, u32, u32, u8);

    pub fn serialize<S: Serializer>(cells: &[CompactCell], s: S) -> Result<S::Ok, S::Error> {
        let mut runs: Vec<CellRun> = Vec::with_capacity(cells.len() / 4 + 8);
        for &c in cells {
            if let Some(last) = runs.last_mut() {
                if last.1 == c.0 && last.2 == c.1 && last.3 == c.2 && last.4 == c.3 {
                    last.0 += 1;
                    continue;
                }
            }
            runs.push(CellRun(1, c.0, c.1, c.2, c.3));
        }
        runs.serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<CompactCell>, D::Error> {
        let runs = Vec::<CellRun>::deserialize(d)?;
        // Untrusted run lengths: bound the total so a tiny frame cannot expand into gigabytes.
        let mut total: usize = 0;
        for r in &runs {
            total = total.saturating_add(r.0 as usize);
            if total > super::MAX_SNAPSHOT_CELLS {
                return Err(serde::de::Error::custom(format!(
                    "snapshot cell count exceeds {}",
                    super::MAX_SNAPSHOT_CELLS
                )));
            }
        }
        let mut cells = Vec::with_capacity(total);
        for r in runs {
            let cell = CompactCell(r.1, r.2, r.3, r.4);
            cells.resize(cells.len() + r.0 as usize, cell);
        }
        Ok(cells)
    }
}

impl CompactCell {
    pub fn from_cell(c: &RenderCell) -> Self {
        Self(c.ch, pack_rgba(c.fg), pack_rgba(c.bg), pack_flags(c.flags))
    }

    pub fn to_cell(self) -> RenderCell {
        RenderCell {
            ch: self.0,
            fg: unpack_rgba(self.1),
            bg: unpack_rgba(self.2),
            flags: unpack_flags(self.3),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TermMouseButton {
    Left,
    Middle,
    Right,
    WheelUp,
    WheelDown,
    WheelLeft,
    WheelRight,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TermMouseAction {
    Press,
    Release,
    Move,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermModifiers {
    pub shift: bool,
    pub alt: bool,
    pub ctrl: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompactPaneSnapshot {
    pub cols: usize,
    pub rows: usize,
    #[serde(with = "rle_cells")]
    pub cells: Vec<CompactCell>,
    pub cursor_col: usize,
    pub cursor_row: usize,
    pub cursor_visible: bool,
    /// Absent in frames from older daemons; decodes as a block cursor.
    #[serde(default)]
    pub cursor_shape: crate::terminal::CursorShapeKind,
    pub display_offset: usize,
    pub title: String,
    #[serde(default)]
    pub term_mode: u32,
    /// When `true`, `CompactCell` fg/bg carry semantic theme tags (`alpha == 0`) for default
    /// fg/bg, cursor, and ANSI 0..15 so each client resolves them against its own active theme.
    /// Absent in frames from older daemons (`false`), which baked `Theme::default()` RGBA values.
    #[serde(default)]
    pub semantic_colors: bool,
    /// Run-merged OSC 8 hyperlinks present on visible rows. Omitted on wire when empty for
    /// zero overhead and full compatibility with older clients/daemons.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hyperlinks: Vec<CompactHyperlinkSpan>,
    /// Visible Warp-style command execution blocks derived from OSC 133 lifecycle markers.
    /// Omitted on wire when empty for full compatibility with older clients/daemons.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blocks: Vec<CompactCommandBlock>,
    /// Scrollback for the empty rows under what an agent draws: see `fill_empty_rows`, after
    /// which it holds those empty rows. Absent for other panes and from older daemons.
    #[serde(default, with = "rle_cells", skip_serializing_if = "Vec::is_empty")]
    pub spare_rows: Vec<CompactCell>,
    /// Rows at the top that come from the scrollback and are not on the screen of the program.
    #[serde(skip)]
    pub filled_rows: usize,
    /// Number of the first visible line, which stays with the text while it scrolls. Absent
    /// from older daemons.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub top_line: Option<i64>,
    /// Lines between `spare_rows` and the screen that are not shown, as the screen repeats them.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub spare_skip: usize,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

impl CompactPaneSnapshot {
    /// Number of the line in the first row of the screen of the program.
    fn first_line(&self) -> i64 {
        self.top_line.unwrap_or(-(self.display_offset as i64))
    }

    /// Number of the line at the top when nothing is scrolled back. It only goes down when the
    /// lines are counted again, as after clearing the scrollback.
    pub fn newest_top_line(&self) -> i64 {
        self.first_line() + self.display_offset as i64
    }

    /// Number of the line that `row` shows.
    pub fn line_at_row(&self, row: usize) -> i64 {
        let line = self.first_line() + row as i64 - self.filled_rows as i64;
        if row < self.filled_rows {
            line - self.spare_skip as i64
        } else {
            line
        }
    }

    /// The row that shows a line, if it is in view.
    pub fn row_of_line(&self, line: i64) -> Option<usize> {
        let row = line - self.first_line() + self.filled_rows as i64;
        let above = row + self.spare_skip as i64;
        if row >= self.filled_rows as i64 {
            (row < self.rows as i64).then_some(row as usize)
        } else {
            (0..self.filled_rows as i64)
                .contains(&above)
                .then_some(above as usize)
        }
    }

    /// Moves the screen down over its empty rows and shows `spare_rows` above it, or puts it
    /// back. Returns whether that changed anything.
    pub fn fill_empty_rows(&mut self, fill: bool) -> bool {
        let spare = self.spare_rows.len();
        if spare == 0 || fill == (self.filled_rows > 0) {
            return false;
        }
        let n = spare / self.cols;
        if fill {
            let empty = self.cells.split_off(self.cells.len() - spare);
            let screen = std::mem::take(&mut self.cells);
            self.cells = std::mem::replace(&mut self.spare_rows, empty);
            self.cells.extend(screen);
        } else {
            let screen = self.cells.split_off(spare);
            let above = std::mem::replace(&mut self.cells, screen);
            let empty = std::mem::replace(&mut self.spare_rows, above);
            self.cells.extend(empty);
        }
        self.filled_rows = if fill { n } else { 0 };
        let last = self.rows - 1;
        let moved = |row: usize| {
            if fill {
                (row + n).min(last)
            } else {
                row.saturating_sub(n)
            }
        };
        self.cursor_row = moved(self.cursor_row);
        for link in &mut self.hyperlinks {
            link.row = moved(link.row);
        }
        for block in &mut self.blocks {
            block.row_start = moved(block.row_start);
            block.row_end = moved(block.row_end);
            block.output_row_start = block.output_row_start.map(moved);
        }
        true
    }

    pub fn from_snapshot(s: &TerminalRenderSnapshot) -> Self {
        Self {
            cols: s.cols,
            rows: s.rows,
            cells: s.cells.iter().map(CompactCell::from_cell).collect(),
            cursor_col: s.cursor_col,
            cursor_row: s.cursor_row,
            cursor_visible: s.cursor_visible,
            cursor_shape: s.cursor_shape,
            display_offset: s.display_offset,
            title: s.title.clone(),
            term_mode: s.term_mode,
            semantic_colors: false,
            hyperlinks: s.hyperlinks.clone(),
            blocks: Vec::new(),
            spare_rows: Vec::new(),
            filled_rows: 0,
            top_line: None,
            spare_skip: 0,
        }
    }

    /// A decoded snapshot is trustworthy only when its dimensions are within the clamped
    /// terminal bounds, its cell count matches them exactly, and any OSC 8 hyperlink / block
    /// spans stay within bounds.
    pub fn is_consistent(&self) -> bool {
        (1..=crate::terminal::MAX_COLS).contains(&self.cols)
            && (1..=crate::terminal::MAX_ROWS).contains(&self.rows)
            && self.cells.len() == self.cols * self.rows
            && self.spare_rows.len() < self.cells.len()
            && self.spare_rows.len() % self.cols == 0
            && self.hyperlinks.len() <= MAX_SNAPSHOT_HYPERLINKS
            && self.hyperlinks.iter().all(|h| {
                h.row < self.rows
                    && h.col_start <= h.col_end
                    && h.col_end < self.cols
                    && !h.uri.is_empty()
                    && h.uri.len() <= MAX_HYPERLINK_URI_BYTES
                    && h.id
                        .as_deref()
                        .map(|id| id.len() <= MAX_HYPERLINK_ID_BYTES)
                        .unwrap_or(true)
            })
            && self.blocks.len() <= MAX_SNAPSHOT_BLOCKS
            && self.blocks.iter().all(|b| {
                b.row_start <= b.row_end
                    && b.row_end < self.rows
                    && b.output_row_start
                        .map(|o| o >= b.row_start && o <= b.row_end)
                        .unwrap_or(true)
            })
    }

    /// Resolves semantic color tags into concrete RGBA values using `theme` for legacy clients
    /// that attached without advertising `semantic_colors`.
    pub fn resolve_legacy(&self, theme: &Theme) -> Self {
        if !self.semantic_colors {
            return self.clone();
        }
        let cells = self
            .cells
            .iter()
            .map(|&CompactCell(ch, fg, bg, flags)| {
                CompactCell(
                    ch,
                    pack_rgba(resolve_cell_color(fg, true, theme)),
                    pack_rgba(resolve_cell_color(bg, true, theme)),
                    flags,
                )
            })
            .collect();
        Self {
            cols: self.cols,
            rows: self.rows,
            cells,
            cursor_col: self.cursor_col,
            cursor_row: self.cursor_row,
            cursor_visible: self.cursor_visible,
            cursor_shape: self.cursor_shape,
            display_offset: self.display_offset,
            title: self.title.clone(),
            term_mode: self.term_mode,
            semantic_colors: false,
            hyperlinks: self.hyperlinks.clone(),
            blocks: self.blocks.clone(),
            // The clients that need this do not know them.
            spare_rows: Vec::new(),
            filled_rows: 0,
            top_line: None,
            spare_skip: 0,
        }
    }

    pub fn to_snapshot(&self) -> TerminalRenderSnapshot {
        self.to_snapshot_with_theme(&Theme::default())
    }

    pub fn to_snapshot_with_theme(&self, theme: &Theme) -> TerminalRenderSnapshot {
        TerminalRenderSnapshot {
            cols: self.cols,
            rows: self.rows,
            cells: self
                .cells
                .iter()
                .map(|c| RenderCell {
                    ch: c.0,
                    fg: resolve_cell_color(c.1, self.semantic_colors, theme),
                    bg: resolve_cell_color(c.2, self.semantic_colors, theme),
                    flags: unpack_flags(c.3),
                })
                .collect(),
            cursor_col: self.cursor_col,
            cursor_row: self.cursor_row,
            cursor_visible: self.cursor_visible,
            cursor_shape: self.cursor_shape,
            display_offset: self.display_offset,
            title: self.title.clone(),
            term_mode: self.term_mode,
            hyperlinks: self.hyperlinks.clone(),
        }
    }

    pub fn mode(&self) -> TermMode {
        TermMode::from_bits_truncate(self.term_mode)
    }

    pub fn is_alt_screen(&self) -> bool {
        self.mode().contains(TermMode::ALT_SCREEN)
    }

    pub fn mouse_reporting(&self) -> bool {
        self.mode().intersects(TermMode::MOUSE_MODE)
    }

    pub fn mouse_drag(&self) -> bool {
        self.mode()
            .intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION)
    }

    pub fn mouse_motion(&self) -> bool {
        self.mode().contains(TermMode::MOUSE_MOTION)
    }

    pub fn bracketed_paste(&self) -> bool {
        self.mode().contains(TermMode::BRACKETED_PASTE)
    }

    pub fn app_cursor(&self) -> bool {
        self.mode().contains(TermMode::APP_CURSOR)
    }

    pub fn focus_in_out(&self) -> bool {
        self.mode().contains(TermMode::FOCUS_IN_OUT)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionView {
    pub pane_id: String,
    pub tab_id: String,
    pub title: String,
    pub project: String,
    pub cwd: PathBuf,
    pub agent: AgentKind,
    pub status: AgentStatus,
    pub status_detail: String,
    /// Tokens of the turn in progress, such as `↓ 7.6k`, when the agent reports them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_tokens: Option<String>,
    pub elapsed_secs: f64,
    pub archived: bool,
    #[serde(default)]
    pub git_branch: Option<String>,
    #[serde(default)]
    pub git_added: u32,
    #[serde(default)]
    pub git_deleted: u32,
    #[serde(default)]
    pub rss_bytes: u64,
    #[serde(default)]
    pub cpu_percent: f32,
    /// Number of active background subagents, CLI tasks, or OS background processes still running.
    #[serde(default)]
    pub background_tasks: u16,
    /// Compact label describing active background work (e.g. `"2 subagents"`, `"1 bg task"`).
    #[serde(default)]
    pub background_detail: String,
    /// Question that can be answered from outside the pane, while the agent waits on one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<PendingPrompt>,
    /// Whether the agent goes on by itself when its usage limit resets, while it waits for that.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continues_after_limit: Option<bool>,
    /// Signs of work of an agent that says it works.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub health: Option<rulo_agents::Health>,
    /// The work of an agent whose transcript can be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work: Option<crate::supervise::WorkBrief>,
}

impl SessionView {
    /// Title as shown in the sidebar and tabs. Older daemons stored the agent's status glyph
    /// (`✳`, `◐`) or brand prefix (`OC | `) as part of the title; RULO draws its own logo and
    /// status, so drop it.
    pub fn display_title(&self) -> &str {
        crate::workspace::strip_title_status_prefix(&self.title)
    }

    /// It says it works, but nothing shows it.
    pub fn is_quiet(&self) -> bool {
        self.health
            .is_some_and(|h| h.state == rulo_agents::HealthState::Quiet)
    }

    /// Returns true when `status_detail` contains no readable alphanumeric text (for example,
    /// raw OpenCode block-spinner characters like `⬝⬝⬝⬝⬝⬝⬝⬝` or `▪▪▪▪▪▪▪▪` sent by an older daemon).
    pub fn has_unreadable_status_detail(&self) -> bool {
        self.status_detail
            .chars()
            .filter(|c| c.is_alphanumeric())
            .count()
            < 2
    }

    /// Clean status subtitle safe to render in the sidebar, split headers, and tooltips even
    /// while connected to an older daemon.
    pub fn display_status_detail(&self) -> &str {
        if !self.has_unreadable_status_detail() {
            return self.status_detail.trim();
        }
        match self.status {
            AgentStatus::Working => "Working",
            AgentStatus::Blocked => "Waiting for approval",
            AgentStatus::Done => "Ready",
            AgentStatus::Failed => "Failed",
            AgentStatus::RateLimited => "Rate limited",
            AgentStatus::Idle => {
                if self.agent.is_ai_agent() {
                    "Ready"
                } else {
                    "zsh"
                }
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TabView {
    pub id: String,
    #[serde(default)]
    pub space_id: String,
    pub root: SplitNode,
    pub focused_pane: String,
    pub zoomed: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct QuotaView {
    pub used_percent: Option<f32>,
    pub resets_in: Option<String>,
    pub window_label: Option<String>,
    pub rate_limited: bool,
    /// Real 5-hour window (`used` percentage + reset), when the source reports one.
    #[serde(default)]
    pub five_hour: Option<rulo_agents::quota::QuotaWindow>,
    /// Real weekly window, when the source reports one.
    #[serde(default)]
    pub weekly: Option<rulo_agents::quota::QuotaWindow>,
    /// Per-model / group windows reported by the source.
    #[serde(default)]
    pub extra: Vec<rulo_agents::quota::QuotaNamedWindow>,
    #[serde(default)]
    pub cost: Option<rulo_agents::quota::QuotaCost>,
    #[serde(default)]
    pub credits: Option<f64>,
    #[serde(default)]
    pub plan: Option<String>,
    /// Seconds between the last source update and this snapshot (`None` = never updated).
    #[serde(default)]
    pub age_secs: Option<u64>,
    /// How fast it goes, estimated from what was seen of it.
    #[serde(default)]
    pub pace: Option<crate::usage::Pace>,
}

impl QuotaView {
    pub fn from_quota(q: &AgentQuota) -> Self {
        Self {
            used_percent: q.used_percent,
            resets_in: q.resets_in.clone(),
            window_label: q.window_label.clone(),
            rate_limited: q.rate_limited,
            five_hour: q.five_hour.clone(),
            weekly: q.weekly.clone(),
            extra: q.extra.clone(),
            cost: q.cost.clone(),
            credits: q.credits,
            plan: q.plan.clone(),
            age_secs: q.updated_at.map(|t| t.elapsed().as_secs()),
            pace: None,
        }
    }

    pub fn remaining_percent(&self) -> Option<f32> {
        if self.rate_limited {
            return Some(0.0);
        }
        self.used_percent.map(|u| (100.0 - u).clamp(0.0, 100.0))
    }

    pub fn effective_used_percent(&self) -> Option<f32> {
        if self.rate_limited {
            return Some(100.0);
        }
        self.used_percent.map(|u| u.clamp(0.0, 100.0))
    }
}

#[derive(Debug, Clone)]
pub struct ProjectSummary {
    pub id: String,
    pub name: String,
    pub cwd: PathBuf,
    pub tab_indices: Vec<usize>,
    pub ai_chat_count: usize,
    pub has_waiting: bool,
    pub has_working: bool,
    pub rss_bytes: u64,
    pub cpu_percent: f32,
}

#[derive(Debug, Clone)]
pub struct AgentChatGroup {
    pub agent: AgentKind,
    pub pane_ids: Vec<String>,
}

/// One repository/project header of the sidebar with every session (AI agents and shells) under it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectChatGroup {
    /// Header label (git root or cwd basename, as resolved by `resolve_project_name`).
    pub project: String,
    /// The Space this header selects when clicked; `None` for sessions that no longer sit in a tab.
    pub space_id: Option<String>,
    pub pane_ids: Vec<String>,
}

/// State of a daemon-managed Remote Control service, as read from the CLI screen.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum RemoteControlState {
    /// Launched (or relaunching) and not connected yet.
    Connecting,
    Connected,
    /// The process runs but its screen is not recognized: shown as "Running", never guessed.
    Running,
    Error(String),
}

/// One Remote Control service (enabled project) as shown by the clients.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteControlView {
    /// Canonical project root (git root, else cwd): the service key.
    pub root: PathBuf,
    /// Session name passed to the CLI (the project name).
    pub name: String,
    pub state: RemoteControlState,
    /// Used and total session slots (`Capacity: 1/32`).
    pub capacity: Option<(u32, u32)>,
    /// The `https://claude.ai/code...` URL printed by the CLI.
    pub url: Option<String>,
    /// Last non-empty lines of the CLI screen, for "Show console".
    pub console_tail: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WorkspaceView {
    #[serde(default)]
    pub protocol_version: u32,
    pub sessions: Vec<SessionView>,
    pub tabs: Vec<TabView>,
    pub active_tab: usize,
    pub visible_panes: HashMap<String, CompactPaneSnapshot>,
    #[serde(default)]
    pub pane_gens: HashMap<String, u64>,
    pub quotas: HashMap<AgentKind, QuotaView>,
    #[serde(default)]
    pub daemon_rss_bytes: u64,
    #[serde(default)]
    pub daemon_cpu_percent: f32,
    #[serde(default)]
    pub remote_controls: Vec<RemoteControlView>,
    /// Number of currently attached terminal mirror clients (`rulo mirror` / Moshi SSH).
    #[serde(default)]
    pub mirror_clients: usize,
    /// The same clients one by one. Empty with a daemon that cannot tell them apart.
    #[serde(default)]
    pub mirrors: Vec<MirrorView>,
    /// What `ClientRequest::Supervise` may ask for; 0 with a daemon that would hang up on it.
    #[serde(default)]
    pub supervision: u32,
    /// Something was closed that `ClientRequest::ReopenClosed` brings back.
    #[serde(default)]
    pub reopens: bool,
    /// Processes that go on without the session that started them.
    #[serde(default)]
    pub left_behind: u32,
    /// Agents that are not installed. Empty until someone looked.
    #[serde(default)]
    pub missing_agents: Vec<AgentKind>,
    /// Changes when the tasks do, or what they wait for.
    #[serde(default)]
    pub tasks_seen: u64,
    /// Agents that get in each other's way, the urgent ones first.
    #[serde(default)]
    pub conflicts: Vec<crate::conflicts::Conflict>,
}

/// A terminal attached with `rulo mirror`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MirrorView {
    pub id: u64,
    /// What it says about itself, such as "Moshi · 100.64.0.3". Empty when it said nothing.
    pub name: String,
    /// When it connected, in seconds since the Unix epoch.
    pub since: u64,
    /// It was used last, so panes have its size.
    #[serde(default)]
    pub sizes_panes: bool,
}

impl WorkspaceView {
    /// Drops pane snapshots that fail `is_consistent` (corrupt or hostile frames); returns how many.
    pub fn drop_inconsistent_panes(&mut self) -> usize {
        let before = self.visible_panes.len();
        self.visible_panes.retain(|_, snap| snap.is_consistent());
        before - self.visible_panes.len()
    }

    /// Merges cached pane snapshots from the previous view for visible panes whose
    /// generation did not change (delta IPC avoids re-transmitting unchanged screens).
    pub fn apply_delta_cache(&mut self, prev: &mut HashMap<String, CompactPaneSnapshot>) {
        if self.pane_gens.is_empty() {
            return;
        }
        for pid in self.pane_gens.keys() {
            if !self.visible_panes.contains_key(pid) {
                if let Some(cached) = prev.remove(pid) {
                    self.visible_panes.insert(pid.clone(), cached);
                }
            }
        }
    }
    pub fn active_tab(&self) -> Option<&TabView> {
        self.tabs.get(self.active_tab)
    }

    pub fn focused_pane_id(&self) -> Option<&str> {
        self.active_tab().map(|t| t.focused_pane.as_str())
    }

    pub fn session(&self, pane_id: &str) -> Option<&SessionView> {
        self.sessions.iter().find(|s| s.pane_id == pane_id)
    }

    pub fn focused_session(&self) -> Option<&SessionView> {
        let id = self.focused_pane_id()?;
        self.session(id)
    }

    pub fn quota(&self, agent: AgentKind) -> QuotaView {
        self.quotas.get(&agent).cloned().unwrap_or_default()
    }

    pub fn counts(&self) -> (usize, usize, usize, usize) {
        let mut all = 0;
        let mut waiting = 0;
        let mut working = 0;
        let mut archived = 0;
        for s in &self.sessions {
            if s.archived {
                archived += 1;
                continue;
            }
            all += 1;
            if s.status.is_waiting() {
                waiting += 1;
            }
            if s.status.is_working() {
                working += 1;
            }
        }
        (all, waiting, working, archived)
    }

    /// Counts `(all_ai_chats, waiting_ai_chats, working_ai_chats, archived_sessions)`.
    pub fn ai_chat_counts(&self) -> (usize, usize, usize, usize) {
        let mut all = 0;
        let mut waiting = 0;
        let mut working = 0;
        let mut archived = 0;
        for s in &self.sessions {
            if s.archived {
                archived += 1;
                continue;
            }
            if !s.agent.is_ai_agent() {
                continue;
            }
            all += 1;
            if s.status.is_waiting() {
                waiting += 1;
            }
            if s.status.is_working() {
                working += 1;
            }
        }
        (all, waiting, working, archived)
    }

    pub fn tab_project(&self, tab_idx: usize) -> Option<String> {
        let tab = self.tabs.get(tab_idx)?;
        if let Some(s) = self.session(&tab.focused_pane) {
            return Some(s.project.clone());
        }
        for pid in tab.root.pane_ids() {
            if let Some(s) = self.session(&pid) {
                return Some(s.project.clone());
            }
        }
        None
    }

    pub fn active_space_id(&self) -> Option<&str> {
        let tab = self.active_tab()?;
        if tab.space_id.is_empty() {
            None
        } else {
            Some(tab.space_id.as_str())
        }
    }

    /// Returns all active Spaces (Projects) in creation order, each with its own tabs & AI status.
    pub fn projects(&self) -> Vec<ProjectSummary> {
        let mut order: Vec<String> = Vec::new();
        let mut by_space: HashMap<String, ProjectSummary> = HashMap::new();
        let mut tab_to_space: HashMap<String, String> = HashMap::new();

        for (idx, tab) in self.tabs.iter().enumerate() {
            let sess = self.session(&tab.focused_pane).or_else(|| {
                tab.root
                    .pane_ids()
                    .into_iter()
                    .find_map(|pid| self.session(&pid))
            });
            let Some(sess) = sess else {
                continue;
            };
            let key = if tab.space_id.is_empty() {
                sess.project.clone()
            } else {
                tab.space_id.clone()
            };
            tab_to_space.insert(tab.id.clone(), key.clone());
            if !by_space.contains_key(&key) {
                order.push(key.clone());
            }
            let entry = by_space
                .entry(key.clone())
                .or_insert_with(|| ProjectSummary {
                    id: key,
                    name: sess.project.clone(),
                    cwd: sess.cwd.clone(),
                    tab_indices: Vec::new(),
                    ai_chat_count: 0,
                    has_waiting: false,
                    has_working: false,
                    rss_bytes: 0,
                    cpu_percent: 0.0,
                });
            // Keep the Space's displayed name/cwd synced to its active tab when user `cd`s
            if idx == self.active_tab {
                entry.name = sess.project.clone();
                entry.cwd = sess.cwd.clone();
            }
            entry.tab_indices.push(idx);
        }

        for s in &self.sessions {
            if s.archived {
                continue;
            }
            let space_key = tab_to_space
                .get(&s.tab_id)
                .map(String::as_str)
                .unwrap_or(s.project.as_str());
            if let Some(entry) = by_space.get_mut(space_key) {
                entry.rss_bytes = entry.rss_bytes.saturating_add(s.rss_bytes);
                entry.cpu_percent += s.cpu_percent;
                if s.agent.is_ai_agent() {
                    entry.ai_chat_count += 1;
                    if s.status.is_waiting() {
                        entry.has_waiting = true;
                    }
                    if s.status.is_working() {
                        entry.has_working = true;
                    }
                }
            }
        }

        order
            .into_iter()
            .filter_map(|k| by_space.remove(&k))
            .collect()
    }

    /// Returns the indices into `self.tabs` that should appear in the top horizontal tab bar.
    /// Pass `Some(space_id)` to isolate a single Space's tabs, or `None` for all tabs.
    pub fn visible_tab_indices(&self, selected_space: Option<&str>) -> Vec<usize> {
        if let Some(space_id) = selected_space {
            let filtered: Vec<usize> = (0..self.tabs.len())
                .filter(|&i| {
                    let t = &self.tabs[i];
                    if !t.space_id.is_empty() {
                        t.space_id == space_id
                    } else {
                        self.tab_project(i).as_deref() == Some(space_id)
                    }
                })
                .collect();
            if !filtered.is_empty() {
                return filtered;
            }
        }
        (0..self.tabs.len()).collect()
    }

    /// Pane ids in sidebar order (project groups, shells included). Drives Cmd+N selection.
    pub fn sidebar_pane_order(
        &self,
        filter: SessionFilter,
        search_query: &str,
        archived_expanded: bool,
    ) -> Vec<String> {
        self.grouped_by_project(filter, search_query, archived_expanded)
            .into_iter()
            .flat_map(|g| g.pane_ids)
            .collect()
    }

    /// Groups every session (AI agents and shells) under its project header.
    /// Headers follow the order of `projects()`; sessions keep their order in `self.sessions`.
    /// Sessions that no longer belong to a tab are grouped by their own project name after them.
    /// The status filter only applies to the active (non-archived) list.
    pub fn grouped_by_project(
        &self,
        filter: SessionFilter,
        search_query: &str,
        archived_expanded: bool,
    ) -> Vec<ProjectChatGroup> {
        let projects = self.projects();
        self.grouped_by_project_from(&projects, filter, search_query, archived_expanded)
    }

    /// Same as `grouped_by_project`, reusing an already-computed `projects` slice so sidebar
    /// renderers do not rebuild `self.projects()` twice on every redraw frame.
    pub fn grouped_by_project_from(
        &self,
        projects: &[ProjectSummary],
        filter: SessionFilter,
        search_query: &str,
        archived_expanded: bool,
    ) -> Vec<ProjectChatGroup> {
        let query = search_query.trim().to_ascii_lowercase();
        let mut tab_to_group: HashMap<&str, usize> = HashMap::new();
        for (gi, p) in projects.iter().enumerate() {
            for &ti in &p.tab_indices {
                if let Some(tab) = self.tabs.get(ti) {
                    tab_to_group.insert(tab.id.as_str(), gi);
                }
            }
        }
        let mut out: Vec<ProjectChatGroup> = projects
            .iter()
            .map(|p| ProjectChatGroup {
                project: p.name.clone(),
                space_id: Some(p.id.clone()),
                pane_ids: Vec::new(),
            })
            .collect();
        let space_count = out.len();

        for s in &self.sessions {
            if s.archived != archived_expanded {
                continue;
            }
            if !archived_expanded {
                match filter {
                    SessionFilter::All => {}
                    SessionFilter::Waiting if !s.status.is_waiting() => continue,
                    SessionFilter::Working if !s.status.is_working() => continue,
                    _ => {}
                }
            }
            if !query.is_empty() {
                let matches_field = |field: &str| {
                    field.len() >= query.len() && (field.to_ascii_lowercase().contains(&query))
                };
                let matched = matches_field(&s.project)
                    || matches_field(&s.title)
                    || matches_field(s.agent.display_name())
                    || matches_field(&s.status_detail)
                    || (query.contains(' ')
                        && format!(
                            "{} {} {} {}",
                            s.project,
                            s.title,
                            s.agent.display_name(),
                            s.status_detail
                        )
                        .to_ascii_lowercase()
                        .contains(&query));
                if !matched {
                    continue;
                }
            }
            let gi = match tab_to_group.get(s.tab_id.as_str()) {
                Some(&gi) => gi,
                None => match out
                    .iter()
                    .skip(space_count)
                    .position(|g| g.project == s.project)
                {
                    Some(i) => space_count + i,
                    None => {
                        out.push(ProjectChatGroup {
                            project: s.project.clone(),
                            space_id: None,
                            pane_ids: Vec::new(),
                        });
                        out.len() - 1
                    }
                },
            };
            out[gi].pane_ids.push(s.pane_id.clone());
        }
        out.retain(|g| !g.pane_ids.is_empty());
        out
    }

    pub fn grouped_sessions(
        &self,
        filter: SessionFilter,
        search_query: &str,
        archived_expanded: bool,
    ) -> Vec<SessionGroup> {
        let query = search_query.trim().to_ascii_lowercase();
        let mut groups: BTreeMap<String, Vec<String>> = BTreeMap::new();

        for s in &self.sessions {
            if s.archived != archived_expanded {
                continue;
            }
            if !archived_expanded {
                match filter {
                    SessionFilter::All => {}
                    SessionFilter::Waiting if !s.status.is_waiting() => continue,
                    SessionFilter::Working if !s.status.is_working() => continue,
                    _ => {}
                }
            }
            if !query.is_empty() {
                let hay = format!(
                    "{} {} {} {}",
                    s.project,
                    s.title,
                    s.agent.display_name(),
                    s.status_detail
                )
                .to_ascii_lowercase();
                if !hay.contains(&query) {
                    continue;
                }
            }
            groups
                .entry(s.project.clone())
                .or_default()
                .push(s.pane_id.clone());
        }

        groups
            .into_iter()
            .map(|(project, pane_ids)| SessionGroup { project, pane_ids })
            .collect()
    }

    /// Aggregates live RSS memory and CPU % across every pane inside `tab`.
    pub fn tab_resource_usage(&self, tab: &TabView) -> (u64, f32) {
        let mut rss = 0u64;
        let mut cpu = 0.0f32;
        for pid in tab.root.pane_ids() {
            if let Some(s) = self.session(&pid) {
                rss = rss.saturating_add(s.rss_bytes);
                cpu += s.cpu_percent;
            }
        }
        (rss, cpu)
    }

    pub fn tab_display_info(
        &self,
        tab: &TabView,
    ) -> (
        AgentKind,
        String,
        AgentStatus,
        bool,
        Option<String>,
        u32,
        u32,
    ) {
        if let Some(s) = self.session(&tab.focused_pane) {
            return (
                s.agent,
                s.display_title().to_string(),
                s.status,
                tab.zoomed,
                s.git_branch.clone(),
                s.git_added,
                s.git_deleted,
            );
        }
        (
            AgentKind::Shell,
            "Zsh".to_string(),
            AgentStatus::Idle,
            tab.zoomed,
            None,
            0,
            0,
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ClientRequest {
    Attach {
        initial_cwd: PathBuf,
        #[serde(default)]
        protocol_version: u32,
        /// A terminal client (`rulo mirror`, usually over SSH) rather than the desktop GUI.
        /// It never marks the GUI as frontmost, so desktop notifications keep firing.
        #[serde(default)]
        remote: bool,
        /// A transparent re-attach after a dropped connection, not a user arriving: the
        /// client does not take the pane sizes from the client that was active.
        #[serde(default)]
        resume: bool,
        /// Client understands semantic theme color tags (`alpha == 0`) in `CompactPaneSnapshot`
        /// and resolves them locally against its own active theme (or SGR codes in `rulo mirror`).
        #[serde(default)]
        semantic_colors: bool,
        /// Client can read a notification with the transition `Stalled`.
        #[serde(default)]
        knows_stalled: bool,
        /// Name a mirror gives itself, for the list of connected devices.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        device: Option<String>,
    },
    SpawnTab {
        cwd: Option<PathBuf>,
        agent: Option<AgentKind>,
        cols: usize,
        rows: usize,
        /// Runs before the prompt of a tab without an agent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        setup: Option<TabSetup>,
    },
    SpawnTabInSpace {
        space_id: String,
        agent: Option<AgentKind>,
        cols: usize,
        rows: usize,
    },
    NewSpace {
        cwd: Option<PathBuf>,
        agent: Option<AgentKind>,
        cols: usize,
        rows: usize,
    },
    SelectSpace {
        space_id: String,
    },
    SelectSpaceRelative {
        delta: isize,
    },
    SplitFocused {
        direction: SplitDirection,
        agent: Option<AgentKind>,
        cols: usize,
        rows: usize,
    },
    ClosePane {
        pane_id: String,
    },
    CloseTab {
        tab_idx: usize,
    },
    /// Closes every tab and pane belonging to `space_id` and terminates their process trees.
    CloseProject {
        space_id: String,
    },
    /// Opens again what was closed last. Only for a daemon whose view says it `reopens`: an
    /// older one would hang up.
    ReopenClosed,
    /// Terminates all child/foreground processes running inside every pane of `space_id`
    /// while keeping the project's tabs open.
    KillProjectProcesses {
        space_id: String,
    },
    FocusPane {
        pane_id: String,
    },
    SelectTab {
        index: usize,
    },
    MoveTab {
        from: usize,
        to: usize,
    },
    MoveSession {
        pane_id: String,
        target_pane_id: String,
    },
    SelectTabRelative {
        delta: isize,
    },
    CycleFocusInTab {
        delta: isize,
    },
    FocusSpatial {
        dir: NavDirection,
        main_rect: Rect,
    },
    FocusNextAgent {
        delta: isize,
    },
    FocusNextWaitingAgent,
    ToggleZoom,
    EqualizeSplits,
    SetDividerRatio {
        path: Vec<bool>,
        ratio: f32,
    },
    ResizeFocusedSplit {
        dir: NavDirection,
        step: f32,
    },
    ArchivePane {
        pane_id: String,
    },
    /// Chooses whether an agent stopped at its usage limit goes on when it resets.
    ContinueAfterLimit {
        pane_id: String,
        on: bool,
    },
    ResizePane {
        pane_id: String,
        cols: usize,
        rows: usize,
    },
    WriteBytes {
        pane_id: String,
        bytes: Vec<u8>,
    },
    SendText {
        pane_id: String,
        text: String,
    },
    SubmitText {
        pane_id: String,
        text: String,
    },
    SendNamedKeys {
        pane_id: String,
        keys: Vec<String>,
        /// Recompute relative navigation from the current menu selection.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        menu_choice: Option<(String, u64)>,
    },
    ScrollLines {
        pane_id: String,
        delta: i32,
        #[serde(default)]
        col: usize,
        #[serde(default)]
        row: usize,
        #[serde(default)]
        mods: TermModifiers,
    },
    MouseEvent {
        pane_id: String,
        button: TermMouseButton,
        action: TermMouseAction,
        col: usize,
        row: usize,
        #[serde(default)]
        mods: TermModifiers,
    },
    PasteText {
        pane_id: String,
        text: String,
    },
    FocusChanged {
        pane_id: String,
        focused: bool,
    },
    ScrollToBottom {
        pane_id: String,
    },
    ExtractSelection {
        pane_id: String,
        start: (usize, usize),
        end: (usize, usize),
    },
    /// The text between two `(line, column)` places, as numbered by
    /// `CompactPaneSnapshot::line_at_row`. Only for a daemon that sends `top_line`: an older one
    /// would hang up.
    ExtractLines {
        pane_id: String,
        start: (i64, usize),
        end: (i64, usize),
    },
    SetClientFocus {
        frontmost: bool,
    },
    /// Turns the Remote Control service of a project on or off. `root` is the canonical
    /// project root (`resolve_project_root`), as reported by `RemoteControlView::root`.
    ToggleRemoteControl {
        root: PathBuf,
    },
    /// Ends the connection of one of `WorkspaceView::mirrors`. Its sessions keep running.
    DisconnectMirror {
        id: u64,
    },
    /// Gives the panes the size of this client, as typing in it does. Like the request above,
    /// only for a daemon that lists its mirrors: an older one would drop the connection.
    UseMySize,
    /// Only for a daemon whose view has a `supervision` above 0: an older one would hang up.
    Supervise(crate::supervise::Supervise),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum DaemonMessage {
    State(WorkspaceView),
    Selection {
        text: String,
    },
    Notify(AgentNotificationEvent),
    Dismiss(String),
    ShutdownEmpty,
    /// The user ended this mirror from the desktop. Only sent to one that gave a device name.
    Disconnected,
    /// The answer to a `ClientRequest::Supervise`.
    Report(crate::supervise::Report),
}

const MAX_FRAME_LEN: usize = 32 * 1024 * 1024;

pub fn write_frame<W: Write, T: Serialize>(writer: &mut W, msg: &T) -> io::Result<()> {
    let payload = serde_json::to_vec(msg)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
    if payload.len() > MAX_FRAME_LEN {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("IPC frame too large: {} bytes", payload.len()),
        ));
    }
    let len = payload.len() as u32;
    writer.write_all(&len.to_le_bytes())?;
    writer.write_all(&payload)?;
    writer.flush()
}

pub fn read_frame<R: Read, T: for<'de> Deserialize<'de>>(reader: &mut R) -> io::Result<T> {
    let mut len_buf = [0u8; 4];
    reader.read_exact(&mut len_buf)?;
    let len = u32::from_le_bytes(len_buf) as usize;
    if len == 0 || len > MAX_FRAME_LEN {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("invalid IPC frame length: {len}"),
        ));
    }
    let mut payload = vec![0u8; len];
    reader.read_exact(&mut payload)?;
    serde_json::from_slice(&payload)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))
}

pub fn default_state_dir() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            if !local.is_empty() {
                return PathBuf::from(local).join("RULO").join("state");
            }
        }
        return crate::home_dir()
            .join("AppData")
            .join("Local")
            .join("RULO")
            .join("state");
    }
    #[cfg(target_os = "linux")]
    {
        if let Ok(xdg) = std::env::var("XDG_STATE_HOME") {
            if !xdg.is_empty() {
                return PathBuf::from(xdg).join("rulo");
            }
        }
        return crate::home_dir().join(".local").join("state").join("rulo");
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        crate::home_dir().join(".local").join("state").join("rulo")
    }
}

pub fn default_socket_path() -> PathBuf {
    default_state_dir().join("rulo.sock")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quota_view_parses_payloads_without_window_fields() {
        let q: QuotaView = serde_json::from_str(
            r#"{"used_percent":12.0,"resets_in":"1h","window_label":"5h","rate_limited":false}"#,
        )
        .unwrap();
        assert_eq!(q.used_percent, Some(12.0));
        assert!((q.remaining_percent().unwrap() - 88.0).abs() < 1e-4);
        assert!(q.five_hour.is_none() && q.weekly.is_none() && q.extra.is_empty());
    }

    fn make_session(
        pane_id: &str,
        tab_id: &str,
        project: &str,
        agent: AgentKind,
        status: AgentStatus,
    ) -> SessionView {
        SessionView {
            pane_id: pane_id.to_string(),
            tab_id: tab_id.to_string(),
            title: project.to_string(),
            project: project.to_string(),
            cwd: PathBuf::from(format!("/tmp/{project}")),
            agent,
            status,
            status_detail: String::new(),
            turn_tokens: None,
            elapsed_secs: 1.0,
            archived: false,
            git_branch: None,
            git_added: 0,
            git_deleted: 0,
            rss_bytes: 0,
            cpu_percent: 0.0,
            background_tasks: 0,
            background_detail: String::new(),
            prompt: None,
            continues_after_limit: None,
            health: None,
            work: None,
        }
    }

    fn encode_rle(runs: &[(u32, char)]) -> Vec<u8> {
        #[derive(Serialize)]
        struct Frame {
            cols: usize,
            rows: usize,
            cells: Vec<(u32, char, u32, u32, u8)>,
            cursor_col: usize,
            cursor_row: usize,
            cursor_visible: bool,
            display_offset: usize,
            title: String,
            term_mode: u32,
        }
        let f = Frame {
            cols: 2,
            rows: 2,
            cells: runs.iter().map(|&(n, c)| (n, c, 0, 0, 0)).collect(),
            cursor_col: 0,
            cursor_row: 0,
            cursor_visible: true,
            display_offset: 0,
            title: String::new(),
            term_mode: 0,
        };
        serde_json::to_vec(&f).unwrap()
    }

    #[test]
    fn rle_decode_rejects_run_lengths_beyond_the_snapshot_cap() {
        let bomb = encode_rle(&[(u32::MAX, 'x')]);
        let res = serde_json::from_slice::<CompactPaneSnapshot>(&bomb);
        assert!(res.is_err(), "a 4-billion-cell run must be rejected");
        let split_bomb = encode_rle(&[(u32::MAX, 'x'), (u32::MAX, 'y')]);
        assert!(serde_json::from_slice::<CompactPaneSnapshot>(&split_bomb).is_err());
    }

    #[test]
    fn snapshot_without_cursor_shape_decodes_as_block() {
        // `encode_rle` mimics an older daemon: its frame has no `cursor_shape` field.
        let old = encode_rle(&[(4, 'a')]);
        let snap: CompactPaneSnapshot = serde_json::from_slice(&old).unwrap();
        assert_eq!(snap.cursor_shape, crate::terminal::CursorShapeKind::Block);
    }

    #[test]
    fn cursor_shape_round_trips_through_the_compact_snapshot() {
        let mut snap: CompactPaneSnapshot =
            serde_json::from_slice(&encode_rle(&[(4, 'a')])).unwrap();
        snap.cursor_shape = crate::terminal::CursorShapeKind::Beam;
        let again: CompactPaneSnapshot =
            serde_json::from_slice(&serde_json::to_vec(&snap).unwrap()).unwrap();
        assert_eq!(again.cursor_shape, crate::terminal::CursorShapeKind::Beam);
        assert_eq!(
            again.to_snapshot().cursor_shape,
            crate::terminal::CursorShapeKind::Beam
        );
    }

    #[test]
    fn rle_decode_still_round_trips_valid_snapshots() {
        let ok = encode_rle(&[(3, 'a'), (1, 'b')]);
        let snap: CompactPaneSnapshot = serde_json::from_slice(&ok).unwrap();
        assert_eq!(snap.cells.len(), 4);
        assert!(snap.is_consistent());
        let again: CompactPaneSnapshot =
            serde_json::from_slice(&serde_json::to_vec(&snap).unwrap()).unwrap();
        assert_eq!(again.cells, snap.cells);
    }

    #[test]
    fn inconsistent_snapshots_are_dropped_from_a_view() {
        let good: CompactPaneSnapshot = serde_json::from_slice(&encode_rle(&[(4, 'a')])).unwrap();
        let mut bad = good.clone();
        bad.rows = 3; // 2x3 != 4 cells
        let mut view = WorkspaceView::default();
        view.visible_panes.insert("good".into(), good);
        view.visible_panes.insert("bad".into(), bad);
        assert_eq!(view.drop_inconsistent_panes(), 1);
        assert!(view.visible_panes.contains_key("good"));
        assert!(!view.visible_panes.contains_key("bad"));
    }

    #[test]
    fn groups_projects_filters_tabs_and_groups_active_ai_chats_by_cli() {
        let view = WorkspaceView {
            protocol_version: IPC_PROTOCOL_VERSION,
            sessions: vec![
                make_session("p1", "t1", "RULO", AgentKind::Shell, AgentStatus::Idle),
                make_session("p2", "t2", "RULO", AgentKind::Agy, AgentStatus::Working),
                make_session(
                    "p3",
                    "t3",
                    "websistemas",
                    AgentKind::Claude,
                    AgentStatus::Blocked,
                ),
                make_session("p4", "t4", "websistemas", AgentKind::Agy, AgentStatus::Idle),
            ],
            tabs: vec![
                TabView {
                    id: "t1".into(),
                    space_id: "space-1".into(),
                    root: SplitNode::Leaf("p1".into()),
                    focused_pane: "p1".into(),
                    zoomed: false,
                },
                TabView {
                    id: "t2".into(),
                    space_id: "space-1".into(),
                    root: SplitNode::Leaf("p2".into()),
                    focused_pane: "p2".into(),
                    zoomed: false,
                },
                TabView {
                    id: "t3".into(),
                    space_id: "space-2".into(),
                    root: SplitNode::Leaf("p3".into()),
                    focused_pane: "p3".into(),
                    zoomed: false,
                },
                TabView {
                    id: "t4".into(),
                    space_id: "space-2".into(),
                    root: SplitNode::Leaf("p4".into()),
                    focused_pane: "p4".into(),
                    zoomed: false,
                },
            ],
            active_tab: 0,
            visible_panes: HashMap::new(),
            pane_gens: HashMap::new(),
            quotas: HashMap::new(),
            daemon_rss_bytes: 0,
            daemon_cpu_percent: 0.0,
            remote_controls: Vec::new(),
            mirror_clients: 0,
            mirrors: Vec::new(),
            supervision: 0,
            reopens: false,
            left_behind: 0,
            missing_agents: Vec::new(),
            tasks_seen: 0,
            conflicts: Vec::new(),
        };

        let projects = view.projects();
        assert_eq!(projects.len(), 2);
        assert_eq!(projects[0].id, "space-1");
        assert_eq!(projects[0].name, "RULO");
        assert_eq!(projects[0].tab_indices, vec![0, 1]);
        assert!(projects[0].has_working);
        assert_eq!(projects[1].id, "space-2");
        assert_eq!(projects[1].name, "websistemas");
        assert_eq!(projects[1].tab_indices, vec![2, 3]);
        assert!(projects[1].has_waiting);

        assert_eq!(view.visible_tab_indices(Some("space-1")), vec![0, 1]);
        assert_eq!(view.visible_tab_indices(Some("space-2")), vec![2, 3]);
        assert_eq!(view.visible_tab_indices(None), vec![0, 1, 2, 3]);

        // Sidebar pane order includes the plain Shell (p1) like the project-grouped sidebar.
        assert_eq!(
            view.sidebar_pane_order(SessionFilter::All, "", false),
            vec!["p1", "p2", "p3", "p4"]
        );
        assert_eq!(view.ai_chat_counts(), (3, 1, 1, 0));
    }

    #[test]
    fn keeps_two_spaces_in_same_directory_distinct_with_isolated_tabs() {
        let view = WorkspaceView {
            protocol_version: IPC_PROTOCOL_VERSION,
            sessions: vec![
                make_session("p1", "t1", "RULO", AgentKind::Shell, AgentStatus::Idle),
                make_session("p2", "t2", "RULO", AgentKind::Shell, AgentStatus::Idle),
                make_session("p3", "t3", "RULO", AgentKind::Shell, AgentStatus::Idle),
            ],
            tabs: vec![
                TabView {
                    id: "t1".into(),
                    space_id: "space-1".into(),
                    root: SplitNode::Leaf("p1".into()),
                    focused_pane: "p1".into(),
                    zoomed: false,
                },
                TabView {
                    id: "t2".into(),
                    space_id: "space-1".into(),
                    root: SplitNode::Leaf("p2".into()),
                    focused_pane: "p2".into(),
                    zoomed: false,
                },
                TabView {
                    id: "t3".into(),
                    space_id: "space-2".into(),
                    root: SplitNode::Leaf("p3".into()),
                    focused_pane: "p3".into(),
                    zoomed: false,
                },
            ],
            active_tab: 2,
            visible_panes: HashMap::new(),
            pane_gens: HashMap::new(),
            quotas: HashMap::new(),
            daemon_rss_bytes: 0,
            daemon_cpu_percent: 0.0,
            remote_controls: Vec::new(),
            mirror_clients: 0,
            mirrors: Vec::new(),
            supervision: 0,
            reopens: false,
            left_behind: 0,
            missing_agents: Vec::new(),
            tasks_seen: 0,
            conflicts: Vec::new(),
        };

        let spaces = view.projects();
        assert_eq!(spaces.len(), 2);
        assert_eq!(spaces[0].id, "space-1");
        assert_eq!(spaces[0].tab_indices, vec![0, 1]);
        assert_eq!(spaces[1].id, "space-2");
        assert_eq!(spaces[1].tab_indices, vec![2]);
        assert_eq!(view.active_space_id(), Some("space-2"));
        assert_eq!(view.visible_tab_indices(view.active_space_id()), vec![2]);
    }

    #[test]
    fn displayed_titles_drop_agent_status_glyphs_from_older_daemons() {
        let mut view = grouping_view();
        let s = view
            .sessions
            .iter_mut()
            .find(|s| s.pane_id == "p2")
            .unwrap();
        s.title = "✳ Proyecto completo".into();
        assert_eq!(
            view.session("p2").unwrap().display_title(),
            "Proyecto completo"
        );
        let tab = view
            .tabs
            .iter()
            .find(|t| t.focused_pane == "p2")
            .unwrap()
            .clone();
        assert_eq!(view.tab_display_info(&tab).1, "Proyecto completo");
        // Plain titles are unchanged.
        assert_eq!(view.session("p3").unwrap().display_title(), "Fix login");
    }

    fn grouping_view() -> WorkspaceView {
        let mut sessions = vec![
            make_session("p1", "t1", "RULO", AgentKind::Shell, AgentStatus::Idle),
            make_session("p2", "t2", "RULO", AgentKind::Claude, AgentStatus::Working),
            make_session(
                "p3",
                "t3",
                "websistemas",
                AgentKind::Codex,
                AgentStatus::Blocked,
            ),
            make_session(
                "p4",
                "t3",
                "websistemas",
                AgentKind::Shell,
                AgentStatus::Idle,
            ),
            // Orphan (no tab): grouped by its own project name, after the spaces.
            make_session("p5", "gone", "scratch", AgentKind::Shell, AgentStatus::Idle),
        ];
        sessions[2].title = "Fix login".into();
        let tab = |id: &str, space: &str, pane: &str| TabView {
            id: id.into(),
            space_id: space.into(),
            root: SplitNode::Leaf(pane.into()),
            focused_pane: pane.into(),
            zoomed: false,
        };
        WorkspaceView {
            protocol_version: IPC_PROTOCOL_VERSION,
            sessions,
            tabs: vec![
                tab("t1", "space-1", "p1"),
                tab("t2", "space-1", "p2"),
                tab("t3", "space-2", "p3"),
            ],
            ..WorkspaceView::default()
        }
    }

    fn group_ids(g: &[ProjectChatGroup]) -> Vec<(String, Option<String>, Vec<String>)> {
        g.iter()
            .map(|g| (g.project.clone(), g.space_id.clone(), g.pane_ids.clone()))
            .collect()
    }

    #[test]
    fn grouped_by_project_includes_shells_in_stable_project_order() {
        let g = grouping_view().grouped_by_project(SessionFilter::All, "", false);
        assert_eq!(
            group_ids(&g),
            vec![
                (
                    "RULO".to_string(),
                    Some("space-1".to_string()),
                    vec!["p1".to_string(), "p2".to_string()]
                ),
                (
                    "websistemas".to_string(),
                    Some("space-2".to_string()),
                    vec!["p3".to_string(), "p4".to_string()]
                ),
                ("scratch".to_string(), None, vec!["p5".to_string()]),
            ]
        );
    }

    #[test]
    fn grouped_by_project_applies_status_filters_and_drops_empty_groups() {
        let v = grouping_view();
        let waiting = v.grouped_by_project(SessionFilter::Waiting, "", false);
        assert_eq!(
            group_ids(&waiting),
            vec![(
                "websistemas".to_string(),
                Some("space-2".to_string()),
                vec!["p3".to_string()]
            )]
        );
        let working = v.grouped_by_project(SessionFilter::Working, "", false);
        assert_eq!(working.len(), 1);
        assert_eq!(working[0].pane_ids, vec!["p2"]);
    }

    #[test]
    fn grouped_by_project_search_matches_title_project_and_agent() {
        let v = grouping_view();
        let by_title = v.grouped_by_project(SessionFilter::All, "  FIX login ", false);
        assert_eq!(by_title.len(), 1);
        assert_eq!(by_title[0].pane_ids, vec!["p3"]);
        let by_project = v.grouped_by_project(SessionFilter::All, "scratch", false);
        assert_eq!(by_project[0].pane_ids, vec!["p5"]);
        let by_agent = v.grouped_by_project(SessionFilter::All, "claude", false);
        assert_eq!(by_agent[0].pane_ids, vec!["p2"]);
        assert!(
            v.grouped_by_project(SessionFilter::All, "nope", false)
                .is_empty()
        );
    }

    #[test]
    fn grouped_by_project_archived_view_ignores_status_filter() {
        let mut v = grouping_view();
        v.sessions[1].archived = true;
        let arch = v.grouped_by_project(SessionFilter::Waiting, "", true);
        assert_eq!(arch.len(), 1);
        assert_eq!(arch[0].pane_ids, vec!["p2"]);
        let active = v.grouped_by_project(SessionFilter::All, "", false);
        assert!(
            active
                .iter()
                .all(|g| !g.pane_ids.contains(&"p2".to_string()))
        );
    }

    #[test]
    fn counts_include_shell_sessions_and_use_status_helpers() {
        let v = grouping_view();
        assert_eq!(v.counts(), (5, 1, 1, 0));
        // existing behaviour: AI-only counts still exclude shells
        assert_eq!(v.ai_chat_counts(), (2, 1, 1, 0));
    }

    #[test]
    fn sidebar_pane_order_includes_shells_in_project_group_order() {
        let v = grouping_view();
        let flat: Vec<String> = v
            .grouped_by_project(SessionFilter::All, "", false)
            .into_iter()
            .flat_map(|g| g.pane_ids)
            .collect();
        let order = v.sidebar_pane_order(SessionFilter::All, "", false);
        assert_eq!(order, flat);
        assert_eq!(order.len(), 5, "shells are included, not only AI chats");
    }

    #[test]
    fn projects_order_is_unchanged_by_grouping() {
        let v = grouping_view();
        let names: Vec<_> = v.projects().into_iter().map(|p| p.name).collect();
        assert_eq!(names, vec!["RULO", "websistemas"]);
    }

    #[test]
    fn remote_control_request_and_view_cross_the_wire() {
        assert_eq!(IPC_PROTOCOL_VERSION, 7);
        let req = ClientRequest::ToggleRemoteControl {
            root: PathBuf::from("/work/my project"),
        };
        let mut buf = Vec::new();
        write_frame(&mut buf, &req).unwrap();
        let back: ClientRequest = read_frame(&mut buf.as_slice()).unwrap();
        assert!(matches!(
            back,
            ClientRequest::ToggleRemoteControl { root } if root == std::path::Path::new("/work/my project")
        ));

        let view = RemoteControlView {
            root: PathBuf::from("/work/p"),
            name: "p".into(),
            state: RemoteControlState::Error("boom".into()),
            capacity: Some((1, 32)),
            url: Some("https://claude.ai/code?environment=e".into()),
            console_tail: vec!["line".into()],
        };
        let json = serde_json::to_string(&view).unwrap();
        assert_eq!(
            serde_json::from_str::<RemoteControlView>(&json).unwrap(),
            view
        );
    }

    #[test]
    fn a_state_frame_without_remote_controls_still_deserializes() {
        let mut value = serde_json::to_value(WorkspaceView::default()).unwrap();
        value.as_object_mut().unwrap().remove("remote_controls");
        let view: WorkspaceView = serde_json::from_value(value).unwrap();
        assert!(view.remote_controls.is_empty());
    }

    #[test]
    fn semantic_colors_resolve_per_theme_and_distinguish_truecolor() {
        use alacritty_terminal::vte::ansi::{Color, NamedColor, Rgb};

        let midnight = crate::themes::theme_by_name("midnight");
        let daylight = crate::themes::theme_by_name("daylight");
        let stock = Theme::default();

        let def_bg = pack_terminal_color(Color::Named(NamedColor::Background));
        let def_fg = pack_terminal_color(Color::Named(NamedColor::Foreground));
        let ansi_red = pack_terminal_color(Color::Named(NamedColor::Red));
        let explicit_dark_bg = pack_terminal_color(Color::Spec(Rgb {
            r: 0x0B,
            g: 0x0B,
            b: 0x0E,
        }));

        assert_eq!(def_bg, CELL_COLOR_DEFAULT_BG);
        assert_eq!(def_fg, CELL_COLOR_DEFAULT_FG);
        assert!(is_default_cell_bg(
            def_bg,
            true,
            pack_rgba(midnight.terminal_bg)
        ));
        assert!(is_default_cell_bg(
            def_bg,
            true,
            pack_rgba(daylight.terminal_bg)
        ));
        // Explicit TrueColor #0B0B0E is NOT the default background even on rulo-dark.
        assert!(!is_default_cell_bg(
            explicit_dark_bg,
            true,
            pack_rgba(stock.terminal_bg)
        ));
        // Inverted default fg used as bg is NOT the default background.
        assert!(!is_default_cell_bg(
            def_fg,
            true,
            pack_rgba(midnight.terminal_bg)
        ));

        assert_eq!(
            resolve_cell_color(def_bg, true, &midnight),
            midnight.terminal_bg
        );
        assert_eq!(
            resolve_cell_color(def_fg, true, &midnight),
            midnight.terminal_fg
        );
        assert_eq!(
            resolve_cell_color(ansi_red, true, &midnight),
            midnight.ansi[1]
        );
        assert_eq!(
            resolve_cell_color(def_fg, true, &daylight),
            daylight.terminal_fg
        );
        assert_eq!(
            resolve_cell_color(ansi_red, true, &daylight),
            daylight.ansi[1]
        );

        // Dimmed semantic fg blends toward the theme background on both dark and light themes.
        let dim_fg = dim_packed_color(def_fg);
        let light_dim = resolve_cell_color(dim_fg, true, &daylight);
        assert!(
            light_dim.r > daylight.terminal_fg.r && light_dim.r < daylight.terminal_bg.r,
            "dim text on light theme should soften toward white, got {light_dim:?}"
        );
    }

    #[test]
    fn legacy_snapshots_remap_stock_default_colors_onto_active_theme() {
        let midnight = crate::themes::theme_by_name("midnight");
        let daylight = crate::themes::theme_by_name("daylight");
        let stock = Theme::default();

        let stock_bg = pack_rgba(stock.terminal_bg);
        let stock_fg = pack_rgba(stock.terminal_fg);
        let stock_red = pack_rgba(stock.ansi[1]);

        // An older daemon bakes Theme::default().terminal_bg (#0B0B0E) into blank cells.
        assert!(is_default_cell_bg(
            stock_bg,
            false,
            pack_rgba(midnight.terminal_bg)
        ));
        assert!(is_default_cell_bg(
            stock_bg,
            false,
            pack_rgba(daylight.terminal_bg)
        ));
        assert_eq!(
            resolve_cell_color(stock_fg, false, &daylight),
            daylight.terminal_fg
        );
        assert_eq!(
            resolve_cell_color(stock_red, false, &midnight),
            midnight.ansi[1]
        );
    }

    #[test]
    fn semantic_color_wire_fields_remain_backward_compatible_with_v7() {
        // Legacy Attach payload without `semantic_colors` decodes cleanly as false.
        let old_attach = serde_json::json!({
            "Attach": {
                "initial_cwd": "/tmp",
                "protocol_version": IPC_PROTOCOL_VERSION,
                "remote": false,
                "resume": false
            }
        });
        let parsed: ClientRequest = serde_json::from_value(old_attach).unwrap();
        assert!(matches!(
            parsed,
            ClientRequest::Attach {
                semantic_colors: false,
                ..
            }
        ));

        // Semantic snapshot resolves down to concrete RGBA for legacy clients.
        let snap = CompactPaneSnapshot {
            cols: 2,
            rows: 1,
            cells: vec![
                CompactCell('A', CELL_COLOR_DEFAULT_FG, CELL_COLOR_DEFAULT_BG, 0),
                CompactCell(' ', CELL_COLOR_DEFAULT_FG, CELL_COLOR_DEFAULT_BG, 0),
            ],
            cursor_col: 1,
            cursor_row: 0,
            cursor_visible: true,
            cursor_shape: Default::default(),
            display_offset: 0,
            title: String::new(),
            term_mode: 0,
            semantic_colors: true,
            hyperlinks: Vec::new(),
            blocks: Vec::new(),
            spare_rows: Vec::new(),
            filled_rows: 0,
            top_line: None,
            spare_skip: 0,
        };
        let legacy = snap.resolve_legacy(&Theme::default());
        assert!(!legacy.semantic_colors);
        assert_eq!(legacy.cells[0].1, pack_rgba(Theme::default().terminal_fg));
        assert_eq!(legacy.cells[0].2, pack_rgba(Theme::default().terminal_bg));

        // Legacy CompactPaneSnapshot JSON omitting `semantic_colors` and `hyperlinks` decodes cleanly.
        let mut val = serde_json::to_value(&legacy).unwrap();
        val.as_object_mut().unwrap().remove("semantic_colors");
        assert!(val.get("hyperlinks").is_none());
        let back: CompactPaneSnapshot = serde_json::from_value(val).unwrap();
        assert!(!back.semantic_colors);
        assert!(back.hyperlinks.is_empty());
    }

    #[test]
    fn hyperlink_spans_round_trip_and_validate_bounds() {
        let valid = CompactPaneSnapshot {
            cols: 20,
            rows: 3,
            cells: vec![CompactCell('x', 0, 0, CELL_FLAG_WRAPLINE); 60],
            cursor_col: 0,
            cursor_row: 0,
            cursor_visible: false,
            cursor_shape: Default::default(),
            display_offset: 0,
            title: String::new(),
            term_mode: 0,
            semantic_colors: true,
            hyperlinks: vec![CompactHyperlinkSpan {
                row: 1,
                col_start: 2,
                col_end: 10,
                uri: "file:///tmp/demo.rs#L42".to_string(),
                id: Some("hl-1".to_string()),
            }],
            blocks: Vec::new(),
            spare_rows: Vec::new(),
            filled_rows: 0,
            top_line: None,
            spare_skip: 0,
        };
        assert!(valid.is_consistent());
        let json = serde_json::to_string(&valid).unwrap();
        let decoded: CompactPaneSnapshot = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded.hyperlinks, valid.hyperlinks);
        assert!(unpack_flags(decoded.cells[0].3).wrapline);

        let mut bad_col = valid.clone();
        bad_col.hyperlinks[0].col_end = 20;
        assert!(!bad_col.is_consistent());

        let mut bad_uri = valid;
        bad_uri.hyperlinks[0].uri = "a".repeat(MAX_HYPERLINK_URI_BYTES + 1);
        assert!(!bad_uri.is_consistent());
    }

    #[test]
    fn spare_rows_fill_the_empty_ones_and_go_back() {
        let row = |ch| vec![CompactCell(ch, CELL_COLOR_DEFAULT_FG, CELL_COLOR_DEFAULT_BG, 0); 2];
        let sent = CompactPaneSnapshot {
            cols: 2,
            rows: 4,
            cells: [row('c'), row('>'), row(' '), row(' ')].concat(),
            cursor_col: 1,
            cursor_row: 1,
            cursor_visible: true,
            cursor_shape: Default::default(),
            display_offset: 0,
            title: String::new(),
            term_mode: 0,
            semantic_colors: true,
            hyperlinks: vec![CompactHyperlinkSpan {
                row: 0,
                col_start: 0,
                col_end: 1,
                uri: "https://example.com".into(),
                id: None,
            }],
            blocks: Vec::new(),
            spare_rows: [row('a'), row('b')].concat(),
            filled_rows: 0,
            top_line: None,
            spare_skip: 0,
        };
        let wire = serde_json::to_string(&sent).unwrap();
        let mut snap: CompactPaneSnapshot = serde_json::from_str(&wire).unwrap();
        assert!(snap.is_consistent());

        assert!(snap.fill_empty_rows(true));
        assert!(!snap.fill_empty_rows(true), "only once");
        assert!(snap.is_consistent());
        assert_eq!(
            snap.cells,
            [row('a'), row('b'), row('c'), row('>')].concat()
        );
        assert_eq!((snap.cursor_row, snap.hyperlinks[0].row), (3, 2));
        assert_eq!(snap.filled_rows, 2);

        assert!(snap.fill_empty_rows(false));
        assert_eq!(serde_json::to_string(&snap).unwrap(), wire);

        let mut odd = sent;
        odd.spare_rows.pop();
        assert!(!odd.is_consistent());
        odd.spare_rows.clear();
        assert!(!odd.fill_empty_rows(true));
        assert!(!serde_json::to_string(&odd).unwrap().contains("spare_rows"));
    }
}
