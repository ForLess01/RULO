//! Draws the active tab (single pane or split panes), interactive overlays (session picker,
//! quick launcher, close confirm, help), and a tappable one-line status bar with ANSI escapes.
//!
//! Only rows that changed since the previous frame are written, and every frame is wrapped in
//! synchronized output (`\x1b[?2026h`..`l`), keeping redraws fast and flicker-free over mobile SSH.

mod phone;
mod question;
mod side;

pub(crate) use phone::sheet_rows;
pub use question::{QuestionHit, QuestionTap, Questions, question_of};
pub use side::{Side, scroll_list};

use crate::home::{Home, is_phone};
use crate::layout::ScreenLayout;
use crate::osc;
use crate::overlay::{
    ActiveOverlay, BriefingCard, HELP_ENTRIES, LauncherItem, OverlayHit, OverlayHitAction,
    PickerEntry, PickerRow, QuickLauncher, SessionPicker, WAITING_TITLE,
};
use crate::viewport::top_row;
use alacritty_terminal::term::TermMode;
use rulo_agents::{AgentKind, AgentStatus};
use rulo_core::ipc::{
    CompactPaneSnapshot, SemanticCellColor, SessionView, WorkspaceView, decode_semantic_color,
    pack_rgba, resolve_cell_color, unpack_flags,
};
use rulo_core::terminal::CursorShapeKind;
use rulo_core::theme::Theme;
use std::fmt::Write as _;
use std::sync::OnceLock;
use unicode_width::UnicodeWidthChar;

/// Alternate screen, hidden cursor, no autowrap (writing the last cell must never scroll),
/// and SGR mouse reporting so touch taps and wheel scrolling arrive cleanly.
pub const ENTER_SEQUENCE: &str =
    "\x1b[22;0t\x1b[?1049h\x1b[?25l\x1b[?7l\x1b[?1000h\x1b[?1006h\x1b[2J";
/// Undoes everything `ENTER_SEQUENCE` and the mirrored pane modes turned on.
pub const LEAVE_SEQUENCE: &str = "\x1b[?2004l\x1b[?1l\x1b[?1006l\x1b[?1000l\x1b[?7h\x1b[0 q\x1b[0m\x1b[?25h\x1b[?1049l\x1b[23;0t";

/// Rows of the bar at the bottom: two on a phone held upright, so fingers hit its buttons.
fn bar_rows(cols: usize, rows: usize) -> usize {
    if cols < PHONE_COLS && rows >= 20 {
        2
    } else {
        1
    }
}

/// The grid size available for panes: the whole screen minus the bar at the bottom.
pub fn pane_size(cols: usize, rows: usize) -> (usize, usize) {
    let bar = bar_rows(cols, rows);
    (cols.max(1), rows.saturating_sub(bar).max(1))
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
    /// Brings back the answers the user hid.
    ShowQuestion,
    /// Opens or clears the search of the phone's home.
    Search,
    /// What the phone's bar has no room for.
    OpenMenu,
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
    /// Buttons of the question card, and the first row it covers.
    pub question_hits: Vec<QuestionHit>,
    pub question_top: Option<usize>,
    /// Rows of the list on the left while nobody filters it.
    pub side_hits: Vec<OverlayHit>,
}

#[derive(Debug, Default)]
pub struct Renderer {
    /// Question the user answered or put away: its card stays closed.
    pub hidden_question: Option<u64>,
    /// Takes the bar's place for a moment.
    pub notice: Option<String>,
    /// The list on the left of a wide screen, drawn when `layout` leaves room for it.
    pub side: Side,
    /// The list of sessions that fills a phone's screen while it is open.
    pub home: Home,
    title: String,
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

        let tops = pane_tops(view, layout);
        let mut lines = Vec::with_capacity(rows);
        let docked = layout.left > 0;
        let panes_cols = cols - layout.left;
        let phone = is_phone(cols, rows);
        let at_home = phone && self.home.is_open();
        let mut frame_layout = FrameLayout::default();
        if at_home {
            let size = (cols, pane_rows);
            phone::draw_home(&mut lines, view, size, &mut self.home, &mut frame_layout);
        } else {
            for r in 0..pane_rows {
                lines.push(render_pane_row(view, layout, &tops, r, panes_cols));
            }
        }

        let question = question_of(view, (cols, rows));
        let hidden = question.is_some_and(|(_, q)| Some(q.menu) == self.hidden_question);
        if let Some((session, prompt)) = question
            && !hidden
            && !at_home
            && active_overlay.is_none()
            && let Some((hits, top)) = question::draw(&mut lines, cols, session, prompt)
        {
            frame_layout.question_hits = hits;
            frame_layout.question_top = Some(top);
        }
        if let Some(overlay) = active_overlay.as_mut()
            && !(docked && matches!(overlay, ActiveOverlay::Picker(_)))
        {
            // Only what is on top can be tapped.
            frame_layout.overlay_hits.clear();
            draw_overlay_into_lines(
                &mut lines,
                view,
                panes_cols,
                pane_rows,
                phone,
                overlay,
                &mut frame_layout,
            );
        }
        if docked {
            side::draw(
                &mut lines,
                view,
                &mut self.side,
                active_overlay,
                &mut frame_layout,
            );
        }

        let scroll_offset = focused_snap.map(|s| s.display_offset).unwrap_or(0);
        let overlay = active_overlay.as_ref();
        let bar = bar_rows(cols, rows);
        let (bar_lines, status_hits) = if at_home {
            phone::home_bar(cols, bar, self.home.searching, overlay)
        } else if phone {
            let size = (cols, bar);
            phone::session_bar(view, size, prefix_pending, scroll_offset, hidden, overlay)
        } else {
            let (line, hits) = status_row(
                view,
                layout,
                cols,
                prefix_pending,
                scroll_offset,
                hidden,
                overlay,
            );
            (vec![line], hits)
        };
        let notice = self.notice.as_ref().map(|notice| {
            let (text, width) = truncate_to_width(&format!(" {notice} "), cols);
            let rest = " ".repeat(cols - width);
            format!("{ACCENT_BG}{text}{rest}\x1b[0m")
        });
        match notice {
            Some(notice) if !phone => lines.push(notice),
            notice => {
                // A phone's bar is its only way back: it stays, with the notice above.
                if let (Some(notice), Some(last)) = (notice, lines.last_mut()) {
                    *last = notice;
                }
                frame_layout.status_hits = status_hits;
                lines.extend(bar_lines);
            }
        }
        let title = if at_home {
            home_title(view)
        } else {
            window_title(view)
        };
        if title != self.title {
            body.push_str(&osc::title(&title));
            self.title = title;
        }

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
        let covered = at_home || active_overlay.is_some();
        let app_cursor = !covered && mode.contains(TermMode::APP_CURSOR);
        if app_cursor != self.app_cursor {
            self.app_cursor = app_cursor;
            body.push_str(if app_cursor { "\x1b[?1h" } else { "\x1b[?1l" });
        }
        let bracketed = !covered && mode.contains(TermMode::BRACKETED_PASTE);
        if bracketed != self.bracketed_paste {
            self.bracketed_paste = bracketed;
            body.push_str(if bracketed {
                "\x1b[?2004h"
            } else {
                "\x1b[?2004l"
            });
        }

        let next_cursor = if covered {
            None
        } else if let (Some(pane), Some(s)) = (focused_layout, focused_snap)
            && s.cursor_visible
            && s.display_offset == 0
            && let Some(row) = s.cursor_row.checked_sub(top_row(s, pane.rect.h))
            && row < pane.rect.h
            && s.cursor_col < pane.rect.w
            && frame_layout
                .question_top
                .is_none_or(|top| pane.rect.y + row < top)
        {
            Some((
                pane.rect.y + row + 1,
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

/// First visible row of every pane in `layout`, in the same order.
fn pane_tops(view: Option<&WorkspaceView>, layout: &ScreenLayout) -> Vec<usize> {
    layout
        .panes
        .iter()
        .map(|p| {
            view.and_then(|v| v.visible_panes.get(&p.pane_id))
                .map_or(0, |snap| top_row(snap, p.rect.h))
        })
        .collect()
}

/// What the outer terminal calls this window or tab: where you are and what needs you.
fn window_title(view: Option<&WorkspaceView>) -> String {
    let Some(s) = view.and_then(|v| v.focused_session()) else {
        return "RULO".into();
    };
    if s.agent == AgentKind::Shell {
        let title = s.display_title();
        return if title == s.project {
            title.into()
        } else {
            format!("{} · {title}", s.project)
        };
    }
    format!(
        "{} {} · {} · {}",
        status_glyph(s.status),
        s.project,
        s.agent.display_name(),
        s.status.label()
    )
}

/// The same for the phone's home, where no session is in front.
fn home_title(view: Option<&WorkspaceView>) -> String {
    match view.map_or(0, |v| v.counts().1) {
        0 => "RULO".into(),
        waiting => format!("▲ {waiting} waiting · RULO"),
    }
}

fn render_pane_row(
    view: Option<&WorkspaceView>,
    layout: &ScreenLayout,
    tops: &[usize],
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
            Some(snap) => pane_row_slice(snap, tops[0] + r, cols),
            None => plain_row("", cols),
        };
    }

    // Multi-pane row: walk left to right across panes and 1-cell Unicode split dividers.
    let mut line = String::new();
    let mut c = layout.left;
    let cols = layout.left + cols;
    while c < cols {
        if let Some((glyph, touches_focused)) = layout.divider_at(c, r) {
            if touches_focused {
                line.push_str("\x1b[0;38;2;217;119;87;48;2;11;11;14m");
            } else {
                line.push_str("\x1b[0;38;2;49;49;64;48;2;11;11;14m");
            }
            line.push(glyph);
            c += 1;
            continue;
        }
        if let Some((idx, pane)) = layout
            .panes
            .iter()
            .enumerate()
            .find(|(_, p)| p.rect.contains(c, r))
        {
            let local_r = tops[idx] + r - pane.rect.y;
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
    let mut link: Option<&str> = None;
    if r < s.rows && start_col < s.cols {
        let row_start = r.saturating_mul(s.cols);
        let slice_start = row_start.saturating_add(start_col);
        let row_end = (r + 1).saturating_mul(s.cols).min(s.cells.len());
        let Some(row_cells) = s.cells.get(slice_start..row_end) else {
            return 0;
        };
        let has_links = !s.hyperlinks.is_empty();
        let links: Vec<_> = if has_links {
            s.hyperlinks.iter().filter(|h| h.row == r).collect()
        } else {
            Vec::new()
        };
        for (col, cell) in (start_col..).zip(row_cells) {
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
            let here = if links.is_empty() {
                None
            } else {
                links
                    .iter()
                    .find(|h| (h.col_start..=h.col_end).contains(&col))
                    .map(|h| h.uri.as_str())
            };
            if here != link {
                match here.and_then(osc::link_open) {
                    Some(open) => line.push_str(&open),
                    None => line.push_str(osc::LINK_CLOSE),
                }
                link = here;
            }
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
    if link.is_some() {
        line.push_str(osc::LINK_CLOSE);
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

const BAR_BG: &str = "\x1b[0;48;2;17;17;20;38;2;204;206;216m";
const BTN_BG: &str = "\x1b[0;48;2;27;27;35;38;2;236;236;241m";
const BTN_BG_RGB: (u8, u8, u8) = (27, 27, 35);
const BAR_BG_RGB: (u8, u8, u8) = (17, 17, 20);
const ACCENT_BG: &str = "\x1b[0;1;48;2;217;119;87;38;2;11;11;14m";
const ACCENT_BG_RGB: (u8, u8, u8) = (217, 119, 87);
const WARN_BG: &str = "\x1b[0;1;48;2;245;158;11;38;2;11;11;14m";
const LIVE_PILL_BG: &str = "\x1b[0;48;2;27;27;35;38;2;161;161;170m";

/// Narrower screens are phones held upright.
pub(crate) const PHONE_COLS: usize = 60;
/// Room the bar keeps for the project and its state.
const MIN_LEFT_COLS: usize = 18;

struct BarSegment {
    text: String,
    style: &'static str,
    action: Option<StatusBarAction>,
    /// Higher priority stays visible longer on narrow screens; matching group ids drop together.
    priority: u8,
    group: u8,
}

fn rgb_u8(rgb: [f32; 3]) -> (u8, u8, u8) {
    (
        (rgb[0] * 255.0).round().clamp(0.0, 255.0) as u8,
        (rgb[1] * 255.0).round().clamp(0.0, 255.0) as u8,
        (rgb[2] * 255.0).round().clamp(0.0, 255.0) as u8,
    )
}

fn agent_rgb(agent: AgentKind) -> (u8, u8, u8) {
    if agent.is_ai_agent() {
        rgb_u8(agent.brand_rgb())
    } else {
        (161, 161, 170)
    }
}

fn status_rgb(status: AgentStatus, agent: AgentKind) -> (u8, u8, u8) {
    match status {
        AgentStatus::Working => {
            if agent.is_ai_agent() {
                rgb_u8(agent.brand_rgb())
            } else {
                (96, 165, 250)
            }
        }
        AgentStatus::Blocked => (245, 158, 11),
        AgentStatus::Done => (74, 222, 128),
        AgentStatus::Failed | AgentStatus::RateLimited => (248, 113, 113),
        AgentStatus::Idle => (124, 124, 134),
    }
}

fn fg_on_bg(fg: (u8, u8, u8), bg: (u8, u8, u8), bold: bool) -> String {
    if bold {
        format!(
            "\x1b[0;1;38;2;{};{};{};48;2;{};{};{}m",
            fg.0, fg.1, fg.2, bg.0, bg.1, bg.2
        )
    } else {
        format!(
            "\x1b[0;38;2;{};{};{};48;2;{};{};{}m",
            fg.0, fg.1, fg.2, bg.0, bg.1, bg.2
        )
    }
}

/// Renders styled runs into `out`, truncating cleanly to `max_width` display columns.
fn push_styled_runs(out: &mut String, runs: &[(&str, &str)], max_width: usize) -> usize {
    let mut used = 0usize;
    for &(style, text) in runs {
        if used >= max_width {
            break;
        }
        let avail = max_width - used;
        let (fitted, w) = truncate_to_width(text, avail);
        if w > 0 {
            out.push_str(style);
            out.push_str(&fitted);
            used += w;
        }
    }
    used
}

fn segments_width(segs: &[BarSegment]) -> usize {
    segs.iter()
        .map(|s| text_width(&s.text) + 1)
        .sum::<usize>()
        .saturating_sub(1)
}

/// What the left of the bar says about the focused session.
struct SessionLabel<'a> {
    tab: &'a str,
    glyph: String,
    agent: String,
    project: String,
    state: String,
}

impl<'a> SessionLabel<'a> {
    /// The fullest label that fits in `budget` columns. The project and the state go last:
    /// first the agent's name leaves, then the tab position, and then the project shortens.
    fn fitting(s: &SessionView, tab: &'a str, budget: usize) -> Self {
        let shell = s.agent == AgentKind::Shell;
        let title = s.display_title();
        let full = Self {
            tab,
            glyph: if shell {
                String::new()
            } else {
                format!("{} ", status_glyph(s.status))
            },
            agent: match shell {
                false => format!("{} · ", s.agent.display_name()),
                true if title == s.project => String::new(),
                true => format!("{title} · "),
            },
            project: s.project.clone(),
            state: if shell {
                String::new()
            } else {
                format!(" · {}", s.status.label())
            },
        };
        // " ≡ " and the space that ends the label.
        const EDGES: usize = 4;
        let width = |l: &Self| {
            EDGES
                + [l.tab, &l.glyph, &l.agent, &l.project, &l.state]
                    .iter()
                    .map(|t| text_width(t))
                    .sum::<usize>()
        };
        if width(&full) <= budget {
            return full;
        }
        let mut label = Self {
            agent: String::new(),
            ..full
        };
        if width(&label) > budget {
            label.tab = "";
        }
        let over = width(&label).saturating_sub(budget);
        if over > 0 {
            let room = text_width(&label.project).saturating_sub(over + 1);
            label.project = truncate_to_width(&label.project, room).0 + "…";
        }
        label
    }
}

/// Interactive status bar: tappable session switcher on the left, priority-ordered tappable
/// controls on the right. Phones have a bar of their own.
fn status_row(
    view: Option<&WorkspaceView>,
    layout: &ScreenLayout,
    cols: usize,
    prefix_pending: bool,
    scroll_offset: usize,
    question_hidden: bool,
    active_overlay: Option<&ActiveOverlay>,
) -> (String, Vec<StatusBarHit>) {
    if cols == 0 {
        return (String::new(), Vec::new());
    }

    let picker_open = matches!(active_overlay, Some(ActiveOverlay::Picker(_)));
    let launcher_open = matches!(active_overlay, Some(ActiveOverlay::Launcher(_)));
    let help_open = matches!(active_overlay, Some(ActiveOverlay::Help { .. }));

    let mut right_segs: Vec<BarSegment> = Vec::new();
    if prefix_pending {
        let hint = if cols >= 64 {
            " s list · + new · n/p · w wait · z split · x close · d detach "
        } else {
            " s + n/p w z x d "
        };
        right_segs.push(BarSegment {
            text: hint.to_string(),
            style: BTN_BG,
            action: None,
            priority: 100,
            group: 0,
        });
    } else {
        let (_, waiting, working, _) = view.map(|v| v.counts()).unwrap_or((0, 0, 0, 0));
        // The session in front already shows its own state on the left.
        let here = view
            .and_then(|v| v.focused_session())
            .is_some_and(|s| !s.archived && s.status.is_waiting());
        let waiting = waiting - usize::from(here);
        let tab_count = view.map_or(0, |v| v.tabs.len());

        if scroll_offset > 0 {
            right_segs.push(BarSegment {
                text: format!(" ↓ +{scroll_offset} "),
                style: ACCENT_BG,
                action: Some(StatusBarAction::ScrollToBottom),
                priority: 90,
                group: 0,
            });
        }
        if question_hidden {
            right_segs.push(BarSegment {
                text: " Answer ".into(),
                style: ACCENT_BG,
                action: Some(StatusBarAction::ShowQuestion),
                priority: 95,
                group: 0,
            });
        }
        if waiting > 0 {
            right_segs.push(BarSegment {
                text: if cols >= 68 {
                    format!(" ▲ {waiting} wait ")
                } else {
                    format!(" !{waiting} ")
                },
                style: WARN_BG,
                action: Some(StatusBarAction::NextWaitingAgent),
                priority: 100,
                group: 0,
            });
        }
        if working > 0 && cols >= 76 {
            right_segs.push(BarSegment {
                text: format!(" ● {working} "),
                style: LIVE_PILL_BG,
                action: Some(StatusBarAction::OpenPicker),
                priority: 25,
                group: 0,
            });
        }
        if tab_count > 1 {
            right_segs.push(BarSegment {
                text: " ◂ ".into(),
                style: BTN_BG,
                action: Some(StatusBarAction::PrevTab),
                priority: 40,
                group: 1,
            });
            right_segs.push(BarSegment {
                text: " ▸ ".into(),
                style: BTN_BG,
                action: Some(StatusBarAction::NextTab),
                priority: 40,
                group: 1,
            });
        }
        right_segs.push(BarSegment {
            text: " + ".into(),
            style: if launcher_open { ACCENT_BG } else { BTN_BG },
            action: Some(StatusBarAction::OpenLauncher),
            priority: 70,
            group: 0,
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
                priority: 60,
                group: 0,
            });
        }
        right_segs.push(BarSegment {
            text: " ? ".into(),
            style: if help_open { ACCENT_BG } else { BTN_BG },
            action: Some(StatusBarAction::ToggleHelp),
            priority: 20,
            group: 0,
        });
    }

    // Reserve room on the left for the project and its state; drop lowest-priority controls first
    // so urgent badges (`!N` waiting, `↓` scroll-to-bottom) survive on narrow terminals.
    let min_left = cols.min(MIN_LEFT_COLS);
    let mut right_w = segments_width(&right_segs);
    while right_segs.len() > 1 && right_w + min_left + 1 > cols {
        let Some((drop_idx, _)) = right_segs
            .iter()
            .enumerate()
            .min_by_key(|(_, seg)| seg.priority)
        else {
            break;
        };
        let drop_group = right_segs[drop_idx].group;
        if drop_group != 0 {
            right_segs.retain(|s| s.group != drop_group);
        } else {
            right_segs.remove(drop_idx);
        }
        right_w = segments_width(&right_segs);
    }

    let left_budget = cols.saturating_sub(right_w + usize::from(!right_segs.is_empty()));
    let mut line = String::new();
    let mut hits = Vec::new();
    let mut col = 0usize;

    if left_budget > 0 {
        let left_w = if prefix_pending {
            let (fitted, w) = truncate_to_width(" ^B ", left_budget);
            line.push_str(ACCENT_BG);
            line.push_str(&fitted);
            w
        } else {
            let pill_bg = if picker_open {
                ACCENT_BG_RGB
            } else {
                BTN_BG_RGB
            };
            let primary_style = if picker_open {
                fg_on_bg((11, 11, 14), pill_bg, true)
            } else {
                fg_on_bg((236, 236, 241), pill_bg, false)
            };
            let muted_style = if picker_open {
                fg_on_bg((28, 20, 16), pill_bg, false)
            } else {
                fg_on_bg((156, 158, 170), pill_bg, false)
            };
            match view {
                Some(v) => {
                    let tab_pos = format!("{}/{} ", v.active_tab + 1, v.tabs.len().max(1));
                    match v.focused_session() {
                        Some(s) => {
                            let label = SessionLabel::fitting(s, &tab_pos, left_budget);
                            let on = |rgb| {
                                let rgb = if picker_open { (11, 11, 14) } else { rgb };
                                fg_on_bg(rgb, pill_bg, true)
                            };
                            let state_style = on(status_rgb(s.status, s.agent));
                            let agent_style = on(agent_rgb(s.agent));
                            push_styled_runs(
                                &mut line,
                                &[
                                    (&muted_style, " ≡ "),
                                    (&muted_style, label.tab),
                                    (&state_style, &label.glyph),
                                    (&agent_style, &label.agent),
                                    (&primary_style, &label.project),
                                    (&state_style, &label.state),
                                    (&muted_style, " "),
                                ],
                                left_budget,
                            )
                        }
                        None => push_styled_runs(
                            &mut line,
                            &[(&primary_style, " ≡ RULO ")],
                            left_budget,
                        ),
                    }
                }
                None => push_styled_runs(&mut line, &[(&primary_style, " ≡ RULO ")], left_budget),
            }
        };
        if left_w > 0 && !prefix_pending {
            hits.push(StatusBarHit {
                col_start: 0,
                col_end: left_w,
                action: StatusBarAction::OpenPicker,
            });
        }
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

const CARD_BG_RGB: (u8, u8, u8) = (11, 11, 14);
const CARD_SEL_RGB: (u8, u8, u8) = (28, 28, 38);
const CARD_BG: &str = "\x1b[0;48;2;11;11;14;38;2;236;236;241m";
const CARD_DIM: &str = "\x1b[0;48;2;11;11;14;38;2;124;124;134m";
const CARD_MUTED: &str = "\x1b[0;48;2;11;11;14;38;2;161;161;170m";
const CARD_BORDER: &str = "\x1b[0;48;2;11;11;14;38;2;49;49;64m";
const CARD_HEADER: &str = "\x1b[0;1;48;2;11;11;14;38;2;236;236;241m";
const CARD_ACCENT: &str = "\x1b[0;1;48;2;11;11;14;38;2;217;119;87m";
const CARD_WARN: &str = "\x1b[0;1;48;2;11;11;14;38;2;245;158;11m";
const CARD_SEL_BG: &str = "\x1b[0;1;48;2;28;28;38;38;2;244;244;248m";
const CARD_SEL_ACCENT: &str = "\x1b[0;1;48;2;28;28;38;38;2;217;119;87m";
const CARD_SEL_MUTED: &str = "\x1b[0;48;2;28;28;38;38;2;168;170;182m";
const CARD_BTN: &str = "\x1b[0;48;2;27;27;35;38;2;236;236;241m";
const CARD_DANGER: &str = "\x1b[0;1;48;2;153;38;46;38;2;255;242;242m";
const SCRIM_BG: &str = "\x1b[0;48;2;7;7;10m";

/// Height the session list asks for.
fn picker_height(row_count: usize) -> usize {
    (row_count + 7).clamp(9, 36)
}

pub(crate) fn picker_body_rows(pane_rows: usize, row_count: usize) -> usize {
    let desired_h = picker_height(row_count);
    let ch = pane_rows
        .saturating_sub(1)
        .min(desired_h)
        .max(5.min(pane_rows));
    let chrome = if ch >= 7 { 6 } else { 4 };
    ch.saturating_sub(chrome).max(1)
}

pub(crate) fn launcher_body_rows(pane_rows: usize) -> usize {
    let desired_h = LauncherItem::ALL.len() + 4;
    let ch = pane_rows
        .saturating_sub(1)
        .min(desired_h)
        .max(5.min(pane_rows));
    let chrome = if ch >= 6 { 4 } else { 3 };
    ch.saturating_sub(chrome).max(1)
}

pub(crate) fn help_body_rows(pane_rows: usize) -> usize {
    let desired_h = HELP_ENTRIES.len() + 4;
    let ch = pane_rows
        .saturating_sub(1)
        .min(desired_h)
        .max(5.min(pane_rows));
    let chrome = if ch >= 6 { 4 } else { 3 };
    ch.saturating_sub(chrome).max(1)
}

fn draw_overlay_into_lines(
    lines: &mut [String],
    view: Option<&WorkspaceView>,
    cols: usize,
    pane_rows: usize,
    phone: bool,
    overlay: &mut ActiveOverlay,
    frame_layout: &mut FrameLayout,
) {
    if cols < 16 || pane_rows < 5 {
        return;
    }
    if phone {
        phone::draw_sheet(lines, view, cols, overlay, frame_layout);
        return;
    }
    match overlay {
        ActiveOverlay::Picker(picker) => {
            render_picker(lines, view, cols, pane_rows, picker, frame_layout);
        }
        ActiveOverlay::Launcher(launcher) => {
            render_launcher(lines, view, cols, pane_rows, launcher, frame_layout);
        }
        ActiveOverlay::ConfirmClose { pane_id, label } => {
            render_confirm_close(lines, cols, pane_rows, pane_id, label, frame_layout);
        }
        ActiveOverlay::Help { scroll } => {
            render_help(lines, cols, pane_rows, scroll, frame_layout);
        }
        ActiveOverlay::Briefing(card) => {
            render_briefing(lines, cols, pane_rows, card, frame_layout);
        }
        // Only the phone's bar opens it.
        ActiveOverlay::Menu(_) => {}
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
        row.push_str(SCRIM_BG);
        row.extend(std::iter::repeat_n(' ', left_pad));
    }
    row.push_str(card_ansi);
    if right_pad > 0 {
        row.push_str(SCRIM_BG);
        row.extend(std::iter::repeat_n(' ', right_pad));
    }
    row.push_str("\x1b[0m");
    row
}

fn top_border(title: &str, right_tag: Option<&str>, w: usize) -> String {
    let inner = w.saturating_sub(2);
    let (rt, rtw) = match right_tag {
        Some(tag) if inner > text_width(tag) + 6 => {
            let (t, tw) = truncate_to_width(tag, inner / 2);
            (t, tw)
        }
        _ => (String::new(), 0),
    };
    let title_budget = inner.saturating_sub(rtw + 2 + usize::from(rtw > 0));
    let (t, tw) = truncate_to_width(title, title_budget);
    let dashes = inner.saturating_sub(1 + tw + rtw + usize::from(rtw > 0));
    let mut s = String::new();
    s.push_str(CARD_BORDER);
    s.push('╭');
    s.push('─');
    s.push_str(CARD_HEADER);
    s.push_str(&t);
    s.push_str(CARD_BORDER);
    s.extend(std::iter::repeat_n('─', dashes));
    if rtw > 0 {
        s.push_str(CARD_ACCENT);
        s.push_str(&rt);
        s.push_str(CARD_BORDER);
        s.push('─');
    }
    s.push('╮');
    s
}

fn divider_row(right_hint: Option<&str>, w: usize) -> String {
    let inner = w.saturating_sub(2);
    let (hint, hw) = match right_hint {
        Some(h) if inner > text_width(h) + 3 => {
            let (t, tw) = truncate_to_width(h, inner.saturating_sub(3));
            (t, tw)
        }
        _ => (String::new(), 0),
    };
    let left_dashes = inner.saturating_sub(hw + usize::from(hw > 0));
    let mut s = String::new();
    s.push_str(CARD_BORDER);
    s.push('├');
    s.extend(std::iter::repeat_n('─', left_dashes));
    if hw > 0 {
        s.push_str(CARD_DIM);
        s.push_str(&hint);
        s.push_str(CARD_BORDER);
        s.push('─');
    }
    s.push('┤');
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

/// How the rows of a session list share its width.
struct ListColumns {
    width: usize,
    two_lines: bool,
    /// Beside the panes, where the session in front is plain to see.
    docked: bool,
    /// Widths that line up the agents and their states, 0 where there is no room.
    agent: usize,
    state: usize,
}

impl ListColumns {
    fn new(entries: &[PickerEntry], width: usize, two_lines: bool) -> Self {
        let longest = |text: fn(&PickerEntry) -> &'static str| {
            entries
                .iter()
                .map(|e| text_width(text(e)))
                .max()
                .unwrap_or(0)
        };
        let agent = longest(|e| e.agent.display_name());
        let state = longest(|e| e.status.label());
        Self {
            width,
            two_lines,
            docked: false,
            agent: if width >= 46 { agent } else { 0 },
            state: if width >= 54 { state } else { 0 },
        }
    }
}

/// One drawn row of a session list, to be filled up to its width with `fill`.
struct ListRow {
    ansi: String,
    width: usize,
    fill: &'static str,
    /// The session it opens.
    pane_id: Option<String>,
}

fn list_row(
    row: &PickerRow,
    entries: &[PickerEntry],
    picker: &SessionPicker,
    columns: &ListColumns,
) -> ListRow {
    let mut ansi = String::new();
    let entry_idx = match row {
        PickerRow::Header { title, count } => {
            let waiting = title == WAITING_TITLE;
            let count = format!(" {count}");
            let width = push_styled_runs(
                &mut ansi,
                &[
                    (
                        if waiting { CARD_WARN } else { CARD_ACCENT },
                        if waiting { " ▲ " } else { " ▾ " },
                    ),
                    (CARD_HEADER, title),
                    (CARD_DIM, &count),
                ],
                columns.width,
            );
            return ListRow {
                ansi,
                width,
                fill: CARD_BG,
                pane_id: None,
            };
        }
        PickerRow::Session { entry_idx, .. }
        | PickerRow::Detail { entry_idx }
        | PickerRow::Space { entry_idx } => *entry_idx,
    };
    let e = &entries[entry_idx];
    let selected = entry_idx == picker.selected;
    let fill = if selected { CARD_SEL_BG } else { CARD_BG };
    let (bar, bar_style) = if selected {
        ("▎", CARD_SEL_ACCENT)
    } else {
        (" ", CARD_BG)
    };
    let width = if let PickerRow::Session { number, .. } = row {
        let two_lines = columns.two_lines;
        let mark = e.is_focused && !columns.docked;
        let bg_rgb = if selected { CARD_SEL_RGB } else { CARD_BG_RGB };
        let muted = if selected { CARD_SEL_MUTED } else { CARD_MUTED };
        let number = if *number <= 9 && picker.filter.is_empty() {
            format!("{number} ")
        } else {
            "· ".to_string()
        };
        let glyph = format!("{} ", status_glyph(e.status));
        let glyph_style = fg_on_bg(status_rgb(e.status, e.agent), bg_rgb, true);
        let agent_bold = selected || e.agent.is_ai_agent();
        let agent_style = fg_on_bg(agent_rgb(e.agent), bg_rgb, agent_bold);
        let agent = format!("{:<1$} ", e.agent.display_name(), columns.agent);
        let state = if columns.state > 0 {
            format!("{:<1$} ", e.status.label(), columns.state)
        } else if two_lines && !e.listed_as_waiting && e.agent.is_ai_agent() {
            e.status.label().to_string()
        } else {
            String::new()
        };
        // Out of its project's group, a session has to say where it belongs.
        let project = match (e.listed_as_waiting, two_lines) {
            (true, true) => e.project.clone(),
            (true, false) => format!("{} · ", e.project),
            _ => String::new(),
        };
        push_styled_runs(
            &mut ansi,
            &[
                (bar_style, bar),
                (muted, "  "),
                (muted, &number),
                (&glyph_style, &glyph),
                (&agent_style, &agent),
                (&glyph_style, &state),
                (fill, &project),
                (muted, if two_lines { "" } else { e.line_detail() }),
                (bar_style, if mark { " · active" } else { "" }),
            ],
            columns.width,
        )
    } else {
        let muted = if selected { CARD_SEL_MUTED } else { CARD_DIM };
        push_styled_runs(
            &mut ansi,
            &[
                (bar_style, bar),
                (muted, "      "),
                (muted, e.line_detail()),
            ],
            columns.width,
        )
    };
    ListRow {
        ansi,
        width,
        fill,
        pane_id: Some(e.pane_id.clone()),
    }
}

fn render_picker(
    lines: &mut [String],
    view: Option<&WorkspaceView>,
    cols: usize,
    pane_rows: usize,
    picker: &mut SessionPicker,
    frame_layout: &mut FrameLayout,
) {
    let entries = picker.entries(view);
    let rows = SessionPicker::rows(&entries, false);
    let desired_h = picker_height(rows.len());
    let (cx, cy, cw, ch) = card_rect(cols, pane_rows, 76, desired_h);
    let inner_w = cw.saturating_sub(2);
    let has_dividers = ch >= 7;
    let body_rows = ch.saturating_sub(if has_dividers { 6 } else { 4 }).max(1);
    picker.clamp_selection(entries.len(), body_rows, &rows);

    let right_pad = cols.saturating_sub(cx + cw);
    frame_layout.overlay_card = Some((cx, cy, cw, ch));

    // Top border with compact live summary on the right
    let title = format!(" Sessions ({}) ", entries.len());
    let (_, waiting, working, _) = view.map(|v| v.counts()).unwrap_or((0, 0, 0, 0));
    let summary = match (working, waiting) {
        (0, 0) => None,
        (w, 0) => Some(format!(" ● {w} ")),
        (0, b) => Some(format!(" ▲ {b} ")),
        (w, b) => Some(format!(" ● {w} · ▲ {b} ")),
    };
    lines[cy] = overlay_full_row(cx, &top_border(&title, summary.as_deref(), cw), right_pad);

    // Row 1: Filter bar
    let filter_row = cy + 1;
    let mut f_inner = String::new();
    let fw = if picker.filter.is_empty() {
        let prompt = if inner_w >= 44 {
            "Type to filter · 1-9 jump · tap row"
        } else {
            "Type to filter · 1-9"
        };
        push_styled_runs(
            &mut f_inner,
            &[(CARD_ACCENT, " / "), (CARD_DIM, prompt)],
            inner_w,
        )
    } else {
        let hint = if inner_w >= 40 { "  (^U clear)" } else { "" };
        push_styled_runs(
            &mut f_inner,
            &[
                (CARD_ACCENT, " / "),
                (CARD_HEADER, &picker.filter),
                (CARD_ACCENT, "▎"),
                (CARD_DIM, hint),
            ],
            inner_w,
        )
    };
    lines[filter_row] = overlay_full_row(cx, &framed_line(&f_inner, cw, fw, CARD_BG), right_pad);

    let body_start = if has_dividers {
        let above = picker.scroll;
        let above_hint = (above > 0).then(|| format!(" ▲ {above} above "));
        lines[cy + 2] = overlay_full_row(cx, &divider_row(above_hint.as_deref(), cw), right_pad);
        cy + 3
    } else {
        cy + 2
    };

    // Body rows
    let columns = ListColumns::new(&entries, inner_w, false);
    for vis in 0..body_rows {
        let screen_r = body_start + vis;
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

        let row = list_row(row_item, &entries, picker, &columns);
        lines[screen_r] = overlay_full_row(
            cx,
            &framed_line(&row.ansi, cw, row.width, row.fill),
            right_pad,
        );
        if let Some(pane_id) = row.pane_id {
            frame_layout.overlay_hits.push(OverlayHit {
                row: screen_r,
                col_start: cx + 1,
                col_end: cx + cw - 1,
                action: OverlayHitAction::SelectSession(pane_id),
            });
        }
    }

    if has_dividers {
        let below = rows.len().saturating_sub(picker.scroll + body_rows);
        let below_hint = (below > 0).then(|| format!(" ▼ {below} more "));
        lines[cy + ch - 3] =
            overlay_full_row(cx, &divider_row(below_hint.as_deref(), cw), right_pad);
    }

    // Footer buttons row
    let footer_row = cy + ch - 2;
    if footer_row < lines.len() {
        let buttons: [(&str, &str, OverlayHitAction); 5] = [
            (" + New ", CARD_BTN, OverlayHitAction::OpenLauncher),
            (" ✕ Close ", CARD_BTN, OverlayHitAction::AskCloseSelected),
            (" ? ", CARD_BTN, OverlayHitAction::OpenHelp),
            (" ← Detach ", CARD_BTN, OverlayHitAction::Detach),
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

fn launcher_glyph(item: LauncherItem) -> (&'static str, (u8, u8, u8)) {
    match item {
        LauncherItem::SpawnShell => ("❯", (161, 161, 170)),
        LauncherItem::SpawnAgent(a) => ("●", agent_rgb(a)),
        LauncherItem::SplitVertical => ("│", ACCENT_BG_RGB),
        LauncherItem::SplitHorizontal => ("─", ACCENT_BG_RGB),
    }
}

fn render_launcher(
    lines: &mut [String],
    view: Option<&WorkspaceView>,
    cols: usize,
    pane_rows: usize,
    launcher: &mut QuickLauncher,
    frame_layout: &mut FrameLayout,
) {
    let items = launcher.items();
    let desired_h = items.len() + 4;
    let (cx, cy, cw, ch) = card_rect(cols, pane_rows, 54, desired_h);
    let inner_w = cw.saturating_sub(2);
    let has_divider = ch >= 6;
    let body_rows = ch.saturating_sub(if has_divider { 4 } else { 3 }).max(1);
    launcher.clamp_scroll(body_rows);
    let right_pad = cols.saturating_sub(cx + cw);
    frame_layout.overlay_card = Some((cx, cy, cw, ch));

    let project = view
        .and_then(|v| v.focused_session())
        .map(|s| s.project.as_str())
        .unwrap_or("RULO");
    let title = format!(" New in {project} ");
    lines[cy] = overlay_full_row(cx, &top_border(&title, Some(" 1-8 "), cw), right_pad);

    for vis in 0..body_rows {
        let screen_r = cy + 1 + vis;
        if screen_r >= lines.len() {
            break;
        }
        let idx = launcher.scroll + vis;
        let Some(item) = items.get(idx) else {
            lines[screen_r] = overlay_full_row(cx, &framed_line("", cw, 0, CARD_BG), right_pad);
            continue;
        };
        let is_sel = idx == launcher.selected;
        let bg_rgb = if is_sel { CARD_SEL_RGB } else { CARD_BG_RGB };
        let fill = if is_sel { CARD_SEL_BG } else { CARD_BG };
        let muted = if is_sel { CARD_SEL_MUTED } else { CARD_DIM };
        let bar = if is_sel { "▎" } else { " " };
        let bar_style = if is_sel { CARD_SEL_ACCENT } else { CARD_BG };
        let (dot, dot_rgb) = launcher_glyph(*item);
        let dot_style = fg_on_bg(dot_rgb, bg_rgb, true);
        let label_style = fg_on_bg(
            if is_sel { (244, 244, 248) } else { dot_rgb },
            bg_rgb,
            is_sel || matches!(item, LauncherItem::SpawnAgent(_)),
        );
        let num = format!(" {}. ", idx + 1);
        let label = if inner_w >= 34 {
            format!("{:<12} ", item.label())
        } else {
            item.label().to_string()
        };
        let sub = if inner_w >= 34 { item.subtitle() } else { "" };
        let mut inner = String::new();
        let tw = push_styled_runs(
            &mut inner,
            &[
                (bar_style, bar),
                (muted, &num),
                (&dot_style, dot),
                (&dot_style, " "),
                (&label_style, &label),
                (muted, sub),
            ],
            inner_w,
        );
        lines[screen_r] = overlay_full_row(cx, &framed_line(&inner, cw, tw, fill), right_pad);
        frame_layout.overlay_hits.push(OverlayHit {
            row: screen_r,
            col_start: cx + 1,
            col_end: cx + cw - 1,
            action: OverlayHitAction::Launch(*item),
        });
    }

    if has_divider {
        let below = items.len().saturating_sub(launcher.scroll + body_rows);
        let hint = match (launcher.scroll > 0, below > 0) {
            (true, true) => Some(" ▲▼ scroll ".to_string()),
            (true, false) => Some(" ▲ more above ".to_string()),
            (false, true) => Some(format!(" ▼ {below} more ")),
            (false, false) => None,
        };
        lines[cy + ch - 3] = overlay_full_row(cx, &divider_row(hint.as_deref(), cw), right_pad);
    }

    let footer_row = cy + ch - 2;
    if footer_row < lines.len() {
        let buttons = [
            (" ≡ Sessions ", CARD_BTN, OverlayHitAction::OpenPicker),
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
    let (cx, cy, cw, ch) = card_rect(cols, pane_rows, 48, 6);
    let inner_w = cw.saturating_sub(2);
    let right_pad = cols.saturating_sub(cx + cw);
    frame_layout.overlay_card = Some((cx, cy, cw, ch));

    lines[cy] = overlay_full_row(cx, &top_border(" Close Pane? ", None, cw), right_pad);

    let msg = format!(" Close {label}?");
    let (t, tw) = truncate_to_width(&msg, inner_w);
    let inner = format!("{CARD_HEADER}{t}");
    lines[cy + 1] = overlay_full_row(cx, &framed_line(&inner, cw, tw, CARD_BG), right_pad);

    if ch >= 6 {
        let (sub, sw) = truncate_to_width(" Running process in this pane will end.", inner_w);
        let sub_inner = format!("{CARD_DIM}{sub}");
        lines[cy + 2] = overlay_full_row(cx, &framed_line(&sub_inner, cw, sw, CARD_BG), right_pad);
    }

    lines[cy + ch - 3] = overlay_full_row(cx, &divider_row(None, cw), right_pad);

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

fn render_briefing(
    lines: &mut [String],
    cols: usize,
    pane_rows: usize,
    card: &mut BriefingCard,
    frame_layout: &mut FrameLayout,
) {
    let (cx, cy, cw, ch) = card_rect(cols, pane_rows, 64, card.lines.len() + 4);
    let inner_w = cw.saturating_sub(2);
    let right_pad = cols.saturating_sub(cx + cw);
    let body_rows = ch.saturating_sub(3).max(1);
    card.scroll = card.scroll.min(card.lines.len().saturating_sub(body_rows));
    frame_layout.overlay_card = Some((cx, cy, cw, ch));

    let title = format!(" {} ", card.title());
    lines[cy] = overlay_full_row(cx, &top_border(&title, None, cw), right_pad);
    for vis in 0..body_rows {
        let row = cy + 1 + vis;
        if row >= lines.len() {
            break;
        }
        let mut inner = String::new();
        let width = match card.lines.get(card.scroll + vis) {
            None => 0,
            Some((kind, text)) => {
                let kind = format!(" {kind:<10}");
                let runs = [(CARD_ACCENT, kind.as_str()), (CARD_MUTED, text)];
                push_styled_runs(&mut inner, &runs, inner_w)
            }
        };
        lines[row] = overlay_full_row(cx, &framed_line(&inner, cw, width, CARD_BG), right_pad);
    }
    let footer_row = cy + ch - 2;
    if footer_row < lines.len() {
        let buttons = [(" Close ", CARD_BTN, OverlayHitAction::Dismiss)];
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
    scroll: &mut usize,
    frame_layout: &mut FrameLayout,
) {
    let desired_h = HELP_ENTRIES.len() + 4;
    let (cx, cy, cw, ch) = card_rect(cols, pane_rows, 64, desired_h);
    let inner_w = cw.saturating_sub(2);
    let has_divider = ch >= 6;
    let body_rows = ch.saturating_sub(if has_divider { 4 } else { 3 }).max(1);
    let max_scroll = HELP_ENTRIES.len().saturating_sub(body_rows);
    *scroll = (*scroll).min(max_scroll);
    let right_pad = cols.saturating_sub(cx + cw);
    frame_layout.overlay_card = Some((cx, cy, cw, ch));

    lines[cy] = overlay_full_row(
        cx,
        &top_border(" RULO Mirror Keys ", Some(" ^B "), cw),
        right_pad,
    );

    for vis in 0..body_rows {
        let screen_r = cy + 1 + vis;
        if screen_r >= lines.len() {
            break;
        }
        let Some(&(k, desc)) = HELP_ENTRIES.get(*scroll + vis) else {
            lines[screen_r] = overlay_full_row(cx, &framed_line("", cw, 0, CARD_BG), right_pad);
            continue;
        };
        let mut inner = String::new();
        let key_col = if inner_w >= 40 {
            format!(" {k:<17} ")
        } else {
            format!(" {k} ")
        };
        let tw = push_styled_runs(
            &mut inner,
            &[(CARD_ACCENT, &key_col), (CARD_MUTED, desc)],
            inner_w,
        );
        lines[screen_r] = overlay_full_row(cx, &framed_line(&inner, cw, tw, CARD_BG), right_pad);
    }

    if has_divider {
        let below = HELP_ENTRIES.len().saturating_sub(*scroll + body_rows);
        let hint = match (*scroll > 0, below > 0) {
            (true, true) => Some(" ▲▼ scroll ".to_string()),
            (true, false) => Some(" ▲ more above ".to_string()),
            (false, true) => Some(format!(" ▼ {below} more ")),
            (false, false) => None,
        };
        lines[cy + ch - 3] = overlay_full_row(cx, &divider_row(hint.as_deref(), cw), right_pad);
    }

    let footer_row = cy + ch - 2;
    if footer_row < lines.len() {
        let buttons = [
            (" ≡ Sessions ", CARD_BTN, OverlayHitAction::OpenPicker),
            (" + New ", CARD_BTN, OverlayHitAction::OpenLauncher),
            (" ← Detach ", CARD_BTN, OverlayHitAction::Detach),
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
    if inner_w > 2 {
        inner.push_str(CARD_BG);
        inner.push(' ');
        used = 1;
    }
    for (idx, (label, style, action)) in buttons.iter().enumerate() {
        let gap = usize::from(idx > 0);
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
    use rulo_core::ipc::CompactHyperlinkSpan;
    use rulo_core::workspace::{SplitDirection, SplitNode};

    pub(super) fn strip_escapes(s: &str) -> String {
        let mut out = String::new();
        let mut chars = s.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '\x1b' {
                if chars.peek() == Some(&']') {
                    while !matches!(chars.next(), None | Some('\x07' | '\\')) {}
                    continue;
                }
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
        let layout = ScreenLayout::compute(Some(&view), 60, 29, SplitViewMode::Auto);
        let mut overlay = None;
        let (out, fl) =
            Renderer::default().render(Some(&view), &layout, 60, 30, false, &mut overlay);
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
    fn a_pane_sized_by_the_desktop_shows_its_last_lines_and_cursor() {
        let rows: Vec<String> = (1..=40).map(|n| format!("row-{n:02}")).collect();
        let refs: Vec<&str> = rows.iter().map(String::as_str).collect();
        let mut snap = snapshot(&refs, 120);
        snap.cursor_visible = true;
        snap.cursor_row = 39;
        snap.cursor_col = 3;
        let view = view_with(snap);
        let layout = ScreenLayout::compute(Some(&view), 46, 17, SplitViewMode::Auto);
        let (out, _) = Renderer::default().render(Some(&view), &layout, 46, 18, false, &mut None);
        let plain = strip_escapes(&out);
        assert!(
            plain.contains("row-40") && plain.contains("row-24"),
            "{plain}"
        );
        assert!(!plain.contains("row-23"), "{plain}");
        assert!(
            out.contains("\x1b[17;4H\x1b[?25h"),
            "cursor not on the last row"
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
        let layout = ScreenLayout::compute(Some(&view), 81, 29, SplitViewMode::Auto);
        let mut overlay = None;
        let (out, fl) =
            Renderer::default().render(Some(&view), &layout, 81, 30, false, &mut overlay);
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
        let layout = ScreenLayout::compute(Some(&view), 70, 29, SplitViewMode::Auto);

        let mut overlay = Some(ActiveOverlay::Picker(SessionPicker::open_for(Some(&view))));
        let (_, fl) = Renderer::default().render(Some(&view), &layout, 70, 30, false, &mut overlay);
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
        let (_, fl) = Renderer::default().render(Some(&view), &layout, 70, 30, false, &mut overlay);
        assert!(
            fl.overlay_hits.iter().any(|h| h.action
                == OverlayHitAction::Launch(LauncherItem::SpawnAgent(AgentKind::Claude)))
        );
    }

    #[test]
    fn links_open_and_close_around_their_cells() {
        let mut snap = snapshot(&["see docs now", "plain"], 12);
        let mut link = |col_start, col_end, uri: &str| {
            snap.hyperlinks.push(CompactHyperlinkSpan {
                row: 0,
                col_start,
                col_end,
                uri: uri.into(),
                id: None,
            });
        };
        link(4, 7, "https://rulo.dev");
        link(9, 11, "file:///etc/hosts");
        let row = pane_row_slice(&snap, 0, 12);
        let docs = row.split("\x1b]8;;https://rulo.dev\x1b\\").nth(1).unwrap();
        assert!(docs.starts_with("docs\x1b]8;;\x1b\\"), "{row:?}");
        assert!(!row.contains("file:"), "{row:?}");
        // Cut by the edge of the screen, a link still closes.
        assert!(pane_row_slice(&snap, 0, 6).contains("do\x1b]8;;\x1b\\"));
        assert!(!pane_row_slice(&snap, 1, 12).contains("\x1b]8"));
    }

    #[test]
    fn the_window_title_follows_the_focused_session() {
        let mut view = view_with(snapshot(&["abc"], 10));
        let layout = ScreenLayout::compute(Some(&view), 40, 2, SplitViewMode::Auto);
        let mut r = Renderer::default();
        let (out, _) = r.render(Some(&view), &layout, 40, 3, false, &mut None);
        assert!(
            out.contains("\x1b]2;● RULO · Claude Code · Working\x07"),
            "{out:?}"
        );
        view.sessions[0].status = AgentStatus::Blocked;
        let (out, _) = r.render(Some(&view), &layout, 40, 3, false, &mut None);
        assert!(
            out.contains("\x1b]2;▲ RULO · Claude Code · Waiting\x07"),
            "{out:?}"
        );
    }

    #[test]
    fn a_notice_takes_the_bar_for_a_moment() {
        let view = view_with(snapshot(&["abc"], 10));
        let layout = ScreenLayout::compute(Some(&view), 80, 29, SplitViewMode::Auto);
        let mut r = Renderer {
            notice: Some("Copy sent · 3 lines".into()),
            ..Default::default()
        };
        let (out, fl) = r.render(Some(&view), &layout, 80, 30, false, &mut None);
        assert!(out.contains("Copy sent · 3 lines"));
        assert!(fl.status_hits.is_empty());
        r.notice = None;
        let (out, fl) = r.render(Some(&view), &layout, 80, 30, false, &mut None);
        assert!(!out.contains("Copy sent") && !fl.status_hits.is_empty());

        r.notice = Some("Copy sent · 3 lines".into());
        let layout = ScreenLayout::compute(Some(&view), 46, 38, SplitViewMode::Auto);
        let (out, fl) = r.render(Some(&view), &layout, 46, 40, false, &mut None);
        assert!(out.contains("Copy sent"));
        let back = StatusBarAction::OpenPicker;
        assert!(fl.status_hits.iter().any(|h| h.action == back));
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

    #[test]
    fn every_overlay_frames_all_rows_without_bleed_through_at_all_sizes() {
        let bleed_lines: Vec<&str> = vec!["BLEED_MARKER_0123456789_BLEED_MARKER"; 24];
        let view = view_with(snapshot(&bleed_lines, 80));

        for (cols, rows) in [(80usize, 24usize), (38, 18), (56, 8)] {
            let (pc, pr) = pane_size(cols, rows);
            let layout = ScreenLayout::compute(Some(&view), pc, pr, SplitViewMode::Auto);
            let overlays: [(&str, ActiveOverlay); 5] = [
                (
                    "picker",
                    ActiveOverlay::Picker(SessionPicker::open_for(Some(&view))),
                ),
                (
                    "launcher",
                    ActiveOverlay::Launcher(QuickLauncher::default()),
                ),
                (
                    "confirm_close",
                    ActiveOverlay::ConfirmClose {
                        pane_id: "p1".into(),
                        label: "Claude · RULO".into(),
                    },
                ),
                ("help", ActiveOverlay::Help { scroll: 0 }),
                (
                    "briefing",
                    ActiveOverlay::Briefing(BriefingCard {
                        pane_id: "p1".into(),
                        away_secs: 2520,
                        lines: vec![
                            ("Needs you", "Allow the benchmark? ".repeat(6)),
                            ("Done", "Fewer allocations".into()),
                        ],
                        scroll: 0,
                    }),
                ),
            ];
            for (name, mut ov) in overlays {
                let mut lines: Vec<String> = (0..pr)
                    .map(|r| {
                        render_pane_row(
                            Some(&view),
                            &layout,
                            &pane_tops(Some(&view), &layout),
                            r,
                            cols,
                        )
                    })
                    .collect();
                let mut fl = FrameLayout::default();
                draw_overlay_into_lines(&mut lines, Some(&view), cols, pr, false, &mut ov, &mut fl);
                let (cx, cy, cw, ch) = fl.overlay_card.expect("card bounds");
                assert!(cy + ch <= pr, "{name} overflows {cols}x{rows}");

                for (r, row_str) in lines.iter().enumerate().skip(cy).take(ch) {
                    let plain = strip_escapes(row_str);
                    assert!(
                        !plain.contains("BLEED"),
                        "{name} ({cols}x{rows}) row {r} leaked underlying pane text: {plain:?}"
                    );
                    assert_eq!(
                        text_width(&plain),
                        cols,
                        "{name} ({cols}x{rows}) row {r} width mismatch: {plain:?}"
                    );
                    let chars: Vec<char> = plain.chars().collect();
                    let left_ch = chars[cx];
                    let right_ch = chars[cx + cw - 1];
                    if r == cy {
                        assert_eq!((left_ch, right_ch), ('╭', '╮'), "{name} top {cols}x{rows}");
                    } else if r == cy + ch - 1 {
                        assert_eq!(
                            (left_ch, right_ch),
                            ('╰', '╯'),
                            "{name} bottom {cols}x{rows}"
                        );
                    } else {
                        assert!(
                            matches!((left_ch, right_ch), ('│', '│') | ('├', '┤')),
                            "{name} mid row {r} ({cols}x{rows}) bad border ({left_ch:?}, {right_ch:?})"
                        );
                    }
                }
            }
        }
    }

    fn bar(view: &WorkspaceView, cols: usize) -> (String, Vec<StatusBarHit>) {
        let layout = ScreenLayout::compute(Some(view), cols, 20, SplitViewMode::Auto);
        let (line, hits) = status_row(Some(view), &layout, cols, false, 0, false, None);
        (strip_escapes(&line), hits)
    }

    #[test]
    fn a_long_project_shortens_before_its_state_leaves_the_bar() {
        let mut view = view_with(snapshot(&["x"], 64));
        view.sessions[0].project = "a-very-long-project-name-that-never-fits-in-here".into();
        let (text, _) = bar(&view, 62);
        assert!(text.contains("… · Working"), "{text}");
        assert_eq!(text_width(&text), 62);
        let (text, _) = bar(&view, 130);
        assert!(text.contains('◂') && text.contains('?') && text.contains("Claude Code"));
    }

    #[test]
    fn the_waiting_badge_counts_the_other_sessions() {
        let mut view = view_with(snapshot(&["x"], 46));
        view.sessions[0].status = AgentStatus::Blocked;
        assert!(bar(&view, 64).0.contains("!1"));
        view.sessions[1].status = AgentStatus::Idle;
        let (text, _) = bar(&view, 64);
        assert!(!text.contains('!') && text.contains("Waiting"), "{text}");
    }

    #[test]
    fn launcher_scrolls_to_bottom_items_on_short_landscape_screens() {
        let view = view_with(snapshot(&["x"], 56));
        let layout = ScreenLayout::compute(Some(&view), 56, 7, SplitViewMode::Auto);
        let launcher = QuickLauncher {
            selected: LauncherItem::ALL.len() - 1,
            ..Default::default()
        };
        let mut overlay = Some(ActiveOverlay::Launcher(launcher));
        let (_, fl) = Renderer::default().render(Some(&view), &layout, 56, 8, false, &mut overlay);
        assert!(
            fl.overlay_hits
                .iter()
                .any(|h| h.action == OverlayHitAction::Launch(LauncherItem::SplitHorizontal)),
            "bottom launcher item unreachable on short screen: {:?}",
            fl.overlay_hits
        );
    }

    fn wide(view: &WorkspaceView, r: &mut Renderer, overlay: Option<ActiveOverlay>) -> FrameLayout {
        let (cols, rows) = (140, 20);
        let left = r.side.width(cols, rows);
        let layout = ScreenLayout::compute(Some(view), cols - left, rows - 1, SplitViewMode::Auto)
            .beside(left);
        r.render(Some(view), &layout, cols, rows, false, &mut { overlay })
            .1
    }

    #[test]
    fn a_wide_terminal_keeps_the_sessions_beside_the_panes() {
        let side = Side::default();
        assert_eq!(side.width(111, 30), 0, "the panes keep 80 columns");
        assert_eq!(side.width(112, 30), 32);

        let mut view = view_with(snapshot(&["hello pane"; 19], 108));
        view.sessions[0].status_detail = "Running tests".into();
        let mut r = Renderer::default();
        let hits = wide(&view, &mut r, None);
        let text: Vec<String> = r.prev_rows.iter().map(|l| strip_escapes(l)).collect();
        assert!(text[0].starts_with(" Sessions 2"), "{:?}", text[0]);
        for row in &text[..19] {
            assert_eq!(
                row.chars().position(|c| "│┤".contains(c)),
                Some(31),
                "{row:?}"
            );
            assert_eq!(
                row.chars().skip(32).take(10).collect::<String>(),
                "hello pane"
            );
        }
        let all = text.join("\n");
        assert!(all.contains("Claude Code Working") && all.contains("Running tests"));
        let opens = |action: &OverlayHitAction| {
            hits.side_hits
                .iter()
                .filter(|h| h.action == *action)
                .count()
        };
        assert_eq!(opens(&OverlayHitAction::SelectSession("p2".into())), 2);
        assert_eq!(opens(&OverlayHitAction::OpenPicker), 1);
    }

    #[test]
    fn filtering_a_docked_list_leaves_the_panes_in_view() {
        let view = view_with(snapshot(&["hello pane"; 19], 108));
        let mut r = Renderer::default();
        let mut picker = SessionPicker::open_for(Some(&view));
        picker.filter = "codex".into();
        let hits = wide(&view, &mut r, Some(ActiveOverlay::Picker(picker)));
        let text: Vec<String> = r.prev_rows.iter().map(|l| strip_escapes(l)).collect();
        assert!(text[0].starts_with(" / codex▎"));
        assert!(text[..19].iter().all(|row| row.contains("hello pane")));
        assert!(
            !text.join("\n").contains(WAITING_TITLE),
            "rows keep their place"
        );
        assert_eq!(hits.overlay_card, Some((0, 0, 32, 19)));
        assert_eq!(hits.overlay_hits.len(), 2);

        // The other cards open over the panes, and their buttons are where they are drawn.
        let hits = wide(&view, &mut r, Some(ActiveOverlay::Help { scroll: 0 }));
        assert!(strip_escapes(&r.prev_rows[0]).starts_with(" Sessions 2"));
        assert!(hits.overlay_card.unwrap().0 > 32);
        assert!(hits.overlay_hits.iter().all(|h| h.col_start > 32));
    }

    #[test]
    fn the_list_lines_up_whatever_the_agents_are_called() {
        let view = view_with(snapshot(&["x"], 100));
        let mut r = Renderer::default();
        let mut overlay = Some(ActiveOverlay::Picker(SessionPicker::open_for(Some(&view))));
        let layout = ScreenLayout::compute(Some(&view), 100, 29, SplitViewMode::Auto);
        r.render(Some(&view), &layout, 100, 30, false, &mut overlay);
        let text: Vec<String> = r.prev_rows.iter().map(|l| strip_escapes(l)).collect();
        let column = |label: &str| {
            // The last one above the bar: the first may be a group's title.
            let row = text[..29].iter().rfind(|l| l.contains(label)).unwrap();
            row[..row.find(label).unwrap()].chars().count()
        };
        assert_eq!(column("Working"), column("Waiting "));
    }

    #[test]
    fn all_chrome_glyphs_are_unambiguously_single_cell_wide() {
        for ch in "≡◂▸▾▎●▲▼✓✕○❯⊞▢╭╮╰╯│─├┤←↓".chars()
        {
            assert_eq!(
                ch.width(),
                Some(1),
                "glyph {ch:?} (U+{:04X}) must be 1 cell wide to avoid Mosh/iOS border drift",
                ch as u32
            );
        }
    }
}
