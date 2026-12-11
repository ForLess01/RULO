use crate::glyphs::{FontFace, GlyphAtlas};
use crate::icons::{IconAtlas, IconId};
use crate::path_preview::{DetectedPath, FilePreviewData};
use crate::renderer::DrawList;
use crate::warp_prompt::{CommandHistory, WarpPromptState, WarpPromptStore};
use rulo_agents::{format_duration, AgentKind, AgentStatus};
use std::collections::HashSet;
use rulo_core::{
    AppConfig, CompactPaneSnapshot, QuotaRingMode, QuotaView, Rect, Rgba, SessionFilter,
    SessionView, SplitDirection, TerminalInputMode, Theme, WorkspaceView,
};

pub const TOPBAR_H: f32 = 38.0;
/// Minimized/compact left sidebar rail width (~18% of 260px — adapts all controls cleanly).
pub const SIDEBAR_COMPACT_W: f32 = 48.0;

/// Authentic Nerd Font hardware telemetry & settings symbols from bundled `SymbolsNerdFontMono-Regular.ttf`:
/// - `nf-oct-cpu` (`U+F4BC`): square CPU processor die with pins
/// - `nf-fa-memory` (`U+EFC5`): RAM DIMM module stick with memory chips & pins
/// - `nf-md-expansion_card` (`U+F08AE`): PCIe GPU graphics card with fan
/// - `nf-fa-thermometer_half` (`U+F2C9`): SoC thermal sensor temperature
const NF_CPU: char = '\u{f4bc}';
const NF_RAM: char = '\u{efc5}';
const NF_GPU: char = '\u{f08ae}';
const NF_TEMP: char = '\u{f2c9}';
const NF_GIT_BRANCH: char = '\u{f418}';

// Settings panel Nerd Font icons
const NF_GEAR: char = '\u{f013}';
const NF_COLUMNS: char = '\u{f0db}';
const NF_BELL: char = '\u{f0f3}';
const NF_KEYBOARD: char = '\u{f11c}';
const NF_FONT: char = '\u{f031}';
const NF_TEXT_HEIGHT: char = '\u{f034}';
const NF_SIDEBAR_W: char = '\u{f0c9}';
const NF_TERMINAL: char = '\u{f120}';
const NF_RING: char = '\u{f111}';
const NF_SLIDERS: char = '\u{f1de}';
const NF_MOUSE: char = '\u{f245}';
const NF_COPY: char = '\u{f0c5}';
const NF_BORDER: char = '\u{f2d0}';
const NF_VOLUME: char = '\u{f028}';
const NF_REPEAT: char = '\u{f01e}';
const NF_MUSIC: char = '\u{f001}';
const NF_PLAY: char = '\u{f04b}';
const NF_RESET: char = '\u{f0e2}';
const NF_BOLT: char = '\u{f0e7}';

#[derive(Debug, Clone)]
pub struct UiChromeState {
    /// True = full expanded sidebar (`sidebar_width`), False = minimized compact icon rail (`SIDEBAR_COMPACT_W`).
    pub sidebar_expanded: bool,
    pub sidebar_width: f32,
    pub sidebar_dragging: bool,
    /// False (default, Herdr Spaces style): top tab bar shows only tabs of the active Space.
    /// True: top tab bar shows tabs across all Spaces.
    pub show_all_tabs: bool,
    pub filter: SessionFilter,
    pub search_query: String,
    pub search_focused: bool,
    /// Smooth -1.0..=1.0 split for the full-width single-row [New session | Search] bar:
    ///   0.0 = 50/50 resting icons, -1.0 = New session expanded, +1.0 = Search expanded.
    pub action_split: f32,
    pub archived_expanded: bool,
    /// Project ids (Space id, or project name for orphans) whose session rows are collapsed.
    pub collapsed_projects: HashSet<String>,
    pub sidebar_scroll: f32,
}

impl UiChromeState {
    pub fn new(sidebar_width: f32) -> Self {
        Self {
            sidebar_expanded: true,
            sidebar_width,
            sidebar_dragging: false,
            show_all_tabs: false,
            filter: SessionFilter::All,
            search_query: String::new(),
            search_focused: false,
            action_split: 0.0,
            archived_expanded: false,
            collapsed_projects: HashSet::new(),
            sidebar_scroll: 0.0,
        }
    }

    pub fn effective_sidebar_width(&self, window_w: f32) -> f32 {
        if self.sidebar_expanded {
            self.sidebar_width.clamp(190.0, (window_w * 0.45).max(200.0))
        } else {
            SIDEBAR_COMPACT_W
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsTab {
    General,
    Panes,
    Notifications,
    Shortcuts,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct AppResourceMetrics {
    pub gui_rss_bytes: u64,
    pub gui_cpu_percent: f32,
    pub gpu_percent: f32,
    pub gpu_vram_bytes: u64,
    pub temp_celsius: Option<f32>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum HitTarget {
    TitlebarDrag,
    AppMetrics,
    SidebarToggle,
    SidebarResize,
    NewSessionBtn,
    SearchBox,
    FilterAll,
    FilterWaiting,
    FilterWorking,
    FilterCycle,
    SelectProject(Option<String>),
    NewProjectBtn,
    ToggleProjectGroup(String),
    SessionRow(String),
    ArchiveSession(String),
    ArchivedToggle,
    Tab(usize),
    NewTabBtn,
    SplitVertBtn,
    SplitHorizBtn,
    QuickAgent(AgentKind),
    SoundToggleBtn,
    NotifyTestBtn,
    Pane(String),
    Divider {
        path: Vec<bool>,
        direction: SplitDirection,
        container_rect: Rect,
    },
    JumpToBottom(String),
    WarpDock(String),
    // Settings Modal
    SettingsBackdrop,
    SettingsCard,
    SettingsClose,
    SettingsTabSelect(SettingsTab),
    SettingsCycleFont,
    SettingsFontDec,
    SettingsFontInc,
    SettingsSidebarDec,
    SettingsSidebarInc,
    SettingsInputClassic,
    SettingsInputWarp,
    SettingsQuotaRemaining,
    SettingsQuotaUsed,
    // Panes Settings
    SettingsDimDec,
    SettingsDimInc,
    SettingsToggleFocusMouse,
    SettingsToggleCopySelect,
    SettingsToggleActiveBorder,
    SettingsPaddingDec,
    SettingsPaddingInc,
    // Notifications Settings
    SettingsToggleNotify,
    SettingsToggleSound,
    SettingsVolDec,
    SettingsVolInc,
    SettingsRepeatDec,
    SettingsRepeatInc,
    SettingsCycleAgentSound(AgentKind),
    SettingsPreviewAgentSound(AgentKind),
    SettingsToggleComplete,
    SettingsToggleBlocked,
    SettingsToggleFailed,
    // Shortcuts Settings
    SettingsStartRebind(String),
    SettingsResetShortcuts,
    // Hover File Preview Popover
    PreviewCard,
    PreviewCopyContent,
    PreviewCopyPath,
    PreviewOpenFinder,
}

const FLAG_BOLD: u8 = 1 << 0;
const FLAG_ITALIC: u8 = 1 << 1;
const FLAG_UNDERLINE: u8 = 1 << 2;
const FLAG_WIDE: u8 = 1 << 4;
const FLAG_WIDE_SPACER: u8 = 1 << 5;

/// Intersection of two rects, or `None` when they do not overlap with positive area.
fn intersect_rect(a: Rect, b: Rect) -> Option<Rect> {
    let x0 = a.x.max(b.x);
    let y0 = a.y.max(b.y);
    let x1 = (a.x + a.w).min(b.x + b.w);
    let y1 = (a.y + a.h).min(b.y + b.h);
    if x1 > x0 && y1 > y0 {
        Some(Rect::new(x0, y0, x1 - x0, y1 - y0))
    } else {
        None
    }
}

/// Pushes a hit region clipped to `clip` so scrolled-out list rows never steal hits
/// from widgets drawn above the list. Skipped entirely when fully clipped.
fn push_hit_clipped(hits: &mut Vec<HitRegion>, rect: Rect, clip: Rect, target: HitTarget) {
    if let Some(rect) = intersect_rect(rect, clip) {
        hits.push(HitRegion { rect, target });
    }
}

/// Width in cells of the terminal cursor: double when the cell under it is a wide glyph.
fn cursor_cell_span(flags: u8) -> usize {
    if flags & FLAG_WIDE != 0 {
        2
    } else {
        1
    }
}

/// Terminal font face for a cell's style flags (bold-italic has its own face).
fn terminal_face(flags: u8) -> FontFace {
    crate::glyphs::term_face(flags & FLAG_BOLD != 0, flags & FLAG_ITALIC != 0)
}

/// Rect and style of the terminal cursor for a shape.
struct CursorDraw {
    rect: Rect,
    /// Filled shape vs outline-only.
    filled: bool,
    radius: f32,
}

/// Cursor geometry per shape. `w` is the cursor cell span width (double on wide glyphs).
/// An unfocused terminal always shows the hollow block outline.
fn cursor_draw(
    shape: rulo_core::terminal::CursorShapeKind,
    focused: bool,
    x: f32,
    y: f32,
    w: f32,
    cell_h: f32,
) -> CursorDraw {
    use rulo_core::terminal::CursorShapeKind as K;
    let block = Rect::new(x, y + 1.0, w.max(2.0), cell_h - 2.0);
    if !focused {
        return CursorDraw { rect: block, filled: false, radius: 1.5 };
    }
    match shape {
        K::Block => CursorDraw { rect: block, filled: true, radius: 1.5 },
        K::HollowBlock => CursorDraw { rect: block, filled: false, radius: 1.5 },
        K::Underline => CursorDraw {
            rect: Rect::new(x, y + cell_h - 3.0, w.max(2.0), 2.0),
            filled: true,
            radius: 0.0,
        },
        K::Beam => CursorDraw {
            rect: Rect::new(x, y + 1.0, 2.0, cell_h - 2.0),
            filled: true,
            radius: 0.0,
        },
    }
}

/// First column of a selection row; a start on a wide-glyph spacer moves left onto the glyph.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PillText {
    LabelAndCount,
    CountOnly,
}

const PILL_ICON_SIZE: f32 = 12.5;
const PILL_ICON_GAP: f32 = 5.0;
const PILL_PAD: f32 = 8.0;

/// What a status filter pill shows. The animated icon (hourglass, walker) always stays;
/// the word ("Waiting") is dropped first when the pill is too narrow, keeping the count.
fn filter_pill_content(pill_w: f32, label_and_count_w: f32, _count_w: f32) -> (bool, PillText) {
    if PILL_ICON_SIZE + PILL_ICON_GAP + label_and_count_w + PILL_PAD <= pill_w {
        (true, PillText::LabelAndCount)
    } else {
        (true, PillText::CountOnly)
    }
}

/// Lays out IME preedit text from the cursor: each char with its cell offset, plus the
/// total width in cells (wide CJK chars take two cells).
fn preedit_layout(text: &str) -> (Vec<(char, usize)>, usize) {
    let mut col = 0;
    let mut out = Vec::with_capacity(text.chars().count());
    for ch in text.chars() {
        out.push((ch, col));
        col += crate::warp_prompt::char_cells(ch);
    }
    (out, col)
}

fn selection_start_col(sc: usize, start_flags: u8) -> usize {
    if sc > 0 && start_flags & FLAG_WIDE_SPACER != 0 {
        sc - 1
    } else {
        sc
    }
}

#[derive(Debug, Clone)]
pub struct HitRegion {
    pub rect: Rect,
    pub target: HitTarget,
}

pub struct HoverPreviewView<'a> {
    pub detected: &'a DetectedPath,
    pub data: &'a FilePreviewData,
    pub anchor_rect: Rect,
}

#[derive(Debug, Clone)]
pub struct WarpDockLayout {
    pub pane_id: String,
    pub text_origin_x: f32,
    pub text_origin_y: f32,
    pub max_cols: usize,
    pub scroll_line: usize,
}

pub struct UiFrameOutput {
    pub hit_regions: Vec<HitRegion>,
    pub sidebar_list_rect: Option<Rect>,
    pub action_row_rects: Option<(Rect, Rect)>,
    pub tab_rects: Vec<(usize, Rect)>,
    pub session_row_rects: Vec<(String, String, Rect)>,
    pub filter_anim_interval_ms: Option<u64>,
    pub main_rect: Rect,
    pub pane_rects: Vec<(String, Rect)>,
    /// Per-pane `(pane_id, output_rect, origin_y)` for pixel-accurate hit-testing in Classic & Warp modes.
    pub pane_output_layouts: Vec<(String, Rect, f32)>,
    pub warp_dock_layouts: Vec<WarpDockLayout>,
    pub pane_sizes: Vec<(String, usize, usize)>,
    pub preview_popover_rect: Option<Rect>,
}

#[allow(clippy::too_many_arguments)]
pub fn build_ui_frame(
    dl: &mut DrawList,
    view: &WorkspaceView,
    chrome: &UiChromeState,
    config: &AppConfig,
    theme: &Theme,
    atlas: &mut GlyphAtlas,
    icons: &IconAtlas,
    width: f32,
    height: f32,
    mouse_pos: (f32, f32),
    window_focused: bool,
    settings_open: bool,
    settings_tab: SettingsTab,
    capturing_shortcut: Option<&str>,
    settings_scroll: f32,
    selection: Option<(&str, (usize, usize), (usize, usize))>,
    hover_preview: Option<HoverPreviewView<'_>>,
    hovered_url: Option<(&str, usize, usize, usize)>,
    toast: Option<&str>,
    anim_time_secs: f32,
    dragging_tab: Option<(usize, f32)>,
    dragging_session: Option<(&str, f32)>,
    app_metrics: AppResourceMetrics,
    warp_prompts: &WarpPromptStore,
    ime_preedit: Option<&str>,
) -> UiFrameOutput {
    dl.clear();
    let mut hits: Vec<HitRegion> = Vec::with_capacity(80);
    let mut deferred_tooltip: Option<(Rect, String, String)> = None;
    let (mx, my) = mouse_pos;

    let sidebar_w = chrome.effective_sidebar_width(width);

    // 1. Base Surfaces — Left Sidebar + Right Outer Chrome Canvas + Rounded Terminal Container
    dl.rect(Rect::new(0.0, 0.0, width, height), theme.topbar_bg, None);
    dl.rect(
        Rect::new(0.0, TOPBAR_H, sidebar_w, (height - TOPBAR_H).max(0.0)),
        theme.sidebar_bg,
        None,
    );

    let card_margin_x = 8.0;
    let card_margin_bot = 8.0;
    let term_card_rect = Rect::new(
        sidebar_w + card_margin_x,
        TOPBAR_H,
        (width - sidebar_w - card_margin_x * 2.0).max(1.0),
        (height - TOPBAR_H - card_margin_bot).max(1.0),
    );
    let main_rect = Rect::new(
        term_card_rect.x + 2.0,
        term_card_rect.y + 2.0,
        (term_card_rect.w - 4.0).max(1.0),
        (term_card_rect.h - 4.0).max(1.0),
    );

    // 1px Hairline Chrome Dividers (sidebar header hairline + draggable right seam)
    dl.rect(
        Rect::new(0.0, TOPBAR_H - 1.0, sidebar_w, 1.0),
        theme.border,
        None,
    );
    let sidebar_border_grab = Rect::new(sidebar_w - 4.0, 0.0, 8.0, height);
    let sidebar_border_active =
        chrome.sidebar_dragging || (!settings_open && sidebar_border_grab.contains(mx, my));
    dl.rect(
        Rect::new(
            sidebar_w - if sidebar_border_active { 1.5 } else { 1.0 },
            0.0,
            if sidebar_border_active { 2.0 } else { 1.0 },
            height,
        ),
        if sidebar_border_active {
            theme.accent_orange.with_alpha(0.75)
        } else {
            theme.border
        },
        None,
    );

    // 2. Top Bar — Drag region & Sidebar Toggle (centered in compact rail when minimized!)
    let topbar_cy = (TOPBAR_H - 1.0) * 0.5;
    hits.push(HitRegion {
        rect: Rect::new(0.0, 0.0, width, TOPBAR_H),
        target: HitTarget::TitlebarDrag,
    });

    let toggle_x = if chrome.sidebar_expanded {
        10.0
    } else {
        ((sidebar_w - 1.0 - 26.0) * 0.5).round()
    };
    let toggle_rect = Rect::new(toggle_x, topbar_cy - 12.0, 26.0, 24.0);
    if !settings_open && toggle_rect.contains(mx, my) {
        dl.rounded_rect(
            toggle_rect,
            6.0,
            theme.pill_hover_bg,
            Rgba::new(0.0, 0.0, 0.0, 0.0),
            0.0,
            None,
        );
    }
    dl.icon_centered(
        icons,
        toggle_rect.x + toggle_rect.w * 0.5,
        topbar_cy,
        15.0,
        IconId::Sidebar,
        if !settings_open && toggle_rect.contains(mx, my) {
            1.0
        } else {
            0.85
        },
        None,
    );
    hits.push(HitRegion {
        rect: toggle_rect,
        target: HitTarget::SidebarToggle,
    });

    // Live RULO overall resource telemetry (CPU, RAM, GPU):
    // - When sidebar is expanded: sits in the top-left sidebar titlebar.
    // - When sidebar is minimized: moves seamlessly into the topbar just left of the right-side controls
    //   so the overall KPIs remain visible at all times without crowding the 48px compact rail.
    let base_right_controls_w = 104.0f32;
    let mut right_controls_w = base_right_controls_w;
    let (metrics_avail_right, metrics_avail_w) = if chrome.sidebar_expanded {
        let avail_left = toggle_rect.x + toggle_rect.w + 6.0;
        let avail_right = sidebar_w - 8.0;
        (avail_right, (avail_right - avail_left).max(0.0))
    } else {
        let avail_right = width - base_right_controls_w - 6.0;
        let min_tabs_reserve = term_card_rect.x + 12.0 + 140.0;
        (avail_right, (avail_right - min_tabs_reserve).max(0.0))
    };

    if metrics_avail_w >= 82.0 {
        let rulo_cpu = app_metrics.gui_cpu_percent + view.daemon_cpu_percent;
        let rulo_rss = app_metrics
            .gui_rss_bytes
            .saturating_add(view.daemon_rss_bytes);
        let gpu_pct = app_metrics.gpu_percent;
        let sessions_rss: u64 = view
            .sessions
            .iter()
            .filter(|s| !s.archived)
            .map(|s| s.rss_bytes)
            .fold(0u64, |acc, v| acc.saturating_add(v));
        let sessions_cpu: f32 = view
            .sessions
            .iter()
            .filter(|s| !s.archived)
            .map(|s| s.cpu_percent)
            .sum();

        let cpu_val = format_cpu_compact(rulo_cpu);
        let ram_val = format_mem_compact(rulo_rss);
        let gpu_val = format_cpu_compact(gpu_pct);
        let temp_opt = app_metrics.temp_celsius;
        let temp_val = temp_opt
            .map(|t| format!("{:.0}°", t.round()))
            .unwrap_or_default();

        let cpu_gw = atlas.get_or_rasterize(FontFace::UiTiny, NF_CPU).advance;
        let ram_gw = atlas.get_or_rasterize(FontFace::UiTiny, NF_RAM).advance;
        let gpu_gw = atlas.get_or_rasterize(FontFace::UiTiny, NF_GPU).advance;
        let temp_gw = atlas.get_or_rasterize(FontFace::UiTiny, NF_TEMP).advance;
        let cpu_vw = atlas.measure_text(FontFace::UiTiny, &cpu_val);
        let ram_vw = atlas.measure_text(FontFace::UiTiny, &ram_val);
        let gpu_vw = atlas.measure_text(FontFace::UiTiny, &gpu_val);
        let temp_vw = if temp_opt.is_some() {
            atlas.measure_text(FontFace::UiTiny, &temp_val)
        } else {
            0.0
        };

        let icon_gap = 3.0f32;
        let item_gap = 9.0f32;
        let tight_gap = 6.0f32;
        let seg_cpu_w = cpu_gw + icon_gap + cpu_vw;
        let seg_ram_w = ram_gw + icon_gap + ram_vw;
        let seg_gpu_w = gpu_gw + icon_gap + gpu_vw;
        let seg_temp_w = if temp_opt.is_some() {
            temp_gw + icon_gap + temp_vw
        } else {
            0.0
        };

        let all4_w = seg_cpu_w + item_gap + seg_ram_w + item_gap + seg_gpu_w + item_gap + seg_temp_w;
        let all4_tight_w =
            seg_cpu_w + tight_gap + seg_ram_w + tight_gap + seg_gpu_w + tight_gap + seg_temp_w;
        let all3_w = seg_cpu_w + item_gap + seg_ram_w + item_gap + seg_gpu_w;
        let all3_tight_w = seg_cpu_w + tight_gap + seg_ram_w + tight_gap + seg_gpu_w;
        let two_w = seg_cpu_w + item_gap + seg_ram_w;

        let (show_gpu, show_temp, gap, content_w) = if temp_opt.is_some() && all4_w + 12.0 <= metrics_avail_w {
            (true, true, item_gap, all4_w)
        } else if temp_opt.is_some() && all4_tight_w + 10.0 <= metrics_avail_w {
            (true, true, tight_gap, all4_tight_w)
        } else if all3_w + 12.0 <= metrics_avail_w {
            (true, false, item_gap, all3_w)
        } else if all3_tight_w + 10.0 <= metrics_avail_w {
            (true, false, tight_gap, all3_tight_w)
        } else {
            (false, false, item_gap, two_w)
        };

        let pad_x = 6.0f32;
        let pill_w = (content_w + pad_x * 2.0).min(metrics_avail_w);
        if !chrome.sidebar_expanded {
            right_controls_w = base_right_controls_w + pill_w + 12.0;
        }
        let metrics_rect = Rect::new(
            metrics_avail_right - pill_w,
            topbar_cy - 10.5,
            pill_w,
            21.0,
        );
        let metrics_hover = !settings_open && metrics_rect.contains(mx, my);
        if metrics_hover {
            dl.rounded_rect(
                metrics_rect,
                5.5,
                theme.pill_hover_bg,
                theme.border,
                1.0,
                None,
            );
        }

        let val_col = if metrics_hover {
            theme.text_primary
        } else {
            theme.text_secondary
        };
        let cpu_icon_col = if rulo_cpu >= 50.0 {
            theme.status_waiting
        } else if metrics_hover {
            theme.accent_orange
        } else {
            theme.text_dim
        };
        let ram_icon_col = if metrics_hover {
            theme.accent_orange
        } else {
            theme.text_dim
        };
        let gpu_icon_col = if gpu_pct >= 40.0 {
            theme.status_waiting
        } else if metrics_hover {
            theme.accent_orange
        } else {
            theme.text_dim
        };
        let temp_icon_col = match temp_opt {
            Some(t) if t >= 88.0 => theme.status_failed,
            Some(t) if t >= 72.0 => theme.status_waiting,
            _ if metrics_hover => theme.accent_orange,
            _ => theme.text_dim,
        };

        let mut cx = metrics_rect.x + pad_x;
        let items: [(char, f32, &str, f32, Rgba, bool); 4] = [
            (NF_CPU, cpu_gw, &cpu_val, cpu_vw, cpu_icon_col, true),
            (NF_RAM, ram_gw, &ram_val, ram_vw, ram_icon_col, true),
            (NF_GPU, gpu_gw, &gpu_val, gpu_vw, gpu_icon_col, show_gpu),
            (NF_TEMP, temp_gw, &temp_val, temp_vw, temp_icon_col, show_temp),
        ];
        for (icon_ch, gw, val_s, vw, icol, visible) in items {
            if !visible {
                continue;
            }
            let icon_box = Rect::new(cx, topbar_cy - 7.0, gw, 14.0);
            dl.glyph_centered_in(
                atlas,
                icon_box,
                icon_ch,
                FontFace::UiTiny,
                icol,
                Some(metrics_rect),
            );
            dl.text_vcentered(
                atlas,
                cx + gw + icon_gap,
                topbar_cy,
                val_s,
                FontFace::UiTiny,
                val_col,
                Some(metrics_rect),
            );
            cx += gw + icon_gap + vw + gap;
        }

        if metrics_hover {
            let l1 = if let Some(t) = temp_opt {
                format!(
                    "RULO   {NF_CPU} {}   {NF_RAM} {}   {NF_GPU} {}   {NF_TEMP} {:.1}°C",
                    format_cpu_detail(rulo_cpu),
                    format_mem_detail(rulo_rss),
                    format_cpu_detail(gpu_pct),
                    t,
                )
            } else {
                format!(
                    "RULO   {NF_CPU} {}   {NF_RAM} {}   {NF_GPU} {}",
                    format_cpu_detail(rulo_cpu),
                    format_mem_detail(rulo_rss),
                    format_cpu_detail(gpu_pct),
                )
            };
            let l2 = format!(
                "GUI {} · Daemon {} · VRAM {} · Tabs {} ({})",
                format_mem_compact(app_metrics.gui_rss_bytes),
                format_mem_compact(view.daemon_rss_bytes),
                format_mem_compact(app_metrics.gpu_vram_bytes),
                format_mem_compact(sessions_rss),
                format_cpu_detail(sessions_cpu),
            );
            let w1 = atlas.measure_text(FontFace::UiSmall, &l1);
            let w2 = atlas.measure_text(FontFace::UiTiny, &l2);
            let tw = (w1.max(w2) + 22.0).clamp(240.0, 380.0);
            let tip_x = (metrics_rect.x + metrics_rect.w * 0.5 - tw * 0.5)
                .clamp(8.0, (width - tw - 8.0).max(8.0));
            deferred_tooltip = Some((Rect::new(tip_x, TOPBAR_H + 6.0, tw, 44.0), l1, l2));
        }
        hits.push(HitRegion {
            rect: metrics_rect,
            target: HitTarget::AppMetrics,
        });
    }

    // 3. Top Bar — Folder-Style Horizontal Tabs (NO 'x' button; keyboard-first Cmd+W)
    //    Z-order: inactive tabs behind -> rounded terminal container -> active tab fused on top!
    let tab_start_x = term_card_rect.x + 12.0;
    let tab_area_max_x = (width - right_controls_w).max(tab_start_x + 40.0);

    let active_space_id = view.active_space_id();
    let tab_space_filter = if chrome.show_all_tabs {
        None
    } else {
        active_space_id
    };
    let visible_tab_indices = view.visible_tab_indices(tab_space_filter);

    let tab_count = visible_tab_indices.len().max(1);
    let avail_for_tabs = (tab_area_max_x - tab_start_x - 32.0).max(80.0);
    let tab_w = (avail_for_tabs / tab_count as f32).clamp(132.0, 268.0);

    // Precompute tab layout slots so we can draw inactive -> terminal card -> active cleanly
    let mut tab_slots: Vec<(usize, Rect)> = Vec::with_capacity(visible_tab_indices.len());
    let mut cur_tab_x = tab_start_x;
    for idx in visible_tab_indices {
        if cur_tab_x + 70.0 > tab_area_max_x {
            break;
        }
        let w = tab_w.min(tab_area_max_x - cur_tab_x - 30.0).max(70.0);
        let tab_top = 7.0;
        let is_active = idx == view.active_tab;
        let tab_h = if is_active {
            TOPBAR_H - tab_top + 1.5
        } else {
            TOPBAR_H - tab_top
        };
        tab_slots.push((idx, Rect::new(cur_tab_x, tab_top, w, tab_h)));
        cur_tab_x += w + 4.0;
    }

    let tab_accent_for = |agent: AgentKind, status: AgentStatus, is_active: bool, is_hover: bool| -> Rgba {
        let base = match status {
            AgentStatus::Failed | AgentStatus::RateLimited => theme.status_failed,
            AgentStatus::Blocked => theme.status_waiting,
            _ if agent.is_ai_agent() => {
                let [r, g, b] = agent.brand_rgb();
                Rgba::new(r, g, b, 1.0)
            }
            _ => Rgba::from_hex(0x4A4A5E),
        };
        if is_active {
            base.with_alpha(0.92)
        } else if is_hover {
            base.with_alpha(0.72)
        } else {
            base.with_alpha(0.42)
        }
    };

    // Pass 3a: Draw INACTIVE folder tabs tucked behind the rounded terminal container border
    let dragged_idx = dragging_tab.map(|(i, _)| i);
    for &(idx, tab_rect) in &tab_slots {
        if idx == view.active_tab || dragged_idx == Some(idx) {
            continue;
        }
        let Some(tab) = view.tabs.get(idx) else {
            continue;
        };
        let (agent, title, status, is_zoomed, git_branch, git_added, git_deleted) =
            view.tab_display_info(tab);
        let is_hover = !settings_open && tab_rect.contains(mx, my);
        let border_col = tab_accent_for(agent, status, false, is_hover);
        let bg = if is_hover {
            Rgba::from_hex(0x16161F)
        } else {
            Rgba::from_hex(0x111118)
        };
        dl.folder_tab(tab_rect, 8.5, bg, border_col, 1.15, true, None);
        draw_folder_tab_content(
            dl,
            atlas,
            icons,
            theme,
            tab_rect,
            false,
            agent,
            &title,
            status,
            is_zoomed,
            git_branch.as_deref(),
            git_added,
            git_deleted,
        );
        if is_hover && dragging_tab.is_none() {
            let (tab_rss, tab_cpu) = view.tab_resource_usage(tab);
            let pane_count = tab.root.pane_ids().len();
            let l1 = if agent.is_ai_agent() {
                format!("{}  ·  {}", agent.display_name(), title)
            } else if let Some(ref b) = git_branch {
                if !b.is_empty() {
                    format!("{title}  ·  {b}")
                } else {
                    format!("{title}  ·  Shell")
                }
            } else {
                format!("{title}  ·  Shell")
            };
            let l2 = if pane_count > 1 {
                format!(
                    "{NF_CPU} {}   {NF_RAM} {}   ·  {} panes",
                    format_cpu_detail(tab_cpu),
                    format_mem_detail(tab_rss),
                    pane_count
                )
            } else {
                format!(
                    "{NF_CPU} {}   {NF_RAM} {}",
                    format_cpu_detail(tab_cpu),
                    format_mem_detail(tab_rss)
                )
            };
            let w1 = atlas.measure_text(FontFace::UiSmall, &l1);
            let w2 = atlas.measure_text(FontFace::UiTiny, &l2);
            let tw = (w1.max(w2) + 22.0).clamp(150.0, 265.0);
            let tip_x = (tab_rect.x + tab_rect.w * 0.5 - tw * 0.5)
                .clamp(sidebar_w + 8.0, (width - tw - 8.0).max(sidebar_w + 8.0));
            deferred_tooltip = Some((Rect::new(tip_x, TOPBAR_H + 6.0, tw, 42.0), l1, l2));
        }
        hits.push(HitRegion {
            rect: tab_rect,
            target: HitTarget::Tab(idx),
        });
    }

    // Pass 3b: Rounded Terminal Container Card (matches sketch!)
    let active_tab_border_col = view
        .tabs
        .get(view.active_tab)
        .map(|tab| {
            let (agent, _, status, _, _, _, _) = view.tab_display_info(tab);
            if matches!(status, AgentStatus::Failed | AgentStatus::RateLimited | AgentStatus::Blocked) {
                tab_accent_for(agent, status, true, false).with_alpha(0.45)
            } else {
                Rgba::from_hex(0x2D2D3C)
            }
        })
        .unwrap_or_else(|| Rgba::from_hex(0x2D2D3C));
    dl.rounded_rect(
        term_card_rect,
        11.0,
        theme.terminal_bg,
        active_tab_border_col,
        1.25,
        None,
    );

    // Pass 3c: Draw ACTIVE (and/or dragged) folder tab on top, seamlessly fused into the terminal container!
    for &(idx, base_rect) in &tab_slots {
        if idx != view.active_tab && dragged_idx != Some(idx) {
            continue;
        }
        let Some(tab) = view.tabs.get(idx) else {
            continue;
        };
        let is_being_dragged = dragged_idx == Some(idx);
        let tab_rect = if let Some((_, dx)) = dragging_tab.filter(|(i, _)| *i == idx) {
            let min_x = tab_start_x;
            let max_x = (tab_area_max_x - base_rect.w - 28.0).max(min_x);
            Rect::new(
                (base_rect.x + dx).clamp(min_x, max_x),
                base_rect.y - 1.0,
                base_rect.w,
                base_rect.h + 1.0,
            )
        } else {
            base_rect
        };
        let (agent, title, status, is_zoomed, git_branch, git_added, git_deleted) =
            view.tab_display_info(tab);
        let border_col = if is_being_dragged {
            theme.accent_orange
        } else {
            tab_accent_for(agent, status, true, false)
        };
        dl.folder_tab(
            tab_rect,
            8.5,
            theme.terminal_bg,
            border_col,
            if is_being_dragged { 1.6 } else { 1.35 },
            true,
            None,
        );
        draw_folder_tab_content(
            dl,
            atlas,
            icons,
            theme,
            Rect::new(tab_rect.x, tab_rect.y, tab_rect.w, tab_rect.h - 1.5),
            true,
            agent,
            &title,
            status,
            is_zoomed,
            git_branch.as_deref(),
            git_added,
            git_deleted,
        );
        if !settings_open && dragging_tab.is_none() && base_rect.contains(mx, my) {
            let (tab_rss, tab_cpu) = view.tab_resource_usage(tab);
            let pane_count = tab.root.pane_ids().len();
            let l1 = if agent.is_ai_agent() {
                format!("{}  ·  {}", agent.display_name(), title)
            } else if let Some(ref b) = git_branch {
                if !b.is_empty() {
                    format!("{title}  ·  {b}")
                } else {
                    format!("{title}  ·  Shell")
                }
            } else {
                format!("{title}  ·  Shell")
            };
            let l2 = if pane_count > 1 {
                format!(
                    "{NF_CPU} {}   {NF_RAM} {}   ·  {} panes",
                    format_cpu_detail(tab_cpu),
                    format_mem_detail(tab_rss),
                    pane_count
                )
            } else {
                format!(
                    "{NF_CPU} {}   {NF_RAM} {}",
                    format_cpu_detail(tab_cpu),
                    format_mem_detail(tab_rss)
                )
            };
            let w1 = atlas.measure_text(FontFace::UiSmall, &l1);
            let w2 = atlas.measure_text(FontFace::UiTiny, &l2);
            let tw = (w1.max(w2) + 22.0).clamp(150.0, 265.0);
            let tip_x = (base_rect.x + base_rect.w * 0.5 - tw * 0.5)
                .clamp(sidebar_w + 8.0, (width - tw - 8.0).max(sidebar_w + 8.0));
            deferred_tooltip = Some((Rect::new(tip_x, TOPBAR_H + 6.0, tw, 42.0), l1, l2));
        }
        hits.push(HitRegion {
            rect: base_rect,
            target: HitTarget::Tab(idx),
        });
    }

    // '+' New Tab Button (dead-center optical glyph!)
    let plus_rect = Rect::new(cur_tab_x + 2.0, topbar_cy - 12.0, 24.0, 24.0);
    if plus_rect.x + plus_rect.w < width - right_controls_w {
        if !settings_open && plus_rect.contains(mx, my) {
            dl.rounded_rect(
                plus_rect,
                6.0,
                theme.pill_hover_bg,
                Rgba::new(0.0, 0.0, 0.0, 0.0),
                0.0,
                None,
            );
        }
        dl.glyph_centered_in(
            atlas,
            plus_rect,
            '+',
            FontFace::UiMedium,
            theme.text_secondary,
            None,
        );
        hits.push(HitRegion {
            rect: plus_rect,
            target: HitTarget::NewTabBtn,
        });
    }

    // Right Topbar SVG Controls
    let split_v_rect = Rect::new(width - 94.0, topbar_cy - 12.0, 26.0, 24.0);
    let split_h_rect = Rect::new(width - 64.0, topbar_cy - 12.0, 26.0, 24.0);
    let bell_rect = Rect::new(width - 34.0, topbar_cy - 12.0, 26.0, 24.0);

    for (rect, icon_id, target, alpha) in [
        (split_v_rect, IconId::SplitVert, HitTarget::SplitVertBtn, 0.85f32),
        (split_h_rect, IconId::SplitHoriz, HitTarget::SplitHorizBtn, 0.85f32),
        (
            bell_rect,
            IconId::Bell,
            HitTarget::NotifyTestBtn,
            if config.notifications_enabled { 1.0 } else { 0.4 },
        ),
    ] {
        let hover = !settings_open && rect.contains(mx, my);
        if hover {
            dl.rounded_rect(
                rect,
                6.0,
                theme.pill_hover_bg,
                Rgba::new(0.0, 0.0, 0.0, 0.0),
                0.0,
                None,
            );
        }
        dl.icon_centered(
            icons,
            rect.x + rect.w * 0.5,
            topbar_cy,
            15.0,
            icon_id,
            if hover { 1.0 } else { alpha },
            None,
        );
        hits.push(HitRegion { rect, target });
    }

    // 4. Left Sidebar (Expanded full panel OR Minimized compact 48px rail)
    let mut sidebar_list_rect = None;
    let mut action_row_rects = None;
    let mut session_row_rects: Vec<(String, String, Rect)> = Vec::new();
    let mut filter_anim_interval_ms: Option<u64> = None;

    if !chrome.sidebar_expanded {
        // --- MINIMIZED COMPACT RAIL (~48px) ---
        let rail_w = sidebar_w - 1.0;
        let rail_cx = rail_w * 0.5;
        let mut y = TOPBAR_H + 10.0;

        // Compact "New session" icon button
        let new_btn = Rect::new(rail_cx - 16.0, y, 32.0, 32.0);
        let new_hover = !settings_open && new_btn.contains(mx, my);
        dl.rounded_rect(
            new_btn,
            7.0,
            if new_hover { theme.pill_hover_bg } else { theme.pill_bg },
            theme.border,
            1.0,
            None,
        );
        dl.icon_centered(icons, rail_cx, new_btn.y + 16.0, 14.5, IconId::NewSession, 0.95, Some(new_btn));
        hits.push(HitRegion {
            rect: new_btn,
            target: HitTarget::NewSessionBtn,
        });
        y += 38.0;

        // Compact "Search" icon button (expands & focuses search on click)
        let search_rect = Rect::new(rail_cx - 16.0, y, 32.0, 30.0);
        let search_hover = !settings_open && search_rect.contains(mx, my);
        dl.rounded_rect(
            search_rect,
            7.0,
            if search_hover { theme.pill_hover_bg } else { theme.input_bg },
            theme.border,
            1.0,
            None,
        );
        dl.icon_centered(icons, rail_cx, search_rect.y + 15.0, 13.5, IconId::Search, 0.88, Some(search_rect));
        hits.push(HitRegion {
            rect: search_rect,
            target: HitTarget::SearchBox,
        });
        y += 36.0;

        // Compact filter status pill (animated icon + count, cycles All -> Waiting -> Working)
        let (all_n, waiting_n, working_n, archived_n) = view.ai_chat_counts();
        let filter_pill = Rect::new(rail_cx - 16.0, y, 32.0, 24.0);
        let filter_hover = !settings_open && filter_pill.contains(mx, my);
        let (f_icon, f_count, f_color, f_tip_l1) = match chrome.filter {
            SessionFilter::All => (
                IconId::FilterAll,
                all_n,
                theme.text_primary,
                format!("All AI chats · {all_n}"),
            ),
            SessionFilter::Waiting => {
                let anim = waiting_n > 0 || filter_hover;
                if anim {
                    filter_anim_interval_ms = Some(625);
                }
                let frame = if anim { (anim_time_secs * 1.6) as usize } else { 0 };
                (
                    IconId::hourglass_frame(frame),
                    waiting_n,
                    theme.status_waiting,
                    format!("Waiting for input · {waiting_n}"),
                )
            }
            SessionFilter::Working => {
                let anim = working_n > 0 || filter_hover;
                if anim {
                    filter_anim_interval_ms = Some(155);
                }
                let frame = if anim { (anim_time_secs * 6.5) as usize } else { 0 };
                (
                    IconId::walk_frame(frame),
                    working_n,
                    theme.accent_orange,
                    format!("Working right now · {working_n}"),
                )
            }
        };
        dl.rounded_rect(
            filter_pill,
            6.5,
            if filter_hover { theme.pill_active_bg } else { theme.pill_bg },
            theme.border,
            1.0,
            None,
        );
        let f_cy = filter_pill.y + filter_pill.h * 0.5;
        let count_s = f_count.to_string();
        let cw = atlas.measure_text(FontFace::UiTiny, &count_s);
        let total_w = 11.0 + 3.0 + cw;
        let sx = filter_pill.x + (filter_pill.w - total_w) * 0.5;
        dl.icon_centered(icons, sx + 5.5, f_cy, 11.0, f_icon, 0.95, Some(filter_pill));
        dl.text_vcentered(atlas, sx + 14.0, f_cy, &count_s, FontFace::UiTiny, f_color, Some(filter_pill));
        if filter_hover {
            let l2 = "Click to cycle filter".to_string();
            let w1 = atlas.measure_text(FontFace::UiSmall, &f_tip_l1);
            let w2 = atlas.measure_text(FontFace::UiTiny, &l2);
            let tw = (w1.max(w2) + 22.0).clamp(150.0, 230.0);
            deferred_tooltip = Some((Rect::new(sidebar_w + 8.0, filter_pill.y - 6.0, tw, 42.0), f_tip_l1, l2));
        }
        hits.push(HitRegion {
            rect: filter_pill,
            target: HitTarget::FilterCycle,
        });
        y += 32.0;

        // Bottom stacked quota rings + sound + archived heights
        let archived_h = 36.0;
        let sound_h = 34.0;
        let rings_h = 4.0 * 30.0 + 3.0 * 6.0 + 16.0; // 4 stacked 30px rings + gaps + padding
        let footer_top = (height - archived_h - sound_h - rings_h).max(y + 44.0);

        let list_rect = Rect::new(0.0, y, rail_w, (footer_top - y).max(0.0));
        sidebar_list_rect = Some(list_rect);

        // Scrollable compact rail: Projects badges first, then active AI CLI chat tiles
        let projects = view.projects();
        let groups = view.grouped_ai_chats(
            chrome.filter,
            &chrome.search_query,
            chrome.archived_expanded,
        );
        let focused_pane = view.focused_pane_id().unwrap_or("");
        let mut sy = y + 4.0 - chrome.sidebar_scroll;

        for proj in &projects {
            let tile = Rect::new(rail_cx - 16.0, sy, 32.0, 32.0);
            if tile.y + tile.h >= list_rect.y && tile.y <= list_rect.y + list_rect.h {
                let is_active_proj = active_space_id == Some(proj.id.as_str());
                let is_hover =
                    !settings_open && tile.contains(mx, my) && list_rect.contains(mx, my);
                dl.squircle(
                    tile,
                    if is_active_proj {
                        theme.accent_orange.with_alpha(0.18)
                    } else if is_hover {
                        theme.pill_hover_bg
                    } else {
                        theme.pill_bg
                    },
                    if is_active_proj {
                        theme.accent_orange.with_alpha(0.75)
                    } else {
                        theme.border
                    },
                    if is_active_proj { 1.35 } else { 1.0 },
                    Some(list_rect),
                );
                let initials = project_initials(&proj.name);
                dl.text_centered_in(
                    atlas,
                    tile,
                    &initials,
                    FontFace::UiTiny,
                    if is_active_proj {
                        theme.accent_orange
                    } else {
                        theme.text_primary
                    },
                    Some(tile),
                );
                if is_hover {
                    let tab_word = if proj.tab_indices.len() == 1 { "tab" } else { "tabs" };
                    let l1 = if proj.ai_chat_count > 0 {
                        format!(
                            "{}  ·  {} {tab_word}  ·  {} AI",
                            proj.name,
                            proj.tab_indices.len(),
                            proj.ai_chat_count
                        )
                    } else {
                        format!("{}  ·  {} {tab_word}", proj.name, proj.tab_indices.len())
                    };
                    let l2 = format!(
                        "{NF_CPU} {}   {NF_RAM} {}",
                        format_cpu_detail(proj.cpu_percent),
                        format_mem_detail(proj.rss_bytes),
                    );
                    let w1 = atlas.measure_text(FontFace::UiSmall, &l1);
                    let w2 = atlas.measure_text(FontFace::UiTiny, &l2);
                    let tw = (w1.max(w2) + 22.0).clamp(160.0, 265.0);
                    let th = 42.0;
                    let ty = (tile.y + tile.h * 0.5 - th * 0.5)
                        .clamp(TOPBAR_H + 6.0, (height - th - 6.0).max(TOPBAR_H + 6.0));
                    deferred_tooltip = Some((Rect::new(sidebar_w + 8.0, ty, tw, th), l1, l2));
                }
                hits.push(HitRegion {
                    rect: tile,
                    target: HitTarget::SelectProject(Some(proj.id.clone())),
                });
            }
            sy += 38.0;
        }

        if !projects.is_empty() && !groups.is_empty() {
            if sy >= list_rect.y && sy <= list_rect.y + list_rect.h {
                dl.rect(
                    Rect::new(10.0, sy + 2.0, rail_w - 20.0, 1.0),
                    theme.border,
                    Some(list_rect),
                );
            }
            sy += 10.0;
        }

        let load_phase = (anim_time_secs / 1.45).rem_euclid(1.0);
        let mut tile_seq = 0usize;
        for (group_idx, group) in groups.into_iter().enumerate() {
            if group_idx > 0 && !group.pane_ids.is_empty() {
                if sy >= list_rect.y && sy <= list_rect.y + list_rect.h {
                    dl.rect(
                        Rect::new(rail_cx - 7.0, sy + 1.0, 14.0, 1.0),
                        theme.border.with_alpha(0.65),
                        Some(list_rect),
                    );
                }
                sy += 7.0;
            }

            // Compute per-chat discriminator badges when multiple chats exist under the same agent
            // (project initials if distinct, otherwise compact 1-based ordinal so each chat is unmistakable).
            let raw_tags: Vec<String> = group
                .pane_ids
                .iter()
                .map(|pid| {
                    view.session(pid)
                        .map(|s| {
                            let src = if !s.project.is_empty() {
                                s.project.as_str()
                            } else {
                                s.title.as_str()
                            };
                            project_initials(src)
                        })
                        .unwrap_or_default()
                })
                .collect();
            let unique_tags: HashSet<&str> = raw_tags.iter().map(String::as_str).collect();
            let use_project_tags = group.pane_ids.len() > 1 && unique_tags.len() == raw_tags.len();
            let show_badge = group.pane_ids.len() > 1;

            for (idx_in_group, pane_id) in group.pane_ids.into_iter().enumerate() {
                let Some(s) = view.session(&pane_id) else {
                    continue;
                };
                let tile = Rect::new(rail_cx - 17.0, sy, 34.0, 34.0);
                if tile.y + tile.h >= list_rect.y && tile.y <= list_rect.y + list_rect.h {
                    let is_selected = s.pane_id == focused_pane;
                    let is_hover =
                        !settings_open && tile.contains(mx, my) && list_rect.contains(mx, my);
                    let [br, bg, bb] = s.agent.brand_rgb();
                    let brand = Rgba::new(br, bg, bb, 1.0);
                    let base_fill = if is_selected {
                        Rgba::new(
                            theme.row_selected_bg.r * 0.88 + br * 0.12,
                            theme.row_selected_bg.g * 0.88 + bg * 0.12,
                            theme.row_selected_bg.b * 0.88 + bb * 0.12,
                            1.0,
                        )
                    } else if is_hover {
                        theme.row_hover_bg
                    } else {
                        theme.rail_tile_bg
                    };

                    if s.status == AgentStatus::Working {
                        // Drive smooth ~30fps GPU comet sweep while minimized AI chat is actively working
                        filter_anim_interval_ms =
                            Some(filter_anim_interval_ms.map_or(33, |cur| cur.min(33)));
                        let staggered_phase =
                            (load_phase + tile_seq as f32 * 0.27).rem_euclid(1.0);
                        dl.squircle_loading(
                            tile,
                            base_fill,
                            brand,
                            if is_selected { 2.0 } else { 1.75 },
                            staggered_phase,
                            Some(list_rect),
                        );
                    } else {
                        let (border_col, border_w) = match s.status {
                            AgentStatus::Done => (theme.status_done.with_alpha(0.65), 1.35),
                            AgentStatus::Blocked => (theme.status_waiting.with_alpha(0.80), 1.5),
                            AgentStatus::Failed | AgentStatus::RateLimited => {
                                (theme.status_failed.with_alpha(0.80), 1.5)
                            }
                            _ if is_selected => (brand.with_alpha(0.70), 1.35),
                            _ if is_hover => (theme.border, 1.0),
                            _ => (theme.rail_tile_border, 1.0),
                        };
                        dl.squircle(tile, base_fill, border_col, border_w, Some(list_rect));
                    }

                    // Active focused left accent pill on rail edge
                    if is_selected {
                        dl.rounded_rect(
                            Rect::new(1.5, tile.y + 8.0, 2.5, 18.0),
                            1.25,
                            brand.with_alpha(0.95),
                            Rgba::new(0.0, 0.0, 0.0, 0.0),
                            0.0,
                            Some(list_rect),
                        );
                    }

                    let icon_offset = if show_badge { -1.0 } else { 0.0 };
                    dl.agent_icon(
                        icons,
                        rail_cx + icon_offset,
                        tile.y + tile.h * 0.5 + icon_offset,
                        if show_badge { 15.5 } else { 16.5 },
                        s.agent,
                        1.0,
                        Some(list_rect),
                    );

                    // Top-right micro status dot for non-working alert/completion states
                    let dot_color = match s.status {
                        AgentStatus::Blocked => Some(theme.status_waiting),
                        AgentStatus::Done => Some(theme.status_done),
                        AgentStatus::Failed | AgentStatus::RateLimited => {
                            Some(theme.status_failed)
                        }
                        _ => None,
                    };
                    if let Some(dc) = dot_color {
                        let dx = tile.x + tile.w - 4.0;
                        let dy = tile.y + 4.5;
                        dl.circle(dx, dy, 4.0, theme.sidebar_bg, Some(list_rect));
                        dl.circle(dx, dy, 2.6, dc, Some(list_rect));
                    }

                    // Bottom-right discriminator micro-badge to distinguish multiple AI chats of the same agent
                    if show_badge {
                        let badge_label = if use_project_tags {
                            raw_tags[idx_in_group].clone()
                        } else {
                            (idx_in_group + 1).to_string()
                        };
                        let bw = (atlas.measure_text(FontFace::UiTiny, &badge_label) + 6.0)
                            .clamp(13.0, 20.0);
                        let bh = 12.0;
                        let badge_rect = Rect::new(
                            tile.x + tile.w - bw + 1.5,
                            tile.y + tile.h - bh + 1.5,
                            bw,
                            bh,
                        );
                        dl.rounded_rect(
                            badge_rect,
                            4.0,
                            theme.rail_badge_bg.with_alpha(0.96),
                            if is_selected {
                                brand.with_alpha(0.80)
                            } else {
                                theme.border
                            },
                            1.0,
                            Some(list_rect),
                        );
                        dl.text_centered_in(
                            atlas,
                            badge_rect,
                            &badge_label,
                            FontFace::UiTiny,
                            if is_selected {
                                theme.text_primary
                            } else {
                                theme.text_secondary
                            },
                            Some(badge_rect),
                        );
                    }

                    if is_hover {
                        let l1 = if show_badge {
                            format!(
                                "{} #{}  ·  {}",
                                s.agent.display_name(),
                                idx_in_group + 1,
                                s.title
                            )
                        } else {
                            format!("{}  ·  {}", s.agent.display_name(), s.title)
                        };
                        let l2 = format!(
                            "{NF_CPU} {}   {NF_RAM} {}   ·  {}",
                            format_cpu_detail(s.cpu_percent),
                            format_mem_detail(s.rss_bytes),
                            s.status_detail,
                        );
                        let w1 = atlas.measure_text(FontFace::UiSmall, &l1);
                        let w2 = atlas.measure_text(FontFace::UiTiny, &l2);
                        let tw = (w1.max(w2) + 22.0).clamp(165.0, 275.0);
                        let th = 42.0;
                        let ty = (tile.y + tile.h * 0.5 - th * 0.5)
                            .clamp(TOPBAR_H + 6.0, (height - th - 6.0).max(TOPBAR_H + 6.0));
                        deferred_tooltip =
                            Some((Rect::new(sidebar_w + 8.0, ty, tw, th), l1, l2));
                    }

                    hits.push(HitRegion {
                        rect: tile,
                        target: HitTarget::SessionRow(s.pane_id.clone()),
                    });
                }
                tile_seq += 1;
                sy += 40.0;
            }
        }

        // Stacked bottom quota rings
        let rings_top = footer_top;
        dl.rect(Rect::new(0.0, rings_top, rail_w, 1.0), theme.border, None);
        let quick_agents = [
            AgentKind::Claude,
            AgentKind::Codex,
            AgentKind::Agy,
            AgentKind::OpenCode,
        ];
        let mut ry = rings_top + 9.0;
        for agent in quick_agents {
            let r = Rect::new(rail_cx - 15.0, ry, 30.0, 30.0);
            let cy = r.y + r.h * 0.5;
            let hover = !settings_open && r.contains(mx, my);
            let quota = view.quota(agent);
            let (progress, arc_color, track_color) =
                compute_ring_visual(agent, &quota, config.quota_ring_mode, hover);

            if hover {
                dl.circle(rail_cx, cy, 12.0, theme.pill_hover_bg, None);
                let l1 = match (quota.remaining_percent(), quota.effective_used_percent()) {
                    (Some(rem), Some(used)) => format!(
                        "{}  ·  {:.0}% left ({:.0}% used)",
                        agent.display_name(),
                        rem,
                        used
                    ),
                    _ => format!("{}  ·  No live quota yet", agent.display_name()),
                };
                let l2 = match &quota.resets_in {
                    Some(reset) => format!("Resets in {reset} · Click to launch"),
                    None => "Click to launch · ⇧Click to split".to_string(),
                };
                let w1 = atlas.measure_text(FontFace::UiSmall, &l1);
                let w2 = atlas.measure_text(FontFace::UiTiny, &l2);
                let tw = (w1.max(w2) + 22.0).clamp(176.0, 250.0);
                let th = 44.0;
                let ty = (cy - th * 0.5).clamp(TOPBAR_H + 6.0, (height - th - 6.0).max(TOPBAR_H + 6.0));
                deferred_tooltip = Some((Rect::new(sidebar_w + 8.0, ty, tw, th), l1, l2));
            }
            dl.progress_ring(rail_cx, cy, 13.5, 1.9, progress, track_color, arc_color, None);
            dl.agent_icon(icons, rail_cx, cy, 13.0, agent, if hover { 1.0 } else { 0.94 }, None);
            hits.push(HitRegion {
                rect: r,
                target: HitTarget::QuickAgent(agent),
            });
            ry += 36.0;
        }

        // Compact sound toggle
        let sound_top = rings_top + rings_h;
        let sound_rect = Rect::new(rail_cx - 14.0, sound_top + 3.0, 28.0, 28.0);
        let sound_hover = !settings_open && sound_rect.contains(mx, my);
        if sound_hover {
            dl.rounded_rect(sound_rect, 7.0, theme.pill_hover_bg, Rgba::new(0.0, 0.0, 0.0, 0.0), 0.0, None);
        }
        dl.icon_centered(
            icons,
            rail_cx,
            sound_rect.y + 14.0,
            15.0,
            if config.sound_enabled { IconId::SoundOn } else { IconId::SoundOff },
            if sound_hover { 1.0 } else { 0.85 },
            None,
        );
        hits.push(HitRegion {
            rect: sound_rect,
            target: HitTarget::SoundToggleBtn,
        });

        // Compact archived button
        let arch_y = sound_top + sound_h;
        let arch_cy = arch_y + archived_h * 0.5;
        dl.rect(Rect::new(0.0, arch_y, rail_w, 1.0), theme.border, None);
        let arch_rect = Rect::new(0.0, arch_y + 1.0, rail_w, archived_h - 1.0);
        if chrome.archived_expanded || (!settings_open && arch_rect.contains(mx, my)) {
            dl.rect(arch_rect, theme.row_hover_bg, None);
        }
        dl.icon_centered(
            icons,
            rail_cx,
            arch_cy,
            14.5,
            IconId::Archive,
            if chrome.archived_expanded { 1.0 } else { 0.8 },
            Some(arch_rect),
        );
        if archived_n > 0 {
            let badge = Rect::new(rail_cx + 6.0, arch_cy - 10.0, 14.0, 12.0);
            dl.rounded_rect(badge, 6.0, theme.pill_active_bg, theme.border, 1.0, Some(arch_rect));
            dl.text_centered_in(atlas, badge, &archived_n.to_string(), FontFace::UiTiny, theme.text_primary, Some(badge));
        }
        hits.push(HitRegion {
            rect: arch_rect,
            target: HitTarget::ArchivedToggle,
        });
    } else if sidebar_w > 0.0 {
        let pad = 10.0;
        let inner_w = (sidebar_w - pad * 2.0 - 1.0).max(80.0);
        let mut y = TOPBAR_H + 10.0;

        // Single-row FULL-WIDTH action bar: [New session | Search agents]
        // Always spans 100% of inner_w: 50/50 centered icons at rest, smoothly expanding to reveal
        // text on hover (or when Search is focused / has query)!
        let row_h = 32.0;
        let row_gap = 6.0;
        let min_w = 36.0;
        let half_w = ((inner_w - row_gap) * 0.5).max(min_w);
        let max_w = (inner_w - min_w - row_gap).max(half_w);

        let split = chrome.action_split.clamp(-1.0, 1.0);
        let new_t = (-split).clamp(0.0, 1.0);
        let search_t = split.clamp(0.0, 1.0);
        let new_w = if split < 0.0 {
            half_w + (max_w - half_w) * new_t
        } else {
            half_w - (half_w - min_w) * search_t
        };
        let search_w = (inner_w - row_gap - new_w).max(min_w);

        let new_btn = Rect::new(pad, y, new_w, row_h);
        let search_rect = Rect::new(pad + new_w + row_gap, y, search_w, row_h);
        action_row_rects = Some((new_btn, search_rect));

        let row_cy = y + row_h * 0.5;
        let new_hover = !settings_open && new_btn.contains(mx, my);
        dl.rounded_rect(
            new_btn,
            7.5,
            if new_hover || new_t > 0.25 {
                theme.pill_hover_bg
            } else {
                theme.pill_bg
            },
            if new_hover {
                theme.accent_orange.with_alpha(0.55)
            } else {
                theme.border
            },
            1.0,
            None,
        );
        // Smoothly glide icon from dead-center (resting 50%) to left-aligned (expanded with text)
        let new_icon_center = new_btn.x + new_btn.w * 0.5;
        let new_icon_left = new_btn.x + 17.0;
        let new_icon_x = new_icon_center + (new_icon_left - new_icon_center) * new_t;
        dl.icon_centered(
            icons,
            new_icon_x,
            row_cy,
            14.0,
            IconId::NewSession,
            if new_hover { 1.0 } else { 0.92 },
            Some(new_btn),
        );
        if new_t > 0.22 && new_btn.w > 90.0 {
            let text_alpha = ((new_t - 0.22) / 0.78).clamp(0.0, 1.0);
            let new_tab_kbd = if cfg!(target_os = "macos") { "⌘T" } else { "^⇧T" };
            let kbd_w = atlas.measure_text(FontFace::UiTiny, new_tab_kbd);
            let show_kbd = new_btn.w >= 132.0;
            let text_budget = if show_kbd {
                (new_btn.w - 31.0 - kbd_w - 14.0).max(20.0)
            } else {
                (new_btn.w - 38.0).max(20.0)
            };
            dl.text_vcentered_truncated(
                atlas,
                new_btn.x + 30.0,
                row_cy,
                text_budget,
                "New session",
                FontFace::UiSmall,
                theme.text_primary.with_alpha(text_alpha),
                Some(new_btn),
            );
            if show_kbd {
                dl.text_vcentered(
                    atlas,
                    new_btn.x + new_btn.w - kbd_w - 9.0,
                    row_cy,
                    new_tab_kbd,
                    FontFace::UiTiny,
                    theme.text_muted.with_alpha(text_alpha),
                    Some(new_btn),
                );
            }
        }
        hits.push(HitRegion {
            rect: new_btn,
            target: HitTarget::NewSessionBtn,
        });

        let search_hover = !settings_open && search_rect.contains(mx, my);
        let search_border = if chrome.search_focused {
            theme.accent_orange.with_alpha(0.75)
        } else if search_hover {
            theme.accent_orange.with_alpha(0.45)
        } else {
            theme.border
        };
        dl.rounded_rect(
            search_rect,
            7.5,
            if search_hover && !chrome.search_focused {
                theme.pill_hover_bg
            } else {
                theme.input_bg
            },
            search_border,
            1.0,
            None,
        );
        let search_icon_center = search_rect.x + search_rect.w * 0.5;
        let search_icon_left = search_rect.x + 17.0;
        let search_icon_x = search_icon_center + (search_icon_left - search_icon_center) * search_t;
        dl.icon_centered(
            icons,
            search_icon_x,
            row_cy,
            13.5,
            IconId::Search,
            if chrome.search_focused || search_hover {
                1.0
            } else {
                0.85
            },
            Some(search_rect),
        );
        if search_t > 0.22 && search_rect.w > 90.0 {
            let text_alpha = ((search_t - 0.22) / 0.78).clamp(0.0, 1.0);
            let show_slash = search_rect.w >= 122.0;
            let right_pad = if show_slash { 28.0 } else { 8.0 };
            if chrome.search_query.is_empty() {
                let label = if chrome.search_focused {
                    "Type to filter..."
                } else {
                    "Search agents"
                };
                dl.text_vcentered_truncated(
                    atlas,
                    search_rect.x + 30.0,
                    row_cy,
                    (search_rect.w - 30.0 - right_pad).max(16.0),
                    label,
                    FontFace::UiSmall,
                    theme.text_muted.with_alpha(text_alpha),
                    Some(search_rect),
                );
            } else {
                let display = if chrome.search_focused {
                    format!("{}|", chrome.search_query)
                } else {
                    chrome.search_query.clone()
                };
                dl.text_vcentered_truncated(
                    atlas,
                    search_rect.x + 30.0,
                    row_cy,
                    (search_rect.w - 30.0 - right_pad).max(16.0),
                    &display,
                    FontFace::UiSmall,
                    theme.text_primary.with_alpha(text_alpha),
                    Some(search_rect),
                );
            }
            if show_slash {
                let slash_rect = Rect::new(
                    search_rect.x + search_rect.w - 23.0,
                    row_cy - 8.5,
                    17.0,
                    17.0,
                );
                dl.rounded_rect(
                    slash_rect,
                    4.5,
                    theme.pill_bg.with_alpha(text_alpha),
                    theme.border.with_alpha(text_alpha),
                    1.0,
                    Some(search_rect),
                );
                dl.glyph_centered_in(
                    atlas,
                    slash_rect,
                    '/',
                    FontFace::UiTiny,
                    theme.text_muted.with_alpha(text_alpha),
                    Some(slash_rect),
                );
            }
        }
        hits.push(HitRegion {
            rect: search_rect,
            target: HitTarget::SearchBox,
        });
        y += 40.0;

        // Animated Icon + Count Segmented Filter Bar (All grid | Animated Hourglass | Animated Walker!)
        let (all_n, waiting_n, working_n, archived_n) = view.counts();
        let track_rect = Rect::new(pad, y, inner_w, 30.0);
        dl.rounded_rect(
            track_rect,
            8.0,
            theme.segment_track_bg,
            theme.border,
            1.0,
            None,
        );

        let seg_pad = 3.0;
        let seg_h = track_rect.h - seg_pad * 2.0;
        let seg_y = track_rect.y + seg_pad;
        let seg_cy = seg_y + seg_h * 0.5;
        let usable_w = inner_w - seg_pad * 2.0 - 4.0;
        let seg_w = (usable_w / 3.0).floor();
        let seg_w_last = (usable_w - seg_w * 2.0).max(seg_w);

        let rect_all = Rect::new(track_rect.x + seg_pad, seg_y, seg_w, seg_h);
        let rect_wait = Rect::new(track_rect.x + seg_pad + seg_w + 2.0, seg_y, seg_w, seg_h);
        let rect_work = Rect::new(track_rect.x + seg_pad + seg_w * 2.0 + 4.0, seg_y, seg_w_last, seg_h);

        let wait_anim = waiting_n > 0 || (!settings_open && rect_wait.contains(mx, my));
        let work_anim = working_n > 0 || (!settings_open && rect_work.contains(mx, my));
        if work_anim {
            filter_anim_interval_ms = Some(155);
        } else if wait_anim {
            filter_anim_interval_ms = Some(625);
        }
        let hourglass_icon =
            IconId::hourglass_frame(if wait_anim { (anim_time_secs * 1.6) as usize } else { 0 });
        let walk_icon =
            IconId::walk_frame(if work_anim { (anim_time_secs * 6.5) as usize } else { 0 });

        let pills = [
            (
                rect_all,
                SessionFilter::All,
                HitTarget::FilterAll,
                IconId::FilterAll,
                all_n,
                theme.text_primary,
                format!("All sessions · {all_n}"),
                "Show every active session, shells included",
            ),
            (
                rect_wait,
                SessionFilter::Waiting,
                HitTarget::FilterWaiting,
                hourglass_icon,
                waiting_n,
                if waiting_n > 0 {
                    theme.status_waiting
                } else {
                    theme.text_secondary
                },
                format!("Waiting for input · {waiting_n}"),
                "Blocked, approval, or rate-limited chats",
            ),
            (
                rect_work,
                SessionFilter::Working,
                HitTarget::FilterWorking,
                walk_icon,
                working_n,
                if working_n > 0 {
                    theme.accent_orange
                } else {
                    theme.text_secondary
                },
                format!("Working right now · {working_n}"),
                "Chats currently streaming or running tools",
            ),
        ];

        for (rect, filter_kind, hit, icon_id, count, num_color, tip_l1, tip_l2) in pills {
            let active = !chrome.archived_expanded && chrome.filter == filter_kind;
            let hover = !settings_open && rect.contains(mx, my);
            let bg = if active {
                theme.pill_active_bg
            } else if hover {
                theme.pill_hover_bg
            } else {
                Rgba::new(0.0, 0.0, 0.0, 0.0)
            };
            if bg.a > 0.0 {
                dl.rounded_rect(
                    rect,
                    6.0,
                    bg,
                    if active {
                        theme.pill_active_border
                    } else {
                        Rgba::new(0.0, 0.0, 0.0, 0.0)
                    },
                    if active { 1.0 } else { 0.0 },
                    None,
                );
            }

            // Animated icon + text label as in the reference ("All 12", "Waiting 2"). When the
            // segment is too narrow the word is dropped (it stays in the tooltip), never the icon.
            let full_label = format!("{} {count}", filter_label(filter_kind));
            let count_label = count.to_string();
            let icon_sz = PILL_ICON_SIZE;
            let gap = PILL_ICON_GAP;
            let (show_icon, text_kind) = filter_pill_content(
                rect.w,
                atlas.measure_text(FontFace::UiSmall, &full_label),
                atlas.measure_text(FontFace::UiSmall, &count_label),
            );
            let label = match text_kind {
                PillText::LabelAndCount => full_label,
                PillText::CountOnly => count_label,
            };
            let label_w = atlas.measure_text(FontFace::UiSmall, &label);
            let content_w = if show_icon { icon_sz + gap + label_w } else { label_w };
            let start_x = rect.x + ((rect.w - content_w) * 0.5).max(4.0);
            let icon_alpha = if active || count > 0 || hover { 0.96 } else { 0.52 };
            let mut text_x = start_x;
            if show_icon {
                dl.icon_centered(
                    icons,
                    start_x + icon_sz * 0.5,
                    seg_cy,
                    icon_sz,
                    icon_id,
                    icon_alpha,
                    Some(rect),
                );
                text_x += icon_sz + gap;
            }
            dl.text_vcentered_truncated(
                atlas,
                text_x,
                seg_cy,
                (rect.x + rect.w - 4.0 - text_x).max(12.0),
                &label,
                FontFace::UiSmall,
                if active {
                    theme.text_primary
                } else if count > 0 {
                    num_color
                } else {
                    theme.text_muted
                },
                Some(rect),
            );

            if hover {
                let w1 = atlas.measure_text(FontFace::UiSmall, &tip_l1);
                let w2 = atlas.measure_text(FontFace::UiTiny, tip_l2);
                let tw = (w1.max(w2) + 22.0).clamp(160.0, 240.0);
                let tip_x = (rect.x + rect.w * 0.5 - tw * 0.5).clamp(8.0, (width - tw - 8.0).max(8.0));
                deferred_tooltip = Some((
                    Rect::new(tip_x, track_rect.y + track_rect.h + 6.0, tw, 42.0),
                    tip_l1,
                    tip_l2.to_string(),
                ));
            }

            hits.push(HitRegion { rect, target: hit });
        }
        y += 38.0;

        let archived_h = 36.0;
        let toolbar_h = 46.0;
        let footer_top = (height - archived_h - toolbar_h).max(y + 40.0);

        let list_rect = Rect::new(0.0, y, sidebar_w - 1.0, (footer_top - y).max(0.0));
        sidebar_list_rect = Some(list_rect);

        // Scrollable Sidebar Body: one repository-grouped session list (AI agents and shells).
        // A project header selects its Space (tabs in the top bar); rows focus/archive/drag sessions.
        let projects = view.projects();
        let project_groups = view.grouped_by_project(
            chrome.filter,
            &chrome.search_query,
            chrome.archived_expanded,
        );
        let focused_pane = view.focused_pane_id().unwrap_or("");
        let mut sy = y - chrome.sidebar_scroll;

        // --- Controls row (no label): `All` tabs toggle + `+` new project ---
        if !projects.is_empty() {
            if sy + 20.0 > list_rect.y && sy < list_rect.y + list_rect.h {
                // Compact `+` button to spawn a new Space/Project (Cmd+N) without Finder popup
                let add_btn = Rect::new(sidebar_w - pad - 18.0, sy + 1.0, 18.0, 18.0);
                let add_hover =
                    !settings_open && add_btn.contains(mx, my) && list_rect.contains(mx, my);
                if add_hover {
                    dl.rounded_rect(
                        add_btn,
                        4.5,
                        theme.pill_active_bg,
                        theme.border,
                        1.0,
                        Some(list_rect),
                    );
                }
                dl.glyph_centered_in(
                    atlas,
                    add_btn,
                    '+',
                    FontFace::UiSmall,
                    if add_hover {
                        theme.text_primary
                    } else {
                        theme.text_muted
                    },
                    Some(add_btn),
                );
                hits.push(HitRegion {
                    rect: add_btn,
                    target: HitTarget::NewProjectBtn,
                });

                if projects.len() > 1 {
                    let all_btn = Rect::new(add_btn.x - 36.0, sy + 2.0, 32.0, 16.0);
                    let all_hover =
                        !settings_open && all_btn.contains(mx, my) && list_rect.contains(mx, my);
                    dl.rounded_rect(
                        all_btn,
                        4.5,
                        if chrome.show_all_tabs || all_hover {
                            theme.pill_active_bg
                        } else {
                            theme.pill_bg
                        },
                        if chrome.show_all_tabs {
                            theme.accent_orange.with_alpha(0.55)
                        } else {
                            theme.border
                        },
                        1.0,
                        Some(list_rect),
                    );
                    dl.text_centered_in(
                        atlas,
                        all_btn,
                        "All",
                        FontFace::UiTiny,
                        if chrome.show_all_tabs {
                            theme.accent_orange
                        } else if all_hover {
                            theme.text_primary
                        } else {
                            theme.text_secondary
                        },
                        Some(all_btn),
                    );
                    hits.push(HitRegion {
                        rect: all_btn,
                        target: HitTarget::SelectProject(None),
                    });
                }
            }
            sy += 22.0;
            // (the rows below are the repository-grouped session list)
        }


        if project_groups.is_empty() && sy + 36.0 > list_rect.y && sy < list_rect.y + list_rect.h {
                let (empty_title, empty_sub) = if chrome.archived_expanded {
                    ("No archived sessions".to_string(), "Option-click a row to archive")
                } else if !chrome.search_query.trim().is_empty() {
                    (
                        format!("No sessions match \u{201c}{}\u{201d}", chrome.search_query.trim()),
                        "Clear the search to see every session",
                    )
                } else if view.sessions.iter().all(|s| s.archived) {
                    ("No sessions \u{2014} press \u{2318}T".to_string(), "Or launch a CLI below")
                } else {
                    ("No sessions in this filter".to_string(), "Pick All to see every session")
                };
                dl.text_vcentered_truncated(
                    atlas,
                    pad + 2.0,
                    sy + 10.0,
                    inner_w - 4.0,
                    &empty_title,
                    FontFace::UiSmall,
                    theme.text_muted,
                    Some(list_rect),
                );
                dl.text_vcentered_truncated(
                    atlas,
                    pad + 2.0,
                    sy + 26.0,
                    inner_w - 4.0,
                    empty_sub,
                    FontFace::UiTiny,
                    theme.text_dim,
                    Some(list_rect),
                );
        }

        let work_pulse = 0.52 + 0.43 * ((anim_time_secs * 3.2).sin() * 0.5 + 0.5);

        for group in &project_groups {
            let proj = group
                .space_id
                .as_deref()
                .and_then(|id| projects.iter().find(|p| p.id == id));
            let group_key = group
                .space_id
                .clone()
                .unwrap_or_else(|| group.project.clone());
            let is_collapsed = chrome.collapsed_projects.contains(&group_key);
            let is_selected_proj =
                group.space_id.is_some() && active_space_id == group.space_id.as_deref();

            // Muted project header (git root / cwd basename). Click selects the Space and its tabs.
            let hdr_rect = Rect::new(pad - 2.0, sy, inner_w + 4.0, 26.0);
            let hdr_cy = hdr_rect.y + hdr_rect.h * 0.5;
            let hdr_visible =
                hdr_rect.y + hdr_rect.h >= list_rect.y && hdr_rect.y <= list_rect.y + list_rect.h;
            let hdr_hover = !settings_open
                && hdr_visible
                && hdr_rect.contains(mx, my)
                && list_rect.contains(mx, my);

            let mut group_has_waiting = false;
            let mut group_has_working = false;
            let mut group_rss = 0u64;
            let mut group_cpu = 0.0f32;
            for pid in &group.pane_ids {
                if let Some(s) = view.session(pid) {
                    group_has_waiting |= s.status.is_waiting();
                    group_has_working |= s.status.is_working();
                    group_rss = group_rss.saturating_add(s.rss_bytes);
                    group_cpu += s.cpu_percent;
                }
            }

            if hdr_visible {
                let count_s = if is_collapsed {
                    format!("{} \u{203a}", group.pane_ids.len())
                } else {
                    group.pane_ids.len().to_string()
                };
                let badge_w = (atlas.measure_text(FontFace::UiTiny, &count_s) + 10.0).max(18.0);
                let badge_rect = Rect::new(
                    hdr_rect.x + hdr_rect.w - badge_w - 6.0,
                    hdr_cy - 8.0,
                    badge_w,
                    16.0,
                );
                let badge_hover = !settings_open
                    && badge_rect.contains(mx, my)
                    && list_rect.contains(mx, my);

                if is_selected_proj {
                    dl.rounded_rect(
                        hdr_rect,
                        6.5,
                        theme.accent_orange.with_alpha(0.14),
                        theme.accent_orange.with_alpha(0.45),
                        1.0,
                        Some(list_rect),
                    );
                } else if hdr_hover {
                    dl.rounded_rect(
                        hdr_rect,
                        6.5,
                        theme.row_hover_bg.with_alpha(0.75),
                        Rgba::new(0.0, 0.0, 0.0, 0.0),
                        0.0,
                        Some(list_rect),
                    );
                }
                dl.icon_centered(
                    icons,
                    hdr_rect.x + 15.0,
                    hdr_cy,
                    13.0,
                    IconId::Folder,
                    if is_selected_proj { 1.0 } else { 0.6 },
                    Some(list_rect),
                );

                let collapsed_dot = is_collapsed && (group_has_waiting || group_has_working);
                dl.rounded_rect(
                    badge_rect,
                    5.0,
                    if badge_hover {
                        theme.pill_active_bg
                    } else {
                        theme.pill_bg
                    },
                    Rgba::new(0.0, 0.0, 0.0, 0.0),
                    0.0,
                    Some(list_rect),
                );
                dl.text_centered_in(
                    atlas,
                    badge_rect,
                    &count_s,
                    FontFace::UiTiny,
                    if is_collapsed && group_has_waiting {
                        theme.status_waiting
                    } else if is_collapsed && group_has_working {
                        theme.accent_orange
                    } else if badge_hover {
                        theme.text_primary
                    } else {
                        theme.text_muted
                    },
                    Some(badge_rect),
                );
                let mut right_edge = badge_rect.x - 6.0;
                if collapsed_dot {
                    let dc = if group_has_waiting {
                        theme.status_waiting
                    } else {
                        theme.accent_orange
                    };
                    dl.circle(right_edge - 3.0, hdr_cy, 2.8, dc, Some(list_rect));
                    right_edge -= 11.0;
                }
                let name_x = hdr_rect.x + 28.0;
                dl.text_vcentered_truncated(
                    atlas,
                    name_x,
                    hdr_cy,
                    (right_edge - name_x).max(32.0),
                    &group.project,
                    if is_selected_proj {
                        FontFace::UiMedium
                    } else {
                        FontFace::UiSmall
                    },
                    if is_selected_proj {
                        theme.text_primary
                    } else if hdr_hover {
                        theme.text_secondary
                    } else {
                        theme.text_muted
                    },
                    Some(list_rect),
                );

                if badge_hover {
                    let l1 = if is_collapsed {
                        format!("Expand {}", group.project)
                    } else {
                        format!("Collapse {}", group.project)
                    };
                    let l2 = "Show or hide this project's sessions".to_string();
                    let tw = (atlas
                        .measure_text(FontFace::UiSmall, &l1)
                        .max(atlas.measure_text(FontFace::UiTiny, &l2))
                        + 22.0)
                        .clamp(165.0, 255.0);
                    let th = 40.0;
                    let ty = (hdr_cy - th * 0.5)
                        .clamp(TOPBAR_H + 6.0, (height - th - 6.0).max(TOPBAR_H + 6.0));
                    deferred_tooltip = Some((Rect::new(sidebar_w + 8.0, ty, tw, th), l1, l2));
                } else if hdr_hover {
                    let tabs = proj.map_or(0, |p| p.tab_indices.len());
                    let tab_word = if tabs == 1 { "tab" } else { "tabs" };
                    let l1 = if tabs > 0 {
                        format!(
                            "{}  \u{b7}  {} {tab_word}  \u{b7}  {} sessions",
                            group.project,
                            tabs,
                            group.pane_ids.len()
                        )
                    } else {
                        format!("{}  \u{b7}  {} sessions", group.project, group.pane_ids.len())
                    };
                    let l2 = format!(
                        "{NF_CPU} {}   {NF_RAM} {}",
                        format_cpu_detail(proj.map_or(group_cpu, |p| p.cpu_percent)),
                        format_mem_detail(proj.map_or(group_rss, |p| p.rss_bytes)),
                    );
                    let tw = (atlas
                        .measure_text(FontFace::UiSmall, &l1)
                        .max(atlas.measure_text(FontFace::UiTiny, &l2))
                        + 22.0)
                        .clamp(160.0, 285.0);
                    let th = 42.0;
                    let ty = (hdr_cy - th * 0.5)
                        .clamp(TOPBAR_H + 6.0, (height - th - 6.0).max(TOPBAR_H + 6.0));
                    deferred_tooltip = Some((Rect::new(sidebar_w + 8.0, ty, tw, th), l1, l2));
                }

                // Header selects the project/space (as the old PROJECTS entry); the count badge
                // is pushed last so it wins the hit-test and toggles collapse.
                if let Some(id) = &group.space_id {
                    push_hit_clipped(
                        &mut hits,
                        hdr_rect,
                        list_rect,
                        HitTarget::SelectProject(Some(id.clone())),
                    );
                }
                push_hit_clipped(
                    &mut hits,
                    badge_rect,
                    list_rect,
                    HitTarget::ToggleProjectGroup(group_key.clone()),
                );
            }

            sy += 28.0;

            if is_collapsed {
                sy += 4.0;
                continue;
            }

            let row_x = hdr_rect.x;
            let row_w = hdr_rect.w.max(96.0);
            let row_h = 38.0;
            let row_stride = 40.0;

            let valid_panes: Vec<&str> = group
                .pane_ids
                .iter()
                .map(String::as_str)
                .filter(|pid| view.session(pid).is_some())
                .collect();

            for pane_id in valid_panes {
                let Some(s) = view.session(pane_id) else {
                    continue;
                };
                let base_row = Rect::new(row_x, sy, row_w, row_h);
                let is_dragged_row = dragging_session
                    .map(|(id, _)| id == s.pane_id)
                    .unwrap_or(false);
                let row_rect =
                    if let Some((_, dy)) = dragging_session.filter(|(id, _)| *id == s.pane_id) {
                        Rect::new(
                            base_row.x,
                            base_row.y + dy.clamp(-32.0, 32.0),
                            base_row.w,
                            base_row.h,
                        )
                    } else {
                        base_row
                    };
                // Rows reorder within their project group (the key is the group name).
                session_row_rects.push((s.pane_id.clone(), group.project.clone(), base_row));

                if row_rect.y + row_rect.h >= list_rect.y && row_rect.y <= list_rect.y + list_rect.h
                {
                    let is_selected = s.pane_id == focused_pane;
                    let [br, bg_c, bb] = s.agent.brand_rgb();
                    let brand_col = Rgba::new(br, bg_c, bb, 1.0);
                    let is_hover =
                        !settings_open && row_rect.contains(mx, my) && list_rect.contains(mx, my);

                    // Subtle accent tick on the separate vertical guide rail for active / live state
                    let rail_tick_col = if is_selected {
                        Some(brand_col.with_alpha(0.85))
                    } else if s.status.is_waiting() {
                        Some(theme.status_waiting.with_alpha(0.88))
                    } else if s.status == AgentStatus::Working {
                        Some(theme.accent_orange.with_alpha(work_pulse))
                    } else {
                        None
                    };
                    if let Some(tick_col) = rail_tick_col {
                        let tick_h = 20.0;
                        let tick_y = row_rect.y + (row_rect.h - tick_h) * 0.5;
                        dl.rounded_rect(
                            Rect::new(row_rect.x, tick_y, 2.0, tick_h),
                            1.0,
                            tick_col,
                            Rgba::new(0.0, 0.0, 0.0, 0.0),
                            0.0,
                            Some(list_rect),
                        );
                    }

                    // Flat, borderless row at rest; crisp minimal surface on hover/selection
                    let row_bg = if is_dragged_row || is_selected {
                        theme.row_selected_bg
                    } else if is_hover {
                        theme.row_hover_bg
                    } else {
                        Rgba::new(0.0, 0.0, 0.0, 0.0)
                    };
                    if row_bg.a > 0.0 {
                        let (border_col, border_w) = if is_dragged_row {
                            (theme.accent_orange.with_alpha(0.85), 1.25)
                        } else if is_selected {
                            (theme.row_selected_border, 1.0)
                        } else {
                            (Rgba::new(0.0, 0.0, 0.0, 0.0), 0.0)
                        };
                        dl.rounded_rect(
                            row_rect,
                            6.5,
                            row_bg,
                            border_col,
                            border_w,
                            Some(list_rect),
                        );
                    }

                    let top_line_cy = row_rect.y + 12.5;
                    let bot_line_cy = row_rect.y + 27.0;
                    let text_left = row_rect.x + 28.0;
                    dl.agent_icon(
                        icons,
                        row_rect.x + 15.0,
                        row_rect.y + 19.0,
                        13.5,
                        s.agent,
                        if is_selected || is_hover { 0.98 } else { 0.86 },
                        Some(list_rect),
                    );

                    // Line 1 right: hover reveals quick Archive/Restore icon; rest shows quiet elapsed time
                    let archive_btn = Rect::new(
                        row_rect.x + row_rect.w - 24.0,
                        top_line_cy - 9.0,
                        18.0,
                        18.0,
                    );
                    let show_archive_btn = is_hover && !is_dragged_row;
                    let archive_hover = show_archive_btn && archive_btn.contains(mx, my);

                    let top_right_reserved = if show_archive_btn {
                        if archive_hover {
                            dl.rounded_rect(
                                archive_btn,
                                4.5,
                                theme.pill_active_bg,
                                theme.border,
                                1.0,
                                Some(list_rect),
                            );
                            let (l1, l2) = if chrome.archived_expanded {
                                ("Restore session", "Move back to active sessions")
                            } else {
                                ("Archive session", "Hide from active list (reversible)")
                            };
                            let tw = (atlas.measure_text(FontFace::UiSmall, l1)
                                .max(atlas.measure_text(FontFace::UiTiny, l2))
                                + 22.0)
                                .clamp(165.0, 235.0);
                            let th = 40.0;
                            let ty = (row_rect.y + row_rect.h * 0.5 - th * 0.5)
                                .clamp(TOPBAR_H + 6.0, (height - th - 6.0).max(TOPBAR_H + 6.0));
                            deferred_tooltip = Some((
                                Rect::new(sidebar_w + 8.0, ty, tw, th),
                                l1.to_string(),
                                l2.to_string(),
                            ));
                        } else {
                            let elapsed = if s.elapsed_secs < 1.0 {
                                "now".to_string()
                            } else {
                                format_duration(s.elapsed_secs)
                            };
                            let l1 = format!("{}  ·  {}", s.agent.display_name(), s.status_detail);
                            let l2 = format!(
                                "{NF_CPU} {}   {NF_RAM} {}   ·  {}",
                                format_cpu_detail(s.cpu_percent),
                                format_mem_detail(s.rss_bytes),
                                elapsed,
                            );
                            let tw = (atlas
                                .measure_text(FontFace::UiSmall, &l1)
                                .max(atlas.measure_text(FontFace::UiTiny, &l2))
                                + 22.0)
                                .clamp(170.0, 285.0);
                            let th = 42.0;
                            let ty = (row_rect.y + row_rect.h * 0.5 - th * 0.5)
                                .clamp(TOPBAR_H + 6.0, (height - th - 6.0).max(TOPBAR_H + 6.0));
                            deferred_tooltip =
                                Some((Rect::new(sidebar_w + 8.0, ty, tw, th), l1, l2));
                        }
                        dl.icon_centered(
                            icons,
                            archive_btn.x + archive_btn.w * 0.5,
                            archive_btn.y + archive_btn.h * 0.5,
                            11.5,
                            IconId::Archive,
                            if archive_hover { 0.96 } else { 0.58 },
                            Some(list_rect),
                        );
                        28.0
                    } else {
                        let elapsed = s.elapsed_secs;
                        let time_str = if elapsed < 1.0 {
                            "now".to_string()
                        } else {
                            format_duration(elapsed)
                        };
                        let time_w = atlas.measure_text(FontFace::UiTiny, &time_str);
                        dl.text_vcentered(
                            atlas,
                            row_rect.x + row_rect.w - time_w - 8.0,
                            top_line_cy,
                            &time_str,
                            FontFace::UiTiny,
                            theme.text_dim,
                            Some(list_rect),
                        );
                        time_w + 14.0
                    };

                    // Line 1 left: brand icon + clean primary title
                    let display_title = if s.title == s.project || s.title.is_empty() {
                        s.agent.display_name().to_string()
                    } else {
                        s.title.clone()
                    };
                    dl.text_vcentered_truncated(
                        atlas,
                        text_left,
                        top_line_cy,
                        (row_rect.w - 28.0 - top_right_reserved - 6.0).max(24.0),
                        &display_title,
                        if is_selected {
                            FontFace::UiMedium
                        } else {
                            FontFace::UiSmall
                        },
                        if is_selected {
                            theme.text_primary
                        } else {
                            theme.text_primary.with_alpha(0.88)
                        },
                        Some(list_rect),
                    );

                    // Line 2: TUI Nerd Font / animated Braille spinner + semantic status on left,
                    //         quiet git branch on right when space allows
                    let sub_color = match s.status {
                        AgentStatus::Done => theme.status_done.with_alpha(0.82),
                        AgentStatus::Blocked => theme.status_waiting,
                        AgentStatus::Failed | AgentStatus::RateLimited => theme.status_failed,
                        AgentStatus::Working => theme.accent_orange.with_alpha(0.95),
                        AgentStatus::Idle => theme.text_dim,
                    };
                    let mut bot_right_reserved = 8.0;
                    if let Some(ref branch) = s.git_branch {
                        if !branch.is_empty() && row_rect.w >= 160.0 {
                            let max_branch_w = (row_rect.w * 0.36).clamp(36.0, 78.0);
                            let bw = atlas
                                .measure_text(FontFace::UiTiny, branch)
                                .min(max_branch_w);
                            dl.text_vcentered_truncated(
                                atlas,
                                row_rect.x + row_rect.w - bw - 8.0,
                                bot_line_cy,
                                max_branch_w,
                                branch,
                                FontFace::UiTiny,
                                theme.text_dim,
                                Some(list_rect),
                            );
                            bot_right_reserved = bw + 16.0;
                        }
                    }

                    // TUI / Nerd Font status glyph (animated 12fps Braille spinner when Working!)
                    const TUI_SPINNER: [char; 10] = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];
                    let status_glyph: char = match s.status {
                        AgentStatus::Working => {
                            filter_anim_interval_ms =
                                Some(filter_anim_interval_ms.map_or(85, |cur| cur.min(85)));
                            let frame = (anim_time_secs * 11.5) as usize % TUI_SPINNER.len();
                            TUI_SPINNER[frame]
                        }
                        AgentStatus::Blocked => '\u{f071}',     // Nerd Font warning/approval
                        AgentStatus::Done => '\u{f00c}',        // Nerd Font check
                        AgentStatus::Failed => '\u{f00d}',      // Nerd Font cross
                        AgentStatus::RateLimited => '\u{f017}', // Nerd Font clock/limit
                        AgentStatus::Idle => '◦',
                    };
                    let mut glyph_buf = [0u8; 4];
                    let glyph_str = status_glyph.encode_utf8(&mut glyph_buf);
                    let glyph_w = atlas.measure_text(FontFace::UiTiny, glyph_str).max(9.0);
                    dl.text_vcentered(
                        atlas,
                        text_left,
                        bot_line_cy,
                        glyph_str,
                        FontFace::UiTiny,
                        sub_color,
                        Some(list_rect),
                    );
                    let status_text_x = text_left + glyph_w + 4.5;
                    let status_max_w = (row_rect.x + row_rect.w - bot_right_reserved - status_text_x).max(20.0);
                    dl.text_vcentered_truncated(
                        atlas,
                        status_text_x,
                        bot_line_cy,
                        status_max_w,
                        &s.status_detail,
                        FontFace::UiTiny,
                        sub_color,
                        Some(list_rect),
                    );

                    push_hit_clipped(
                        &mut hits,
                        row_rect,
                        list_rect,
                        HitTarget::SessionRow(s.pane_id.clone()),
                    );
                    if show_archive_btn {
                        push_hit_clipped(
                            &mut hits,
                            archive_btn,
                            list_rect,
                            HitTarget::ArchiveSession(s.pane_id.clone()),
                        );
                    }
                }
                sy += row_stride;
            }
            sy += 8.0;
        }

        // Bottom Official-SVG Quick-Launch Agent Quota Rings (vertically centered in toolbar!)
        let tb_y = footer_top;
        let tb_cy = tb_y + toolbar_h * 0.5;
        dl.rect(Rect::new(0.0, tb_y, sidebar_w - 1.0, 1.0), theme.border, None);
        let quick_agents = [
            AgentKind::Claude,
            AgentKind::Codex,
            AgentKind::Agy,
            AgentKind::OpenCode,
        ];
        // Sound toggle SVG (vertically centered in toolbar) — compute first so rings never collide!
        let sound_rect = Rect::new(sidebar_w - pad - 28.0, tb_cy - 14.0, 28.0, 28.0);
        let avail_rings_w = (sound_rect.x - (pad + 2.0) - 6.0).max(112.0);
        let ring_gap = ((avail_rings_w - 4.0 * 32.0) / 3.0).clamp(3.0, 8.0);
        let btn_sz = ((avail_rings_w - 3.0 * ring_gap) / 4.0).clamp(24.0, 32.0);
        let ring_r = (btn_sz * 0.45).clamp(11.0, 14.5);
        let icon_sz = (btn_sz * 0.45).clamp(11.5, 14.5);
        let ring_stroke = 2.0;
        let mut bx = pad + 2.0;
        let mut hovered_quota: Option<(AgentKind, f32)> = None;

        for agent in quick_agents {
            let r = Rect::new(bx, tb_cy - btn_sz * 0.5, btn_sz, btn_sz);
            let cx = r.x + r.w * 0.5;
            let hover = !settings_open && r.contains(mx, my);

            let quota = view.quota(agent);
            let (progress, arc_color, track_color) =
                compute_ring_visual(agent, &quota, config.quota_ring_mode, hover);

            if hover {
                dl.circle(cx, tb_cy, ring_r - 1.5, theme.pill_hover_bg, None);
                hovered_quota = Some((agent, cx));
            }
            dl.progress_ring(cx, tb_cy, ring_r, ring_stroke, progress, track_color, arc_color, None);
            dl.agent_icon(
                icons,
                cx,
                tb_cy,
                icon_sz,
                agent,
                if hover { 1.0 } else { 0.94 },
                None,
            );
            hits.push(HitRegion {
                rect: r,
                target: HitTarget::QuickAgent(agent),
            });
            bx += btn_sz + ring_gap;
        }

        let sound_hover = !settings_open && sound_rect.contains(mx, my);
        if sound_hover {
            dl.rounded_rect(
                sound_rect,
                7.0,
                theme.pill_hover_bg,
                Rgba::new(0.0, 0.0, 0.0, 0.0),
                0.0,
                None,
            );
        }
        dl.icon_centered(
            icons,
            sound_rect.x + sound_rect.w * 0.5,
            tb_cy,
            15.0,
            if config.sound_enabled {
                IconId::SoundOn
            } else {
                IconId::SoundOff
            },
            if sound_hover { 1.0 } else { 0.85 },
            None,
        );
        hits.push(HitRegion {
            rect: sound_rect,
            target: HitTarget::SoundToggleBtn,
        });

        // Floating hover tooltip for hovered agent quota ring (deferred so it renders over panes!)
        if let Some((agent, anchor_cx)) = hovered_quota {
            let quota = view.quota(agent);
            let line1 = match (quota.remaining_percent(), quota.effective_used_percent()) {
                (Some(rem), Some(used)) => format!(
                    "{}  ·  {:.0}% left ({:.0}% used)",
                    agent.display_name(),
                    rem,
                    used
                ),
                _ => format!("{}  ·  No live quota yet", agent.display_name()),
            };
            let line2 = match &quota.resets_in {
                Some(reset) => format!("Resets in {reset} · Click to launch"),
                None => "Click to launch · ⇧Click to split".to_string(),
            };
            let w1 = atlas.measure_text(FontFace::UiSmall, &line1);
            let w2 = atlas.measure_text(FontFace::UiTiny, &line2);
            let tip_w = (w1.max(w2) + 22.0).clamp(176.0, 250.0);
            let tip_h = 44.0;
            let tip_x = (anchor_cx - tip_w * 0.5).clamp(8.0, (width - tip_w - 8.0).max(8.0));
            let tip_y = (tb_y - tip_h - 8.0).max(TOPBAR_H + 8.0);
            deferred_tooltip = Some((Rect::new(tip_x, tip_y, tip_w, tip_h), line1, line2));
        }

        // Bottom "Archived" row (optically centered icon + label + count!)
        let arch_y = tb_y + toolbar_h;
        let arch_cy = arch_y + archived_h * 0.5;
        dl.rect(
            Rect::new(0.0, arch_y, sidebar_w - 1.0, 1.0),
            theme.border,
            None,
        );
        let arch_rect = Rect::new(0.0, arch_y + 1.0, sidebar_w - 1.0, archived_h - 1.0);
        if chrome.archived_expanded || (!settings_open && arch_rect.contains(mx, my)) {
            dl.rect(arch_rect, theme.row_hover_bg, None);
        }
        dl.icon_centered(
            icons,
            pad + 9.0,
            arch_cy,
            14.0,
            IconId::Archive,
            if chrome.archived_expanded { 1.0 } else { 0.8 },
            Some(arch_rect),
        );
        dl.text_vcentered(
            atlas,
            pad + 23.0,
            arch_cy,
            "Archived",
            FontFace::UiSmall,
            if chrome.archived_expanded {
                theme.text_primary
            } else {
                theme.text_muted
            },
            Some(arch_rect),
        );
        let count_s = archived_n.to_string();
        let cw = atlas.measure_text(FontFace::UiSmall, &count_s);
        dl.text_vcentered(
            atlas,
            sidebar_w - pad - cw - 6.0,
            arch_cy,
            &count_s,
            FontFace::UiSmall,
            theme.text_muted,
            Some(arch_rect),
        );
        hits.push(HitRegion {
            rect: arch_rect,
            target: HitTarget::ArchivedToggle,
        });
    }

    // 5. Main Terminal Split Panes (Classic direct PTY & Warp-style bottom-docked command bar)
    let mut pane_rects = Vec::new();
    let mut pane_output_layouts: Vec<(String, Rect, f32)> = Vec::new();
    let mut warp_dock_layouts: Vec<WarpDockLayout> = Vec::new();
    let mut pane_sizes = Vec::new();
    let pad_x = config.pane_padding;
    let pad_y = (config.pane_padding * 0.85).max(6.0);

    if let Some(tab) = view.active_tab() {
        let (rects, dividers) = if tab.zoomed {
            (vec![(tab.focused_pane.clone(), main_rect)], Vec::new())
        } else {
            tab.root.layout(main_rect, 1.0)
        };
        let multi_pane = rects.len() > 1;
        pane_rects = rects.clone();

        let cell_w = atlas.term_metrics.cell_w;
        let cell_h = atlas.term_metrics.cell_h;
        let empty_prompt = WarpPromptState::default();

        for (pane_id, prect) in &rects {
            let is_focused = tab.focused_pane == *pane_id;
            let session_opt = view.session(pane_id);
            let is_ai_agent = session_opt.map(|s| s.agent.is_ai_agent()).unwrap_or(false);
            let compact_opt = view.visible_panes.get(pane_id);
            let is_alt_screen = compact_opt.map(|c| c.is_alt_screen()).unwrap_or(false);
            // Warp Command Dock automatically yields full viewport to alt-screen TUIs & AI agent TUIs!
            let warp_active = config.input_mode == TerminalInputMode::Warp
                && !is_alt_screen
                && !is_ai_agent
                && prect.h >= 120.0;

            let prompt_state = warp_prompts.get(pane_id).unwrap_or(&empty_prompt);
            let dock_pad_x = 12.0f32;
            let dock_top_pad = 8.0f32;
            let dock_chips_h = 21.0f32;
            let dock_chips_gap = 8.0f32;
            let dock_bot_pad = 12.0f32;
            let dock_header_h = dock_top_pad + dock_chips_h + dock_chips_gap;

            let (output_rect, dock_card_rect, dock_max_cols) = if warp_active {
                let text_area_w = (prect.w - dock_pad_x * 2.0).max(cell_w * 8.0);
                let max_cols = (text_area_w / cell_w).floor().max(8.0) as usize;
                let line_count = prompt_state.wrapped_lines(max_cols).len().clamp(1, 6);
                let desired_dock_h =
                    1.0 + dock_header_h + (line_count as f32 * cell_h) + dock_bot_pad;
                let max_dock_h = (prect.h * 0.42).max(66.0);
                let dock_h = desired_dock_h.min(max_dock_h);
                let out_h = (prect.h - dock_h).max(cell_h * 3.0);
                let out_r = Rect::new(prect.x, prect.y, prect.w, out_h);
                let card_r = Rect::new(
                    prect.x,
                    out_r.y + out_r.h,
                    prect.w.max(80.0),
                    (prect.h - out_h).max(56.0),
                );
                (out_r, Some(card_r), max_cols)
            } else {
                (*prect, None, 80usize)
            };

            hits.push(HitRegion {
                rect: output_rect,
                target: HitTarget::Pane(pane_id.clone()),
            });

            let content_w = (output_rect.w - pad_x * 2.0).max(cell_w * 4.0);
            let content_h = (output_rect.h - pad_y * 2.0).max(cell_h * 2.0);
            let cols = (content_w / cell_w).floor().max(10.0) as usize;
            let rows = (content_h / cell_h).floor().max(4.0) as usize;
            pane_sizes.push((pane_id.clone(), cols, rows));

            if let Some(compact) = compact_opt {
                let snap_rows = compact.rows;
                let snap_cols = compact.cols;
                if snap_rows > 0 && snap_cols > 0 && compact.cells.len() >= snap_rows * snap_cols {
                    let default_bg_packed = rulo_core::ipc::pack_rgba(theme.terminal_bg);
                    let origin_x = output_rect.x + pad_x;
                    // In Warp mode, keep non-alt-screen output (both Shell above the Command Dock AND
                    // inline AI TUIs like `agy`/`claude`) anchored to the bottom so content grows UPWARD
                    // instead of jumping to the top when entering an inline AI session.
                    let bottom_anchored =
                        config.input_mode == TerminalInputMode::Warp && !is_alt_screen;
                    let origin_y = if bottom_anchored && compact.display_offset == 0 {
                        let used_rows =
                            (last_non_empty_row(compact, default_bg_packed) + 1).min(snap_rows);
                        let avail_h = (output_rect.h - pad_y * 2.0).max(cell_h);
                        let used_h = (used_rows as f32 * cell_h).min(avail_h);
                        (output_rect.y + output_rect.h - pad_y - used_h)
                            .max(output_rect.y + pad_y)
                    } else {
                        output_rect.y + pad_y
                    };
                    pane_output_layouts.push((pane_id.clone(), output_rect, origin_y));

                    let pane_sel = selection.and_then(|(sel_pid, a, b)| {
                        if sel_pid == pane_id {
                            Some(if a <= b { (a, b) } else { (b, a) })
                        } else {
                            None
                        }
                    });
                    let pane_hovered_path = hover_preview
                        .as_ref()
                        .map(|hp| hp.detected)
                        .filter(|d| d.pane_id == *pane_id);

                    // 1. Cell backgrounds & underlines — iterate CompactCell directly (zero Vec<RenderCell>
                    //    unpack allocation) and horizontally run-merge contiguous same-color cells into 1 quad!
                    for r in 0..snap_rows {
                        let cy = origin_y + r as f32 * cell_h;
                        let row_slice = &compact.cells[r * snap_cols..(r + 1) * snap_cols];

                        let mut bg_run_start = 0usize;
                        let mut bg_run_color: u32 = default_bg_packed;
                        let mut ul_run_start = 0usize;
                        let mut ul_run_color: u32 = 0;
                        let mut ul_active = false;

                        for (c, cell) in row_slice.iter().enumerate() {
                            let flags = cell.3;
                            if (flags & FLAG_WIDE_SPACER) != 0 {
                                continue;
                            }

                            let bg = cell.2;
                            if bg != bg_run_color {
                                if bg_run_color != default_bg_packed && c > bg_run_start {
                                    dl.rect(
                                        Rect::new(
                                            origin_x + bg_run_start as f32 * cell_w,
                                            cy,
                                            (c - bg_run_start) as f32 * cell_w,
                                            cell_h,
                                        ),
                                        rulo_core::ipc::unpack_rgba(bg_run_color),
                                        Some(output_rect),
                                    );
                                }
                                bg_run_start = c;
                                bg_run_color = bg;
                            }

                            let has_ul = (flags & FLAG_UNDERLINE) != 0;
                            if has_ul {
                                let fg = cell.1;
                                if !ul_active {
                                    ul_active = true;
                                    ul_run_start = c;
                                    ul_run_color = fg;
                                } else if fg != ul_run_color {
                                    dl.rect(
                                        Rect::new(
                                            origin_x + ul_run_start as f32 * cell_w,
                                            cy + cell_h - 1.5,
                                            (c - ul_run_start) as f32 * cell_w,
                                            1.0,
                                        ),
                                        rulo_core::ipc::unpack_rgba(ul_run_color),
                                        Some(output_rect),
                                    );
                                    ul_run_start = c;
                                    ul_run_color = fg;
                                }
                            } else if ul_active {
                                dl.rect(
                                    Rect::new(
                                        origin_x + ul_run_start as f32 * cell_w,
                                        cy + cell_h - 1.5,
                                        (c - ul_run_start) as f32 * cell_w,
                                        1.0,
                                    ),
                                    rulo_core::ipc::unpack_rgba(ul_run_color),
                                    Some(output_rect),
                                );
                                ul_active = false;
                            }
                        }

                        if bg_run_color != default_bg_packed && snap_cols > bg_run_start {
                            dl.rect(
                                Rect::new(
                                    origin_x + bg_run_start as f32 * cell_w,
                                    cy,
                                    (snap_cols - bg_run_start) as f32 * cell_w,
                                    cell_h,
                                ),
                                rulo_core::ipc::unpack_rgba(bg_run_color),
                                Some(output_rect),
                            );
                        }
                        if ul_active && snap_cols > ul_run_start {
                            dl.rect(
                                Rect::new(
                                    origin_x + ul_run_start as f32 * cell_w,
                                    cy + cell_h - 1.5,
                                    (snap_cols - ul_run_start) as f32 * cell_w,
                                    1.0,
                                ),
                                rulo_core::ipc::unpack_rgba(ul_run_color),
                                Some(output_rect),
                            );
                        }

                        if let Some(((r0, c0), (r1, c1))) = pane_sel {
                            if r >= r0 && r <= r1 {
                                let sc = if r == r0 {
                                    selection_start_col(c0.min(snap_cols - 1), row_slice[c0.min(snap_cols - 1)].3)
                                } else {
                                    0
                                };
                                let ec = if r == r1 {
                                    c1.min(snap_cols - 1)
                                } else {
                                    snap_cols - 1
                                };
                                if ec >= sc {
                                    let extra_wide =
                                        if (row_slice[ec].3 & FLAG_WIDE) != 0 && ec + 1 < snap_cols
                                        {
                                            1
                                        } else {
                                            0
                                        };
                                    dl.rect(
                                        Rect::new(
                                            origin_x + sc as f32 * cell_w,
                                            cy,
                                            (ec - sc + 1 + extra_wide) as f32 * cell_w,
                                            cell_h,
                                        ),
                                        theme.selection_bg,
                                        Some(output_rect),
                                    );
                                }
                            }
                        }
                    }

                    if let Some(hp) = pane_hovered_path {
                        if hp.row < snap_rows && hp.col_start < snap_cols {
                            let cy = origin_y + hp.row as f32 * cell_h;
                            let c0 = hp.col_start;
                            let c1 = hp.col_end.min(snap_cols - 1);
                            let w = (c1.saturating_sub(c0) + 1) as f32 * cell_w;
                            let hx = origin_x + c0 as f32 * cell_w;
                            dl.rect(
                                Rect::new(hx, cy, w, cell_h),
                                theme.accent_orange.with_alpha(0.11),
                                Some(output_rect),
                            );
                            dl.rect(
                                Rect::new(hx, cy + cell_h - 1.5, w, 1.5),
                                theme.accent_orange.with_alpha(0.88),
                                Some(output_rect),
                            );
                        }
                    }

                    if let Some((url_pid, u_row, u_c0, u_c1)) = hovered_url {
                        if url_pid == pane_id && u_row < snap_rows && u_c0 < snap_cols {
                            let cy = origin_y + u_row as f32 * cell_h;
                            let c1 = u_c1.min(snap_cols - 1);
                            let w = (c1.saturating_sub(u_c0) + 1) as f32 * cell_w;
                            let hx = origin_x + u_c0 as f32 * cell_w;
                            let link_blue = Rgba::from_hex(0x60A5FA);
                            dl.rect(
                                Rect::new(hx, cy, w, cell_h),
                                link_blue.with_alpha(0.12),
                                Some(output_rect),
                            );
                            dl.rect(
                                Rect::new(hx, cy + cell_h - 1.5, w, 1.5),
                                link_blue.with_alpha(0.92),
                                Some(output_rect),
                            );
                        }
                    }

                    // Cursor (suppressed in raw PTY output when Warp Command Dock owns focus)
                    let active_block_cursor = !warp_active
                        && compact.cursor_visible
                        && is_focused
                        && window_focused
                        && !chrome.search_focused
                        && !settings_open;
                    if !warp_active
                        && compact.cursor_visible
                        && compact.cursor_row < snap_rows
                        && compact.cursor_col < snap_cols
                    {
                        let cur_x = origin_x + compact.cursor_col as f32 * cell_w;
                        let cur_y = origin_y + compact.cursor_row as f32 * cell_h;
                        let cur_flags = compact.cells
                            [compact.cursor_row * snap_cols + compact.cursor_col]
                            .3;
                        let cur_w = if compact.cursor_col + cursor_cell_span(cur_flags) <= snap_cols {
                            cursor_cell_span(cur_flags) as f32 * cell_w
                        } else {
                            cell_w
                        };
                        let cd = cursor_draw(
                            compact.cursor_shape,
                            active_block_cursor,
                            cur_x,
                            cur_y,
                            cur_w,
                            cell_h,
                        );
                        if cd.filled {
                            dl.rounded_rect(
                                cd.rect,
                                cd.radius,
                                theme.cursor_bg.with_alpha(0.88),
                                Rgba::new(0.0, 0.0, 0.0, 0.0),
                                0.0,
                                Some(output_rect),
                            );
                        } else {
                            dl.rounded_rect(
                                cd.rect,
                                cd.radius,
                                Rgba::new(0.0, 0.0, 0.0, 0.0),
                                theme.cursor_bg.with_alpha(0.55),
                                1.0,
                                Some(output_rect),
                            );
                        }
                    }

                    // 2. Cell glyphs — unpack fg color ONLY for non-blank visible characters!
                    for r in 0..snap_rows {
                        let cy = origin_y + r as f32 * cell_h;
                        let row_slice = &compact.cells[r * snap_cols..(r + 1) * snap_cols];
                        // Only a filled block inverts the glyph under it; bar/underline leave it as is.
                        let cursor_on_row = active_block_cursor
                            && compact.cursor_shape == rulo_core::terminal::CursorShapeKind::Block
                            && r == compact.cursor_row;
                        for (c, cell) in row_slice.iter().enumerate() {
                            let ch = cell.0;
                            let flags = cell.3;
                            if ch == ' ' || ch == '\0' || (flags & FLAG_WIDE_SPACER) != 0 {
                                continue;
                            }
                            let cx = origin_x + c as f32 * cell_w;
                            let face = terminal_face(flags);
                            let fg = if cursor_on_row && c == compact.cursor_col {
                                theme.cursor_fg
                            } else {
                                rulo_core::ipc::unpack_rgba(cell.1)
                            };
                            dl.cell_char(atlas, cx, cy, ch, face, fg, output_rect);
                        }
                    }

                    // IME preedit: underlined composition text drawn over the cursor cell.
                    if let Some(pre) = ime_preedit.filter(|p| {
                        !p.is_empty() && is_focused && !warp_active && !chrome.search_focused
                    }) && compact.cursor_row < snap_rows
                    {
                        let (chars, width_cells) = preedit_layout(pre);
                        let px = origin_x + compact.cursor_col as f32 * cell_w;
                        let py = origin_y + compact.cursor_row as f32 * cell_h;
                        let w = width_cells as f32 * cell_w;
                        dl.rect(Rect::new(px, py, w, cell_h), theme.terminal_bg, Some(output_rect));
                        for (ch, off) in chars {
                            dl.cell_char(
                                atlas,
                                px + off as f32 * cell_w,
                                py,
                                ch,
                                FontFace::TermRegular,
                                theme.text_primary,
                                output_rect,
                            );
                        }
                        dl.rect(
                            Rect::new(px, py + cell_h - 1.5, w, 1.5),
                            theme.text_primary,
                            Some(output_rect),
                        );
                    }

                    if compact.display_offset > 0 {
                        let label = "Jump to bottom (click) ↓";
                        let lw = atlas.measure_text(FontFace::UiSmall, label);
                        let pw = lw + 24.0;
                        let ph = 26.0;
                        let pill_rect = Rect::new(
                            output_rect.x + (output_rect.w - pw) * 0.5,
                            output_rect.y + output_rect.h - ph - 12.0,
                            pw,
                            ph,
                        );
                        let hover = !settings_open && pill_rect.contains(mx, my);
                        dl.rounded_rect(
                            pill_rect,
                            13.0,
                            if hover {
                                theme.pill_active_bg
                            } else {
                                theme.pill_bg.with_alpha(0.95)
                            },
                            theme.border,
                            1.0,
                            Some(output_rect),
                        );
                        dl.text_centered_in(
                            atlas,
                            pill_rect,
                            label,
                            FontFace::UiSmall,
                            theme.text_primary,
                            Some(pill_rect),
                        );
                        hits.push(HitRegion {
                            rect: pill_rect,
                            target: HitTarget::JumpToBottom(pane_id.clone()),
                        });
                    }
                }
            }

            // 3. Pinned Bottom Command Bar
            if let Some(dock_rect) = dock_card_rect {
                let dock_focused =
                    is_focused && window_focused && !chrome.search_focused && !settings_open;
                let dock_layout = draw_warp_command_dock(
                    dl,
                    atlas,
                    icons,
                    theme,
                    pane_id,
                    dock_rect,
                    dock_top_pad,
                    dock_chips_h,
                    dock_chips_gap,
                    dock_pad_x,
                    dock_bot_pad,
                    dock_max_cols,
                    dock_focused,
                    session_opt,
                    prompt_state,
                    &warp_prompts.history,
                );
                warp_dock_layouts.push(dock_layout);
                hits.push(HitRegion {
                    rect: dock_rect,
                    target: HitTarget::WarpDock(pane_id.clone()),
                });
            }

            if multi_pane && !is_focused && config.unfocused_split_dim > 0.005 {
                dl.rect(
                    *prect,
                    Rgba::new(0.0, 0.0, 0.0, config.unfocused_split_dim),
                    Some(*prect),
                );
            }

            if multi_pane && is_focused && config.active_pane_border {
                dl.rect(
                    Rect::new(prect.x, prect.y, prect.w, 2.0),
                    theme.accent_orange.with_alpha(0.8),
                    Some(*prect),
                );
            }
        }

        // Split dividers
        for div in dividers {
            let grab = match div.direction {
                SplitDirection::Vertical => {
                    Rect::new(div.rect.x - 3.0, div.rect.y, div.rect.w + 6.0, div.rect.h)
                }
                SplitDirection::Horizontal => {
                    Rect::new(div.rect.x, div.rect.y - 3.0, div.rect.w, div.rect.h + 6.0)
                }
            };
            let hover = !settings_open && grab.contains(mx, my);
            let col = if hover {
                theme.accent_orange.with_alpha(0.7)
            } else {
                theme.divider
            };
            let draw_r = if hover {
                match div.direction {
                    SplitDirection::Vertical => {
                        Rect::new(div.rect.x - 0.5, div.rect.y, 2.0, div.rect.h)
                    }
                    SplitDirection::Horizontal => {
                        Rect::new(div.rect.x, div.rect.y - 0.5, div.rect.w, 2.0)
                    }
                }
            } else {
                div.rect
            };
            dl.rect(draw_r, col, None);
            hits.push(HitRegion {
                rect: grab,
                target: HitTarget::Divider {
                    path: div.path,
                    direction: div.direction,
                    container_rect: div.container_rect,
                },
            });
        }
    }

    // Draggable sidebar right border hitbox (on top of panes & sidebar!)
    hits.push(HitRegion {
        rect: sidebar_border_grab,
        target: HitTarget::SidebarResize,
    });

    // Deferred floating hover tooltips (always rendered cleanly above terminal panes!)
    if let Some((tip_rect, line1, line2)) = deferred_tooltip {
        dl.rounded_rect(
            tip_rect,
            8.0,
            Rgba::from_hex(0x181820).with_alpha(0.98),
            Rgba::from_hex(0x323240),
            1.0,
            None,
        );
        dl.text_vcentered_truncated(
            atlas,
            tip_rect.x + 11.0,
            tip_rect.y + 14.5,
            tip_rect.w - 22.0,
            &line1,
            FontFace::UiSmall,
            theme.text_primary,
            Some(tip_rect),
        );
        dl.text_vcentered_truncated(
            atlas,
            tip_rect.x + 11.0,
            tip_rect.y + 30.5,
            tip_rect.w - 22.0,
            &line2,
            FontFace::UiTiny,
            theme.text_muted,
            Some(tip_rect),
        );
    }

    // Hover File Preview Floating Popover (rendered cleanly over terminal panes!)
    let mut preview_popover_rect = None;
    if !settings_open {
        if let Some(hp) = hover_preview {
            preview_popover_rect = Some(draw_file_preview_popover(
                dl,
                &mut hits,
                hp.data,
                hp.anchor_rect,
                sidebar_w,
                width,
                height,
                mouse_pos,
                theme,
                atlas,
                icons,
            ));
        }
    }

    // Subtle Floating Feedback Toast (e.g. "Copied", "Copied path", "Revealed in Finder")
    if let Some(msg) = toast {
        draw_toast(dl, main_rect, msg, theme, atlas);
    }

    // 6. Tabbed Settings Modal Overlay
    if settings_open {
        draw_settings_modal(
            dl,
            &mut hits,
            config,
            settings_tab,
            capturing_shortcut,
            settings_scroll,
            theme,
            atlas,
            icons,
            width,
            height,
            mouse_pos,
        );
    }

    UiFrameOutput {
        hit_regions: hits,
        sidebar_list_rect,
        action_row_rects,
        tab_rects: tab_slots,
        session_row_rects,
        filter_anim_interval_ms,
        main_rect,
        pane_rects,
        pane_output_layouts,
        warp_dock_layouts,
        pane_sizes,
        preview_popover_rect,
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_file_preview_popover(
    dl: &mut DrawList,
    hits: &mut Vec<HitRegion>,
    data: &FilePreviewData,
    anchor: Rect,
    sidebar_w: f32,
    width: f32,
    height: f32,
    mouse_pos: (f32, f32),
    theme: &Theme,
    atlas: &mut GlyphAtlas,
    icons: &IconAtlas,
) -> Rect {
    let (mx, my) = mouse_pos;
    let min_x = sidebar_w + 10.0;
    let avail_w = (width - min_x - 12.0).max(260.0);
    let pop_w = 468.0f32.min(avail_w);

    let header_h = 46.0;
    let footer_h = 38.0;
    let line_h = 16.0;
    let code_pad_y = 8.0;
    let shown_lines = data.lines.len().clamp(1, 16);
    let extra_trunc = if data.truncated { 16.0 } else { 0.0 };
    let max_code_h = (height - TOPBAR_H - header_h - footer_h - 48.0).clamp(64.0, 276.0);
    let code_h = (shown_lines as f32 * line_h + code_pad_y * 2.0 + extra_trunc).min(max_code_h);
    let pop_h = header_h + code_h + footer_h;

    // Place above anchor if space permits; otherwise below anchor
    let pop_y = if anchor.y - pop_h - 8.0 >= TOPBAR_H + 6.0 {
        anchor.y - pop_h - 8.0
    } else {
        (anchor.y + anchor.h + 6.0).min((height - pop_h - 8.0).max(TOPBAR_H + 6.0))
    };
    let pop_x = anchor
        .x
        .clamp(min_x, (width - pop_w - 10.0).max(min_x))
        .round();
    let card = Rect::new(pop_x, pop_y.round(), pop_w, pop_h);

    // Subtle elevation shadow
    dl.rounded_rect(
        Rect::new(card.x - 2.0, card.y + 4.0, card.w + 4.0, card.h + 4.0),
        12.0,
        Rgba::new(0.0, 0.0, 0.0, 0.42),
        Rgba::new(0.0, 0.0, 0.0, 0.0),
        0.0,
        None,
    );
    dl.rounded_rect(
        card,
        10.0,
        Rgba::from_hex(0x14141B),
        Rgba::from_hex(0x313140),
        1.0,
        None,
    );
    hits.push(HitRegion {
        rect: card,
        target: HitTarget::PreviewCard,
    });

    // Header: Badge + File name + Meta summary (row 1), Short path (row 2)
    let row1_cy = card.y + 15.5;
    let row2_cy = card.y + 33.5;

    let badge_w = (atlas.measure_text(FontFace::UiTiny, &data.badge) + 12.0).clamp(28.0, 52.0);
    let badge_rect = Rect::new(card.x + 12.0, row1_cy - 8.5, badge_w, 17.0);
    let (badge_bg, badge_fg) = if data.is_dir {
        (Rgba::from_hex(0x1D2B3A), Rgba::from_hex(0x60A5FA))
    } else if data.is_binary {
        (Rgba::from_hex(0x2B2335), Rgba::from_hex(0xC084FC))
    } else {
        (Rgba::from_hex(0x2B2118), theme.accent_orange)
    };
    dl.rounded_rect(badge_rect, 4.5, badge_bg, badge_fg.with_alpha(0.35), 1.0, Some(card));
    dl.text_centered_in(
        atlas,
        badge_rect,
        &data.badge,
        FontFace::UiTiny,
        badge_fg,
        Some(badge_rect),
    );

    let meta_w = atlas.measure_text(FontFace::UiTiny, &data.meta_summary);
    dl.text_vcentered(
        atlas,
        card.x + card.w - meta_w - 12.0,
        row1_cy,
        &data.meta_summary,
        FontFace::UiTiny,
        theme.text_muted,
        Some(card),
    );

    let name_x = badge_rect.x + badge_rect.w + 8.0;
    let name_max_w = (card.x + card.w - meta_w - 22.0 - name_x).max(60.0);
    dl.text_vcentered_truncated(
        atlas,
        name_x,
        row1_cy,
        name_max_w,
        &data.file_name,
        FontFace::UiMedium,
        theme.text_primary,
        Some(card),
    );

    dl.text_vcentered_truncated(
        atlas,
        card.x + 12.0,
        row2_cy,
        card.w - 24.0,
        &data.short_path,
        FontFace::UiTiny,
        theme.text_muted,
        Some(card),
    );

    // Code / Directory Preview Area
    let code_rect = Rect::new(card.x + 1.0, card.y + header_h, card.w - 2.0, code_h);
    dl.rect(code_rect, Rgba::from_hex(0x0D0D13), Some(card));
    dl.rect(
        Rect::new(card.x + 1.0, code_rect.y, card.w - 2.0, 1.0),
        Rgba::from_hex(0x242430),
        Some(card),
    );
    dl.rect(
        Rect::new(card.x + 1.0, code_rect.y + code_rect.h - 1.0, card.w - 2.0, 1.0),
        Rgba::from_hex(0x242430),
        Some(card),
    );

    let has_line_nums = data.lines.iter().any(|l| l.number.is_some());
    let gutter_w = if has_line_nums { 38.0 } else { 12.0 };
    if has_line_nums {
        dl.rect(
            Rect::new(code_rect.x + gutter_w - 4.0, code_rect.y + 1.0, 1.0, code_rect.h - 2.0),
            Rgba::from_hex(0x1C1C26),
            Some(code_rect),
        );
    }

    let mut ly = code_rect.y + code_pad_y;
    for line in &data.lines {
        if ly + line_h > code_rect.y + code_rect.h - 2.0 {
            break;
        }
        let line_cy = ly + line_h * 0.5;
        if line.highlighted {
            dl.rect(
                Rect::new(code_rect.x, ly, code_rect.w, line_h),
                theme.accent_orange.with_alpha(0.14),
                Some(code_rect),
            );
            dl.rect(
                Rect::new(code_rect.x, ly, 2.5, line_h),
                theme.accent_orange,
                Some(code_rect),
            );
        }
        if let Some(num) = line.number {
            let num_s = num.to_string();
            let nw = atlas.measure_text(FontFace::UiTiny, &num_s);
            dl.text_vcentered(
                atlas,
                code_rect.x + gutter_w - 10.0 - nw,
                line_cy,
                &num_s,
                FontFace::UiTiny,
                if line.highlighted {
                    theme.accent_orange
                } else {
                    theme.text_dim
                },
                Some(code_rect),
            );
        }
        let text_color = if data.is_dir && line.text.ends_with('/') {
            Rgba::from_hex(0x93C5FD)
        } else if data.is_binary || line.number.is_none() && !data.is_dir {
            theme.text_secondary
        } else if line.highlighted {
            theme.text_primary
        } else {
            theme.text_primary.with_alpha(0.90)
        };
        dl.text_vcentered_truncated(
            atlas,
            code_rect.x + gutter_w + 4.0,
            line_cy,
            (code_rect.w - gutter_w - 14.0).max(40.0),
            &line.text,
            FontFace::UiSmall,
            text_color,
            Some(code_rect),
        );
        ly += line_h;
    }

    if data.truncated && ly + 12.0 <= code_rect.y + code_rect.h {
        dl.text_vcentered(
            atlas,
            code_rect.x + gutter_w + 4.0,
            ly + 6.0,
            "… more lines (click Copy or Finder to inspect full file)",
            FontFace::UiTiny,
            theme.text_dim,
            Some(code_rect),
        );
    }

    // Footer Action Bar: Copy | Copy path | Finder
    let footer_y = code_rect.y + code_rect.h;
    let footer_cy = footer_y + footer_h * 0.5;
    let btn_h = 25.0;
    let mut bx = card.x + 10.0;

    let mut actions: Vec<(IconId, &str, HitTarget)> = Vec::with_capacity(3);
    if !data.is_binary {
        actions.push((
            IconId::Copy,
            if data.is_dir { "Copy list" } else { "Copy" },
            HitTarget::PreviewCopyContent,
        ));
    }
    actions.push((IconId::PathLink, "Copy path", HitTarget::PreviewCopyPath));
    actions.push((IconId::Folder, "Finder", HitTarget::PreviewOpenFinder));

    for (icon_id, label, target) in actions {
        let lw = atlas.measure_text(FontFace::UiSmall, label);
        let bw = lw + 34.0;
        let btn = Rect::new(bx, (footer_cy - btn_h * 0.5).round(), bw, btn_h);
        let hover = btn.contains(mx, my);
        dl.rounded_rect(
            btn,
            6.5,
            if hover {
                theme.pill_active_bg
            } else {
                theme.pill_bg
            },
            if hover {
                theme.accent_orange.with_alpha(0.65)
            } else {
                theme.border
            },
            1.0,
            Some(card),
        );
        dl.icon_centered(
            icons,
            btn.x + 14.0,
            footer_cy,
            12.5,
            icon_id,
            if hover { 1.0 } else { 0.85 },
            Some(btn),
        );
        dl.text_vcentered(
            atlas,
            btn.x + 24.0,
            footer_cy,
            label,
            FontFace::UiSmall,
            if hover {
                theme.text_primary
            } else {
                theme.text_secondary
            },
            Some(btn),
        );
        hits.push(HitRegion { rect: btn, target });
        bx += bw + 8.0;
    }

    card
}

fn draw_toast(
    dl: &mut DrawList,
    main_rect: Rect,
    msg: &str,
    theme: &Theme,
    atlas: &mut GlyphAtlas,
) {
    let tw = atlas.measure_text(FontFace::UiSmall, msg);
    let pw = (tw + 32.0).clamp(84.0, 260.0);
    let ph = 28.0;
    let rect = Rect::new(
        (main_rect.x + main_rect.w - pw - 16.0).max(main_rect.x + 12.0),
        (main_rect.y + main_rect.h - ph - 16.0).max(main_rect.y + 12.0),
        pw,
        ph,
    );
    let cy = rect.y + rect.h * 0.5;
    dl.rounded_rect(
        rect,
        14.0,
        Rgba::from_hex(0x181822).with_alpha(0.96),
        theme.status_done.with_alpha(0.55),
        1.0,
        None,
    );
    dl.circle(rect.x + 13.0, cy, 3.2, theme.status_done, Some(rect));
    dl.text_vcentered_truncated(
        atlas,
        rect.x + 22.0,
        cy,
        rect.w - 30.0,
        msg,
        FontFace::UiSmall,
        theme.text_primary,
        Some(rect),
    );
}

fn compute_ring_visual(
    agent: AgentKind,
    quota: &QuotaView,
    mode: QuotaRingMode,
    hover: bool,
) -> (f32, Rgba, Rgba) {
    let track = if hover {
        Rgba::from_hex(0x363645)
    } else {
        Rgba::from_hex(0x282834)
    };
    let [r, g, b] = agent.brand_rgb();
    let brand = Rgba::new(r, g, b, 1.0);

    let Some(used) = quota.effective_used_percent() else {
        return (0.0, brand, track);
    };
    let rem = (100.0 - used).clamp(0.0, 100.0);

    let arc_color = if quota.rate_limited || rem <= 10.0 {
        Rgba::from_hex(0xF87171)
    } else if rem <= 25.0 {
        Rgba::from_hex(0xF59E0B)
    } else {
        brand
    };

    let progress = match mode {
        QuotaRingMode::Remaining => rem / 100.0,
        QuotaRingMode::Used => used / 100.0,
    };

    (progress, arc_color, track)
}

#[allow(clippy::too_many_arguments)]
fn draw_settings_modal(
    dl: &mut DrawList,
    hits: &mut Vec<HitRegion>,
    config: &AppConfig,
    tab: SettingsTab,
    capturing_shortcut: Option<&str>,
    settings_scroll: f32,
    theme: &Theme,
    atlas: &mut GlyphAtlas,
    icons: &IconAtlas,
    width: f32,
    height: f32,
    mouse_pos: (f32, f32),
) {
    let (mx, my) = mouse_pos;
    let full = Rect::new(0.0, 0.0, width, height);
    dl.rect(full, Rgba::new(0.0, 0.0, 0.0, 0.62), None);
    hits.push(HitRegion {
        rect: full,
        target: HitTarget::SettingsBackdrop,
    });

    let card_w = 556.0f32.min(width - 40.0);
    let card_h = 544.0f32.min(height - 44.0);
    let card_x = ((width - card_w) * 0.5).round();
    let card_y = ((height - card_h) * 0.5).round();
    let card = Rect::new(card_x, card_y, card_w, card_h);

    dl.rounded_rect(
        card,
        12.0,
        Rgba::from_hex(0x14141A),
        Rgba::from_hex(0x2B2B36),
        1.0,
        None,
    );
    hits.push(HitRegion {
        rect: card,
        target: HitTarget::SettingsCard,
    });

    // Header (optically centered at card.y + 23) with Nerd Font Gear icon
    let header_cy = card.y + 23.0;
    let gear_box = Rect::new(card.x + 18.0, header_cy - 8.0, 16.0, 16.0);
    dl.glyph_centered_in(
        atlas,
        gear_box,
        NF_GEAR,
        FontFace::UiSmall,
        theme.accent_orange,
        Some(card),
    );
    dl.text_vcentered(
        atlas,
        card.x + 39.0,
        header_cy,
        "Settings",
        FontFace::UiMedium,
        theme.text_primary,
        Some(card),
    );
    let close_rect = Rect::new(card.x + card.w - 38.0, header_cy - 12.0, 24.0, 24.0);
    if close_rect.contains(mx, my) {
        dl.rounded_rect(
            close_rect,
            6.0,
            theme.pill_hover_bg,
            Rgba::new(0.0, 0.0, 0.0, 0.0),
            0.0,
            None,
        );
    }
    dl.glyph_centered_in(
        atlas,
        close_rect,
        '×',
        FontFace::UiMedium,
        theme.text_secondary,
        Some(card),
    );
    hits.push(HitRegion {
        rect: close_rect,
        target: HitTarget::SettingsClose,
    });

    // 4-Tab Bar with Nerd Font Icons: General | Panes | Notifications | Shortcuts
    let left_x = card.x + 20.0;
    let right_edge = card.x + card.w - 20.0;
    let tab_bar_w = right_edge - left_x;
    let tab_bar = Rect::new(left_x, card.y + 46.0, tab_bar_w, 32.0);
    dl.rounded_rect(tab_bar, 7.0, theme.input_bg, theme.border, 1.0, None);

    let tabs = [
        (SettingsTab::General, NF_GEAR, "General"),
        (SettingsTab::Panes, NF_COLUMNS, "Panes"),
        (SettingsTab::Notifications, NF_BELL, "Notifications"),
        (SettingsTab::Shortcuts, NF_KEYBOARD, "Shortcuts"),
    ];
    let seg_w = (tab_bar.w - 6.0) / 4.0;
    for (i, (st, icon_ch, label)) in tabs.iter().enumerate() {
        let r = Rect::new(
            tab_bar.x + 3.0 + i as f32 * seg_w,
            tab_bar.y + 3.0,
            seg_w,
            tab_bar.h - 6.0,
        );
        let active = *st == tab;
        if active {
            dl.rounded_rect(
                r,
                5.5,
                theme.pill_active_bg,
                Rgba::from_hex(0x363646),
                1.0,
                None,
            );
        } else if r.contains(mx, my) {
            dl.rounded_rect(
                r,
                5.5,
                theme.pill_hover_bg,
                Rgba::new(0.0, 0.0, 0.0, 0.0),
                0.0,
                None,
            );
        }
        let gw = atlas.get_or_rasterize(FontFace::UiTiny, *icon_ch).advance;
        let lw = atlas.measure_text(FontFace::UiSmall, label);
        let gap = 5.0;
        let total = gw + gap + lw;
        let sx = r.x + (r.w - total) * 0.5;
        let cy = r.y + r.h * 0.5;
        dl.glyph_centered_in(
            atlas,
            Rect::new(sx, cy - 7.0, gw, 14.0),
            *icon_ch,
            FontFace::UiTiny,
            if active {
                theme.accent_orange
            } else {
                theme.text_dim
            },
            Some(r),
        );
        dl.text_vcentered(
            atlas,
            sx + gw + gap,
            cy,
            label,
            FontFace::UiSmall,
            if active {
                theme.text_primary
            } else {
                theme.text_secondary
            },
            Some(r),
        );
        hits.push(HitRegion {
            rect: r,
            target: HitTarget::SettingsTabSelect(*st),
        });
    }

    let footer_y = card.y + card.h - 48.0;
    let body_clip = Rect::new(card.x + 1.0, card.y + 84.0, card.w - 2.0, (footer_y - (card.y + 84.0)).max(1.0));
    let mut y = card.y + 98.0;

    match tab {
        SettingsTab::General => {
            draw_settings_section_header(dl, atlas, theme, body_clip, left_x, y, NF_TERMINAL, "TERMINAL & TYPOGRAPHY");
            y += 20.0;

            let font_btn = Rect::new(right_edge - 172.0, y, 172.0, 28.0);
            let row_cy = font_btn.y + font_btn.h * 0.5;
            draw_settings_row_label(dl, atlas, theme, body_clip, left_x, row_cy, NF_FONT, "Font Family");
            dl.rounded_rect(
                font_btn,
                6.0,
                if font_btn.contains(mx, my) {
                    theme.pill_active_bg
                } else {
                    theme.pill_bg
                },
                theme.border,
                1.0,
                None,
            );
            dl.text_centered_in(
                atlas,
                font_btn,
                &config.font_family,
                FontFace::UiSmall,
                theme.text_primary,
                Some(font_btn),
            );
            hits.push(HitRegion {
                rect: font_btn,
                target: HitTarget::SettingsCycleFont,
            });
            y += 38.0;

            draw_stepper_row(
                dl,
                hits,
                theme,
                atlas,
                body_clip,
                left_x,
                right_edge,
                y,
                NF_TEXT_HEIGHT,
                "Font Size",
                &format!("{:.1} pt", config.font_size),
                HitTarget::SettingsFontDec,
                HitTarget::SettingsFontInc,
                mouse_pos,
            );
            y += 38.0;

            draw_stepper_row(
                dl,
                hits,
                theme,
                atlas,
                body_clip,
                left_x,
                right_edge,
                y,
                NF_SIDEBAR_W,
                "Sidebar Width",
                &format!("{:.0} px", config.sidebar_width),
                HitTarget::SettingsSidebarDec,
                HitTarget::SettingsSidebarInc,
                mouse_pos,
            );
            y += 38.0;

            // Terminal Input Mode: Classic direct PTY vs pinned bottom Command Bar
            let im_w = 196.0;
            let im_seg = Rect::new(right_edge - im_w, y, im_w, 28.0);
            let im_cy = im_seg.y + im_seg.h * 0.5;
            draw_settings_row_label(dl, atlas, theme, body_clip, left_x, im_cy, NF_TERMINAL, "Input Mode");
            dl.rounded_rect(im_seg, 6.0, theme.input_bg, theme.border, 1.0, None);
            let classic_r = Rect::new(im_seg.x + 2.0, im_seg.y + 2.0, im_w * 0.5 - 3.0, 24.0);
            let warp_r = Rect::new(
                im_seg.x + im_w * 0.5 + 1.0,
                im_seg.y + 2.0,
                im_w * 0.5 - 3.0,
                24.0,
            );
            for (r, label, active, target) in [
                (
                    classic_r,
                    "Classic",
                    config.input_mode == TerminalInputMode::Classic,
                    HitTarget::SettingsInputClassic,
                ),
                (
                    warp_r,
                    "Command Bar",
                    config.input_mode == TerminalInputMode::Warp,
                    HitTarget::SettingsInputWarp,
                ),
            ] {
                if active {
                    dl.rounded_rect(
                        r,
                        5.0,
                        theme.pill_active_bg,
                        Rgba::from_hex(0x363646),
                        1.0,
                        None,
                    );
                }
                dl.text_centered_in(
                    atlas,
                    r,
                    label,
                    FontFace::UiSmall,
                    if active {
                        theme.text_primary
                    } else {
                        theme.text_secondary
                    },
                    Some(r),
                );
                hits.push(HitRegion { rect: r, target });
            }
            y += 48.0;

            draw_settings_section_header(dl, atlas, theme, body_clip, left_x, y, NF_RING, "AGENT QUOTA RINGS");
            y += 20.0;

            let seg_w = 176.0;
            let seg = Rect::new(right_edge - seg_w, y, seg_w, 28.0);
            let seg_cy = seg.y + seg.h * 0.5;
            draw_settings_row_label(dl, atlas, theme, body_clip, left_x, seg_cy, NF_SLIDERS, "Ring Fill Mode");
            dl.rounded_rect(seg, 6.0, theme.input_bg, theme.border, 1.0, None);
            let rem_r = Rect::new(seg.x + 2.0, seg.y + 2.0, seg_w * 0.5 - 3.0, 24.0);
            let used_r = Rect::new(seg.x + seg_w * 0.5 + 1.0, seg.y + 2.0, seg_w * 0.5 - 3.0, 24.0);
            for (r, label, active, target) in [
                (
                    rem_r,
                    "Remaining",
                    config.quota_ring_mode == QuotaRingMode::Remaining,
                    HitTarget::SettingsQuotaRemaining,
                ),
                (
                    used_r,
                    "Used",
                    config.quota_ring_mode == QuotaRingMode::Used,
                    HitTarget::SettingsQuotaUsed,
                ),
            ] {
                if active {
                    dl.rounded_rect(
                        r,
                        5.0,
                        theme.pill_active_bg,
                        Rgba::from_hex(0x363646),
                        1.0,
                        None,
                    );
                }
                dl.text_centered_in(
                    atlas,
                    r,
                    label,
                    FontFace::UiSmall,
                    if active {
                        theme.text_primary
                    } else {
                        theme.text_secondary
                    },
                    Some(r),
                );
                hits.push(HitRegion { rect: r, target });
            }
        }
        SettingsTab::Panes => {
            draw_settings_section_header(dl, atlas, theme, body_clip, left_x, y, NF_COLUMNS, "SPLIT PANES");
            y += 20.0;

            draw_stepper_row(
                dl,
                hits,
                theme,
                atlas,
                body_clip,
                left_x,
                right_edge,
                y,
                NF_SLIDERS,
                "Unfocused Pane Dimming",
                &format!("{:.0}%", config.unfocused_split_dim * 100.0),
                HitTarget::SettingsDimDec,
                HitTarget::SettingsDimInc,
                mouse_pos,
            );
            y += 38.0;

            draw_toggle_row(
                dl,
                hits,
                theme,
                atlas,
                body_clip,
                left_x,
                right_edge,
                y,
                NF_MOUSE,
                "Focus Follows Mouse Hover",
                config.focus_follows_mouse,
                HitTarget::SettingsToggleFocusMouse,
                mouse_pos,
            );
            y += 38.0;

            draw_toggle_row(
                dl,
                hits,
                theme,
                atlas,
                body_clip,
                left_x,
                right_edge,
                y,
                NF_COPY,
                "Copy Selection to Clipboard",
                config.copy_on_select,
                HitTarget::SettingsToggleCopySelect,
                mouse_pos,
            );
            y += 38.0;

            draw_toggle_row(
                dl,
                hits,
                theme,
                atlas,
                body_clip,
                left_x,
                right_edge,
                y,
                NF_BORDER,
                "Active Split Accent Indicator",
                config.active_pane_border,
                HitTarget::SettingsToggleActiveBorder,
                mouse_pos,
            );
            y += 38.0;

            draw_stepper_row(
                dl,
                hits,
                theme,
                atlas,
                body_clip,
                left_x,
                right_edge,
                y,
                NF_COLUMNS,
                "Pane Inner Padding",
                &format!("{:.0} px", config.pane_padding),
                HitTarget::SettingsPaddingDec,
                HitTarget::SettingsPaddingInc,
                mouse_pos,
            );
            y += 46.0;

            dl.text_vcentered(
                atlas,
                left_x,
                y,
                "Tip: Drag split dividers to resize, or double-click a divider to equalize.",
                FontFace::UiTiny,
                theme.text_muted,
                Some(body_clip),
            );
        }
        SettingsTab::Notifications => {
            draw_settings_section_header(
                dl,
                atlas,
                theme,
                body_clip,
                left_x,
                y,
                NF_BELL,
                "NOTIFICATIONS, VOLUME & REPEAT",
            );
            y += 18.0;

            draw_toggle_row(
                dl,
                hits,
                theme,
                atlas,
                body_clip,
                left_x,
                right_edge,
                y,
                NF_BELL,
                if cfg!(target_os = "macos") {
                    "Interactive macOS Banners"
                } else if cfg!(target_os = "windows") {
                    "Interactive Windows Notifications"
                } else {
                    "Interactive Desktop Notifications"
                },
                config.notifications_enabled,
                HitTarget::SettingsToggleNotify,
                mouse_pos,
            );
            y += 34.0;

            draw_toggle_row(
                dl,
                hits,
                theme,
                atlas,
                body_clip,
                left_x,
                right_edge,
                y,
                NF_MUSIC,
                "Notification Sounds",
                config.sound_enabled,
                HitTarget::SettingsToggleSound,
                mouse_pos,
            );
            y += 34.0;

            draw_stepper_row(
                dl,
                hits,
                theme,
                atlas,
                body_clip,
                left_x,
                right_edge,
                y,
                NF_VOLUME,
                "Sound Volume",
                &format!("{:.0}%", config.sound_volume * 100.0),
                HitTarget::SettingsVolDec,
                HitTarget::SettingsVolInc,
                mouse_pos,
            );
            y += 34.0;

            draw_stepper_row(
                dl,
                hits,
                theme,
                atlas,
                body_clip,
                left_x,
                right_edge,
                y,
                NF_REPEAT,
                "Sound Repeatability",
                &format!("{}x", config.sound_repeat),
                HitTarget::SettingsRepeatDec,
                HitTarget::SettingsRepeatInc,
                mouse_pos,
            );
            y += 36.0;

            let row_cy = y + 13.0;
            draw_settings_row_label(dl, atlas, theme, body_clip, left_x, row_cy, NF_BOLT, "Notify On");
            let mut px = right_edge - 252.0;
            for (label, enabled, target) in [
                ("Done", config.notify_on_complete, HitTarget::SettingsToggleComplete),
                ("Approval", config.notify_on_blocked, HitTarget::SettingsToggleBlocked),
                ("Error/Limit", config.notify_on_failed, HitTarget::SettingsToggleFailed),
            ] {
                let pw = 80.0;
                let pr = Rect::new(px, y, pw, 26.0);
                dl.rounded_rect(
                    pr,
                    6.0,
                    if enabled {
                        theme.accent_orange.with_alpha(0.22)
                    } else {
                        theme.pill_bg
                    },
                    if enabled {
                        theme.accent_orange.with_alpha(0.75)
                    } else {
                        theme.border
                    },
                    1.0,
                    None,
                );
                dl.text_centered_in(
                    atlas,
                    pr,
                    label,
                    FontFace::UiTiny,
                    if enabled {
                        theme.text_primary
                    } else {
                        theme.text_muted
                    },
                    Some(pr),
                );
                hits.push(HitRegion { rect: pr, target });
                px += pw + 6.0;
            }
            y += 40.0;

            draw_settings_section_header(
                dl,
                atlas,
                theme,
                body_clip,
                left_x,
                y,
                NF_MUSIC,
                "PER-AGENT SOUND TYPE (CLICK TO CYCLE · ▶ PREVIEW)",
            );
            y += 16.0;

            let agents = [
                AgentKind::Agy,
                AgentKind::Claude,
                AgentKind::Codex,
                AgentKind::OpenCode,
                AgentKind::Gemini,
                AgentKind::Shell,
            ];
            let col_gap = 10.0f32;
            let col_w = ((right_edge - left_x) - col_gap) * 0.5;
            let card_row_h = 34.0f32;
            for (idx, agent) in agents.iter().enumerate() {
                let col = idx % 2;
                let row = idx / 2;
                let rx = left_x + col as f32 * (col_w + col_gap);
                let ry = y + row as f32 * (card_row_h + 7.0);
                let item_r = Rect::new(rx, ry, col_w, card_row_h);
                if item_r.y + item_r.h > footer_y - 4.0 {
                    continue;
                }
                dl.rounded_rect(
                    item_r,
                    7.0,
                    Rgba::from_hex(0x181822),
                    theme.border,
                    1.0,
                    Some(body_clip),
                );
                let ic_cy = item_r.y + item_r.h * 0.5;
                dl.agent_icon(
                    icons,
                    item_r.x + 15.0,
                    ic_cy,
                    14.5,
                    *agent,
                    1.0,
                    Some(item_r),
                );
                let short_name = match agent {
                    AgentKind::Agy => "Antigravity",
                    AgentKind::Claude => "Claude",
                    AgentKind::Codex => "Codex",
                    AgentKind::OpenCode => "OpenCode",
                    AgentKind::Gemini => "Gemini",
                    AgentKind::Shell => "Shell",
                };
                dl.text_vcentered(
                    atlas,
                    item_r.x + 28.0,
                    ic_cy,
                    short_name,
                    FontFace::UiSmall,
                    theme.text_primary,
                    Some(item_r),
                );

                // Preview ▶ button
                let play_r = Rect::new(item_r.x + item_r.w - 28.0, item_r.y + 5.0, 23.0, 24.0);
                let play_hover = play_r.contains(mx, my);
                dl.rounded_rect(
                    play_r,
                    5.0,
                    if play_hover {
                        theme.accent_orange.with_alpha(0.24)
                    } else {
                        theme.pill_bg
                    },
                    if play_hover {
                        theme.accent_orange.with_alpha(0.70)
                    } else {
                        theme.border
                    },
                    1.0,
                    Some(item_r),
                );
                dl.glyph_centered_in(
                    atlas,
                    play_r,
                    NF_PLAY,
                    FontFace::UiTiny,
                    if play_hover {
                        theme.accent_orange
                    } else {
                        theme.text_secondary
                    },
                    Some(play_r),
                );
                hits.push(HitRegion {
                    rect: play_r,
                    target: HitTarget::SettingsPreviewAgentSound(*agent),
                });

                // Sound preset cycle pill
                let preset = config.sound_for_agent(agent.id());
                let preset_label = if preset.eq_ignore_ascii_case("default") {
                    "Default"
                } else if preset.eq_ignore_ascii_case("none") {
                    "Muted"
                } else {
                    preset.strip_prefix("RULO-").unwrap_or(preset)
                };
                let pill_w = 88.0f32;
                let pill_r = Rect::new(play_r.x - pill_w - 5.0, item_r.y + 5.0, pill_w, 24.0);
                let pill_hover = pill_r.contains(mx, my);
                let is_custom = !preset.eq_ignore_ascii_case("default");
                dl.rounded_rect(
                    pill_r,
                    5.0,
                    if pill_hover {
                        theme.pill_active_bg
                    } else if is_custom {
                        theme.accent_orange.with_alpha(0.14)
                    } else {
                        theme.pill_bg
                    },
                    if is_custom {
                        theme.accent_orange.with_alpha(0.55)
                    } else {
                        theme.border
                    },
                    1.0,
                    Some(item_r),
                );
                dl.text_centered_in(
                    atlas,
                    pill_r,
                    preset_label,
                    FontFace::UiTiny,
                    if is_custom || pill_hover {
                        theme.text_primary
                    } else {
                        theme.text_secondary
                    },
                    Some(pill_r),
                );
                hits.push(HitRegion {
                    rect: pill_r,
                    target: HitTarget::SettingsCycleAgentSound(*agent),
                });
            }
        }
        SettingsTab::Shortcuts => {
            draw_settings_section_header(
                dl,
                atlas,
                theme,
                body_clip,
                left_x,
                y,
                NF_KEYBOARD,
                "CLICK ANY SHORTCUT TO REBIND (SCROLL FOR MORE)",
            );

            // Reset Defaults button
            let reset_r = Rect::new(right_edge - 112.0, y - 10.0, 112.0, 22.0);
            let reset_hover = reset_r.contains(mx, my);
            dl.rounded_rect(
                reset_r,
                5.5,
                if reset_hover {
                    theme.pill_active_bg
                } else {
                    theme.pill_bg
                },
                theme.border,
                1.0,
                Some(body_clip),
            );
            let rgw = atlas.get_or_rasterize(FontFace::UiTiny, NF_RESET).advance;
            let rlw = atlas.measure_text(FontFace::UiTiny, "Reset Defaults");
            let rsx = reset_r.x + (reset_r.w - (rgw + 4.0 + rlw)) * 0.5;
            let rcy = reset_r.y + reset_r.h * 0.5;
            dl.glyph_centered_in(
                atlas,
                Rect::new(rsx, rcy - 6.0, rgw, 12.0),
                NF_RESET,
                FontFace::UiTiny,
                if reset_hover {
                    theme.accent_orange
                } else {
                    theme.text_dim
                },
                Some(reset_r),
            );
            dl.text_vcentered(
                atlas,
                rsx + rgw + 4.0,
                rcy,
                "Reset Defaults",
                FontFace::UiTiny,
                if reset_hover {
                    theme.text_primary
                } else {
                    theme.text_secondary
                },
                Some(reset_r),
            );
            hits.push(HitRegion {
                rect: reset_r,
                target: HitTarget::SettingsResetShortcuts,
            });

            let list_top = y + 18.0;
            let list_clip = Rect::new(
                left_x - 2.0,
                list_top,
                (right_edge - left_x) + 4.0,
                (footer_y - list_top - 6.0).max(1.0),
            );

            let editable_shortcuts: [(char, &str, &str); 18] = [
                (NF_TERMINAL, "New Tab", "new_tab"),
                (NF_COLUMNS, "Close Active Pane", "close_pane"),
                (NF_COLUMNS, "Close Tab", "close_tab"),
                (NF_COLUMNS, "Split Right (Vertical)", "split_vertical"),
                (NF_COLUMNS, "Split Down (Horizontal)", "split_horizontal"),
                (NF_BORDER, "Toggle Pane Zoom", "toggle_zoom"),
                (NF_SLIDERS, "Equalize Split Sizes", "equalize_splits"),
                (NF_COLUMNS, "Cycle Split Next", "cycle_pane_next"),
                (NF_COLUMNS, "Cycle Split Previous", "cycle_pane_prev"),
                (NF_TERMINAL, "Previous Tab", "prev_tab"),
                (NF_TERMINAL, "Next Tab", "next_tab"),
                (NF_SIDEBAR_W, "Toggle Left Sidebar", "toggle_sidebar"),
                (NF_BOLT, "Jump to Waiting AI Agent", "jump_waiting_agent"),
                (NF_TERMINAL, "New Project / Space", "new_project"),
                (NF_SLIDERS, "Focus Sidebar Search", "focus_search"),
                (NF_TERMINAL, "Clear Terminal", "clear_terminal"),
                (NF_GEAR, "Open Settings", "open_settings"),
                (NF_RESET, "Reload Config", "reload_config"),
            ];

            let row_h = 28.0f32;
            let row_gap = 4.0f32;
            let total_h = editable_shortcuts.len() as f32 * (row_h + row_gap);
            let max_scroll = (total_h - list_clip.h).max(0.0);
            let scroll = settings_scroll.clamp(0.0, max_scroll);
            let mut sy = list_top - scroll;

            for (icon_ch, desc, action) in editable_shortcuts {
                let row_r = Rect::new(left_x, sy, right_edge - left_x, row_h);
                if row_r.y + row_r.h >= list_clip.y && row_r.y <= list_clip.y + list_clip.h {
                    let is_capturing = capturing_shortcut == Some(action);
                    let row_cy = row_r.y + row_r.h * 0.5;
                    draw_settings_row_label(dl, atlas, theme, list_clip, left_x, row_cy, icon_ch, desc);

                    let current_display = if is_capturing {
                        "Press keys… (Esc)".to_string()
                    } else {
                        config
                            .trigger_for_action(action)
                            .map(|t| crate::input::format_trigger_display(&t))
                            .unwrap_or_else(|| "Unbound".to_string())
                    };
                    let kw = atlas.measure_text(FontFace::UiTiny, &current_display);
                    let pill_w = (kw + 20.0).clamp(58.0, 146.0);
                    let pill_r = Rect::new(right_edge - pill_w, row_r.y + 2.0, pill_w, row_h - 4.0);
                    let pill_hover = pill_r.contains(mx, my) && list_clip.contains(mx, my);

                    dl.rounded_rect(
                        pill_r,
                        5.5,
                        if is_capturing {
                            theme.accent_orange.with_alpha(0.24)
                        } else if pill_hover {
                            theme.pill_active_bg
                        } else {
                            theme.pill_bg
                        },
                        if is_capturing {
                            theme.accent_orange
                        } else if pill_hover {
                            theme.accent_orange.with_alpha(0.60)
                        } else {
                            theme.border
                        },
                        1.0,
                        Some(list_clip),
                    );
                    dl.text_centered_in(
                        atlas,
                        pill_r,
                        &current_display,
                        FontFace::UiTiny,
                        if is_capturing {
                            theme.accent_orange
                        } else {
                            theme.text_primary
                        },
                        Some(pill_r),
                    );
                    if list_clip.contains(pill_r.x + 2.0, pill_r.y + pill_r.h * 0.5) {
                        hits.push(HitRegion {
                            rect: pill_r,
                            target: HitTarget::SettingsStartRebind(action.to_string()),
                        });
                    }
                }
                sy += row_h + row_gap;
            }
        }
    }

    // Footer bar (optically centered!)
    let footer_cy = footer_y + 24.0;
    dl.rect(Rect::new(card.x, footer_y, card.w, 1.0), theme.border, None);

    let test_btn = Rect::new(left_x, footer_cy - 14.0, 152.0, 28.0);
    dl.rounded_rect(
        test_btn,
        6.5,
        if test_btn.contains(mx, my) {
            theme.pill_active_bg
        } else {
            theme.pill_bg
        },
        theme.border,
        1.0,
        None,
    );
    let bgw = atlas.get_or_rasterize(FontFace::UiTiny, NF_BELL).advance;
    let blw = atlas.measure_text(FontFace::UiSmall, "Test Notification");
    let bsx = test_btn.x + (test_btn.w - (bgw + 5.0 + blw)) * 0.5;
    dl.glyph_centered_in(
        atlas,
        Rect::new(bsx, footer_cy - 6.0, bgw, 12.0),
        NF_BELL,
        FontFace::UiTiny,
        theme.accent_orange,
        Some(test_btn),
    );
    dl.text_vcentered(
        atlas,
        bsx + bgw + 5.0,
        footer_cy,
        "Test Notification",
        FontFace::UiSmall,
        theme.text_primary,
        Some(test_btn),
    );
    hits.push(HitRegion {
        rect: test_btn,
        target: HitTarget::NotifyTestBtn,
    });

    dl.text_vcentered(
        atlas,
        left_x + 164.0,
        footer_cy,
        if cfg!(target_os = "macos") {
            "~/.config/rulo/config  (⇧⌘, reload)"
        } else if cfg!(target_os = "windows") {
            "%APPDATA%\\RULO\\config  (Ctrl+Shift+, reload)"
        } else {
            "~/.config/rulo/config  (Ctrl+Shift+, reload)"
        },
        FontFace::UiTiny,
        theme.text_dim,
        Some(card),
    );

    let done_btn = Rect::new(right_edge - 76.0, footer_cy - 14.0, 76.0, 28.0);
    dl.rounded_rect(
        done_btn,
        6.5,
        if done_btn.contains(mx, my) {
            theme.accent_orange
        } else {
            theme.accent_orange.with_alpha(0.85)
        },
        Rgba::new(0.0, 0.0, 0.0, 0.0),
        0.0,
        None,
    );
    dl.text_centered_in(
        atlas,
        done_btn,
        "Done",
        FontFace::UiMedium,
        Rgba::from_hex(0x0B0B0E),
        Some(done_btn),
    );
    hits.push(HitRegion {
        rect: done_btn,
        target: HitTarget::SettingsClose,
    });
}

fn draw_settings_section_header(
    dl: &mut DrawList,
    atlas: &mut GlyphAtlas,
    theme: &Theme,
    clip: Rect,
    x: f32,
    y: f32,
    icon: char,
    title: &str,
) {
    let gw = atlas.get_or_rasterize(FontFace::UiTiny, icon).advance;
    dl.glyph_centered_in(
        atlas,
        Rect::new(x, y - 6.0, gw, 12.0),
        icon,
        FontFace::UiTiny,
        theme.accent_orange.with_alpha(0.85),
        Some(clip),
    );
    dl.text_vcentered(
        atlas,
        x + gw + 6.0,
        y,
        title,
        FontFace::UiTiny,
        theme.text_muted,
        Some(clip),
    );
}

fn draw_settings_row_label(
    dl: &mut DrawList,
    atlas: &mut GlyphAtlas,
    theme: &Theme,
    clip: Rect,
    x: f32,
    cy: f32,
    icon: char,
    label: &str,
) {
    let icon_box = Rect::new(x, cy - 7.0, 15.0, 14.0);
    dl.glyph_centered_in(
        atlas,
        icon_box,
        icon,
        FontFace::UiTiny,
        theme.text_dim,
        Some(clip),
    );
    dl.text_vcentered(
        atlas,
        x + 21.0,
        cy,
        label,
        FontFace::UiRegular,
        theme.text_primary,
        Some(clip),
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_stepper_row(
    dl: &mut DrawList,
    hits: &mut Vec<HitRegion>,
    theme: &Theme,
    atlas: &mut GlyphAtlas,
    clip: Rect,
    left_x: f32,
    right_edge: f32,
    y: f32,
    icon: char,
    label: &str,
    value: &str,
    dec_target: HitTarget,
    inc_target: HitTarget,
    mouse_pos: (f32, f32),
) {
    let (mx, my) = mouse_pos;
    let row_h = 28.0;
    let row_cy = y + row_h * 0.5;
    draw_settings_row_label(dl, atlas, theme, clip, left_x, row_cy, icon, label);
    let dec = Rect::new(right_edge - 122.0, y, 28.0, row_h);
    let val_r = Rect::new(right_edge - 92.0, y, 62.0, row_h);
    let inc = Rect::new(right_edge - 28.0, y, 28.0, row_h);

    for (r, sym, target) in [(dec, '−', dec_target), (inc, '+', inc_target)] {
        dl.rounded_rect(
            r,
            6.0,
            if r.contains(mx, my) {
                theme.pill_active_bg
            } else {
                theme.pill_bg
            },
            theme.border,
            1.0,
            None,
        );
        dl.glyph_centered_in(atlas, r, sym, FontFace::UiMedium, theme.text_primary, Some(r));
        hits.push(HitRegion { rect: r, target });
    }
    dl.text_centered_in(
        atlas,
        val_r,
        value,
        FontFace::UiSmall,
        theme.text_secondary,
        Some(val_r),
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_toggle_row(
    dl: &mut DrawList,
    hits: &mut Vec<HitRegion>,
    theme: &Theme,
    atlas: &mut GlyphAtlas,
    clip: Rect,
    left_x: f32,
    right_edge: f32,
    y: f32,
    icon: char,
    label: &str,
    enabled: bool,
    target: HitTarget,
    mouse_pos: (f32, f32),
) {
    let (mx, my) = mouse_pos;
    let row_cy = y + 14.0;
    draw_settings_row_label(dl, atlas, theme, clip, left_x, row_cy, icon, label);
    let pill = Rect::new(right_edge - 44.0, row_cy - 11.0, 44.0, 22.0);
    let bg = if enabled {
        theme.accent_orange
    } else if pill.contains(mx, my) {
        theme.pill_active_bg
    } else {
        Rgba::from_hex(0x23232D)
    };
    dl.rounded_rect(
        pill,
        11.0,
        bg,
        theme.border,
        if enabled { 0.0 } else { 1.0 },
        None,
    );
    let knob_x = if enabled {
        pill.x + pill.w - 11.0
    } else {
        pill.x + 11.0
    };
    dl.circle(
        knob_x,
        row_cy,
        8.0,
        Rgba::from_hex(0xF4F4F6),
        None,
    );
    hits.push(HitRegion { rect: pill, target });
}

#[allow(clippy::too_many_arguments)]
fn draw_folder_tab_content(
    dl: &mut DrawList,
    atlas: &mut GlyphAtlas,
    icons: &IconAtlas,
    theme: &Theme,
    tab_rect: Rect,
    is_active: bool,
    agent: AgentKind,
    title: &str,
    status: AgentStatus,
    is_zoomed: bool,
    git_branch: Option<&str>,
    git_added: u32,
    git_deleted: u32,
) {
    let tab_cy = tab_rect.y + tab_rect.h * 0.5;
    dl.agent_icon(
        icons,
        tab_rect.x + 15.0,
        tab_cy,
        14.0,
        agent,
        if is_active { 1.0 } else { 0.85 },
        Some(tab_rect),
    );

    // Right-aligned badges inside folder tab: [branch] [+N] [-M] [ZOOM] (NO close 'x'!)
    let mut right_cursor = tab_rect.x + tab_rect.w - 9.0;
    if !is_active && status.is_waiting() {
        right_cursor -= 12.0;
    }

    if is_zoomed && tab_rect.w >= 120.0 {
        let zr = Rect::new(right_cursor - 36.0, tab_cy - 8.0, 36.0, 16.0);
        dl.rounded_rect(
            zr,
            4.0,
            theme.accent_orange.with_alpha(0.2),
            theme.accent_orange.with_alpha(0.6),
            1.0,
            Some(tab_rect),
        );
        dl.text_centered_in(
            atlas,
            zr,
            "ZOOM",
            FontFace::UiTiny,
            theme.accent_orange,
            Some(zr),
        );
        right_cursor -= 42.0;
    }

    if let Some(branch) = git_branch {
        let min_title_space = 56.0;
        let title_start = tab_rect.x + 28.0;

        if git_deleted > 0 {
            let del_s = format!("-{git_deleted}");
            let dw = atlas.measure_text(FontFace::UiTiny, &del_s);
            if right_cursor - dw - 4.0 > title_start + min_title_space {
                dl.text_vcentered(
                    atlas,
                    right_cursor - dw,
                    tab_cy,
                    &del_s,
                    FontFace::UiTiny,
                    theme.status_failed,
                    Some(tab_rect),
                );
                right_cursor -= dw + 5.0;
            }
        }
        if git_added > 0 {
            let add_s = format!("+{git_added}");
            let aw = atlas.measure_text(FontFace::UiTiny, &add_s);
            if right_cursor - aw - 4.0 > title_start + min_title_space {
                dl.text_vcentered(
                    atlas,
                    right_cursor - aw,
                    tab_cy,
                    &add_s,
                    FontFace::UiTiny,
                    theme.status_done,
                    Some(tab_rect),
                );
                right_cursor -= aw + 6.0;
            }
        }

        let branch_label = if branch.chars().count() > 14 {
            let mut s: String = branch.chars().take(13).collect();
            s.push('…');
            s
        } else {
            branch.to_string()
        };
        let bw = atlas.measure_text(FontFace::UiTiny, &branch_label);
        let pill_w = bw + 12.0;
        if right_cursor - pill_w - 6.0 > title_start + min_title_space {
            let br = Rect::new(right_cursor - pill_w, tab_cy - 8.5, pill_w, 17.0);
            dl.rounded_rect(
                br,
                4.5,
                Rgba::from_hex(0x20202A),
                Rgba::from_hex(0x2D2D3A),
                1.0,
                Some(tab_rect),
            );
            dl.text_centered_in(
                atlas,
                br,
                &branch_label,
                FontFace::UiTiny,
                Rgba::from_hex(0x9BA3BE),
                Some(br),
            );
            right_cursor -= pill_w + 6.0;
        }
    }

    let title_budget = (right_cursor - (tab_rect.x + 28.0) - 4.0).max(20.0);
    dl.text_vcentered_truncated(
        atlas,
        tab_rect.x + 28.0,
        tab_cy,
        title_budget,
        title,
        if is_active {
            FontFace::UiMedium
        } else {
            FontFace::UiRegular
        },
        if is_active {
            theme.text_primary
        } else {
            theme.text_secondary
        },
        Some(tab_rect),
    );

    if !is_active && status.is_waiting() {
        dl.circle(
            tab_rect.x + tab_rect.w - 10.0,
            tab_cy,
            3.0,
            theme.status_waiting,
            Some(tab_rect),
        );
    }
}

fn filter_label(filter: SessionFilter) -> &'static str {
    match filter {
        SessionFilter::All => "All",
        SessionFilter::Waiting => "Waiting",
        SessionFilter::Working => "Working",
    }
}

fn project_initials(name: &str) -> String {
    let parts: Vec<&str> = name
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .collect();
    if parts.len() >= 2 {
        let a = parts[0].chars().next().unwrap_or('P');
        let b = parts[1].chars().next().unwrap_or('R');
        return format!("{a}{b}").to_ascii_uppercase();
    }
    let chars: Vec<char> = name.chars().filter(|c| c.is_alphanumeric()).collect();
    match chars.len() {
        0 => "PR".to_string(),
        1 => chars[0].to_ascii_uppercase().to_string(),
        _ => {
            // Prefer CamelCase initials (e.g. "RULO" -> "RT") when present
            let uppers: Vec<char> = chars.iter().copied().filter(|c| c.is_uppercase()).collect();
            if uppers.len() >= 2 {
                format!("{}{}", uppers[0], uppers[1])
            } else {
                format!("{}{}", chars[0], chars[1]).to_ascii_uppercase()
            }
        }
    }
}

fn format_mem_compact(bytes: u64) -> String {
    if bytes == 0 {
        return "0M".to_string();
    }
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b < MB {
        "<1M".to_string()
    } else if b < GB {
        format!("{}M", (b / MB).round() as u64)
    } else {
        format!("{:.1}G", b / GB)
    }
}

fn format_mem_detail(bytes: u64) -> String {
    if bytes == 0 {
        return "0 MB".to_string();
    }
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b < MB {
        "<1 MB".to_string()
    } else if b < GB {
        format!("{} MB", (b / MB).round() as u64)
    } else {
        format!("{:.2} GB", b / GB)
    }
}

fn format_cpu_compact(pct: f32) -> String {
    let p = pct.max(0.0);
    format!("{:.0}%", p)
}

fn format_cpu_detail(pct: f32) -> String {
    let p = pct.max(0.0);
    if p < 10.0 {
        format!("{:.1}%", p)
    } else {
        format!("{:.0}%", p)
    }
}

/// Scans a terminal snapshot bottom-up to find the last row containing any visible glyph,
/// non-default background cell, or active cursor row, so Warp-mode output anchors cleanly at the bottom.
fn last_non_empty_row(compact: &CompactPaneSnapshot, default_bg_packed: u32) -> usize {
    let cols = compact.cols;
    let rows = compact.rows;
    if cols == 0 || rows == 0 {
        return 0;
    }
    for r in (0..rows).rev() {
        let slice = &compact.cells[r * cols..(r + 1) * cols];
        if slice
            .iter()
            .any(|c| (c.0 != ' ' && c.0 != '\0') || c.2 != default_bg_packed)
        {
            return r.max(compact.cursor_row.min(rows - 1));
        }
    }
    compact.cursor_row.min(rows - 1)
}

fn short_cwd_display(cwd: &std::path::Path) -> String {
    let raw = cwd.display().to_string();
    let home = rulo_core::home_dir().display().to_string();
    if !home.is_empty() && raw.starts_with(&home) {
        let rest = &raw[home.len()..];
        if rest.is_empty() {
            return "~".to_string();
        } else if rest.starts_with('/') || rest.starts_with('\\') {
            return format!("~{rest}");
        }
    }
    raw
}

fn current_username() -> &'static str {
    static USER: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    USER.get_or_init(|| {
        std::env::var("USER")
            .or_else(|_| std::env::var("LOGNAME"))
            .or_else(|_| std::env::var("USERNAME"))
            .unwrap_or_default()
    })
    .as_str()
}

#[allow(clippy::too_many_arguments)]
fn draw_warp_command_dock(
    dl: &mut DrawList,
    atlas: &mut GlyphAtlas,
    icons: &IconAtlas,
    theme: &Theme,
    pane_id: &str,
    dock_rect: Rect,
    top_pad: f32,
    chips_h: f32,
    chips_gap: f32,
    pad_x: f32,
    bot_pad: f32,
    max_cols: usize,
    focused: bool,
    session: Option<&SessionView>,
    prompt: &WarpPromptState,
    history: &CommandHistory,
) -> WarpDockLayout {
    // Full-width docked bottom surface with a crisp 1px top hairline divider
    let dock_bg = Rgba::from_hex(0x101015);
    dl.rect(dock_rect, dock_bg, Some(dock_rect));
    let top_hairline = if focused {
        Rgba::from_hex(0x2D2D3A)
    } else {
        theme.border
    };
    dl.rect(
        Rect::new(dock_rect.x, dock_rect.y, dock_rect.w, 1.0),
        top_hairline,
        Some(dock_rect),
    );

    // Row 1: Context chips — [user] [folder ~/path] [branch main]
    let chips_y = dock_rect.y + 1.0 + top_pad;
    let chips_cy = chips_y + chips_h * 0.5;
    let chip_bg = Rgba::from_hex(0x1B1B23);
    let chip_border = Rgba::from_hex(0x272733);
    let chip_gap = 6.0f32;
    let chip_pad_x = 7.0f32;

    let ghost = prompt.ghost_suffix(history);
    let lines = prompt.wrapped_lines(max_cols);
    let right_hint: Option<&str> = if ghost.is_some() {
        Some("Tab ↹")
    } else if lines.len() > 1 {
        Some("⏎ Run · ⇧⏎ Line")
    } else {
        None
    };

    let right_limit = if let Some(hint) = right_hint.filter(|_| dock_rect.w >= 320.0) {
        let hw = atlas.measure_text(FontFace::UiTiny, hint);
        let hx = dock_rect.x + dock_rect.w - pad_x - hw;
        dl.text_vcentered(
            atlas,
            hx,
            chips_cy,
            hint,
            FontFace::UiTiny,
            theme.text_muted,
            Some(dock_rect),
        );
        hx - 10.0
    } else {
        dock_rect.x + dock_rect.w - pad_x
    };

    let mut cur_x = dock_rect.x + pad_x;

    // Chip 1: Username (emerald green)
    let username = current_username();
    if !username.is_empty() {
        let uw = atlas.measure_text(FontFace::UiSmall, username);
        let pill_w = uw + chip_pad_x * 2.0;
        if cur_x + pill_w < right_limit {
            let pill = Rect::new(cur_x, chips_y, pill_w, chips_h);
            dl.rounded_rect(pill, 5.0, chip_bg, chip_border, 1.0, Some(dock_rect));
            dl.text_centered_in(
                atlas,
                pill,
                username,
                FontFace::UiSmall,
                if focused {
                    Rgba::from_hex(0x4ADE80)
                } else {
                    Rgba::from_hex(0x4ADE80).with_alpha(0.70)
                },
                Some(pill),
            );
            cur_x += pill_w + chip_gap;
        }
    }

    // Reserve space for Git branch chip so CWD truncates gracefully when narrow
    let branch_info = session.and_then(|s| {
        s.git_branch
            .as_deref()
            .filter(|b| !b.is_empty())
            .map(|b| (b, s.git_added, s.git_deleted))
    });
    let git_icon_w = atlas
        .get_or_rasterize(FontFace::UiSmall, NF_GIT_BRANCH)
        .advance;
    let branch_reserve = branch_info
        .map(|(b, a, d)| {
            let mut w = chip_pad_x * 2.0
                + git_icon_w
                + 4.0
                + atlas.measure_text(FontFace::UiSmall, b)
                + chip_gap;
            if a > 0 {
                w += atlas.measure_text(FontFace::UiTiny, &format!("+{a}")) + 6.0;
            }
            if d > 0 {
                w += atlas.measure_text(FontFace::UiTiny, &format!("-{d}")) + 6.0;
            }
            w
        })
        .unwrap_or(0.0);

    // Chip 2: Folder icon + CWD
    let cwd_label = session
        .map(|s| short_cwd_display(&s.cwd))
        .unwrap_or_else(|| "~".to_string());
    let folder_icon_w = 11.5f32;
    let folder_gap = 5.0f32;
    let cwd_text_natural = atlas.measure_text(FontFace::UiSmall, &cwd_label);
    let cwd_max_pill_w = (right_limit - cur_x - branch_reserve).max(76.0);
    let cwd_pill_w = (chip_pad_x * 2.0 + folder_icon_w + folder_gap + cwd_text_natural)
        .min(cwd_max_pill_w)
        .min((right_limit - cur_x).max(0.0));
    if cwd_pill_w >= 44.0 {
        let pill = Rect::new(cur_x, chips_y, cwd_pill_w, chips_h);
        dl.rounded_rect(pill, 5.0, chip_bg, chip_border, 1.0, Some(dock_rect));
        dl.icon_centered(
            icons,
            cur_x + chip_pad_x + folder_icon_w * 0.5,
            chips_cy,
            folder_icon_w,
            IconId::Folder,
            if focused { 0.85 } else { 0.58 },
            Some(pill),
        );
        let text_x = cur_x + chip_pad_x + folder_icon_w + folder_gap;
        let text_budget = (cwd_pill_w - chip_pad_x * 2.0 - folder_icon_w - folder_gap).max(16.0);
        dl.text_vcentered_truncated(
            atlas,
            text_x,
            chips_cy,
            text_budget,
            &cwd_label,
            FontFace::UiSmall,
            if focused {
                theme.text_primary
            } else {
                theme.text_secondary
            },
            Some(pill),
        );
        cur_x += cwd_pill_w + chip_gap;
    }

    // Chip 3: Git branch icon + branch name (+ optional diff counts)
    if let Some((branch, added, deleted)) = branch_info {
        let bw = atlas.measure_text(FontFace::UiSmall, branch);
        let natural_w = chip_pad_x * 2.0 + git_icon_w + 4.0 + bw;
        let pill_w = natural_w.min((right_limit - cur_x).max(0.0));
        if pill_w >= 36.0 {
            let pill = Rect::new(cur_x, chips_y, pill_w, chips_h);
            dl.rounded_rect(pill, 5.0, chip_bg, chip_border, 1.0, Some(dock_rect));
            let icon_x = cur_x + chip_pad_x;
            dl.text_vcentered(
                atlas,
                icon_x,
                chips_cy,
                &NF_GIT_BRANCH.to_string(),
                FontFace::UiSmall,
                theme.text_muted,
                Some(pill),
            );
            let branch_x = icon_x + git_icon_w + 4.0;
            let branch_budget = (pill_w - chip_pad_x * 2.0 - git_icon_w - 4.0).max(12.0);
            dl.text_vcentered_truncated(
                atlas,
                branch_x,
                chips_cy,
                branch_budget,
                branch,
                FontFace::UiSmall,
                if focused {
                    theme.text_secondary
                } else {
                    theme.text_muted
                },
                Some(pill),
            );
            cur_x += pill_w + chip_gap;

            if added > 0 && cur_x + 24.0 < right_limit {
                let s = format!("+{added}");
                let sw = atlas.measure_text(FontFace::UiTiny, &s);
                dl.text_vcentered(
                    atlas,
                    cur_x,
                    chips_cy,
                    &s,
                    FontFace::UiTiny,
                    Rgba::from_hex(0x4ADE80),
                    Some(dock_rect),
                );
                cur_x += sw + 5.0;
            }
            if deleted > 0 && cur_x + 24.0 < right_limit {
                let s = format!("-{deleted}");
                dl.text_vcentered(
                    atlas,
                    cur_x,
                    chips_cy,
                    &s,
                    FontFace::UiTiny,
                    Rgba::from_hex(0xF87171),
                    Some(dock_rect),
                );
            }
        }
    }

    // Row 2: Clean command editor directly below chips (aligned on the same left axis)
    let cell_w = atlas.term_metrics.cell_w;
    let cell_h = atlas.term_metrics.cell_h;
    let text_origin_x = dock_rect.x + pad_x;
    let text_origin_y = chips_y + chips_h + chips_gap;
    let editor_clip = Rect::new(
        dock_rect.x + 2.0,
        text_origin_y - 2.0,
        (dock_rect.w - 4.0).max(1.0),
        (dock_rect.y + dock_rect.h - text_origin_y - bot_pad * 0.5 + 2.0).max(cell_h + 2.0),
    );
    let max_vis_lines = ((dock_rect.y + dock_rect.h - text_origin_y - bot_pad + 2.0) / cell_h)
        .floor()
        .max(1.0) as usize;

    let (cur_line, cur_col) = prompt.cursor_visual_pos(max_cols);
    let scroll_line = if cur_line >= max_vis_lines {
        cur_line + 1 - max_vis_lines
    } else {
        0
    };

    if !prompt.is_empty() {
        let sel = prompt.selection_range();
        let end_line = (scroll_line + max_vis_lines).min(lines.len());
        for (vis_i, line_idx) in (scroll_line..end_line).enumerate() {
            let line = &lines[line_idx];
            let ly = text_origin_y + vis_i as f32 * cell_h;

            // Selection highlight quad
            if let Some((sel_s, sel_e)) = sel {
                if sel_e > line.byte_start && sel_s < line.byte_end {
                    let cs = sel_s.max(line.byte_start);
                    let ce = sel_e.min(line.byte_end);
                    let col_start = crate::warp_prompt::str_cells(&prompt.text[line.byte_start..cs]);
                    let col_end = crate::warp_prompt::str_cells(&prompt.text[line.byte_start..ce]);
                    if col_end > col_start {
                        dl.rounded_rect(
                            Rect::new(
                                text_origin_x + col_start as f32 * cell_w,
                                ly,
                                (col_end - col_start) as f32 * cell_w,
                                cell_h,
                            ),
                            2.0,
                            theme.selection_bg,
                            Rgba::new(0.0, 0.0, 0.0, 0.0),
                            0.0,
                            Some(editor_clip),
                        );
                    }
                }
            }

            let mut col_i = 0usize;
            for ch in line.text.chars() {
                if ch != ' ' && ch != '\0' && ch != '\t' {
                    dl.cell_char(
                        atlas,
                        text_origin_x + col_i as f32 * cell_w,
                        ly,
                        ch,
                        FontFace::TermRegular,
                        theme.text_primary,
                        editor_clip,
                    );
                }
                col_i += crate::warp_prompt::char_cells(ch);
            }

            // Dim ghost autosuggestion suffix right after the caret on the last line
            if line_idx + 1 == lines.len() {
                if let Some(suffix) = ghost {
                    for ch in suffix.chars() {
                        if col_i >= max_cols {
                            break;
                        }
                        if ch != ' ' && ch != '\0' && ch != '\t' {
                            dl.cell_char(
                                atlas,
                                text_origin_x + col_i as f32 * cell_w,
                                ly,
                                ch,
                                FontFace::TermRegular,
                                theme.text_dim.with_alpha(0.75),
                                editor_clip,
                            );
                        }
                        col_i += crate::warp_prompt::char_cells(ch);
                    }
                }
            }
        }
    }

    // Crisp I-beam caret inside the bottom command editor
    let caret_vis_row = cur_line.saturating_sub(scroll_line);
    if caret_vis_row < max_vis_lines {
        let caret_x = text_origin_x + cur_col as f32 * cell_w;
        let caret_y = text_origin_y + caret_vis_row as f32 * cell_h + 1.0;
        let caret_col = if focused {
            theme.text_primary
        } else {
            theme.text_dim.with_alpha(0.45)
        };
        dl.rounded_rect(
            Rect::new(caret_x, caret_y, 2.0, (cell_h - 2.0).max(8.0)),
            1.0,
            caret_col,
            Rgba::new(0.0, 0.0, 0.0, 0.0),
            0.0,
            Some(editor_clip),
        );
    }

    WarpDockLayout {
        pane_id: pane_id.to_string(),
        text_origin_x,
        text_origin_y,
        max_cols,
        scroll_line,
    }
}

#[cfg(test)]
mod hit_tests {
    use super::*;

    #[test]
    fn hit_regions_are_clipped_to_the_list() {
        let list = Rect::new(0.0, 100.0, 200.0, 300.0);
        let mut hits = Vec::new();
        push_hit_clipped(&mut hits, Rect::new(0.0, 80.0, 200.0, 40.0), list, HitTarget::SessionRow("a".into()));
        assert_eq!((hits[0].rect.y, hits[0].rect.h), (100.0, 20.0));
        // Fully inside: unchanged. Fully outside: skipped.
        push_hit_clipped(&mut hits, Rect::new(0.0, 150.0, 200.0, 40.0), list, HitTarget::SessionRow("b".into()));
        assert_eq!((hits[1].rect.y, hits[1].rect.h), (150.0, 40.0));
        push_hit_clipped(&mut hits, Rect::new(0.0, 20.0, 200.0, 40.0), list, HitTarget::SessionRow("c".into()));
        assert_eq!(hits.len(), 2);
        // Zero-size list rect clips everything.
        push_hit_clipped(&mut hits, Rect::new(0.0, 150.0, 200.0, 40.0), Rect::new(0.0, 100.0, 0.0, 0.0), HitTarget::SessionRow("d".into()));
        assert_eq!(hits.len(), 2);
    }

    #[test]
    fn wide_cell_cursor_and_selection_start() {
        assert_eq!(cursor_cell_span(0), 1);
        assert_eq!(cursor_cell_span(FLAG_BOLD | FLAG_WIDE), 2);
        assert_eq!(selection_start_col(5, 0), 5);
        assert_eq!(selection_start_col(5, FLAG_WIDE_SPACER), 4);
        assert_eq!(selection_start_col(0, FLAG_WIDE_SPACER), 0);
    }

    #[test]
    fn filter_pill_keeps_the_animated_icon_and_drops_the_word_first() {
        // Wide enough: icon + "Waiting 2".
        assert_eq!(filter_pill_content(100.0, 52.0, 8.0), (true, PillText::LabelAndCount));
        // Narrow (default 260 px sidebar): the icon stays, only the word goes.
        assert_eq!(filter_pill_content(75.0, 52.0, 8.0), (true, PillText::CountOnly));
        // Extremely narrow: the icon still wins over text.
        assert_eq!(filter_pill_content(20.0, 52.0, 8.0), (true, PillText::CountOnly));
    }

    #[test]
    fn preedit_layout_places_wide_chars_by_cell() {
        assert_eq!(
            preedit_layout("日本a"),
            (vec![('日', 0), ('本', 2), ('a', 4)], 5)
        );
        assert_eq!(preedit_layout(""), (vec![], 0));
        // Plain ASCII keeps one cell per char.
        assert_eq!(preedit_layout("ab"), (vec![('a', 0), ('b', 1)], 2));
    }

    #[test]
    fn cursor_geometry_per_shape() {
        use rulo_core::terminal::CursorShapeKind as K;
        // Block (focused) keeps the exact pre-existing rect and is filled.
        let b = cursor_draw(K::Block, true, 10.0, 20.0, 8.0, 18.0);
        assert_eq!((b.rect.x, b.rect.y, b.rect.w, b.rect.h), (10.0, 21.0, 8.0, 16.0));
        assert!(b.filled);
        // Wide cell: the caller passes a double width, the block follows it.
        assert_eq!(cursor_draw(K::Block, true, 10.0, 20.0, 16.0, 18.0).rect.w, 16.0);
        // Underline: thin bar on the cell bottom spanning the full width.
        let u = cursor_draw(K::Underline, true, 10.0, 20.0, 16.0, 18.0);
        assert_eq!((u.rect.x, u.rect.w, u.rect.h), (10.0, 16.0, 2.0));
        assert_eq!(u.rect.y, 20.0 + 18.0 - 3.0);
        assert!(u.filled);
        // Beam: thin vertical bar on the left edge, same height as the block.
        let m = cursor_draw(K::Beam, true, 10.0, 20.0, 16.0, 18.0);
        assert_eq!((m.rect.x, m.rect.y, m.rect.w, m.rect.h), (10.0, 21.0, 2.0, 16.0));
        assert!(m.filled);
        // Hollow block = block rect, outline only.
        let h = cursor_draw(K::HollowBlock, true, 10.0, 20.0, 8.0, 18.0);
        assert_eq!((h.rect.x, h.rect.y, h.rect.w, h.rect.h), (10.0, 21.0, 8.0, 16.0));
        assert!(!h.filled);
        // Unfocused: every shape degrades to the hollow block.
        for k in [K::Block, K::Underline, K::Beam, K::HollowBlock] {
            let d = cursor_draw(k, false, 10.0, 20.0, 8.0, 18.0);
            assert_eq!((d.rect.x, d.rect.y, d.rect.w, d.rect.h), (10.0, 21.0, 8.0, 16.0));
            assert!(!d.filled);
        }
    }

    #[test]
    fn terminal_face_follows_bold_and_italic_flags() {
        assert_eq!(terminal_face(0), FontFace::TermRegular);
        assert_eq!(terminal_face(FLAG_BOLD), FontFace::TermBold);
        assert_eq!(terminal_face(FLAG_ITALIC), FontFace::TermItalic);
        assert_eq!(terminal_face(FLAG_BOLD | FLAG_ITALIC), FontFace::TermBoldItalic);
    }

    #[test]
    fn no_clip_sentinel_is_not_a_real_clip() {
        assert!(crate::renderer::NO_CLIP[2] < 0.0);
    }
}
