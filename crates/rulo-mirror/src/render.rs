//! Draws the active tab (single pane or split panes), interactive overlays (session picker,
//! quick launcher, close confirm, help), and a tappable one-line status bar with ANSI escapes.
//!
//! Only rows that changed since the previous frame are written, and every frame is wrapped in
//! synchronized output (`\x1b[?2026h`..`l`), keeping redraws fast and flicker-free over mobile SSH.

use crate::layout::ScreenLayout;
use crate::overlay::{
    ActiveOverlay, LauncherItem, OverlayHit, OverlayHitAction, PickerRow, SessionPicker,
};
use alacritty_terminal::term::TermMode;
use rulo_agents::{AgentKind, AgentStatus};
use rulo_core::ipc::{
    CompactPaneSnapshot, SemanticCellColor, WorkspaceView, decode_semantic_color, pack_rgba,
    resolve_cell_color, unpack_flags,
};
use rulo_core::terminal::CursorShapeKind;
use rulo_core::theme::Theme;
use std::fmt::Write as _;
use std::sync::OnceLock;
use unicode_width::UnicodeWidthChar;

/// Alternate screen, hidden cursor, no autowrap (writing the last cell must never scroll),
/// and SGR mouse reporting so touch taps and wheel scrolling arrive cleanly.
pub const ENTER_SEQUENCE: &str = "\x1b[?1049h\x1b[?25l\x1b[?7l\x1b[?1000h\x1b[?1006h\x1b[2J";
/// Undoes everything `ENTER_SEQUENCE` and the mirrored pane modes turned on.
pub const LEAVE_SEQUENCE: &str =
    "\x1b[?2004l\x1b[?1l\x1b[?1006l\x1b[?1000l\x1b[?7h\x1b[0 q\x1b[0m\x1b[?25h\x1b[?1049l";

/// The grid size available for panes: the whole screen minus the bottom status row.
pub fn pane_size(cols: usize, rows: usize) -> (usize, usize) {
    (cols.max(1), rows.saturating_sub(1).max(1))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusBarAction {
    OpenPicker,
    PrevTab,
    NextTab,
    NextWaitingAgent,
    OpenLauncher,
    ToggleSplits,
    ScrollToBottom,
    ToggleHelp,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusBarHit {
    pub col_start: usize,
    pub col_end: usize,
    pub action: StatusBarAction,
}

impl StatusBarHit {
    pub fn contains(&self, col: usize) -> bool {
        col >= self.col_start && col < self.col_end
    }
}

/// Hit-test geometry emitted alongside each rendered frame.
#[derive(Debug, Clone, Default)]
pub struct FrameLayout {
    pub status_hits: Vec<StatusBarHit>,
    pub overlay_hits: Vec<OverlayHit>,
    pub overlay_card: Option<(usize, usize, usize, usize)>,
}

#[derive(Debug, Default)]
pub struct Renderer {
    prev_rows: Vec<String>,
    size: (usize, usize),
    app_cursor: bool,
    bracketed_paste: bool,
    cursor_shape: Option<CursorShapeKind>,
    cursor_visible: bool,
    cursor_pos: Option<(usize, usize)>,
}

impl Renderer {
    /// Returns the ANSI bytes that bring the screen up to date plus interactive hit regions.
    /// Returns an empty string when nothing visually changed, avoiding redundant SSH packets.
    pub fn render(
        &mut self,
        view: Option<&WorkspaceView>,
        layout: &ScreenLayout,
        cols: usize,
        rows: usize,
        prefix_pending: bool,
        active_overlay: &mut Option<ActiveOverlay>,
    ) -> (String, FrameLayout) {
        let mut body = String::new();
        if (cols, rows) != self.size {
            self.size = (cols, rows);
            self.prev_rows.clear();
            self.cursor_pos = None;
            body.push_str("\x1b[2J");
        }
        let (_, pane_rows) = pane_size(cols, rows);
        let focused_layout = layout.focused_pane();
        let focused_snap =
            focused_layout.and_then(|p| view.and_then(|v| v.visible_panes.get(&p.pane_id)));

        let mut lines = Vec::with_capacity(pane_rows + 1);
        for r in 0..pane_rows {
            lines.push(render_pane_row(view, layout, r, cols));
        }

        let mut frame_layout = FrameLayout::default();
        if let Some(overlay) = active_overlay.as_mut() {
            draw_overlay_into_lines(
                &mut lines,
                view,
                cols,
                pane_rows,
                overlay,
                &mut frame_layout,
            );
        }

        let scrolled_up = focused_snap.is_some_and(|s| s.display_offset > 0);
        let (status_line, status_hits) = status_row(
            view,
            layout,
            cols,
            prefix_pending,
            scrolled_up,
            active_overlay.is_some(),
        );
        frame_layout.status_hits = status_hits;
        lines.push(status_line);

        let mut hid_cursor = false;
        for (i, line) in lines.iter().enumerate() {
            if self.prev_rows.get(i) == Some(line) {
                continue;
            }
            if !hid_cursor {
                body.push_str("\x1b[?25l");
                hid_cursor = true;
            }
            let _ = write!(body, "\x1b[{};1H", i + 1);
            body.push_str(line);
        }
        self.prev_rows = lines;

        let mode = focused_snap
            .map(|s| TermMode::from_bits_truncate(s.term_mode))
            .unwrap_or_else(TermMode::empty);
        let app_cursor = active_overlay.is_none() && mode.contains(TermMode::APP_CURSOR);
        if app_cursor != self.app_cursor {
            self.app_cursor = app_cursor;
            body.push_str(if app_cursor { "\x1b[?1h" } else { "\x1b[?1l" });
        }
        let bracketed = active_overlay.is_none() && mode.contains(TermMode::BRACKETED_PASTE);
        if bracketed != self.bracketed_paste {
            self.bracketed_paste = bracketed;
            body.push_str(if bracketed {
                "\x1b[?2004h"
            } else {
                "\x1b[?2004l"
            });
        }

        let next_cursor = if active_overlay.is_some() {
            None
        } else if let (Some(pane), Some(s)) = (focused_layout, focused_snap)
            && s.cursor_visible
            && s.display_offset == 0
            && s.cursor_row < pane.rect.h
            && s.cursor_col < pane.rect.w
        {
            Some((
                pane.rect.y + s.cursor_row + 1,
                pane.rect.x + s.cursor_col + 1,
                s.cursor_shape,
            ))
        } else {
            None
        };

        match next_cursor {
            Some((row1, col1, shape)) => {
                if self.cursor_shape != Some(shape) {
                    self.cursor_shape = Some(shape);
                    let code = match shape {
                        CursorShapeKind::Block | CursorShapeKind::HollowBlock => 2,
                        CursorShapeKind::Underline => 4,
                        CursorShapeKind::Beam => 6,
                    };
                    let _ = write!(body, "\x1b[{code} q");
                }
                if hid_cursor || !self.cursor_visible || self.cursor_pos != Some((row1, col1)) {
                    let _ = write!(body, "\x1b[{row1};{col1}H\x1b[?25h");
                }
                self.cursor_visible = true;
                self.cursor_pos = Some((row1, col1));
            }
            None => {
                if self.cursor_visible && !hid_cursor {
                    body.push_str("\x1b[?25l");
                }
                self.cursor_visible = false;
                self.cursor_pos = None;
            }
        }

        if body.is_empty() {
            return (String::new(), frame_layout);
        }
        let mut out = String::with_capacity(body.len() + 16);
        out.push_str("\x1b[?2026h");
        out.push_str(&body);
        out.push_str("\x1b[?2026l");
        (out, frame_layout)
    }
}

fn render_pane_row(
    view: Option<&WorkspaceView>,
    layout: &ScreenLayout,
    r: usize,
    cols: usize,
) -> String {
    if layout.panes.is_empty() {
        return if view.is_none() && r == 0 {
            plain_row(" Connecting to RULO...", cols)
        } else {
            plain_row("", cols)
        };
    }

    if !layout.is_split_active {
        let pane = &layout.panes[0];
        return match view.and_then(|v| v.visible_panes.get(&pane.pane_id)) {
            Some(snap) => pane_row_slice(snap, r, cols),
            None => plain_row("", cols),
        };
    }

    // Multi-pane row: walk left to right across panes and 1-cell Unicode split dividers.
    let mut line = String::new();
    let mut c = 0usize;
    while c < cols {
        if let Some((glyph, touches_focused)) = layout.divider_at(c, r) {
            if touches_focused {
                line.push_str("\x1b[0;38;2;96;165;250;48;2;14;16;22m");
            } else {
                line.push_str("\x1b[0;38;2;64;70;86;48;2;14;16;22m");
            }
            line.push(glyph);
            c += 1;
            continue;
        }
        if let Some(pane) = layout.pane_at(c, r) {
            let local_r = r - pane.rect.y;
            let span = (pane.rect.x + pane.rect.w - c).min(cols - c);
            if let Some(snap) = view.and_then(|v| v.visible_panes.get(&pane.pane_id)) {
                append_pane_cells(&mut line, snap, local_r, c - pane.rect.x, span);
            } else {
                line.push_str("\x1b[0m");
                line.extend(std::iter::repeat_n(' ', span));
            }
            c += span;
        } else {
            line.push_str("\x1b[0m ");
            c += 1;
        }
    }
    line.push_str("\x1b[0m");
    line
}

/// One full-width screen row of a single pane, clipped to `cols` columns.
fn pane_row_slice(s: &CompactPaneSnapshot, r: usize, cols: usize) -> String {
    let mut line = String::new();
    let written = append_pane_cells_inner(&mut line, s, r, 0, cols);
    line.push_str("\x1b[0m");
    if written < cols {
        line.push_str("\x1b[K");
    }
    line
}

fn append_pane_cells(
    line: &mut String,
    s: &CompactPaneSnapshot,
    r: usize,
    start_col: usize,
    max_width: usize,
) {
    let written = append_pane_cells_inner(line, s, r, start_col, max_width);
    if written < max_width {
        line.push_str("\x1b[0m");
        line.extend(std::iter::repeat_n(' ', max_width - written));
    }
}

fn append_pane_cells_inner(
    line: &mut String,
    s: &CompactPaneSnapshot,
    r: usize,
    start_col: usize,
    max_width: usize,
) -> usize {
    let mut width = 0;
    let mut style: Option<(u32, u32, u8)> = None;
    if r < s.rows && start_col < s.cols {
        let row_start = r * s.cols;
        let row_end = (r + 1) * s.cols;
        for cell in &s.cells[row_start + start_col..row_end] {
            if width >= max_width {
                break;
            }
            let flags = unpack_flags(cell.3);
            if flags.wide_spacer {
                continue;
            }
            let cell_width = if flags.wide { 2 } else { 1 };
            let (ch, cell_width) = if width + cell_width > max_width {
                (' ', 1)
            } else {
                (printable(cell.0, cell_width), cell_width)
            };
            let attrs = cell.3 & 0b1111;
            if style != Some((cell.1, cell.2, attrs)) {
                push_sgr_delta(line, style, cell.1, cell.2, attrs);
                style = Some((cell.1, cell.2, attrs));
            }
            line.push(ch);
            if ch == ' ' {
                line.extend(std::iter::repeat_n(' ', cell_width - 1));
            }
            width += cell_width;
        }
    }
    width
}

/// Characters the outer terminal could misplace (controls, or a width the pane did not
/// lay out) are drawn as blanks so every later cell stays in its column.
fn printable(ch: char, cell_width: usize) -> char {
    match ch.width() {
        Some(w) if w == cell_width => ch,
        _ => ' ',
    }
}

/// Emits minimal SGR deltas from `prev` to `(fg, bg, attrs)` so unchanged truecolor channels
/// are not resent on every token transition (cuts SSH/Mosh bytes ~40–60% on colored output).
fn push_sgr_delta(line: &mut String, prev: Option<(u32, u32, u8)>, fg: u32, bg: u32, attrs: u8) {
    let Some((p_fg, p_bg, p_attrs)) = prev else {
        push_sgr_full(line, fg, bg, attrs);
        return;
    };
    let next_f = unpack_flags(attrs);
    let prev_f = unpack_flags(p_attrs);

    line.push_str("\x1b[");
    let mut first = true;
    let mut sep = |buf: &mut String| {
        if !first {
            buf.push(';');
        }
        first = false;
    };

    if (prev_f.bold && !next_f.bold) || (prev_f.dim && !next_f.dim) {
        sep(line);
        line.push_str("22");
        if next_f.bold {
            sep(line);
            line.push('1');
        }
        if next_f.dim {
            sep(line);
            line.push('2');
        }
    } else {
        if !prev_f.bold && next_f.bold {
            sep(line);
            line.push('1');
        }
        if !prev_f.dim && next_f.dim {
            sep(line);
            line.push('2');
        }
    }
    if prev_f.italic != next_f.italic {
        sep(line);
        line.push_str(if next_f.italic { "3" } else { "23" });
    }
    if prev_f.underline != next_f.underline {
        sep(line);
        line.push_str(if next_f.underline { "4" } else { "24" });
    }
    if fg != p_fg {
        sep(line);
        push_color_code(line, fg, true);
    }
    if bg != p_bg {
        sep(line);
        push_color_code(line, bg, false);
    }
    line.push('m');
}

fn push_sgr_full(line: &mut String, fg: u32, bg: u32, attrs: u8) {
    line.push_str("\x1b[0");
    let flags = unpack_flags(attrs);
    if flags.bold {
        line.push_str(";1");
    }
    if flags.dim {
        line.push_str(";2");
    }
    if flags.italic {
        line.push_str(";3");
    }
    if flags.underline {
        line.push_str(";4");
    }
    line.push(';');
    push_color_code(line, fg, true);
    line.push(';');
    push_color_code(line, bg, false);
    line.push('m');
}

fn push_color_code(line: &mut String, packed: u32, is_fg: bool) {
    let (truecolor, default) = if is_fg { ("38", "39") } else { ("48", "49") };
    if let Some((kind, _dim)) = decode_semantic_color(packed) {
        match (kind, is_fg) {
            (SemanticCellColor::DefaultFg, true) | (SemanticCellColor::DefaultBg, false) => {
                line.push_str(default);
                return;
            }
            (SemanticCellColor::Ansi(idx), true) => {
                let code = if idx < 8 { 30 + idx } else { 90 + (idx - 8) };
                let _ = write!(line, "{code}");
                return;
            }
            (SemanticCellColor::Ansi(idx), false) => {
                let code = if idx < 8 { 40 + idx } else { 100 + (idx - 8) };
                let _ = write!(line, "{code}");
                return;
            }
            // Inverted default bg-as-fg, default fg-as-bg, or cursor color: resolve against the
            // stock theme so reverse-video highlights stay legible on the host terminal.
            _ => {
                static STOCK: OnceLock<Theme> = OnceLock::new();
                let theme = STOCK.get_or_init(Theme::default);
                let resolved = pack_rgba(resolve_cell_color(packed, true, theme));
                let _ = write!(
                    line,
                    "{truecolor};2;{};{};{}",
                    (resolved >> 24) & 0xFF,
                    (resolved >> 16) & 0xFF,
                    (resolved >> 8) & 0xFF
                );
                return;
            }
        }
    }
    if packed & 0xFF == 0 {
        line.push_str(default);
    } else {
        let _ = write!(
            line,
            "{truecolor};2;{};{};{}",
            (packed >> 24) & 0xFF,
            (packed >> 16) & 0xFF,
            (packed >> 8) & 0xFF
        );
    }
}

fn plain_row(text: &str, cols: usize) -> String {
    let mut line = String::from("\x1b[0m");
    let (fitted, width) = fit(text, cols);
    line.push_str(&fitted);
    if width < cols {
        line.push_str("\x1b[K");
    }
    line
}

// --- Interactive Status Bar ---------------------------------------------------------------------

const BAR_BG: &str = "\x1b[0;48;2;20;22;30;38;2;214;218;230m";
const BTN_BG: &str = "\x1b[0;48;2;34;38;52;38;2;226;230;242m";
const ACCENT_BG: &str = "\x1b[0;1;48;2;45;82;140;38;2;240;246;255m";
const WARN_BG: &str = "\x1b[0;1;48;2;168;104;24;38;2;255;250;240m";

struct BarSegment {
    text: String,
    style: &'static str,
    action: Option<StatusBarAction>,
}

/// Interactive status bar: tappable session switcher on the left, tappable nav/action buttons on
/// the right, scaling gracefully down to 36-column portrait phone terminals.
fn status_row(
    view: Option<&WorkspaceView>,
    layout: &ScreenLayout,
    cols: usize,
    prefix_pending: bool,
    scrolled_up: bool,
    overlay_open: bool,
) -> (String, Vec<StatusBarHit>) {
    if cols == 0 {
        return (String::new(), Vec::new());
    }

    let mut right_segs: Vec<BarSegment> = Vec::new();
    if prefix_pending {
        let hint = if cols >= 64 {
            " ^B: s list · + new · n/p · z split · x close · d detach "
        } else if cols >= 38 {
            " ^B: s + n/p w z x d "
        } else {
            " ^B "
        };
        right_segs.push(BarSegment {
            text: hint.to_string(),
            style: WARN_BG,
            action: None,
        });
    } else {
        let waiting = view.map(|v| v.counts().1).unwrap_or(0);
        let tab_count = view.map(|v| v.tabs.len()).unwrap_or(0);

        if scrolled_up {
            right_segs.push(BarSegment {
                text: if cols >= 56 { " ↓ End " } else { " ↓ " }.into(),
                style: ACCENT_BG,
                action: Some(StatusBarAction::ScrollToBottom),
            });
        }
        if waiting > 0 {
            right_segs.push(BarSegment {
                text: if cols >= 70 {
                    format!(" !{waiting} wait ")
                } else {
                    format!(" !{waiting} ")
                },
                style: WARN_BG,
                action: Some(StatusBarAction::NextWaitingAgent),
            });
        }
        if tab_count > 1 {
            right_segs.push(BarSegment {
                text: " ◀ ".into(),
                style: BTN_BG,
                action: Some(StatusBarAction::PrevTab),
            });
            right_segs.push(BarSegment {
                text: " ▶ ".into(),
                style: BTN_BG,
                action: Some(StatusBarAction::NextTab),
            });
        }
        right_segs.push(BarSegment {
            text: " + ".into(),
            style: BTN_BG,
            action: Some(StatusBarAction::OpenLauncher),
        });
        if layout.has_splits {
            right_segs.push(BarSegment {
                text: if layout.is_split_active {
                    " ▢ "
                } else {
                    " ⊞ "
                }
                .into(),
                style: if layout.is_split_active {
                    ACCENT_BG
                } else {
                    BTN_BG
                },
                action: Some(StatusBarAction::ToggleSplits),
            });
        }
        right_segs.push(BarSegment {
            text: " ? ".into(),
            style: if overlay_open { ACCENT_BG } else { BTN_BG },
            action: Some(StatusBarAction::ToggleHelp),
        });
    }

    // Reserve at least 12 cols for the left session pill, dropping optional right buttons if tiny.
    let min_left = cols.min(12);
    let mut right_w: usize = right_segs
        .iter()
        .map(|s| text_width(&s.text) + 1)
        .sum::<usize>()
        .saturating_sub(1);
    while right_segs.len() > 1 && right_w + min_left + 1 > cols {
        right_segs.remove(0);
        right_w = right_segs
            .iter()
            .map(|s| text_width(&s.text) + 1)
            .sum::<usize>()
            .saturating_sub(1);
    }

    let left_budget = cols.saturating_sub(right_w + usize::from(!right_segs.is_empty()));
    let left_text = match view {
        Some(v) => {
            let tab_pos = format!("{}/{}", v.active_tab + 1, v.tabs.len().max(1));
            let label = match v.focused_session() {
                Some(s) if s.agent == AgentKind::Shell => {
                    if left_budget >= 32 {
                        format!("{} · {}", s.display_title(), s.project)
                    } else {
                        s.project.clone()
                    }
                }
                Some(s) => {
                    let glyph = status_glyph(s.status);
                    if left_budget >= 38 {
                        format!(
                            "{} {} {} · {}",
                            s.agent.display_name(),
                            glyph,
                            s.status.label(),
                            s.project
                        )
                    } else {
                        format!("{} {} {}", s.agent.display_name(), glyph, s.project)
                    }
                }
                None => "RULO".to_string(),
            };
            format!(" ☰ {tab_pos} {label} ")
        }
        None => " ☰ RULO ".to_string(),
    };

    let (left_fitted, left_w) = truncate_to_width(&left_text, left_budget);
    let mut line = String::new();
    let mut hits = Vec::new();
    let mut col = 0usize;

    if left_w > 0 {
        line.push_str(if overlay_open { ACCENT_BG } else { BTN_BG });
        line.push_str(&left_fitted);
        hits.push(StatusBarHit {
            col_start: 0,
            col_end: left_w,
            action: StatusBarAction::OpenPicker,
        });
        col = left_w;
    }

    let gap = cols.saturating_sub(col + right_w);
    if gap > 0 {
        line.push_str(BAR_BG);
        line.extend(std::iter::repeat_n(' ', gap));
        col += gap;
    }

    for (idx, seg) in right_segs.iter().enumerate() {
        if idx > 0 && col < cols {
            line.push_str(BAR_BG);
            line.push(' ');
            col += 1;
        }
        let avail = cols.saturating_sub(col);
        if avail == 0 {
            break;
        }
        let (fitted, w) = truncate_to_width(&seg.text, avail);
        line.push_str(seg.style);
        line.push_str(&fitted);
        if let Some(action) = seg.action {
            hits.push(StatusBarHit {
                col_start: col,
                col_end: col + w,
                action,
            });
        }
        col += w;
    }

    if col < cols {
        line.push_str(BAR_BG);
        line.extend(std::iter::repeat_n(' ', cols - col));
    }
    line.push_str("\x1b[0m");
    (line, hits)
}

// --- Interactive Overlays -----------------------------------------------------------------------

const CARD_BG: &str = "\x1b[0;48;2;18;20;28;38;2;226;230;242m";
const CARD_DIM: &str = "\x1b[0;48;2;18;20;28;38;2;128;136;156m";
const CARD_BORDER: &str = "\x1b[0;48;2;18;20;28;38;2;96;165;250m";
const CARD_HEADER: &str = "\x1b[0;1;48;2;18;20;28;38;2;147;197;253m";
const CARD_SEL_BG: &str = "\x1b[0;1;48;2;38;52;82;38;2;245;248;255m";
const CARD_BTN: &str = "\x1b[0;48;2;34;38;52;38;2;226;230;242m";
const CARD_DANGER: &str = "\x1b[0;1;48;2;145;38;48;38;2;255;242;242m";

fn draw_overlay_into_lines(
    lines: &mut [String],
    view: Option<&WorkspaceView>,
    cols: usize,
    pane_rows: usize,
    overlay: &mut ActiveOverlay,
    frame_layout: &mut FrameLayout,
) {
    if cols < 16 || pane_rows < 5 {
        return;
    }
    match overlay {
        ActiveOverlay::Picker(picker) => {
            render_picker(lines, view, cols, pane_rows, picker, frame_layout);
        }
        ActiveOverlay::Launcher(launcher) => {
            render_launcher(
                lines,
                view,
                cols,
                pane_rows,
                launcher.selected,
                frame_layout,
            );
        }
        ActiveOverlay::ConfirmClose { pane_id, label } => {
            render_confirm_close(lines, cols, pane_rows, pane_id, label, frame_layout);
        }
        ActiveOverlay::Help => {
            render_help(lines, cols, pane_rows, frame_layout);
        }
    }
}

fn card_rect(
    cols: usize,
    pane_rows: usize,
    max_w: usize,
    desired_h: usize,
) -> (usize, usize, usize, usize) {
    let w = cols.saturating_sub(2).min(max_w).max(16.min(cols));
    let h = pane_rows
        .saturating_sub(1)
        .min(desired_h)
        .max(5.min(pane_rows));
    let x = (cols.saturating_sub(w)) / 2;
    let y = (pane_rows.saturating_sub(h)) / 2;
    (x, y, w, h)
}

fn overlay_full_row(left_pad: usize, card_ansi: &str, right_pad: usize) -> String {
    let mut row = String::new();
    if left_pad > 0 {
        row.push_str("\x1b[0;48;2;10;11;15m");
        row.extend(std::iter::repeat_n(' ', left_pad));
    }
    row.push_str(card_ansi);
    if right_pad > 0 {
        row.push_str("\x1b[0;48;2;10;11;15m");
        row.extend(std::iter::repeat_n(' ', right_pad));
    }
    row.push_str("\x1b[0m");
    row
}

fn top_border(title: &str, w: usize) -> String {
    let inner = w.saturating_sub(2);
    let title_budget = inner.saturating_sub(2);
    let (t, tw) = truncate_to_width(title, title_budget);
    let dashes = inner.saturating_sub(tw + 1);
    let mut s = String::new();
    s.push_str(CARD_BORDER);
    s.push('╭');
    s.push('─');
    s.push_str(CARD_HEADER);
    s.push_str(&t);
    s.push_str(CARD_BORDER);
    s.extend(std::iter::repeat_n('─', dashes));
    s.push('╮');
    s
}

fn bottom_border(w: usize) -> String {
    let mut s = String::new();
    s.push_str(CARD_BORDER);
    s.push('╰');
    s.extend(std::iter::repeat_n('─', w.saturating_sub(2)));
    s.push('╯');
    s
}

fn framed_line(inner_ansi: &str, w: usize, content_w: usize, fill_style: &str) -> String {
    let inner = w.saturating_sub(2);
    let mut s = String::new();
    s.push_str(CARD_BORDER);
    s.push('│');
    s.push_str(inner_ansi);
    if content_w < inner {
        s.push_str(fill_style);
        s.extend(std::iter::repeat_n(' ', inner - content_w));
    }
    s.push_str(CARD_BORDER);
    s.push('│');
    s
}

fn render_picker(
    lines: &mut [String],
    view: Option<&WorkspaceView>,
    cols: usize,
    pane_rows: usize,
    picker: &mut SessionPicker,
    frame_layout: &mut FrameLayout,
) {
    let entries = SessionPicker::entries(view, &picker.filter);
    let rows = SessionPicker::rows(&entries);
    let desired_h = (rows.len() + 5).clamp(8, 22);
    let (cx, cy, cw, ch) = card_rect(cols, pane_rows, 76, desired_h);
    let inner_w = cw.saturating_sub(2);
    let body_rows = ch.saturating_sub(4).max(1);
    picker.clamp_selection(entries.len(), body_rows, &rows);

    let right_pad = cols.saturating_sub(cx + cw);
    frame_layout.overlay_card = Some((cx, cy, cw, ch));

    // Top border
    let title = format!(" Sessions ({}) ", entries.len());
    lines[cy] = overlay_full_row(cx, &top_border(&title, cw), right_pad);

    // Row 1: Filter bar
    let filter_row = cy + 1;
    let filter_text = if picker.filter.is_empty() {
        " Filter: type to search · 1-9 jump · tap row".to_string()
    } else {
        format!(" Filter: {}_", picker.filter)
    };
    let (ft, fw) = truncate_to_width(&filter_text, inner_w);
    let f_style = if picker.filter.is_empty() {
        CARD_DIM
    } else {
        CARD_BG
    };
    let f_inner = format!("{f_style}{ft}");
    lines[filter_row] = overlay_full_row(cx, &framed_line(&f_inner, cw, fw, CARD_BG), right_pad);

    // Body rows
    for vis in 0..body_rows {
        let screen_r = cy + 2 + vis;
        if screen_r >= lines.len() {
            break;
        }
        if entries.is_empty() && vis == 0 {
            let (msg, mw) = truncate_to_width("  No matching sessions", inner_w);
            let inner = format!("{CARD_DIM}{msg}");
            lines[screen_r] =
                overlay_full_row(cx, &framed_line(&inner, cw, mw, CARD_BG), right_pad);
            continue;
        }
        let Some(row_item) = rows.get(picker.scroll + vis) else {
            lines[screen_r] = overlay_full_row(cx, &framed_line("", cw, 0, CARD_BG), right_pad);
            continue;
        };

        match row_item {
            PickerRow::ProjectHeader { project, count } => {
                let hdr = format!(" {project} ({count})");
                let (t, tw) = truncate_to_width(&hdr, inner_w);
                let inner = format!("{CARD_HEADER}{t}");
                lines[screen_r] =
                    overlay_full_row(cx, &framed_line(&inner, cw, tw, CARD_BG), right_pad);
            }
            PickerRow::Session { entry_idx, number } => {
                let e = &entries[*entry_idx];
                let selected = *entry_idx == picker.selected;
                let row_style = if selected { CARD_SEL_BG } else { CARD_BG };
                let pointer = if selected { "▸" } else { " " };
                let num_tag = if *number <= 9 && picker.filter.is_empty() {
                    format!("{number}.")
                } else {
                    "· ".to_string()
                };
                let glyph = status_glyph(e.status);
                let detail = if !e.detail.is_empty() {
                    e.detail.as_str()
                } else {
                    e.title.as_str()
                };
                let active_mark = if e.is_focused { " [now]" } else { "" };
                let name = e.agent.display_name();
                let raw = if inner_w >= 46 {
                    format!(
                        " {pointer} {num_tag} {name:<8} {glyph} {:<7} {detail}{active_mark}",
                        e.status.label()
                    )
                } else {
                    format!(" {pointer}{num_tag} {name} {glyph} {detail}{active_mark}")
                };
                let (t, tw) = truncate_to_width(&raw, inner_w);
                let inner = format!("{row_style}{t}");
                lines[screen_r] =
                    overlay_full_row(cx, &framed_line(&inner, cw, tw, row_style), right_pad);
                frame_layout.overlay_hits.push(OverlayHit {
                    row: screen_r,
                    col_start: cx + 1,
                    col_end: cx + cw - 1,
                    action: OverlayHitAction::SelectSession(e.pane_id.clone()),
                });
            }
        }
    }

    // Footer buttons row
    let footer_row = cy + ch - 2;
    if footer_row < lines.len() {
        let buttons: [(&str, &str, OverlayHitAction); 4] = [
            (" + New ", CARD_BTN, OverlayHitAction::OpenLauncher),
            (" ✕ Close ", CARD_BTN, OverlayHitAction::AskCloseSelected),
            (" ⏻ Detach ", CARD_BTN, OverlayHitAction::Detach),
            (" Esc ", CARD_BTN, OverlayHitAction::Dismiss),
        ];
        lines[footer_row] = build_footer_buttons_row(
            cx,
            cw,
            right_pad,
            footer_row,
            &buttons,
            &mut frame_layout.overlay_hits,
        );
    }

    // Bottom border
    let bot_row = cy + ch - 1;
    if bot_row < lines.len() {
        lines[bot_row] = overlay_full_row(cx, &bottom_border(cw), right_pad);
    }
}

fn render_launcher(
    lines: &mut [String],
    view: Option<&WorkspaceView>,
    cols: usize,
    pane_rows: usize,
    selected: usize,
    frame_layout: &mut FrameLayout,
) {
    let items = LauncherItem::ALL;
    let desired_h = items.len() + 4;
    let (cx, cy, cw, ch) = card_rect(cols, pane_rows, 52, desired_h);
    let inner_w = cw.saturating_sub(2);
    let right_pad = cols.saturating_sub(cx + cw);
    frame_layout.overlay_card = Some((cx, cy, cw, ch));

    let project = view
        .and_then(|v| v.focused_session())
        .map(|s| s.project.as_str())
        .unwrap_or("RULO");
    let title = format!(" New in {project} (1-8 or tap) ");
    lines[cy] = overlay_full_row(cx, &top_border(&title, cw), right_pad);

    let body_rows = ch.saturating_sub(3);
    for (idx, item) in items.iter().enumerate().take(body_rows) {
        let screen_r = cy + 1 + idx;
        if screen_r >= lines.len() {
            break;
        }
        let is_sel = idx == selected;
        let style = if is_sel { CARD_SEL_BG } else { CARD_BG };
        let pointer = if is_sel { "▸" } else { " " };
        let raw = if inner_w >= 34 {
            format!(
                " {pointer} {}. {:<12} {}",
                idx + 1,
                item.label(),
                item.subtitle()
            )
        } else {
            format!(" {pointer} {}. {}", idx + 1, item.label())
        };
        let (t, tw) = truncate_to_width(&raw, inner_w);
        let inner = format!("{style}{t}");
        lines[screen_r] = overlay_full_row(cx, &framed_line(&inner, cw, tw, style), right_pad);
        frame_layout.overlay_hits.push(OverlayHit {
            row: screen_r,
            col_start: cx + 1,
            col_end: cx + cw - 1,
            action: OverlayHitAction::Launch(*item),
        });
    }

    let footer_row = cy + ch - 2;
    if footer_row < lines.len() {
        let buttons = [
            (" ☰ Sessions ", CARD_BTN, OverlayHitAction::OpenPicker),
            (" Esc ", CARD_BTN, OverlayHitAction::Dismiss),
        ];
        lines[footer_row] = build_footer_buttons_row(
            cx,
            cw,
            right_pad,
            footer_row,
            &buttons,
            &mut frame_layout.overlay_hits,
        );
    }

    let bot_row = cy + ch - 1;
    if bot_row < lines.len() {
        lines[bot_row] = overlay_full_row(cx, &bottom_border(cw), right_pad);
    }
}

fn render_confirm_close(
    lines: &mut [String],
    cols: usize,
    pane_rows: usize,
    pane_id: &str,
    label: &str,
    frame_layout: &mut FrameLayout,
) {
    let (cx, cy, cw, ch) = card_rect(cols, pane_rows, 46, 5);
    let inner_w = cw.saturating_sub(2);
    let right_pad = cols.saturating_sub(cx + cw);
    frame_layout.overlay_card = Some((cx, cy, cw, ch));

    lines[cy] = overlay_full_row(cx, &top_border(" Close Pane? ", cw), right_pad);

    let msg = format!(" Close {label}?");
    let (t, tw) = truncate_to_width(&msg, inner_w);
    let inner = format!("{CARD_BG}{t}");
    lines[cy + 1] = overlay_full_row(cx, &framed_line(&inner, cw, tw, CARD_BG), right_pad);

    let footer_row = cy + ch - 2;
    if footer_row < lines.len() {
        let buttons = [
            (
                " y Close ",
                CARD_DANGER,
                OverlayHitAction::ConfirmClose(pane_id.to_string()),
            ),
            (" n Cancel ", CARD_BTN, OverlayHitAction::Dismiss),
        ];
        lines[footer_row] = build_footer_buttons_row(
            cx,
            cw,
            right_pad,
            footer_row,
            &buttons,
            &mut frame_layout.overlay_hits,
        );
    }

    let bot_row = cy + ch - 1;
    if bot_row < lines.len() {
        lines[bot_row] = overlay_full_row(cx, &bottom_border(cw), right_pad);
    }
}

fn render_help(
    lines: &mut [String],
    cols: usize,
    pane_rows: usize,
    frame_layout: &mut FrameLayout,
) {
    let entries = [
        ("Tap bar / ^B s", "Session picker (filter, 1-9 jump)"),
        ("Tap +   / ^B +", "New Shell, Agent, or Split pane"),
        ("Tap ◀ ▶ / ^B n p", "Previous / next tab (^B 1-9 direct)"),
        ("Tap !N  / ^B w", "Jump to next waiting agent"),
        ("Tap ⊞   / ^B z", "Toggle Split View vs Single Pane"),
        ("^B % / ^B \"", "Split right / Split down"),
        ("^B o   / ^B x", "Next pane / Close pane"),
        ("Wheel  / ^B [ ]", "Scroll back / forward"),
        ("^B d   / ^B ^B", "Detach / send literal Ctrl+B"),
    ];
    let desired_h = entries.len() + 4;
    let (cx, cy, cw, ch) = card_rect(cols, pane_rows, 62, desired_h);
    let inner_w = cw.saturating_sub(2);
    let right_pad = cols.saturating_sub(cx + cw);
    frame_layout.overlay_card = Some((cx, cy, cw, ch));

    lines[cy] = overlay_full_row(cx, &top_border(" RULO Mirror Keys ", cw), right_pad);

    let body_rows = ch.saturating_sub(3);
    for (idx, (k, desc)) in entries.iter().enumerate().take(body_rows) {
        let screen_r = cy + 1 + idx;
        if screen_r >= lines.len() {
            break;
        }
        let raw = if inner_w >= 40 {
            format!(" {k:<17} {desc}")
        } else {
            format!(" {k} {desc}")
        };
        let (t, tw) = truncate_to_width(&raw, inner_w);
        let inner = format!("{CARD_BG}{t}");
        lines[screen_r] = overlay_full_row(cx, &framed_line(&inner, cw, tw, CARD_BG), right_pad);
    }

    let footer_row = cy + ch - 2;
    if footer_row < lines.len() {
        let buttons = [
            (" ☰ Sessions ", CARD_BTN, OverlayHitAction::OpenPicker),
            (" + New ", CARD_BTN, OverlayHitAction::OpenLauncher),
            (" ⏻ Detach ", CARD_BTN, OverlayHitAction::Detach),
            (" Close ", CARD_BTN, OverlayHitAction::Dismiss),
        ];
        lines[footer_row] = build_footer_buttons_row(
            cx,
            cw,
            right_pad,
            footer_row,
            &buttons,
            &mut frame_layout.overlay_hits,
        );
    }

    let bot_row = cy + ch - 1;
    if bot_row < lines.len() {
        lines[bot_row] = overlay_full_row(cx, &bottom_border(cw), right_pad);
    }
}

fn build_footer_buttons_row(
    cx: usize,
    cw: usize,
    right_pad: usize,
    row: usize,
    buttons: &[(&str, &str, OverlayHitAction)],
    hits: &mut Vec<OverlayHit>,
) -> String {
    let inner_w = cw.saturating_sub(2);
    let mut inner = String::new();
    let mut used = 0usize;
    for (label, style, action) in buttons {
        let gap = usize::from(used > 0);
        let lw = text_width(label);
        if used + gap + lw > inner_w {
            break;
        }
        if gap > 0 {
            inner.push_str(CARD_BG);
            inner.push(' ');
            used += 1;
        }
        let start = cx + 1 + used;
        inner.push_str(style);
        inner.push_str(label);
        used += lw;
        hits.push(OverlayHit {
            row,
            col_start: start,
            col_end: start + lw,
            action: action.clone(),
        });
    }
    overlay_full_row(cx, &framed_line(&inner, cw, used, CARD_BG), right_pad)
}

fn status_glyph(status: AgentStatus) -> &'static str {
    match status {
        AgentStatus::Working => "●",
        AgentStatus::Blocked => "▲",
        AgentStatus::Done => "✓",
        AgentStatus::Failed | AgentStatus::RateLimited => "✕",
        AgentStatus::Idle => "○",
    }
}

fn text_width(text: &str) -> usize {
    text.chars().filter_map(|c| c.width()).sum()
}

fn truncate_to_width(text: &str, max_width: usize) -> (String, usize) {
    let mut out = String::new();
    let mut used = 0;
    for ch in text.chars() {
        let w = ch.width().unwrap_or(0);
        if w == 0 {
            continue;
        }
        if used + w > max_width {
            break;
        }
        out.push(ch);
        used += w;
    }
    (out, used)
}

/// Truncates or pads `text` to exactly `width` columns; returns it with its width.
fn fit(text: &str, width: usize) -> (String, usize) {
    let (mut out, used) = truncate_to_width(text, width);
    let padded = width.max(used);
    out.extend(std::iter::repeat_n(' ', padded - used));
    (out, padded)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::SplitViewMode;
    use crate::overlay::QuickLauncher;
    use crate::test_support::{snapshot, view_with};
    use rulo_core::workspace::{SplitDirection, SplitNode};

    fn strip_escapes(s: &str) -> String {
        let mut out = String::new();
        let mut chars = s.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '\x1b' {
                if chars.peek() == Some(&'[') {
                    chars.next();
                    for c in chars.by_ref() {
                        if c.is_ascii_alphabetic() || c == '~' {
                            break;
                        }
                    }
                }
                continue;
            }
            out.push(c);
        }
        out
    }

    #[test]
    fn renders_single_pane_and_tappable_status_bar() {
        let view = view_with(snapshot(&["hello", "world"], 10));
        let layout = ScreenLayout::compute(Some(&view), 60, 2, SplitViewMode::Auto);
        let mut overlay = None;
        let (out, fl) =
            Renderer::default().render(Some(&view), &layout, 60, 3, false, &mut overlay);
        let plain = strip_escapes(&out);
        assert!(plain.contains("hello"));
        assert!(plain.contains("world"));
        assert!(plain.contains("1/2"));
        assert!(
            fl.status_hits
                .iter()
                .any(|h| h.action == StatusBarAction::OpenPicker)
        );
        assert!(
            fl.status_hits
                .iter()
                .any(|h| h.action == StatusBarAction::OpenLauncher)
        );
        assert!(
            fl.status_hits
                .iter()
                .any(|h| h.action == StatusBarAction::NextWaitingAgent)
        );
    }

    #[test]
    fn renders_split_panes_with_divider_and_split_toggle_hit() {
        let mut view = view_with(snapshot(&["LEFT"], 30));
        view.visible_panes
            .insert("p2".into(), snapshot(&["RIGHT"], 30));
        view.tabs[0].root = SplitNode::Split {
            direction: SplitDirection::Vertical,
            ratio: 0.5,
            first: Box::new(SplitNode::Leaf("p1".into())),
            second: Box::new(SplitNode::Leaf("p2".into())),
        };
        let layout = ScreenLayout::compute(Some(&view), 81, 12, SplitViewMode::Auto);
        let mut overlay = None;
        let (out, fl) =
            Renderer::default().render(Some(&view), &layout, 81, 13, false, &mut overlay);
        let plain = strip_escapes(&out);
        assert!(plain.contains("LEFT"));
        assert!(plain.contains("RIGHT"));
        assert!(plain.contains('│'));
        assert!(
            fl.status_hits
                .iter()
                .any(|h| h.action == StatusBarAction::ToggleSplits)
        );
    }

    #[test]
    fn picker_and_launcher_emit_row_hit_targets() {
        let view = view_with(snapshot(&["x"], 10));
        let layout = ScreenLayout::compute(Some(&view), 70, 15, SplitViewMode::Auto);

        let mut overlay = Some(ActiveOverlay::Picker(SessionPicker::open_for(Some(&view))));
        let (_, fl) = Renderer::default().render(Some(&view), &layout, 70, 16, false, &mut overlay);
        assert!(fl.overlay_card.is_some());
        assert!(
            fl.overlay_hits
                .iter()
                .any(|h| h.action == OverlayHitAction::SelectSession("p1".into()))
        );
        assert!(
            fl.overlay_hits
                .iter()
                .any(|h| h.action == OverlayHitAction::OpenLauncher)
        );

        let mut overlay = Some(ActiveOverlay::Launcher(QuickLauncher::default()));
        let (_, fl) = Renderer::default().render(Some(&view), &layout, 70, 16, false, &mut overlay);
        assert!(
            fl.overlay_hits.iter().any(|h| h.action
                == OverlayHitAction::Launch(LauncherItem::SpawnAgent(AgentKind::Claude)))
        );
    }

    #[test]
    fn unchanged_second_frame_emits_zero_bytes() {
        let view = view_with(snapshot(&["abc"], 10));
        let layout = ScreenLayout::compute(Some(&view), 40, 2, SplitViewMode::Auto);
        let mut r = Renderer::default();
        let mut overlay = None;
        let _ = r.render(Some(&view), &layout, 40, 3, false, &mut overlay);
        let (second, _) = r.render(Some(&view), &layout, 40, 3, false, &mut overlay);
        assert!(
            second.is_empty(),
            "expected 0 bytes on no-op frame, got: {second:?}"
        );
    }

    #[test]
    fn delta_sgr_omits_unchanged_background_on_fg_change() {
        let mut line = String::new();
        let bg = 0x101014FF;
        push_sgr_delta(&mut line, None, 0xFF0000FF, bg, 0);
        let first_len = line.len();
        push_sgr_delta(&mut line, Some((0xFF0000FF, bg, 0)), 0x00FF00FF, bg, 0);
        let delta = &line[first_len..];
        assert!(delta.contains("38;2;0;255;0"), "{delta:?}");
        assert!(
            !delta.contains("48;2;"),
            "unchanged bg should not be resent: {delta:?}"
        );
    }

    #[test]
    fn semantic_colors_emit_compact_sgr_defaults_and_ansi_codes() {
        let mut line = String::new();
        push_sgr_full(
            &mut line,
            rulo_core::CELL_COLOR_DEFAULT_FG,
            rulo_core::CELL_COLOR_DEFAULT_BG,
            0,
        );
        assert_eq!(line, "\x1b[0;39;49m");

        line.clear();
        push_sgr_full(
            &mut line,
            rulo_core::pack_ansi_color(1),
            rulo_core::pack_ansi_color(12),
            0,
        );
        assert_eq!(line, "\x1b[0;31;104m");

        // Inverted default fg/bg emits concrete RGB rather than collapsing to 39/49.
        line.clear();
        push_sgr_full(
            &mut line,
            rulo_core::CELL_COLOR_DEFAULT_BG,
            rulo_core::CELL_COLOR_DEFAULT_FG,
            0,
        );
        assert!(line.contains("38;2;"), "{line:?}");
        assert!(line.contains("48;2;"), "{line:?}");
    }
}
