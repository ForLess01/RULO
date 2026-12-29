use crate::context_menu::ContextMenu;
use crate::glyphs::{FontFace, GlyphAtlas};
use crate::icons::{IconAtlas, IconId, LineIcon};
use crate::orbital::{self, ArcAnimator, OrbitalModel, Side};
use crate::path_preview::{
    CellSpan, DetectedPath, DirEntryKind, FilePreviewData, PREVIEW_DIR_VISIBLE_ROWS,
    PREVIEW_VISIBLE_LINES, PathOpenAction, PreviewBody,
};
use crate::renderer::{DrawList, truncated_text};
use crate::warp_prompt::{CommandHistory, WarpPromptState, WarpPromptStore};
use rulo_agents::{AgentKind, AgentStatus};
use rulo_core::{
    AppConfig, CompactPaneSnapshot, Language, Rect, Rgba, RightClickAction, SessionFilter,
    SessionView, SplitDirection, TerminalInputMode, Theme, WarpDockStyle, WorkingAnimation,
    WorkingAnimationPosition, WorkspaceView,
};
use std::collections::HashSet;

pub const TOPBAR_H: f32 = 38.0;
/// Redraw interval of continuous "agent is working" indicators.
pub const AMBIENT_ANIM_MS: u64 = 50;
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
const NF_CHECK: char = '\u{f00c}';

#[derive(Debug, Clone)]
struct WorkspaceOrigin {
    pane: Option<String>,
    expanded: bool,
    scroll: f32,
}

/// A small control the keyboard can visit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChromeControl {
    /// Count of the tabs hidden before the first visible one.
    TabsBefore,
    /// Count of the tabs hidden after the last visible one.
    TabsAfter,
    /// Quota ring of an agent.
    Quota(AgentKind),
    /// Choice of the question in the sidebar balloon.
    Answer(usize),
}

#[derive(Debug, Clone)]
pub struct UiChromeState {
    /// Control that shows its details and reacts to Enter, while the keyboard is on the chrome.
    pub control_focus: Option<ChromeControl>,
    activity: Option<WorkspaceOrigin>,
    focus: Option<WorkspaceOrigin>,
    project_scroll: std::collections::HashMap<String, f32>,
    /// True = full expanded sidebar (`sidebar_width`), False = minimized compact icon rail (`SIDEBAR_COMPACT_W`).
    pub sidebar_expanded: bool,
    pub sidebar_width: f32,
    pub sidebar_dragging: bool,
    pub filter: SessionFilter,
    pub search_query: String,
    pub search_focused: bool,
    pub archived_expanded: bool,
    /// Project ids (Space id, or project name for orphans) whose session rows are collapsed.
    pub collapsed_projects: HashSet<String>,
    pub sidebar_scroll: f32,
    pub attention: Attention,
    /// The changes panel, while it is open.
    pub review: Option<crate::review::ReviewState>,
    /// The Supervisor, while it is open.
    pub panel: Option<crate::panel::Panel>,
    /// The "Connect phone" sheet, while it is open.
    pub phone: Option<crate::phone_setup::PhoneSetup>,
    /// Newer version of RULO to tell the user about.
    pub update: Option<String>,
}

impl UiChromeState {
    pub fn new(sidebar_width: f32) -> Self {
        Self {
            control_focus: None,
            activity: None,
            focus: None,
            project_scroll: Default::default(),
            sidebar_expanded: true,
            sidebar_width,
            sidebar_dragging: false,
            filter: SessionFilter::All,
            search_query: String::new(),
            search_focused: false,
            archived_expanded: false,
            collapsed_projects: HashSet::new(),
            sidebar_scroll: 0.0,
            attention: Attention::default(),
            review: None,
            panel: None,
            phone: None,
            update: None,
        }
    }

    fn origin(&self, view: &WorkspaceView) -> WorkspaceOrigin {
        WorkspaceOrigin {
            pane: view.focused_pane_id().map(str::to_owned),
            expanded: self.sidebar_expanded,
            scroll: self.sidebar_scroll,
        }
    }

    fn restore(&mut self, origin: WorkspaceOrigin) -> Option<String> {
        self.sidebar_expanded = origin.expanded;
        self.sidebar_scroll = origin.scroll;
        origin.pane
    }

    pub fn activity_open(&self) -> bool {
        self.activity.is_some()
    }

    pub fn project_changed(&mut self, old: &WorkspaceView, next: &WorkspaceView) {
        if self.activity_open()
            || self.focus.is_some()
            || !self.sidebar_expanded
            || old.active_space_id() == next.active_space_id()
        {
            return;
        }
        self.project_scroll
            .retain(|id, _| next.tabs.iter().any(|tab| &tab.space_id == id));
        if let Some(id) = old.active_space_id() {
            self.project_scroll
                .insert(id.to_owned(), self.sidebar_scroll);
        }
        if let Some(&scroll) = next
            .active_space_id()
            .and_then(|id| self.project_scroll.get(id))
        {
            self.sidebar_scroll = scroll;
        }
    }

    pub fn toggle_activity(&mut self, view: &WorkspaceView) -> Option<String> {
        if let Some(origin) = self.activity.take() {
            return self.restore(origin);
        }
        if let Some(id) = view.active_space_id() {
            self.project_scroll
                .insert(id.to_owned(), self.sidebar_scroll);
        }
        self.activity = Some(self.origin(view));
        self.search_focused = false;
        self.sidebar_expanded = true;
        self.sidebar_scroll = 0.0;
        None
    }

    pub fn toggle_focus(&mut self, view: &WorkspaceView) -> Option<String> {
        if self.activity_open() {
            return self.toggle_activity(view);
        }
        if let Some(origin) = self.focus.take() {
            return self.restore(origin);
        }
        if view.active_tab().is_some() {
            if let Some(id) = view.active_space_id() {
                self.project_scroll
                    .insert(id.to_owned(), self.sidebar_scroll);
            }
            self.focus = Some(self.origin(view));
            self.search_focused = false;
            self.sidebar_expanded = false;
        }
        None
    }

    /// Moves the keyboard to the next or previous of the `controls` on screen, wrapping around.
    pub fn step_control_focus(&mut self, controls: &[(ChromeControl, HitTarget)], forward: bool) {
        let n = controls.len();
        let at = controls
            .iter()
            .position(|(control, _)| Some(*control) == self.control_focus);
        let next = match (at, forward) {
            _ if n == 0 => None,
            (Some(i), true) => Some((i + 1) % n),
            (Some(i), false) => Some((i + n - 1) % n),
            (None, true) => Some(0),
            (None, false) => Some(n - 1),
        };
        self.control_focus = next.map(|i| controls[i].0);
    }

    pub fn effective_sidebar_width(&self, window_w: f32) -> f32 {
        if self.sidebar_expanded {
            self.sidebar_width
                .clamp(190.0, (window_w * 0.45).max(200.0))
        } else {
            SIDEBAR_COMPACT_W
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsTab {
    General,
    Appearance,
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
    PanelCard,
    PanelClose,
    PanelPage(crate::panel::Page),
    PanelSession(usize),
    PanelField,
    /// Its row and its place in it.
    PanelButton(usize, usize),
    /// Opens or restarts the Supervisor visual walkthrough.
    PanelTourOpen,
    /// Dim area behind the active walkthrough balloon: closes the walkthrough.
    PanelTourBackdrop,
    /// Body of the walkthrough balloon: swallows clicks that miss its controls.
    PanelTourCard,
    PanelTourBack,
    PanelTourNext,
    PanelTourClose,
    PanelTourStep(usize),
    ReviewBackdrop,
    ReviewCard,
    ReviewClose,
    ReviewRefresh,
    ReviewMention,
    ReviewFile(usize),
    /// Changed lines on a tab.
    TabChanges(usize),
    TitlebarDrag,
    AppMetrics,
    SidebarToggle,
    SidebarResize,
    NewSessionBtn,
    SearchBox,
    FilterAll,
    ClearFilter,
    FilterWaiting,
    FilterWorking,
    FilterCycle,
    ToggleActivity,
    ToggleFocus,
    ActivityRow(String),
    SelectProject(String),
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
    /// Turns the Remote Control service of the project root on or off.
    RemoteToggle(std::path::PathBuf),
    /// Opens the "Connect phone" sheet.
    PhoneOpen,
    PhoneClose,
    /// Body of the sheet: swallows clicks that miss its buttons.
    PhoneCard,
    PhoneRecheck,
    Phone(crate::phone_setup::PhoneAction),
    /// Ends the connection of a `rulo mirror` client.
    MirrorDisconnect(u64),
    /// Gives the panes this window's size while a mirror has shrunk them.
    UseMySize,
    RemoteOpenUrl(String),
    RemoteConsoleToggle,
    /// Body of a Remote Control popover: swallows clicks that miss its rows.
    RemoteCard,
    /// Footer indicator: opens the list of active services.
    RemoteGlobal,
    NotifyToggleBtn,
    NotifyTestBtn,
    Pane(String),
    /// Header strip of a pane in a split tab: clicking it only focuses that pane.
    PaneHeader(String),
    Divider {
        path: Vec<bool>,
        direction: SplitDirection,
        container_rect: Rect,
    },
    JumpToBottom(String),
    WarpDock(String),
    WarpDockCwd(String),
    WarpDockGit(String),
    WarpDockHistoryBtn(String),
    WarpDockAcceptGhost(String),
    WarpDockClear(String),
    WarpDockRun(String),
    WarpPaletteCard(String),
    WarpPaletteItem(String, usize),
    BlockSelect(String, u64),
    BlockCopyOutput(String, u64),
    BlockEdit(String, u64),
    BlockRerun(String, u64),
    // Right-click menu
    ContextMenuBackdrop,
    ContextMenuCard,
    ContextMenuItem(usize),
    // Settings Modal
    SettingsBackdrop,
    SettingsCard,
    SettingsClose,
    SettingsTabSelect(SettingsTab),
    SettingsLanguage(Language),
    SettingsCycleFont,
    SettingsFontDec,
    SettingsFontInc,
    SettingsSidebarDec,
    SettingsSidebarInc,
    SettingsInputClassic,
    SettingsInputWarp,
    SettingsDockDocked,
    SettingsDockFloating,
    // Appearance Settings
    SettingsTheme(String),
    SettingsGlass(rulo_core::config::GlassConfig),
    /// Accent override as `#RRGGBB`, or empty to follow the theme.
    SettingsAccent(String),
    SettingsTintDec,
    SettingsTintInc,
    SettingsAppIcon(String),
    SettingsToggleUpdates,
    SettingsToggleWorking,
    SettingsWorkingStyle(WorkingAnimation),
    SettingsWorkingPosition(WorkingAnimationPosition),
    SettingsWorkingIntensityDec,
    SettingsWorkingIntensityInc,
    SettingsWorkingSpeedDec,
    SettingsWorkingSpeedInc,
    SettingsWorkingScaleDec,
    SettingsWorkingScaleInc,
    SettingsToggleRestore,
    SettingsToggleContinue,
    SettingsToggleCheckpoints,
    SettingsToggleBriefing,
    SettingsCheckUpdates,
    /// Row or rail button that says a newer version is out.
    UpdateNotice,
    /// The button of the sidebar that opens the Supervisor on its conflicts.
    SupervisorOpen,
    /// The notice above the footer that leads to a page of the Supervisor.
    SupervisorNotice(crate::panel::Page, Option<String>),
    /// What happened while the user was away.
    BriefingCard,
    BriefingClose(String),
    BriefingChanges(String),
    BriefingDetails(String),
    // Panes Settings
    SettingsDimDec,
    SettingsDimInc,
    SettingsToggleFocusMouse,
    SettingsToggleCopySelect,
    SettingsToggleActiveBorder,
    SettingsPaddingDec,
    SettingsPaddingInc,
    SettingsRightClick(RightClickAction),
    // Notifications Settings
    SettingsToggleNotify,
    SettingsOpenMacNotifications,
    SettingsToggleSound,
    SettingsVolDec,
    SettingsVolInc,
    SettingsRepeatDec,
    SettingsRepeatInc,
    SettingsPickAgentSound(AgentKind),
    SettingsPreviewAgentSound(AgentKind),
    SettingsToggleComplete,
    SettingsToggleBlocked,
    SettingsToggleFocusedApprovals,
    SettingsToggleBalloons,
    SettingsBalloonDec,
    SettingsBalloonInc,
    SettingsToggleFailed,
    SettingsToggleRateLimit,
    SettingsToggleStalled,
    /// Shows or hides an agent's quota ring in the sidebar.
    SettingsToggleQuota(AgentKind),
    // Shortcuts Settings
    SettingsStartRebind(String),
    SettingsResetShortcuts,
    // Hover File Preview Popover
    PreviewCard,
    PreviewOpenFile,
    PreviewCopyContent,
    PreviewCopyPath,
    PreviewOpenFinder,
    // Balloon with the question of a waiting session
    AnswerCard,
    AnswerClose,
    AnswerOpenChat(String),
    AnswerOption {
        pane: String,
        menu: u64,
        id: String,
    },
}

impl HitTarget {
    pub fn is_balloon(&self) -> bool {
        matches!(
            self,
            Self::AnswerCard
                | Self::AnswerClose
                | Self::AnswerOpenChat(_)
                | Self::AnswerOption { .. }
        )
    }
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
    if flags & FLAG_WIDE != 0 { 2 } else { 1 }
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
        return CursorDraw {
            rect: block,
            filled: false,
            radius: 1.5,
        };
    }
    match shape {
        K::Block => CursorDraw {
            rect: block,
            filled: true,
            radius: 1.5,
        },
        K::HollowBlock => CursorDraw {
            rect: block,
            filled: false,
            radius: 1.5,
        },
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

fn review_reason(session: &SessionView) -> &'static str {
    match session.status {
        AgentStatus::Blocked => {
            let detail = session.status_detail.to_ascii_lowercase();
            if detail.contains("approval")
                || detail.contains("permission")
                || detail.starts_with("do you want to proceed")
                || detail.starts_with("do you want to allow")
                || detail.starts_with("do you want to run")
            {
                rulo_core::tr("Approval needed", "Aprobación requerida")
            } else if detail.contains("reply") || detail.contains("response") {
                rulo_core::tr("Reply needed", "Requiere respuesta")
            } else if detail.starts_with("waiting for sign-in") {
                rulo_core::tr("Sign-in needed", "Inicio de sesión")
            } else {
                rulo_core::tr("Needs input", "Requiere entrada")
            }
        }
        AgentStatus::Failed
            if session
                .status_detail
                .to_ascii_lowercase()
                .contains("tests failed") =>
        {
            rulo_core::tr("Tests failed", "Pruebas fallidas")
        }
        AgentStatus::Idle => rulo_core::tr("Idle", "Inactivo"),
        AgentStatus::Working => rulo_core::tr("Working", "Trabajando"),
        AgentStatus::Done => rulo_core::tr("Ready", "Listo"),
        AgentStatus::Failed => rulo_core::tr("Failed", "Falló"),
        AgentStatus::RateLimited => rulo_core::tr("Rate limited", "Límite alcanzado"),
    }
}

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

/// Draws IME preedit text in monospace cells starting at (`px`, `py`): an opaque background,
/// the composition glyphs and an underline. Shared by the terminal cursor and the Warp dock caret.
#[allow(clippy::too_many_arguments)]
fn draw_preedit_cells(
    dl: &mut DrawList,
    atlas: &mut GlyphAtlas,
    theme: &Theme,
    pre: &str,
    px: f32,
    py: f32,
    cell_w: f32,
    cell_h: f32,
    clip: Rect,
) {
    let (chars, width_cells) = preedit_layout(pre);
    let w = width_cells as f32 * cell_w;
    dl.rect(Rect::new(px, py, w, cell_h), theme.terminal_bg, Some(clip));
    for (ch, off) in chars {
        dl.cell_char(
            atlas,
            px + off as f32 * cell_w,
            py,
            ch,
            FontFace::TermRegular,
            theme.text_primary,
            clip,
        );
    }
    dl.rect(
        Rect::new(px, py + cell_h - 1.5, w, 1.5),
        theme.text_primary,
        Some(clip),
    );
}

/// Top-left pixel of the Warp dock caret for a (line, col) visual position, accounting for the
/// editor's vertical scroll. Used both to draw the caret and to place the IME candidate window.
pub fn dock_caret_xy(
    text_origin_x: f32,
    text_origin_y: f32,
    scroll_line: usize,
    line: usize,
    col: usize,
    cell_w: f32,
    cell_h: f32,
) -> (f32, f32) {
    (
        text_origin_x + col as f32 * cell_w,
        text_origin_y + line.saturating_sub(scroll_line) as f32 * cell_h,
    )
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
    /// Card contents and scroll offset; `None` during hover dwell or background load.
    pub card: Option<(&'a FilePreviewData, usize)>,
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
    /// Controls the keyboard can visit, in order, with what Enter does on each.
    pub controls: Vec<(ChromeControl, HitTarget)>,
    pub sidebar_list_rect: Option<Rect>,
    /// Scroll offset at which the last sidebar row is fully visible.
    pub sidebar_max_scroll: f32,
    pub tab_rects: Vec<(usize, Rect)>,
    pub session_row_rects: Vec<(String, String, Rect)>,
    pub filter_anim_interval_ms: Option<u64>,
    /// True when a smooth display-rate animation (e.g. orbital arc tween) needs native vsync cadence.
    pub smooth_anim: bool,
    /// Something moves in the settings, which otherwise keep the window still.
    pub settings_move: bool,
    pub main_rect: Rect,
    pub pane_rects: Vec<(String, Rect)>,
    /// Per-pane `(pane_id, output_rect, origin_y)` for pixel-accurate hit-testing in Classic & Warp modes.
    pub pane_output_layouts: Vec<(String, Rect, f32)>,
    pub warp_dock_layouts: Vec<WarpDockLayout>,
    /// Caret anchor (x, y, h) of the focused sidebar search box, for IME candidate placement.
    pub search_ime_anchor: Option<(f32, f32, f32)>,
    pub pane_sizes: Vec<(String, usize, usize)>,
    pub preview_popover_rect: Option<Rect>,
    /// Floating Warp Command Dock palette rect (`(pane_id, rect)`) when open.
    pub warp_palette_rect: Option<(String, Rect)>,
}

pub use attention::Attention;
pub use panes::PaneCellCache;
pub use remote_control::{RemoteUiState, keeps_global_list_open};

mod attention;
mod briefing;
mod compact_rail;
mod expanded_sidebar;
mod menu_view;
mod overlays;
mod panel;
mod panes;
mod phone;
mod remote_control;
mod review;
mod settings;
mod sidebar;
mod surface;
mod titlebar;
mod warp_dock;

pub(crate) use panel::{nav_extent, panel_extent};
pub(crate) use panes::{draw_silk_wave, effective_pane_padding, fill_agent_panes};
pub(crate) use review::review_line_height;
pub(crate) use settings::settings_max_scroll;
use settings::{draw_folder_tab_content, draw_settings_modal};
pub(crate) use surface::{SHEET_RADIUS, SURFACE_RADIUS, popover_surface};
use warp_dock::{
    DeferredWarpPopover, WarpDockInput, WarpDockMetrics, draw_warp_command_dock,
    draw_warp_palette_popover,
};

/// Everything `build_ui_frame` needs from the app for one frame.
pub struct UiFrameInput<'a> {
    pub dl: &'a mut DrawList,
    pub view: &'a WorkspaceView,
    pub chrome: &'a UiChromeState,
    pub config: &'a AppConfig,
    pub theme: &'a Theme,
    pub atlas: &'a mut GlyphAtlas,
    pub icons: &'a IconAtlas,
    pub width: f32,
    pub height: f32,
    pub mouse_pos: (f32, f32),
    pub window_focused: bool,
    pub settings_open: bool,
    pub settings_tab: SettingsTab,
    pub capturing_shortcut: Option<&'a str>,
    pub settings_scroll: f32,
    pub notification_auth: rulo_notify::NotificationAuthStatus,
    pub selection: Option<&'a crate::selection::Selection>,
    pub hover_preview: Option<HoverPreviewView<'a>>,
    pub hovered_url: Option<(&'a str, &'a [CellSpan])>,
    pub toast: Option<&'a str>,
    pub anim_time_secs: f32,
    /// System "Reduce motion" preference: moving outlines are drawn still.
    pub reduce_motion: bool,
    pub arc_anim: &'a mut ArcAnimator,
    pub remote_ui: &'a mut RemoteUiState,
    pub dragging_tab: Option<(usize, f32)>,
    pub dragging_session: Option<(&'a str, f32)>,
    pub app_metrics: AppResourceMetrics,
    pub warp_prompts: &'a WarpPromptStore,
    pub warp_blocks: &'a mut crate::warp_blocks::WarpBlockStore,
    pub ime_preedit: Option<&'a str>,
    pub pane_cell_cache: &'a mut PaneCellCache,
    pub context_menu: Option<&'a ContextMenu>,
}

/// Per-frame state shared by the section builders (`titlebar`, `sidebar`, `panes`, `overlays`).
struct Frame<'a> {
    inp: UiFrameInput<'a>,
    mx: f32,
    my: f32,
    sidebar_w: f32,
    term_card_rect: Rect,
    main_rect: Rect,
    topbar_cy: f32,
    toggle_rect: Rect,
    sidebar_border_grab: Rect,
    right_controls_w: f32,
    active_space_id: Option<&'a str>,
    sidebar_list_rect: Option<Rect>,
    sidebar_max_scroll: f32,
    search_ime_anchor: Option<(f32, f32, f32)>,
    filter_anim_interval_ms: Option<u64>,
    needs_smooth_anim: bool,
    settings_move: bool,
    preview_popover_rect: Option<Rect>,
    warp_palette_rect: Option<(String, Rect)>,
    hits: Vec<HitRegion>,
    controls: Vec<(ChromeControl, HitTarget)>,
    deferred_tooltip: Option<(Rect, String, String)>,
    deferred_quota_popover: Option<(AgentKind, Rect, bool)>,
    /// Hovered Remote Control header: `(root, project name, icon rect)`.
    deferred_remote_popover: Option<(std::path::PathBuf, String, Rect)>,
    /// Focused pane's floating Warp History / Completions palette rendered above panes.
    deferred_warp_popover: Option<DeferredWarpPopover>,
    /// Footer indicator rect, anchor of the global list popover.
    remote_global_anchor: Option<Rect>,
    tab_slots: Vec<(usize, Rect)>,
    session_row_rects: Vec<(String, String, Rect)>,
    pane_rects: Vec<(String, Rect)>,
    pane_output_layouts: Vec<(String, Rect, f32)>,
    warp_dock_layouts: Vec<WarpDockLayout>,
    pane_sizes: Vec<(String, usize, usize)>,
}

pub fn build_ui_frame(mut input: UiFrameInput<'_>) -> UiFrameOutput {
    rulo_core::i18n::set_lang(input.config.language);
    let pointer = input.mouse_pos;
    if input.context_menu.is_some()
        || input.chrome.review.is_some()
        || input.chrome.phone.is_some()
        || input.chrome.panel.is_some()
    {
        // Nothing under an open menu or panel reacts to the pointer.
        input.mouse_pos = (-100.0, -100.0);
    }
    input.dl.clear();
    input.dl.light_surface = input.theme.is_light();
    let (mx, my) = input.mouse_pos;
    let sidebar_w = input.chrome.effective_sidebar_width(input.width);
    let mut f = Frame {
        inp: input,
        mx,
        my,
        sidebar_w,
        term_card_rect: Rect::new(0.0, 0.0, 0.0, 0.0),
        main_rect: Rect::new(0.0, 0.0, 0.0, 0.0),
        topbar_cy: 0.0,
        toggle_rect: Rect::new(0.0, 0.0, 0.0, 0.0),
        sidebar_border_grab: Rect::new(0.0, 0.0, 0.0, 0.0),
        right_controls_w: 0.0,
        active_space_id: None,
        sidebar_list_rect: None,
        sidebar_max_scroll: 0.0,
        search_ime_anchor: None,
        filter_anim_interval_ms: None,
        needs_smooth_anim: false,
        settings_move: false,
        preview_popover_rect: None,
        warp_palette_rect: None,
        hits: Vec::with_capacity(80),
        controls: Vec::new(),
        deferred_tooltip: None,
        deferred_quota_popover: None,
        deferred_remote_popover: None,
        deferred_warp_popover: None,
        remote_global_anchor: None,
        tab_slots: Vec::new(),
        session_row_rects: Vec::new(),
        pane_rects: Vec::new(),
        pane_output_layouts: Vec::new(),
        warp_dock_layouts: Vec::new(),
        pane_sizes: Vec::new(),
    };

    titlebar::draw_base_surfaces(&mut f);
    titlebar::draw_resource_telemetry(&mut f);
    titlebar::draw_tabs(&mut f);
    sidebar::draw_sidebar(&mut f);
    panes::draw_panes(&mut f);
    overlays::draw_overlays(&mut f);
    attention::draw_balloon(&mut f);
    review::draw_review(&mut f, pointer);
    phone::draw_phone_setup(&mut f, pointer);
    panel::draw_panel(&mut f, pointer);
    if let Some(menu) = f.inp.context_menu {
        menu_view::draw_context_menu(&mut f, menu);
    }

    // Finite interactive transitions (orbital arc easing) run at native display Hz;
    // continuous ambient indicators (silk-waves, breathing split borders) tick at 20 Hz: every
    // tick redraws the whole window, and these slow sines look the same as at 30 Hz.
    let smooth_anim = f.inp.arc_anim.is_animating(f.inp.anim_time_secs);
    let filter_anim_interval_ms = if f.needs_smooth_anim {
        Some(
            f.filter_anim_interval_ms
                .map_or(AMBIENT_ANIM_MS, |cur| cur.min(AMBIENT_ANIM_MS)),
        )
    } else {
        f.filter_anim_interval_ms
    };
    UiFrameOutput {
        hit_regions: f.hits,
        controls: f.controls,
        sidebar_list_rect: f.sidebar_list_rect,
        sidebar_max_scroll: f.sidebar_max_scroll,
        tab_rects: f.tab_slots,
        session_row_rects: f.session_row_rects,
        filter_anim_interval_ms,
        smooth_anim,
        settings_move: f.settings_move,
        main_rect: f.main_rect,
        pane_rects: f.pane_rects,
        pane_output_layouts: f.pane_output_layouts,
        warp_dock_layouts: f.warp_dock_layouts,
        search_ime_anchor: f.search_ime_anchor,
        pane_sizes: f.pane_sizes,
        preview_popover_rect: f.preview_popover_rect,
        warp_palette_rect: f.warp_palette_rect,
    }
}

/// The one thing the sidebar tells above its footer.
struct Notice {
    icon: LineIcon,
    text: String,
    hint: &'static str,
    color: Rgba,
    target: HitTarget,
}

/// The most pressing notice; the others wait for their turn.
fn notice(inp: &UiFrameInput<'_>) -> Option<Notice> {
    let urgent = inp.view.conflicts.iter().filter(|c| c.what.is_urgent());
    if let Some(first) = urgent.clone().next() {
        let more = urgent.count() - 1;
        let mut text = crate::panel::conflict_title(first);
        if more > 0 {
            text = if rulo_core::is_es() {
                format!("{text} y {more} más")
            } else {
                format!("{text} and {more} more")
            };
        }
        return Some(Notice {
            icon: LineIcon::TriangleAlert,
            text,
            hint: rulo_core::tr(
                "Click to see who is involved",
                "Haz clic para ver quién participa",
            ),
            color: inp.theme.status_waiting,
            target: HitTarget::SupervisorNotice(crate::panel::Page::Conflicts, None),
        });
    }
    let about = |s: &SessionView, text: String, hint| Notice {
        icon: LineIcon::TriangleAlert,
        text,
        hint,
        color: inp.theme.status_waiting,
        target: HitTarget::SupervisorNotice(crate::panel::Page::Context, Some(s.pane_id.clone())),
    };
    let supervised = inp.view.supervision > 0;
    let mut sessions = inp
        .view
        .sessions
        .iter()
        .filter(|s| supervised && !s.archived);
    if let Some(s) = sessions.clone().find(|s| {
        s.status == AgentStatus::RateLimited && crate::panel::can_hand_off(inp.view, s.agent)
    }) {
        let text = if rulo_core::is_es() {
            format!("{} alcanzó su límite", s.agent.display_name())
        } else {
            format!("{} is at its limit", s.agent.display_name())
        };
        return Some(about(
            s,
            text,
            rulo_core::tr(
                "Click to continue in another agent",
                "Haz clic para continuar en otro agente",
            ),
        ));
    }
    if let Some(s) = sessions.find(|s| s.work.as_ref().is_some_and(|w| w.at_risk.is_some())) {
        let text = if rulo_core::is_es() {
            format!("{} compactó su chat", s.agent.display_name())
        } else {
            format!("{} compacted its chat", s.agent.display_name())
        };
        return Some(about(
            s,
            text,
            rulo_core::tr(
                "Click to remind it of what you told it",
                "Haz clic para recordarle lo que le dijiste",
            ),
        ));
    }
    let quotas = inp.view.quotas.iter();
    let mut unusual = quotas.filter_map(|(a, q)| Some((a, q.pace.as_ref()?.sudden?)));
    if let Some((agent, (points, minutes))) = unusual.next() {
        return Some(Notice {
            icon: LineIcon::TriangleAlert,
            text: if rulo_core::is_es() {
                format!("Uso inusual de {}", agent.display_name())
            } else {
                format!("Unusual use of {}", agent.display_name())
            },
            hint: rulo_core::tr(
                "Click to see where it goes",
                "Haz clic para ver dónde se usa",
            ),
            color: inp.theme.status_waiting,
            target: HitTarget::SupervisorNotice(crate::panel::Page::Usage, None),
        })
        .filter(|_| points > 0 && minutes > 0);
    }
    let version = inp.chrome.update.as_ref()?;
    Some(Notice {
        icon: LineIcon::Download,
        text: if rulo_core::is_es() {
            format!("RULO {version} está disponible")
        } else {
            format!("RULO {version} is available")
        },
        hint: rulo_core::tr("Click for options", "Haz clic para ver opciones"),
        color: inp.theme.accent_orange,
        target: HitTarget::UpdateNotice,
    })
}

/// `1 tab`, `2 tabs`, `3 processes`.
fn counted(n: usize, noun: &str) -> String {
    let plural = match noun {
        _ if n == 1 => "",
        _ if noun.ends_with('s') => "es",
        _ => "s",
    };
    format!("{n} {noun}{plural}")
}

fn usage_label(cpu_percent: f32, rss_bytes: u64) -> String {
    format!(
        "{NF_CPU} {}   {NF_RAM} {}",
        format_cpu_detail(cpu_percent),
        format_mem_detail(rss_bytes)
    )
}

/// Size of a hover card with these lines; an empty second line leaves a single row.
fn tooltip_size(atlas: &mut GlyphAtlas, line1: &str, line2: &str) -> (f32, f32) {
    let w = atlas
        .measure_text(FontFace::UiSmall, line1)
        .max(atlas.measure_text(FontFace::UiTiny, line2));
    let h = if line2.is_empty() { 28.0 } else { 42.0 };
    ((w + 22.0).min(440.0), h)
}

fn filter_label(filter: SessionFilter) -> &'static str {
    match filter {
        SessionFilter::All => rulo_core::tr("All", "Todas"),
        SessionFilter::Waiting => rulo_core::tr("Waiting", "Espera"),
        SessionFilter::Working => rulo_core::tr("Working", "En curso"),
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

/// Scans a terminal snapshot bottom-up up to `row_limit` to find the last row containing any
/// visible glyph or non-default background cell, returning `None` when no visible rows exist.
fn last_non_empty_row_before(
    compact: &CompactPaneSnapshot,
    default_bg_packed: u32,
    row_limit: usize,
) -> Option<usize> {
    let cols = compact.cols;
    let rows = compact.rows.min(row_limit);
    if cols == 0 || rows == 0 {
        return None;
    }
    let semantic_colors = compact.semantic_colors;
    for r in (0..rows).rev() {
        let slice = &compact.cells[r * cols..(r + 1) * cols];
        if slice.iter().any(|c| {
            (c.0 != ' ' && c.0 != '\0')
                || !rulo_core::ipc::is_default_cell_bg(c.2, semantic_colors, default_bg_packed)
        }) {
            return Some(r);
        }
    }
    None
}

/// Scans a terminal snapshot bottom-up to find the last row containing any visible glyph,
/// non-default background cell, or active cursor row, so Warp-mode output anchors cleanly at the bottom.
fn last_non_empty_row(compact: &CompactPaneSnapshot, default_bg_packed: u32) -> usize {
    let rows = compact.rows;
    if compact.cols == 0 || rows == 0 {
        return 0;
    }
    let cur = compact.cursor_row.min(rows - 1);
    match last_non_empty_row_before(compact, default_bg_packed, rows) {
        Some(r) => r.max(cur),
        None => cur,
    }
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

#[cfg(test)]
mod hit_tests {
    use super::*;

    #[test]
    fn hit_regions_are_clipped_to_the_list() {
        let list = Rect::new(0.0, 100.0, 200.0, 300.0);
        let mut hits = Vec::new();
        push_hit_clipped(
            &mut hits,
            Rect::new(0.0, 80.0, 200.0, 40.0),
            list,
            HitTarget::SessionRow("a".into()),
        );
        assert_eq!((hits[0].rect.y, hits[0].rect.h), (100.0, 20.0));
        // Fully inside: unchanged. Fully outside: skipped.
        push_hit_clipped(
            &mut hits,
            Rect::new(0.0, 150.0, 200.0, 40.0),
            list,
            HitTarget::SessionRow("b".into()),
        );
        assert_eq!((hits[1].rect.y, hits[1].rect.h), (150.0, 40.0));
        push_hit_clipped(
            &mut hits,
            Rect::new(0.0, 20.0, 200.0, 40.0),
            list,
            HitTarget::SessionRow("c".into()),
        );
        assert_eq!(hits.len(), 2);
        // Zero-size list rect clips everything.
        push_hit_clipped(
            &mut hits,
            Rect::new(0.0, 150.0, 200.0, 40.0),
            Rect::new(0.0, 100.0, 0.0, 0.0),
            HitTarget::SessionRow("d".into()),
        );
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
        assert_eq!(
            filter_pill_content(100.0, 52.0, 8.0),
            (true, PillText::LabelAndCount)
        );
        // Narrow (default 260 px sidebar): the icon stays, only the word goes.
        assert_eq!(
            filter_pill_content(75.0, 52.0, 8.0),
            (true, PillText::CountOnly)
        );
        // Extremely narrow: the icon still wins over text.
        assert_eq!(
            filter_pill_content(20.0, 52.0, 8.0),
            (true, PillText::CountOnly)
        );
    }

    #[test]
    fn dock_caret_xy_accounts_for_scroll_and_cell_size() {
        // line 5 with 3 lines scrolled off sits on visual row 2; col 4 -> 4 cells right.
        assert_eq!(
            dock_caret_xy(10.0, 100.0, 3, 5, 4, 8.0, 16.0),
            (42.0, 132.0)
        );
        // caret above the scroll window saturates to the first visible row
        assert_eq!(
            dock_caret_xy(10.0, 100.0, 3, 1, 0, 8.0, 16.0),
            (10.0, 100.0)
        );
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
        assert_eq!(
            (b.rect.x, b.rect.y, b.rect.w, b.rect.h),
            (10.0, 21.0, 8.0, 16.0)
        );
        assert!(b.filled);
        // Wide cell: the caller passes a double width, the block follows it.
        assert_eq!(
            cursor_draw(K::Block, true, 10.0, 20.0, 16.0, 18.0).rect.w,
            16.0
        );
        // Underline: thin bar on the cell bottom spanning the full width.
        let u = cursor_draw(K::Underline, true, 10.0, 20.0, 16.0, 18.0);
        assert_eq!((u.rect.x, u.rect.w, u.rect.h), (10.0, 16.0, 2.0));
        assert_eq!(u.rect.y, 20.0 + 18.0 - 3.0);
        assert!(u.filled);
        // Beam: thin vertical bar on the left edge, same height as the block.
        let m = cursor_draw(K::Beam, true, 10.0, 20.0, 16.0, 18.0);
        assert_eq!(
            (m.rect.x, m.rect.y, m.rect.w, m.rect.h),
            (10.0, 21.0, 2.0, 16.0)
        );
        assert!(m.filled);
        // Hollow block = block rect, outline only.
        let h = cursor_draw(K::HollowBlock, true, 10.0, 20.0, 8.0, 18.0);
        assert_eq!(
            (h.rect.x, h.rect.y, h.rect.w, h.rect.h),
            (10.0, 21.0, 8.0, 16.0)
        );
        assert!(!h.filled);
        // Unfocused: every shape degrades to the hollow block.
        for k in [K::Block, K::Underline, K::Beam, K::HollowBlock] {
            let d = cursor_draw(k, false, 10.0, 20.0, 8.0, 18.0);
            assert_eq!(
                (d.rect.x, d.rect.y, d.rect.w, d.rect.h),
                (10.0, 21.0, 8.0, 16.0)
            );
            assert!(!d.filled);
        }
    }

    #[test]
    fn terminal_face_follows_bold_and_italic_flags() {
        assert_eq!(terminal_face(0), FontFace::TermRegular);
        assert_eq!(terminal_face(FLAG_BOLD), FontFace::TermBold);
        assert_eq!(terminal_face(FLAG_ITALIC), FontFace::TermItalic);
        assert_eq!(
            terminal_face(FLAG_BOLD | FLAG_ITALIC),
            FontFace::TermBoldItalic
        );
    }

    #[test]
    fn no_clip_sentinel_is_not_a_real_clip() {
        assert!(crate::renderer::NO_CLIP[2] < 0.0);
    }

    #[test]
    fn warp_last_non_empty_row_stays_anchored_on_non_default_themes() {
        let midnight = rulo_core::themes::theme_by_name("midnight");
        let midnight_bg = rulo_core::ipc::pack_rgba(midnight.terminal_bg);
        let stock_bg = rulo_core::ipc::pack_rgba(Theme::default().terminal_bg);
        let stock_fg = rulo_core::ipc::pack_rgba(Theme::default().terminal_fg);

        // 1. Semantic snapshot from updated daemon: empty cells carry CELL_COLOR_DEFAULT_BG.
        let mut sem_cells = vec![
            rulo_core::CompactCell(
                ' ',
                rulo_core::CELL_COLOR_DEFAULT_FG,
                rulo_core::CELL_COLOR_DEFAULT_BG,
                0,
            );
            20 * 10
        ];
        sem_cells[2 * 10] = rulo_core::CompactCell(
            '>',
            rulo_core::CELL_COLOR_DEFAULT_FG,
            rulo_core::CELL_COLOR_DEFAULT_BG,
            0,
        );
        let sem_snap = CompactPaneSnapshot {
            cols: 10,
            rows: 20,
            cells: sem_cells,
            cursor_col: 1,
            cursor_row: 2,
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
        assert_eq!(last_non_empty_row(&sem_snap, midnight_bg), 2);

        // 2. Legacy snapshot from an older running daemon baking Theme::default() (#0B0B0E).
        let mut leg_cells = vec![rulo_core::CompactCell(' ', stock_fg, stock_bg, 0); 20 * 10];
        leg_cells[2 * 10] = rulo_core::CompactCell('>', stock_fg, stock_bg, 0);
        let leg_snap = CompactPaneSnapshot {
            cols: 10,
            rows: 20,
            cells: leg_cells,
            cursor_col: 1,
            cursor_row: 2,
            cursor_visible: true,
            cursor_shape: Default::default(),
            display_offset: 0,
            title: String::new(),
            term_mode: 0,
            semantic_colors: false,
            hyperlinks: Vec::new(),
            blocks: Vec::new(),
            spare_rows: Vec::new(),
            filled_rows: 0,
            top_line: None,
            spare_skip: 0,
        };
        assert_eq!(last_non_empty_row(&leg_snap, midnight_bg), 2);

        // 3. Explicit non-default background (e.g. inverted or colored cell) still counts.
        let mut colored = sem_snap;
        colored.cells[7 * 10] = rulo_core::CompactCell(
            ' ',
            rulo_core::CELL_COLOR_DEFAULT_BG,
            rulo_core::CELL_COLOR_DEFAULT_FG,
            0,
        );
        assert_eq!(last_non_empty_row(&colored, midnight_bg), 7);
    }
}
