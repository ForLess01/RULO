use rulo_agents::AgentKind;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// Agents that can report a quota, in the order the sidebar shows them.
pub const QUOTA_AGENTS: [AgentKind; 5] = [
    AgentKind::Claude,
    AgentKind::Codex,
    AgentKind::Agy,
    AgentKind::OpenCode,
    AgentKind::Gemini,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuotaRingMode {
    /// Ring arc fills with remaining quota (100% full when fresh, drains toward 0%).
    Remaining,
    /// Ring arc fills with used quota (0% empty when fresh, fills toward 100%).
    Used,
}

impl Default for QuotaRingMode {
    fn default() -> Self {
        Self::Remaining
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TerminalInputMode {
    /// Classic top-down terminal with direct PTY input.
    Classic,
    /// Warp-style docked command bar pinned at the bottom with bottom-up command output.
    Warp,
}

impl Default for TerminalInputMode {
    fn default() -> Self {
        Self::Classic
    }
}

/// Presentation style of the bottom Warp Command Dock (`warp-dock-style`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WarpDockStyle {
    /// Flush edge-to-edge bottom command bar seamlessly docked to the pane (default).
    #[default]
    Docked,
    /// Elevated rounded capsule floating with inset margin and drop shadow.
    Floating,
}

impl WarpDockStyle {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Docked => "docked",
            Self::Floating => "floating",
        }
    }
}

/// How a pane animates while its agent works (`working-animation-style`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkingAnimation {
    /// Curtains of light that sway and change their hue along the outline.
    #[default]
    Aurora,
    /// Organic 3D noise-carved fluid waves with shimmering water caustics.
    Liquid,
    /// Waves over a grid of dots along the outline.
    Pixels,
    /// Two lights that leave the top and burst where they meet.
    Pulse,
    /// One light with a long tail along the outline.
    Comet,
    /// Molten liquid metal / chrome waves with RGB dispersion and caustic glints.
    Mercury,
    /// Flowing softly lit silk fabric folds across the full pane behind text.
    Silk,
    /// Luminous pulsing neural filament web across the full pane behind text.
    Neuro,
    /// Volumetric diagonal light shafts and drifting motes across the full pane.
    Rays,
    /// Animated topographic contour isolines across the full pane behind text.
    Contour,
    /// Twin prismatic spectral beams with RGB dispersion sweeping around the outline.
    Prism,
    /// High-voltage domain-warped electric plasma arcs crackling along the outline.
    Electric,
    /// Minimal glowing HUD corner brackets with scanning ticks at the four corners.
    Brackets,
    /// Atmospheric luminous glow rising softly from the bottom edge of the pane.
    Horizon,
    /// Ordered 4x4 Bayer matrix retro-dithered gradient waves along the border.
    Dither,
    /// Breathing iridescent AI energy orb floating in the bottom-right corner behind text.
    Orb,
    /// Orbiting Apple-style luminous mesh gradient anchors across the full pane behind text.
    Mesh,
    /// Flowing harmonic wave threads gliding across the pane behind text.
    Threads,
    /// Sleek horizontal laser scanline sweeping over a delicate micro-grid behind text.
    Scanner,
    /// Concentric luminous interference ripples radiating across the full pane behind text.
    Ripple,
}

impl WorkingAnimation {
    pub const ALL: [Self; 20] = [
        Self::Aurora,
        Self::Liquid,
        Self::Pixels,
        Self::Pulse,
        Self::Comet,
        Self::Mercury,
        Self::Silk,
        Self::Neuro,
        Self::Rays,
        Self::Contour,
        Self::Prism,
        Self::Electric,
        Self::Brackets,
        Self::Horizon,
        Self::Dither,
        Self::Orb,
        Self::Mesh,
        Self::Threads,
        Self::Scanner,
        Self::Ripple,
    ];

    /// Whether this animation paints across the pane interior behind terminal text.
    pub const fn is_full_pane(self) -> bool {
        matches!(
            self,
            Self::Silk
                | Self::Neuro
                | Self::Rays
                | Self::Contour
                | Self::Horizon
                | Self::Orb
                | Self::Mesh
                | Self::Threads
                | Self::Scanner
                | Self::Ripple
        )
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Aurora => "aurora",
            Self::Liquid => "liquid",
            Self::Pixels => "pixels",
            Self::Pulse => "pulse",
            Self::Comet => "comet",
            Self::Mercury => "mercury",
            Self::Silk => "silk",
            Self::Neuro => "neuro",
            Self::Rays => "rays",
            Self::Contour => "contour",
            Self::Prism => "prism",
            Self::Electric => "electric",
            Self::Brackets => "brackets",
            Self::Horizon => "horizon",
            Self::Dither => "dither",
            Self::Orb => "orb",
            Self::Mesh => "mesh",
            Self::Threads => "threads",
            Self::Scanner => "scanner",
            Self::Ripple => "ripple",
        }
    }

    pub fn label(self) -> &'static str {
        use crate::i18n::tr;
        match self {
            Self::Aurora => tr("Aurora", "Aurora"),
            Self::Liquid => tr("Liquid", "Líquido"),
            Self::Pixels => tr("Pixels", "Píxeles"),
            Self::Pulse => tr("Pulse", "Pulso"),
            Self::Comet => tr("Comet", "Cometa"),
            Self::Mercury => tr("Mercury", "Mercurio"),
            Self::Silk => tr("Silk", "Seda"),
            Self::Neuro => tr("Neuro", "Neuronal"),
            Self::Rays => tr("Rays", "Rayos"),
            Self::Contour => tr("Contour", "Contorno"),
            Self::Prism => tr("Prism", "Prisma"),
            Self::Electric => tr("Electric", "Eléctrico"),
            Self::Brackets => tr("Brackets", "Esquinas"),
            Self::Horizon => tr("Horizon", "Horizonte"),
            Self::Dither => tr("Dither", "Tramado"),
            Self::Orb => tr("Orb", "Orbe"),
            Self::Mesh => tr("Mesh", "Malla"),
            Self::Threads => tr("Threads", "Hilos"),
            Self::Scanner => tr("Scanner", "Escáner"),
            Self::Ripple => tr("Ripple", "Ondas"),
        }
    }
}

/// Spatial anchor or flow direction for working-agent animations (`working-animation-position`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkingAnimationPosition {
    #[default]
    Bottom,
    Top,
    Left,
    Right,
    Center,
}

impl WorkingAnimationPosition {
    pub const ALL: [Self; 5] = [
        Self::Bottom,
        Self::Top,
        Self::Left,
        Self::Right,
        Self::Center,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Bottom => "bottom",
            Self::Top => "top",
            Self::Left => "left",
            Self::Right => "right",
            Self::Center => "center",
        }
    }

    pub const fn shader_index(self) -> f32 {
        match self {
            Self::Bottom => 0.0,
            Self::Top => 1.0,
            Self::Left => 2.0,
            Self::Right => 3.0,
            Self::Center => 4.0,
        }
    }

    /// Context-aware short label for the Settings › Panes segmented selector.
    pub fn label_for(self, style: WorkingAnimation) -> &'static str {
        use crate::i18n::tr;
        match style {
            WorkingAnimation::Orb => match self {
                Self::Bottom => tr("Bot-R", "Inf-D"),
                Self::Top => tr("Top-R", "Sup-D"),
                Self::Left => tr("Bot-L", "Inf-I"),
                Self::Right => tr("Top-L", "Sup-I"),
                Self::Center => tr("Center", "Centro"),
            },
            WorkingAnimation::Rays => match self {
                Self::Bottom => tr("Top-L", "Sup-I"),
                Self::Top => tr("Top-R", "Sup-D"),
                Self::Left => tr("Bot-L", "Inf-I"),
                Self::Right => tr("Bot-R", "Inf-D"),
                Self::Center => tr("Center", "Centro"),
            },
            WorkingAnimation::Scanner => match self {
                Self::Bottom => tr("Down", "Abajo"),
                Self::Top => tr("Up", "Arriba"),
                Self::Left => tr("Right", "Der."),
                Self::Right => tr("Left", "Izq."),
                Self::Center => tr("Dual", "Doble"),
            },
            _ => match self {
                Self::Bottom => tr("Bottom", "Abajo"),
                Self::Top => tr("Top", "Arriba"),
                Self::Left => tr("Left", "Izq."),
                Self::Right => tr("Right", "Der."),
                Self::Center => tr("Center", "Centro"),
            },
        }
    }
}

/// Which macOS Option key acts as Alt/Meta (Ghostty's `macos-option-as-alt`).
/// `False` keeps Option composing characters, which international layouts need
/// to type `@`, `[`, `{`, `#`, ...
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MacosOptionAsAlt {
    #[default]
    False,
    Left,
    Right,
    True,
}

/// What a right-click in a terminal pane does (when the pane's app is not capturing the mouse).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RightClickAction {
    /// Native context menu (Copy, Paste, Select All, ...).
    #[default]
    Menu,
    /// Paste the clipboard.
    Paste,
    /// Select the word under the cursor and copy it.
    Select,
}

impl RightClickAction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Menu => "menu",
            Self::Paste => "paste",
            Self::Select => "select",
        }
    }
}

/// Default app-icon variant: the original artwork.
pub const DEFAULT_APP_ICON: &str = "classic";
/// Valid `app-icon` names (the artwork lives in rulo-app; a test there keeps both in sync).
pub const APP_ICON_NAMES: [&str; 9] = [
    "classic", "ocean", "sunset", "forest", "rose", "flat", "line", "paper", "neon",
];

/// Canonical app-icon name for `raw`, or `None` when unknown.
pub fn canonical_app_icon(raw: &str) -> Option<&'static str> {
    let norm = raw.trim().to_ascii_lowercase();
    APP_ICON_NAMES.iter().copied().find(|n| *n == norm)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GlassConfig {
    pub enabled: bool,
    pub clear: bool,
    pub level: u8,
    /// None follows the current palette.
    pub light: Option<bool>,
}

impl Default for GlassConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            clear: false,
            level: 2,
            light: None,
        }
    }
}

impl GlassConfig {
    fn tone_name(self) -> &'static str {
        match self.light {
            Some(true) => "light",
            Some(false) => "dark",
            None => "theme",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    /// Interface language (`language = en | es`).
    pub language: crate::i18n::Language,
    // Appearance & Terminal
    pub font_family: String,
    pub font_size: f32,
    pub sidebar_width: f32,
    pub background: String,
    pub cursor_color: String,
    pub cursor_text: String,
    /// Empty means "use the theme's own accent".
    pub accent_color: String,
    /// Built-in theme name (see `themes::theme_infos`); unknown names fall back to the default.
    pub theme: String,
    pub glass: GlassConfig,
    /// 0.0..=0.2: how far the terminal background is blended toward the accent colour.
    pub terminal_bg_tint: f32,
    /// Dock icon variant (see `APP_ICON_NAMES`); unknown names fall back to `classic`.
    pub app_icon: String,

    // Ghostty / Warp-style Panes
    pub unfocused_split_dim: f32,
    pub focus_follows_mouse: bool,
    pub copy_on_select: bool,
    pub pane_padding: f32,
    pub active_pane_border: bool,

    // Notifications & Sounds
    pub notifications_enabled: bool,
    pub sound_enabled: bool,
    pub sound_volume: f32,
    /// Number of times to play a notification sound (1..=5).
    pub sound_repeat: u8,
    /// Per-agent custom sound overrides keyed by agent id (e.g. `"agy" => "Glass"`, `"claude" => "RULO-Claude"`).
    pub agent_sounds: BTreeMap<String, String>,
    pub notify_on_complete: bool,
    pub notify_on_blocked: bool,
    pub notify_focused_approvals: bool,
    /// Shows the question of another session in a balloon next to it.
    pub answer_balloons: bool,
    /// How long a balloon stays, in seconds (4..=60).
    pub answer_balloon_secs: u8,
    pub notify_on_failed: bool,
    pub notify_on_rate_limit: bool,
    /// Tells when an agent at work shows no progress for `stall_minutes`.
    pub notify_on_stalled: bool,
    /// Silence after which an agent at work is said to show no progress; 0 never says it.
    pub stall_minutes: u16,

    /// Asks GitHub for the latest release now and then.
    pub check_for_updates: bool,
    /// Bring tabs, splits and agent chats back when the daemon starts again.
    pub restore_sessions: bool,
    /// Tell agents that a usage limit interrupted to go on when it resets.
    pub continue_after_limit: bool,
    /// Keep a copy of a repository before and after each turn of an agent.
    pub checkpoints: bool,
    /// Tell what happened in a session when the user comes back to it.
    pub briefing: bool,
    /// Open the agents of waiting tasks without being asked. It spends quota and lets them change
    /// files, so only the user turns it on.
    pub start_tasks: bool,
    /// How many tasks may run at once.
    pub tasks_at_once: u8,
    pub checkpoint_days: u32,
    /// What the checkpoints of one repository may take.
    pub checkpoint_megabytes: u32,
    /// Command that runs in the tab of a new worktree; empty for none.
    pub worktree_setup: String,
    /// Version the user chose not to hear about again; empty for none.
    pub skipped_update: String,
    /// Whether the interactive visual guide of the Supervisor has already been shown.
    pub supervisor_tour_seen: bool,

    // Agent Quota Rings
    pub quota_ring_mode: QuotaRingMode,
    /// Agents whose quota ring shows in the sidebar, in the order of [`QUOTA_AGENTS`].
    pub sidebar_quotas: Vec<AgentKind>,

    // Terminal Input Mode (Classic direct PTY vs Warp-style bottom command bar)
    pub input_mode: TerminalInputMode,
    /// Warp Command Dock presentation: `docked` (default, flush) or `floating` (capsule).
    pub warp_dock_style: WarpDockStyle,
    /// Whether the pane animates while its agent works, and how.
    pub working_animation: bool,
    pub working_animation_style: WorkingAnimation,
    pub working_animation_position: WorkingAnimationPosition,
    /// Brightness/visibility multiplier (`0.3..=1.6`, default `1.0`).
    pub working_animation_intensity: f32,
    /// Animation speed multiplier (`0.4..=2.4`, default `1.0`).
    pub working_animation_speed: f32,
    /// Wave/border reach or pattern scale (`0.5..=1.6`, default `1.0`).
    pub working_animation_scale: f32,
    pub macos_option_as_alt: MacosOptionAsAlt,
    /// Right-click behaviour in terminal panes: `menu` (default), `paste` or `select`.
    pub right_click_action: RightClickAction,
    /// Automatic shell integration (`zsh` OSC 7 CWD + OSC 133 prompt markers via `ZDOTDIR`).
    pub shell_integration: bool,

    // Ghostty-style editable keybinds: `"super+d=split_vertical"`, `"super+l=clear_terminal"`, `"super+x=unbind"`, `"super+k=text:\x0c"`
    pub keybinds: Vec<String>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            language: crate::i18n::Language::default(),
            font_family: "Cascadia Code".to_string(),
            font_size: 13.5,
            sidebar_width: 260.0,
            background: "#0B0B0E".to_string(),
            cursor_color: "#C8C093".to_string(),
            cursor_text: "#1F1F28".to_string(),
            accent_color: "#E07A3D".to_string(),
            theme: crate::themes::DEFAULT_THEME.to_string(),
            glass: GlassConfig::default(),
            terminal_bg_tint: 0.0,
            app_icon: DEFAULT_APP_ICON.to_string(),
            unfocused_split_dim: 0.24,
            focus_follows_mouse: true,
            copy_on_select: true,
            pane_padding: 8.0,
            active_pane_border: true,
            notifications_enabled: true,
            sound_enabled: true,
            sound_volume: 0.55,
            sound_repeat: 1,
            agent_sounds: BTreeMap::new(),
            notify_on_complete: true,
            notify_on_blocked: true,
            notify_focused_approvals: true,
            answer_balloons: true,
            answer_balloon_secs: 12,
            notify_on_failed: true,
            notify_on_rate_limit: true,
            notify_on_stalled: true,
            stall_minutes: 8,
            check_for_updates: true,
            restore_sessions: true,
            continue_after_limit: false,
            checkpoints: true,
            briefing: true,
            start_tasks: false,
            tasks_at_once: 2,
            checkpoint_days: 7,
            checkpoint_megabytes: 500,
            worktree_setup: String::new(),
            skipped_update: String::new(),
            supervisor_tour_seen: false,
            quota_ring_mode: QuotaRingMode::Remaining,
            // OpenCode only reports its quota through a browser cookie, so it is opt-in.
            sidebar_quotas: vec![AgentKind::Claude, AgentKind::Codex, AgentKind::Agy],
            input_mode: TerminalInputMode::Classic,
            warp_dock_style: WarpDockStyle::Docked,
            working_animation: true,
            working_animation_style: WorkingAnimation::default(),
            working_animation_position: WorkingAnimationPosition::default(),
            working_animation_intensity: 1.0,
            working_animation_speed: 1.0,
            working_animation_scale: 1.0,
            macos_option_as_alt: MacosOptionAsAlt::False,
            right_click_action: RightClickAction::Menu,
            shell_integration: true,
            keybinds: default_keybinds(),
        }
    }
}

/// Actions whose default shortcut is newer than the first saved configs.
const NEW_KEYBIND_ACTIONS: [&str; 6] = [
    "toggle_activity",
    "toggle_focus",
    "focus_controls",
    "review_changes",
    "supervisor",
    "reopen_closed",
];

/// Keys of a trigger in one spelling and order, to compare `Cmd+Shift+I` with `shift+super+i`.
fn normalized_trigger(trigger: &str) -> Vec<String> {
    let trigger = trigger.trim().to_ascii_lowercase();
    let trigger = trigger
        .strip_prefix("performable:")
        .or_else(|| trigger.strip_prefix("global:"))
        .unwrap_or(&trigger);
    let mut keys: Vec<String> = trigger
        .split('+')
        .map(|key| match key.trim() {
            "cmd" | "command" | "meta" => "super",
            "control" => "ctrl",
            "opt" | "option" => "alt",
            other => other,
        })
        .map(str::to_owned)
        .collect();
    keys.sort();
    keys
}

/// Default Ghostty-compatible shortcuts tailored for RULO's AI-agent workflow.
pub fn default_keybinds() -> Vec<String> {
    #[cfg(target_os = "macos")]
    {
        vec![
            // Splits & Panes
            "super+d=split_vertical".to_string(),
            "super+shift+d=split_horizontal".to_string(),
            "super+alt+left=focus_left".to_string(),
            "super+alt+down=focus_down".to_string(),
            "super+alt+up=focus_up".to_string(),
            "super+alt+right=focus_right".to_string(),
            "super+shift+enter=toggle_zoom".to_string(),
            "super+shift+i=toggle_activity".to_string(),
            "super+shift+y=toggle_focus".to_string(),
            "super+shift+o=focus_controls".to_string(),
            "super+shift+g=review_changes".to_string(),
            "super+shift+s=supervisor".to_string(),
            "super+left_bracket=cycle_pane_prev".to_string(),
            "super+right_bracket=cycle_pane_next".to_string(),
            "super+ctrl+left=resize_split_left".to_string(),
            "super+ctrl+right=resize_split_right".to_string(),
            "super+ctrl+equal=equalize_splits".to_string(),
            // Tabs (keyboard-first, no close 'x' button!)
            "super+t=new_tab".to_string(),
            "super+w=close_pane".to_string(),
            "super+shift+w=close_tab".to_string(),
            "super+shift+t=reopen_closed".to_string(),
            "super+shift+left_bracket=prev_tab".to_string(),
            "super+shift+right_bracket=next_tab".to_string(),
            "super+digit_1=select_tab:1".to_string(),
            "super+digit_2=select_tab:2".to_string(),
            "super+digit_3=select_tab:3".to_string(),
            "super+digit_4=select_tab:4".to_string(),
            "super+digit_5=select_tab:5".to_string(),
            "super+digit_6=select_tab:6".to_string(),
            "super+digit_7=select_tab:7".to_string(),
            "super+digit_8=select_tab:8".to_string(),
            "super+digit_9=select_tab:9".to_string(),
            // Projects & Sidebar (Ghostty/Herdr Spaces navigation)
            "super+n=new_project".to_string(),
            "super+b=toggle_sidebar".to_string(),
            "super+ctrl+up=prev_project".to_string(),
            "super+ctrl+down=next_project".to_string(),
            "super+f=focus_search".to_string(),
            // AI Agent Navigation & Jumping
            "super+alt+k=prev_agent".to_string(),
            "super+alt+j=next_agent".to_string(),
            "super+shift+a=jump_waiting_agent".to_string(),
            "super+alt+digit_1=select_agent:1".to_string(),
            "super+alt+digit_2=select_agent:2".to_string(),
            "super+alt+digit_3=select_agent:3".to_string(),
            "super+alt+digit_4=select_agent:4".to_string(),
            "super+alt+digit_5=select_agent:5".to_string(),
            "super+alt+digit_6=select_agent:6".to_string(),
            "super+alt+digit_7=select_agent:7".to_string(),
            "super+alt+digit_8=select_agent:8".to_string(),
            "super+alt+digit_9=select_agent:9".to_string(),
            // Terminal, Clipboard & Window
            "super+c=copy".to_string(),
            "super+v=paste".to_string(),
            "super+k=clear_terminal".to_string(),
            "super+l=clear_terminal".to_string(),
            "super+enter=toggle_fullscreen".to_string(),
            "super+equal=font_size_increase".to_string(),
            "super+minus=font_size_decrease".to_string(),
            "super+digit_0=font_size_reset".to_string(),
            // Config & Notifications
            "super+comma=open_settings".to_string(),
            "super+shift+comma=reload_config".to_string(),
            "super+shift+n=test_notification".to_string(),
        ]
    }
    #[cfg(not(target_os = "macos"))]
    {
        vec![
            // Splits & Panes (Linux / Windows 11 idiomatic Ctrl+Shift / Alt bindings so Ctrl+C/D/W pass to PTY)
            "ctrl+shift+d=split_vertical".to_string(),
            "ctrl+shift+e=split_horizontal".to_string(),
            "ctrl+alt+left=focus_left".to_string(),
            "ctrl+alt+down=focus_down".to_string(),
            "ctrl+alt+up=focus_up".to_string(),
            "ctrl+alt+right=focus_right".to_string(),
            "ctrl+shift+enter=toggle_zoom".to_string(),
            "ctrl+shift+i=toggle_activity".to_string(),
            "ctrl+shift+y=toggle_focus".to_string(),
            "ctrl+shift+o=focus_controls".to_string(),
            "ctrl+shift+g=review_changes".to_string(),
            "ctrl+shift+s=supervisor".to_string(),
            "ctrl+alt+left_bracket=cycle_pane_prev".to_string(),
            "ctrl+alt+right_bracket=cycle_pane_next".to_string(),
            "ctrl+shift+left=resize_split_left".to_string(),
            "ctrl+shift+right=resize_split_right".to_string(),
            "ctrl+shift+equal=equalize_splits".to_string(),
            // Tabs
            "ctrl+shift+t=new_tab".to_string(),
            "ctrl+shift+w=close_pane".to_string(),
            "ctrl+alt+w=close_tab".to_string(),
            "ctrl+shift+z=reopen_closed".to_string(),
            "ctrl+shift+left_bracket=prev_tab".to_string(),
            "ctrl+shift+right_bracket=next_tab".to_string(),
            "alt+digit_1=select_tab:1".to_string(),
            "alt+digit_2=select_tab:2".to_string(),
            "alt+digit_3=select_tab:3".to_string(),
            "alt+digit_4=select_tab:4".to_string(),
            "alt+digit_5=select_tab:5".to_string(),
            "alt+digit_6=select_tab:6".to_string(),
            "alt+digit_7=select_tab:7".to_string(),
            "alt+digit_8=select_tab:8".to_string(),
            "alt+digit_9=select_tab:9".to_string(),
            // Projects & Sidebar
            "ctrl+shift+n=new_project".to_string(),
            "ctrl+shift+b=toggle_sidebar".to_string(),
            "ctrl+shift+up=prev_project".to_string(),
            "ctrl+shift+down=next_project".to_string(),
            "ctrl+shift+f=focus_search".to_string(),
            // AI Agent Navigation & Jumping
            "ctrl+alt+k=prev_agent".to_string(),
            "ctrl+alt+j=next_agent".to_string(),
            "ctrl+shift+a=jump_waiting_agent".to_string(),
            "ctrl+alt+digit_1=select_agent:1".to_string(),
            "ctrl+alt+digit_2=select_agent:2".to_string(),
            "ctrl+alt+digit_3=select_agent:3".to_string(),
            "ctrl+alt+digit_4=select_agent:4".to_string(),
            "ctrl+alt+digit_5=select_agent:5".to_string(),
            "ctrl+alt+digit_6=select_agent:6".to_string(),
            "ctrl+alt+digit_7=select_agent:7".to_string(),
            "ctrl+alt+digit_8=select_agent:8".to_string(),
            "ctrl+alt+digit_9=select_agent:9".to_string(),
            // Terminal, Clipboard & Window
            "ctrl+shift+c=copy".to_string(),
            "ctrl+shift+v=paste".to_string(),
            "ctrl+shift+k=clear_terminal".to_string(),
            "alt+enter=toggle_fullscreen".to_string(),
            "ctrl+equal=font_size_increase".to_string(),
            "ctrl+minus=font_size_decrease".to_string(),
            "ctrl+digit_0=font_size_reset".to_string(),
            // Config & Notifications
            "ctrl+comma=open_settings".to_string(),
            "ctrl+shift+comma=reload_config".to_string(),
            "ctrl+alt+n=test_notification".to_string(),
        ]
    }
}

impl AppConfig {
    fn config_dir() -> Option<PathBuf> {
        #[cfg(target_os = "windows")]
        {
            if let Ok(appdata) = std::env::var("APPDATA") {
                if !appdata.is_empty() {
                    return Some(PathBuf::from(appdata).join("RULO"));
                }
            }
            return Some(crate::home_dir().join(".config").join("rulo"));
        }
        #[cfg(target_os = "linux")]
        {
            if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
                if !xdg.is_empty() {
                    return Some(PathBuf::from(xdg).join("rulo"));
                }
            }
            return Some(crate::home_dir().join(".config").join("rulo"));
        }
        #[cfg(not(any(target_os = "windows", target_os = "linux")))]
        {
            let home = std::env::var("HOME").ok()?;
            Some(PathBuf::from(home).join(".config").join("rulo"))
        }
    }

    /// Primary human-editable Ghostty-style config file: `~/.config/rulo/config` (or `%APPDATA%\RULO\config` on Windows).
    pub fn config_path() -> Option<PathBuf> {
        Some(Self::config_dir()?.join("config"))
    }

    pub fn load() -> Self {
        let Some(path) = Self::config_path() else {
            return Self::default();
        };
        Self::load_from(&path)
    }

    /// Loads the config at `path`. Only a missing file is treated as a first run
    /// (migrate legacy JSON + write defaults); any other read error keeps the
    /// user's file untouched and falls back to in-memory defaults.
    pub fn load_from(path: &std::path::Path) -> Self {
        match std::fs::read_to_string(path) {
            Ok(raw) => {
                let mut cfg = Self::parse_ghostty_config(&raw);
                cfg.add_new_default_keybinds();
                cfg.clamp();
                return cfg;
            }
            Err(err) if err.kind() != std::io::ErrorKind::NotFound => {
                tracing::warn!(
                    "failed to read config {:?}: {}; using defaults without overwriting it",
                    path,
                    err
                );
                let mut cfg = Self::default();
                if cfg.keybinds.is_empty() {
                    cfg.keybinds = default_keybinds();
                }
                cfg.clamp();
                return cfg;
            }
            Err(_) => {}
        }

        // First run or migration from legacy config.json -> create the config file
        let mut cfg = path
            .parent()
            .map(|dir| dir.join("config.json"))
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|raw| serde_json::from_str::<Self>(&raw).ok())
            .unwrap_or_default();
        if cfg.keybinds.is_empty() {
            cfg.keybinds = default_keybinds();
        }
        cfg.clamp();
        cfg.save_to(path);
        cfg
    }

    pub fn save(&self) {
        let Some(path) = Self::config_path() else {
            return;
        };
        self.save_to(&path);
    }

    fn save_to(&self, path: &std::path::Path) {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let text = self.to_ghostty_config();
        if let Err(err) = std::fs::write(path, text) {
            tracing::warn!("failed to save config to {:?}: {}", path, err);
        }
    }

    pub fn parse_ghostty_config(raw: &str) -> Self {
        let mut cfg = Self::default();
        let mut custom_keybinds: Vec<String> = Vec::new();
        let mut saw_keybind = false;

        for raw_line in raw.lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((k_raw, v_raw)) = line.split_once('=') else {
                continue;
            };
            let key = k_raw.trim().to_ascii_lowercase().replace('_', "-");
            let val = strip_quotes(v_raw.trim());

            match key.as_str() {
                "language" => {
                    if let Some(lang) = crate::i18n::Language::parse(val) {
                        cfg.language = lang;
                    }
                }
                "font-family" => {
                    if !val.is_empty() {
                        cfg.font_family = val.to_string();
                    }
                }
                "font-size" => {
                    if let Ok(v) = val.parse::<f32>()
                        && v.is_finite()
                    {
                        cfg.font_size = v;
                    }
                }
                "sidebar-width" => {
                    if let Ok(v) = val.parse::<f32>() {
                        cfg.sidebar_width = v;
                    }
                }
                "background" => {
                    if parse_hex_color(val).is_some() {
                        cfg.background = val.to_string();
                    }
                }
                "cursor-color" => {
                    if parse_hex_color(val).is_some() {
                        cfg.cursor_color = val.to_string();
                    }
                }
                "cursor-text" => {
                    if parse_hex_color(val).is_some() {
                        cfg.cursor_text = val.to_string();
                    }
                }
                "accent-color" => {
                    if val.is_empty() || parse_hex_color(val).is_some() {
                        cfg.accent_color = val.to_string();
                    }
                }
                "theme" => {
                    cfg.theme = crate::themes::canonical_theme_name(val)
                        .unwrap_or(crate::themes::DEFAULT_THEME)
                        .to_string();
                }
                "app-icon" => {
                    cfg.app_icon = canonical_app_icon(val)
                        .unwrap_or(DEFAULT_APP_ICON)
                        .to_string();
                }
                "liquid-glass" => {
                    if let Some(enabled) = parse_bool(val) {
                        cfg.glass.enabled = enabled;
                    }
                }
                "glass-tone" => {
                    cfg.glass.light = match val {
                        "light" => Some(true),
                        "dark" => Some(false),
                        _ => None,
                    }
                }
                "glass-level" => {
                    if let Ok(level) = val.parse::<i32>() {
                        cfg.glass.level = level.clamp(1, 3) as u8;
                    }
                }
                "glass-style" => cfg.glass.clear = val == "clear",
                "terminal-bg-tint" => {
                    if let Ok(v) = val.parse::<f32>() {
                        cfg.terminal_bg_tint = v;
                    }
                }
                "unfocused-split-dim" => {
                    if let Ok(v) = val.parse::<f32>() {
                        cfg.unfocused_split_dim = v;
                    }
                }
                "focus-follows-mouse" => {
                    if let Some(b) = parse_bool(val) {
                        cfg.focus_follows_mouse = b;
                    }
                }
                "copy-on-select" => {
                    if val.eq_ignore_ascii_case("clipboard") {
                        cfg.copy_on_select = true;
                    } else if let Some(b) = parse_bool(val) {
                        cfg.copy_on_select = b;
                    }
                }
                "pane-padding" | "window-padding-x" => {
                    if let Ok(v) = val.parse::<f32>() {
                        cfg.pane_padding = v;
                    }
                }
                "active-pane-border" => {
                    if let Some(b) = parse_bool(val) {
                        cfg.active_pane_border = b;
                    }
                }
                "notifications-enabled" => {
                    if let Some(b) = parse_bool(val) {
                        cfg.notifications_enabled = b;
                    }
                }
                "sound-enabled" => {
                    if let Some(b) = parse_bool(val) {
                        cfg.sound_enabled = b;
                    }
                }
                "sound-volume" => {
                    if let Ok(v) = val.parse::<f32>() {
                        cfg.sound_volume = v;
                    }
                }
                "sound-repeat" => {
                    if let Ok(v) = val.parse::<u8>() {
                        cfg.sound_repeat = v;
                    }
                }
                "agent-sound" => {
                    if let Some((agent_key, sound_name)) = val.split_once('=') {
                        let ak = agent_key.trim().to_ascii_lowercase();
                        let sn = sound_name.trim().trim_matches('"').trim_matches('\'');
                        if !ak.is_empty() && !sn.is_empty() && !sn.eq_ignore_ascii_case("default") {
                            cfg.agent_sounds.insert(ak, sn.to_string());
                        }
                    }
                }
                "notify-on-complete" => {
                    if let Some(b) = parse_bool(val) {
                        cfg.notify_on_complete = b;
                    }
                }
                "notify-focused-approvals" => {
                    if let Some(b) = parse_bool(val) {
                        cfg.notify_focused_approvals = b;
                    }
                }
                "answer-balloons" => {
                    if let Some(b) = parse_bool(val) {
                        cfg.answer_balloons = b;
                    }
                }
                "answer-balloon-seconds" => {
                    if let Ok(v) = val.parse() {
                        cfg.answer_balloon_secs = v;
                    }
                }
                "notify-on-blocked" => {
                    if let Some(b) = parse_bool(val) {
                        cfg.notify_on_blocked = b;
                    }
                }
                "notify-on-failed" => {
                    if let Some(b) = parse_bool(val) {
                        cfg.notify_on_failed = b;
                    }
                }
                "notify-on-rate-limit" => {
                    if let Some(b) = parse_bool(val) {
                        cfg.notify_on_rate_limit = b;
                    }
                }
                "notify-on-stalled" => {
                    if let Some(b) = parse_bool(val) {
                        cfg.notify_on_stalled = b;
                    }
                }
                "stall-minutes" => {
                    if let Ok(v) = val.parse() {
                        cfg.stall_minutes = v;
                    }
                }
                "checkpoints" => {
                    if let Some(b) = parse_bool(val) {
                        cfg.checkpoints = b;
                    }
                }
                "briefing" => {
                    if let Some(b) = parse_bool(val) {
                        cfg.briefing = b;
                    }
                }
                "start-tasks" => {
                    if let Some(b) = parse_bool(val) {
                        cfg.start_tasks = b;
                    }
                }
                "tasks-at-once" => {
                    if let Ok(v) = val.parse::<u8>() {
                        cfg.tasks_at_once = v.clamp(1, 10);
                    }
                }
                "checkpoint-days" => {
                    if let Ok(v) = val.parse::<u32>() {
                        cfg.checkpoint_days = v.clamp(1, 365);
                    }
                }
                "checkpoint-megabytes" => {
                    if let Ok(v) = val.parse::<u32>() {
                        cfg.checkpoint_megabytes = v.clamp(10, 100_000);
                    }
                }
                // Its quotes belong to the shell.
                "worktree-setup" => cfg.worktree_setup = v_raw.trim().to_string(),
                "continue-after-limit" => {
                    if let Some(b) = parse_bool(val) {
                        cfg.continue_after_limit = b;
                    }
                }
                "restore-sessions" => {
                    if let Some(b) = parse_bool(val) {
                        cfg.restore_sessions = b;
                    }
                }
                "check-for-updates" => {
                    if let Some(b) = parse_bool(val) {
                        cfg.check_for_updates = b;
                    }
                }
                "skipped-update" => cfg.skipped_update = val.to_string(),
                "supervisor-tour-seen" => {
                    if let Some(b) = parse_bool(val) {
                        cfg.supervisor_tour_seen = b;
                    }
                }
                "quota-ring-mode" => match val.to_ascii_lowercase().as_str() {
                    "used" => cfg.quota_ring_mode = QuotaRingMode::Used,
                    "remaining" => cfg.quota_ring_mode = QuotaRingMode::Remaining,
                    _ => {}
                },
                "sidebar-quotas" => {
                    let names: Vec<String> = val
                        .split(',')
                        .map(|n| n.trim().to_ascii_lowercase())
                        .collect();
                    cfg.sidebar_quotas = QUOTA_AGENTS
                        .into_iter()
                        .filter(|a| names.iter().any(|n| n == a.id()))
                        .collect();
                }
                "input-mode" => match val.to_ascii_lowercase().as_str() {
                    "warp" | "bottom" | "dock" => cfg.input_mode = TerminalInputMode::Warp,
                    "classic" | "top" | "direct" => cfg.input_mode = TerminalInputMode::Classic,
                    _ => {}
                },
                "warp-dock-style" | "command-bar-style" => {
                    match val.to_ascii_lowercase().as_str() {
                        "floating" | "float" | "capsule" => {
                            cfg.warp_dock_style = WarpDockStyle::Floating;
                        }
                        "docked" | "flush" | "flat" | "pinned" => {
                            cfg.warp_dock_style = WarpDockStyle::Docked;
                        }
                        _ => {}
                    }
                }
                "working-animation" => {
                    if let Some(b) = parse_bool(val) {
                        cfg.working_animation = b;
                    }
                }
                "working-animation-style" => {
                    let style = WorkingAnimation::ALL
                        .into_iter()
                        .find(|s| val.eq_ignore_ascii_case(s.as_str()));
                    cfg.working_animation_style = style.unwrap_or(cfg.working_animation_style);
                }
                "working-animation-position" => {
                    let pos = WorkingAnimationPosition::ALL
                        .into_iter()
                        .find(|p| val.eq_ignore_ascii_case(p.as_str()));
                    cfg.working_animation_position = pos.unwrap_or(cfg.working_animation_position);
                }
                "working-animation-intensity" => {
                    if let Ok(v) = val.parse::<f32>()
                        && v.is_finite()
                    {
                        cfg.working_animation_intensity = v.clamp(0.3, 1.6);
                    }
                }
                "working-animation-speed" => {
                    if let Ok(v) = val.parse::<f32>()
                        && v.is_finite()
                    {
                        cfg.working_animation_speed = v.clamp(0.4, 2.4);
                    }
                }
                "working-animation-scale" => {
                    if let Ok(v) = val.parse::<f32>()
                        && v.is_finite()
                    {
                        cfg.working_animation_scale = v.clamp(0.5, 1.6);
                    }
                }
                "right-click-action" => match val.to_ascii_lowercase().as_str() {
                    "menu" | "context-menu" => cfg.right_click_action = RightClickAction::Menu,
                    "paste" => cfg.right_click_action = RightClickAction::Paste,
                    "select" | "copy" => cfg.right_click_action = RightClickAction::Select,
                    _ => {}
                },
                "macos-option-as-alt" => match val.to_ascii_lowercase().as_str() {
                    "false" => cfg.macos_option_as_alt = MacosOptionAsAlt::False,
                    "left" => cfg.macos_option_as_alt = MacosOptionAsAlt::Left,
                    "right" => cfg.macos_option_as_alt = MacosOptionAsAlt::Right,
                    "true" => cfg.macos_option_as_alt = MacosOptionAsAlt::True,
                    _ => {}
                },
                "shell-integration" => match val.to_ascii_lowercase().as_str() {
                    "none" | "off" | "disabled" => cfg.shell_integration = false,
                    "detect" | "zsh" | "auto" => cfg.shell_integration = true,
                    _ => {
                        if let Some(b) = parse_bool(val) {
                            cfg.shell_integration = b;
                        }
                    }
                },
                "keybind" => {
                    saw_keybind = true;
                    if !val.is_empty() {
                        custom_keybinds.push(val.to_string());
                    }
                }
                _ => {}
            }
        }

        if saw_keybind {
            // Older versions defaulted equalize_splits to Cmd+Shift+=, which shadows
            // font_size_increase (Cmd++ on layouts where + needs Shift). Migrate that
            // exact saved default to the new one; any other user binding is kept.
            for kb in custom_keybinds.iter_mut() {
                if kb
                    .trim()
                    .eq_ignore_ascii_case("super+shift+equal=equalize_splits")
                {
                    *kb = "super+ctrl+equal=equalize_splits".to_string();
                }
            }
            cfg.keybinds = custom_keybinds;
        }
        cfg.clamp();
        cfg
    }

    pub fn to_ghostty_config(&self) -> String {
        let mut out = String::with_capacity(2800);
        out.push_str(
            "# ============================================================================\n",
        );
        out.push_str(
            "# RULO Configuration — Ghostty-style editable config (~/.config/rulo/config)\n",
        );
        out.push_str(
            "# ============================================================================\n",
        );
        out.push_str("# Reload after editing: Cmd+Shift+, (super+shift+comma)\n\n");

        out.push_str(
            "# --- Font & Colors ----------------------------------------------------------\n",
        );
        out.push_str(&format!(
            "# Interface language: en | es.\nlanguage = {}\n",
            self.language.as_str()
        ));
        out.push_str(&format!("font-family = \"{}\"\n", self.font_family));
        out.push_str(&format!("font-size = {:.1}\n", self.font_size));
        out.push_str(&format!("sidebar-width = {:.0}\n", self.sidebar_width));
        out.push_str(&format!("background = \"{}\"\n", self.background));
        out.push_str(&format!("cursor-color = \"{}\"\n", self.cursor_color));
        out.push_str(&format!("cursor-text = \"{}\"\n", self.cursor_text));
        out.push_str("# Empty accent-color = use the theme's accent.\n");
        out.push_str(&format!("accent-color = \"{}\"\n", self.accent_color));
        out.push_str(
            "# theme: rulo-dark, midnight, arctic, solar-dark, ember, vampire, neon-city,\n",
        );
        out.push_str("#   mocha, graphite, rosewood, daylight, paper\n");
        out.push_str(&format!("theme = {}\n", self.theme));
        out.push_str(&format!(
            "# Native Liquid Glass (macOS 26+). May increase GPU and energy use.\n\
             liquid-glass = {}\nglass-style = {}\nglass-level = {}\nglass-tone = {}\n",
            self.glass.enabled,
            if self.glass.clear { "clear" } else { "regular" },
            self.glass.level,
            self.glass.tone_name()
        ));
        out.push_str(&format!(
            "terminal-bg-tint = {:.2}\n",
            self.terminal_bg_tint
        ));
        out.push_str("# app-icon (Dock icon): classic, ocean, sunset, forest, rose, flat, line, paper, neon\n");
        out.push_str(&format!("app-icon = {}\n\n", self.app_icon));

        out.push_str(
            "# --- Panes & Interaction ----------------------------------------------------\n",
        );
        out.push_str(&format!("pane-padding = {:.0}\n", self.pane_padding));
        out.push_str(&format!(
            "unfocused-split-dim = {:.2}\n",
            self.unfocused_split_dim
        ));
        out.push_str(&format!(
            "focus-follows-mouse = {}\n",
            self.focus_follows_mouse
        ));
        out.push_str(&format!("copy-on-select = {}\n", self.copy_on_select));
        out.push_str(&format!(
            "active-pane-border = {}\n\n",
            self.active_pane_border
        ));

        out.push_str(
            "# --- Notifications & Quota Rings --------------------------------------------\n",
        );
        out.push_str(&format!(
            "notifications-enabled = {}\n",
            self.notifications_enabled
        ));
        out.push_str(&format!("sound-enabled = {}\n", self.sound_enabled));
        out.push_str(&format!("sound-volume = {:.2}\n", self.sound_volume));
        out.push_str(&format!("sound-repeat = {}\n", self.sound_repeat));
        for (agent_id, sound_name) in &self.agent_sounds {
            out.push_str(&format!("agent-sound = {agent_id}={sound_name}\n"));
        }
        out.push_str(&format!(
            "notify-on-complete = {}\n",
            self.notify_on_complete
        ));
        out.push_str(&format!("notify-on-blocked = {}\n", self.notify_on_blocked));
        out.push_str(&format!(
            "notify-focused-approvals = {}\n",
            self.notify_focused_approvals
        ));
        out.push_str(&format!("answer-balloons = {}\n", self.answer_balloons));
        out.push_str(&format!(
            "answer-balloon-seconds = {}\n",
            self.answer_balloon_secs
        ));
        out.push_str(&format!("notify-on-failed = {}\n", self.notify_on_failed));
        out.push_str(&format!(
            "notify-on-rate-limit = {}\n",
            self.notify_on_rate_limit
        ));
        out.push_str(&format!("notify-on-stalled = {}\n", self.notify_on_stalled));
        out.push_str(&format!("stall-minutes = {}\n", self.stall_minutes));
        out.push_str("# Looks for a newer RULO on github.com a few times a day.\n");
        out.push_str(&format!("restore-sessions = {}\n", self.restore_sessions));
        out.push_str(&format!(
            "continue-after-limit = {}\n",
            self.continue_after_limit
        ));
        out.push_str(&format!("checkpoints = {}\n", self.checkpoints));
        out.push_str(&format!("briefing = {}\n", self.briefing));
        out.push_str(
            "# Opens the agents of waiting tasks without asking. It spends their quota.\n",
        );
        out.push_str(&format!("start-tasks = {}\n", self.start_tasks));
        out.push_str(&format!("tasks-at-once = {}\n", self.tasks_at_once));
        out.push_str(&format!("checkpoint-days = {}\n", self.checkpoint_days));
        out.push_str(&format!(
            "checkpoint-megabytes = {}\n",
            self.checkpoint_megabytes
        ));
        out.push_str(&format!("worktree-setup = {}\n", self.worktree_setup));
        out.push_str(&format!("check-for-updates = {}\n", self.check_for_updates));
        if !self.skipped_update.is_empty() {
            out.push_str(&format!("skipped-update = {}\n", self.skipped_update));
        }
        if self.supervisor_tour_seen {
            out.push_str("supervisor-tour-seen = true\n");
        }
        out.push_str(&format!(
            "quota-ring-mode = {}\n",
            match self.quota_ring_mode {
                QuotaRingMode::Remaining => "remaining",
                QuotaRingMode::Used => "used",
            }
        ));
        out.push_str(
            "# Quota rings in the sidebar: claude, codex, agy, opencode, gemini (or none).\n",
        );
        let quotas: Vec<&str> = self.sidebar_quotas.iter().map(|a| a.id()).collect();
        out.push_str(&format!(
            "sidebar-quotas = {}\n",
            if quotas.is_empty() {
                "none".to_string()
            } else {
                quotas.join(", ")
            }
        ));
        out.push_str(&format!(
            "input-mode = {}\n",
            match self.input_mode {
                TerminalInputMode::Classic => "classic",
                TerminalInputMode::Warp => "warp",
            }
        ));
        out.push_str("# Command Bar presentation: docked (flush, default) | floating.\n");
        out.push_str(&format!(
            "warp-dock-style = {}\n",
            self.warp_dock_style.as_str()
        ));
        out.push_str(
            "# Working-agent pane animation: aurora | liquid | pixels | pulse | comet | mercury | silk | neuro | rays | contour | prism | electric | brackets | horizon | dither | orb | mesh | threads | scanner | ripple.\n",
        );
        out.push_str(&format!(
            "working-animation = {}\nworking-animation-style = {}\nworking-animation-position = {}\nworking-animation-intensity = {:.2}\nworking-animation-speed = {:.2}\nworking-animation-scale = {:.2}\n",
            self.working_animation,
            self.working_animation_style.as_str(),
            self.working_animation_position.as_str(),
            self.working_animation_intensity.clamp(0.3, 1.6),
            self.working_animation_speed.clamp(0.4, 2.4),
            self.working_animation_scale.clamp(0.5, 1.6),
        ));
        out.push_str("# Right-click in a pane: menu | paste | select (select word + copy).\n");
        out.push_str(
            "# Apps that capture the mouse still get right-clicks unless Shift is held.\n",
        );
        out.push_str(&format!(
            "right-click-action = {}\n",
            self.right_click_action.as_str()
        ));
        out.push_str(
            "# Which Option key acts as Alt/Meta on macOS: false | left | right | true.\n",
        );
        out.push_str("# Keep false on layouts that type @ [ { # with Option.\n");
        out.push_str(&format!(
            "macos-option-as-alt = {}\n",
            match self.macos_option_as_alt {
                MacosOptionAsAlt::False => "false",
                MacosOptionAsAlt::Left => "left",
                MacosOptionAsAlt::Right => "right",
                MacosOptionAsAlt::True => "true",
            }
        ));
        out.push_str(
            "# Automatic zsh shell integration (OSC 7 CWD + OSC 133 prompt markers): true | false.\n",
        );
        out.push_str(&format!(
            "shell-integration = {}\n\n",
            self.shell_integration
        ));

        out.push_str(
            "# --- Keybindings (Ghostty format: keybind = trigger=action) -----------------\n",
        );
        out.push_str(
            "# Actions: new_tab, close_pane, close_tab, reopen_closed, prev_tab, next_tab, select_tab:1..9,\n",
        );
        out.push_str(
            "#   split_vertical, split_horizontal, focus_left/down/up/right, toggle_zoom,\n",
        );
        out.push_str(
            "#   cycle_pane_prev/next, resize_split_left/right/up/down, equalize_splits,\n",
        );
        out.push_str(
            "#   toggle_sidebar, new_project, prev_project, next_project, focus_search,\n",
        );
        out.push_str("#   next_agent, jump_waiting_agent, select_agent:1..9, copy, paste,\n");
        out.push_str("#   clear_terminal, toggle_fullscreen, open_settings, reload_config,\n");
        out.push_str(
            "#   test_notification, font_size_increase/decrease/reset, text:..., unbind\n",
        );
        for kb in &self.keybinds {
            out.push_str(&format!("keybind = {kb}\n"));
        }
        out
    }

    pub fn clamp(&mut self) {
        // `f32::clamp` passes NaN through unchanged, so restore the default first.
        if !self.font_size.is_finite() {
            self.font_size = AppConfig::default().font_size;
        }
        self.font_size = self.font_size.clamp(10.0, 22.0);
        self.glass.level = self.glass.level.clamp(1, 3);
        self.sidebar_width = self.sidebar_width.clamp(190.0, 440.0);
        self.sound_volume = self.sound_volume.clamp(0.0, 1.0);
        self.sound_repeat = self.sound_repeat.clamp(1, 5);
        self.answer_balloon_secs = self.answer_balloon_secs.clamp(4, 60);
        self.unfocused_split_dim = self.unfocused_split_dim.clamp(0.0, 0.55);
        self.pane_padding = self.pane_padding.clamp(2.0, 24.0);
        if !self.terminal_bg_tint.is_finite() {
            self.terminal_bg_tint = 0.0;
        }
        self.terminal_bg_tint = self.terminal_bg_tint.clamp(0.0, 0.2);
        self.app_icon = canonical_app_icon(&self.app_icon)
            .unwrap_or(DEFAULT_APP_ICON)
            .to_string();
        self.theme = crate::themes::canonical_theme_name(&self.theme)
            .unwrap_or(crate::themes::DEFAULT_THEME)
            .to_string();
    }

    /// What checkpoints may take, or `None` when RULO keeps none by itself.
    pub fn checkpoint_limits(&self) -> Option<crate::checkpoints::Limits> {
        self.checkpoints.then_some(self.limits())
    }

    pub fn limits(&self) -> crate::checkpoints::Limits {
        crate::checkpoints::Limits {
            days: self.checkpoint_days,
            megabytes: self.checkpoint_megabytes,
        }
    }

    /// How long an agent at work may go without visible progress before RULO says so.
    pub fn stall_after(&self) -> Option<std::time::Duration> {
        (self.stall_minutes > 0)
            .then(|| std::time::Duration::from_secs(u64::from(self.stall_minutes) * 60))
    }

    /// Returns whether a notification transition is enabled by the current config.
    pub fn should_notify(&self, transition: rulo_agents::NotificationTransition) -> bool {
        if !self.notifications_enabled {
            return false;
        }
        match transition {
            rulo_agents::NotificationTransition::Complete => self.notify_on_complete,
            rulo_agents::NotificationTransition::Blocked => self.notify_on_blocked,
            rulo_agents::NotificationTransition::Failed => self.notify_on_failed,
            rulo_agents::NotificationTransition::RateLimited => self.notify_on_rate_limit,
            rulo_agents::NotificationTransition::Stalled => self.notify_on_stalled,
            rulo_agents::NotificationTransition::Test => true,
        }
    }

    /// Shows or hides the quota ring of `agent`.
    pub fn toggle_sidebar_quota(&mut self, agent: AgentKind) {
        let was_on = self.sidebar_quotas.contains(&agent);
        let on = |a: &AgentKind| {
            if *a == agent {
                !was_on
            } else {
                self.sidebar_quotas.contains(a)
            }
        };
        self.sidebar_quotas = QUOTA_AGENTS.into_iter().filter(on).collect();
    }

    /// Returns the configured sound preset for an agent id (`"default"` if not overridden).
    pub fn sound_for_agent(&self, agent_id: &str) -> &str {
        self.agent_sounds
            .get(agent_id)
            .map(String::as_str)
            .unwrap_or("default")
    }

    /// Sets or clears (`"default"`) a per-agent sound override.
    pub fn set_sound_for_agent(&mut self, agent_id: &str, sound: &str) {
        if sound.is_empty() || sound.eq_ignore_ascii_case("default") {
            self.agent_sounds.remove(agent_id);
        } else {
            self.agent_sounds
                .insert(agent_id.to_ascii_lowercase(), sound.to_string());
        }
    }

    /// Saved configs list every keybind, so defaults added later never reach them. Gives the
    /// actions in [`NEW_KEYBIND_ACTIONS`] their default keys unless the file already binds the
    /// action or uses those keys (`keys=unbind` keeps one off).
    fn add_new_default_keybinds(&mut self) {
        for line in default_keybinds() {
            let Some((keys, action)) = line.split_once('=') else {
                continue;
            };
            let taken = |saved: &String| {
                saved.split_once('=').is_some_and(|(k, a)| {
                    a.trim().eq_ignore_ascii_case(action)
                        || normalized_trigger(k) == normalized_trigger(keys)
                })
            };
            if NEW_KEYBIND_ACTIONS.contains(&action) && !self.keybinds.iter().any(taken) {
                self.keybinds.push(line);
            }
        }
    }

    /// Returns the first configured trigger string bound to `action`, if any.
    pub fn trigger_for_action(&self, action: &str) -> Option<String> {
        self.keybinds.iter().find_map(|line| {
            let (trig, act) = line.split_once('=')?;
            act.trim()
                .eq_ignore_ascii_case(action.trim())
                .then(|| trig.trim().to_string())
        })
    }

    /// Rebinds `action` to `new_trigger`: the action's first binding (the one
    /// `trigger_for_action` reports) is replaced in place, its other bindings are kept, and any
    /// other action bound to `new_trigger` is evicted. The action text keeps its case
    /// (`text:` payloads are case-sensitive); only the trigger is normalised.
    pub fn rebind_action(&mut self, action: &str, new_trigger: &str) {
        let new_trig_norm = new_trigger.trim().to_ascii_lowercase();
        let action = action.trim();
        let mut replaced = false;
        let mut next = Vec::with_capacity(self.keybinds.len() + 1);
        for line in &self.keybinds {
            if let Some((trig, act)) = line.split_once('=') {
                let t = trig.trim().to_ascii_lowercase();
                let same_action = act.trim().eq_ignore_ascii_case(action);
                if same_action && !replaced {
                    next.push(format!("{new_trig_norm}={action}"));
                    replaced = true;
                    continue;
                }
                if t == new_trig_norm {
                    // Evict the conflicting binding on the exact same trigger (also drops a
                    // duplicate of this action that already used it).
                    continue;
                }
            }
            next.push(line.clone());
        }
        if !replaced {
            next.push(format!("{new_trig_norm}={action}"));
        }
        self.keybinds = next;
    }

    pub fn cycle_font_family(&mut self) {
        const FAMILIES: &[&str] = &["Cascadia Code", "SFMono-Regular", "Menlo"];
        let idx = FAMILIES
            .iter()
            .position(|f| *f == self.font_family)
            .unwrap_or(0);
        self.font_family = FAMILIES[(idx + 1) % FAMILIES.len()].to_string();
    }
}

pub fn parse_hex_color(raw: &str) -> Option<u32> {
    let hex = raw.trim().strip_prefix('#')?;
    if hex.len() != 6 {
        return None;
    }
    u32::from_str_radix(hex, 16).ok()
}

fn strip_quotes(s: &str) -> &str {
    if (s.starts_with('"') && s.ends_with('"') && s.len() >= 2)
        || (s.starts_with('\'') && s.ends_with('\'') && s.len() >= 2)
    {
        &s[1..s.len() - 1]
    } else {
        s
    }
}

fn parse_bool(s: &str) -> Option<bool> {
    match s.to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => Some(true),
        "false" | "0" | "no" | "off" => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg_with(binds: &[&str]) -> AppConfig {
        AppConfig {
            keybinds: binds.iter().map(|s| s.to_string()).collect(),
            ..AppConfig::default()
        }
    }

    #[test]
    fn trigger_for_action_returns_the_first_binding() {
        let cfg = cfg_with(&["super+t=new_tab", "ctrl+t=new_tab", "super+w=close_pane"]);
        assert_eq!(
            cfg.trigger_for_action("new_tab").as_deref(),
            Some("super+t")
        );
        assert_eq!(
            cfg.trigger_for_action("close_pane").as_deref(),
            Some("super+w")
        );
        assert_eq!(cfg.trigger_for_action("missing"), None);
    }

    #[test]
    fn rebind_action_keeps_other_bindings_of_the_same_action() {
        let mut cfg = cfg_with(&["super+t=new_tab", "ctrl+t=new_tab", "super+w=close_pane"]);
        cfg.rebind_action("new_tab", "super+n");
        assert_eq!(
            cfg.keybinds,
            vec!["super+n=new_tab", "ctrl+t=new_tab", "super+w=close_pane"]
        );
    }

    #[test]
    fn rebind_action_evicts_other_action_on_same_trigger() {
        let mut cfg = cfg_with(&["super+t=new_tab", "super+w=close_pane"]);
        cfg.rebind_action("new_tab", "super+w");
        assert_eq!(cfg.keybinds, vec!["super+w=new_tab"]);
    }

    #[test]
    fn rebind_action_preserves_text_payload_case() {
        let mut cfg = cfg_with(&["super+h=text:Hello World"]);
        cfg.rebind_action("text:Hello World", "SUPER+J");
        assert_eq!(cfg.keybinds, vec!["super+j=text:Hello World"]);
    }

    #[test]
    fn non_finite_font_size_is_rejected() {
        let cfg = AppConfig::parse_ghostty_config("font-size = nan\n");
        assert_eq!(cfg.font_size, AppConfig::default().font_size);
        let cfg = AppConfig::parse_ghostty_config("font-size = inf\n");
        assert_eq!(cfg.font_size, AppConfig::default().font_size);
        let mut cfg = AppConfig {
            font_size: f32::NAN,
            ..AppConfig::default()
        };
        cfg.clamp();
        assert_eq!(cfg.font_size, AppConfig::default().font_size);
        let mut cfg = AppConfig {
            font_size: 99.0,
            ..AppConfig::default()
        };
        cfg.clamp();
        assert_eq!(cfg.font_size, 22.0);
    }

    #[test]
    fn round_trips_ghostty_style_config_and_keybinds() {
        let sample = r##"
# Custom RULO config
font-family = "Menlo"
font-size = 15
background = "#121217"
copy-on-select = "clipboard"
quota-ring-mode = used
input-mode = warp
sound-repeat = 3
agent-sound = agy=Glass
agent-sound = claude=Hero
keybind = super+d=split_vertical
keybind = super+l=clear_terminal
keybind = super+alt+digit_2=select_agent:2
"##;
        let mut cfg = AppConfig::parse_ghostty_config(sample);
        assert_eq!(cfg.font_family, "Menlo");
        assert_eq!(cfg.font_size, 15.0);
        assert_eq!(cfg.background, "#121217");
        assert!(cfg.copy_on_select);
        assert_eq!(cfg.quota_ring_mode, QuotaRingMode::Used);
        assert_eq!(cfg.input_mode, TerminalInputMode::Warp);
        assert_eq!(cfg.sound_repeat, 3);
        assert_eq!(cfg.sound_for_agent("agy"), "Glass");
        assert_eq!(cfg.sound_for_agent("claude"), "Hero");
        assert_eq!(cfg.sound_for_agent("codex"), "default");
        assert_eq!(cfg.keybinds.len(), 3);

        cfg.rebind_action("split_vertical", "super+shift+v");
        assert_eq!(
            cfg.trigger_for_action("split_vertical").as_deref(),
            Some("super+shift+v")
        );

        let serialized = cfg.to_ghostty_config();
        let reparsed = AppConfig::parse_ghostty_config(&serialized);
        assert_eq!(reparsed.font_family, "Menlo");
        assert_eq!(reparsed.input_mode, TerminalInputMode::Warp);
        assert_eq!(reparsed.sound_repeat, 3);
        assert_eq!(reparsed.sound_for_agent("agy"), "Glass");
        assert_eq!(reparsed.keybinds, cfg.keybinds);
    }

    #[test]
    fn sidebar_quotas_leave_opencode_out_until_it_is_turned_on() {
        use AgentKind::*;
        let mut cfg = AppConfig::parse_ghostty_config("font-size = 15\n");
        assert_eq!(cfg.sidebar_quotas, [Claude, Codex, Agy]);

        cfg.toggle_sidebar_quota(OpenCode);
        cfg.toggle_sidebar_quota(Claude);
        assert_eq!(cfg.sidebar_quotas, [Codex, Agy, OpenCode]);
        let reparsed = AppConfig::parse_ghostty_config(&cfg.to_ghostty_config());
        assert_eq!(reparsed.sidebar_quotas, cfg.sidebar_quotas);

        // Always in the same order, whatever the file says; unknown names are ignored.
        let cfg = AppConfig::parse_ghostty_config("sidebar-quotas = gemini, nope, Claude\n");
        assert_eq!(cfg.sidebar_quotas, [Claude, Gemini]);
    }

    #[test]
    fn every_sidebar_quota_can_be_turned_off() {
        let mut cfg = AppConfig::default();
        for agent in cfg.sidebar_quotas.clone() {
            cfg.toggle_sidebar_quota(agent);
        }
        let reparsed = AppConfig::parse_ghostty_config(&cfg.to_ghostty_config());
        assert!(reparsed.sidebar_quotas.is_empty());
    }

    #[test]
    fn focused_approval_preference_persists() {
        assert!(AppConfig::default().notify_focused_approvals);
        let cfg = AppConfig::parse_ghostty_config("notify-focused-approvals = false");
        assert!(
            !AppConfig::parse_ghostty_config(&cfg.to_ghostty_config()).notify_focused_approvals
        );
    }

    #[test]
    fn restoring_sessions_is_on_until_turned_off_and_persists() {
        assert!(AppConfig::default().restore_sessions);
        let off = AppConfig::parse_ghostty_config("restore-sessions = false\n");
        assert!(!off.restore_sessions);
        let saved = AppConfig::parse_ghostty_config(&off.to_ghostty_config());
        assert!(!saved.restore_sessions);
    }

    #[test]
    fn continuing_after_a_limit_is_off_until_turned_on_and_persists() {
        assert!(!AppConfig::default().continue_after_limit);
        let on = AppConfig::parse_ghostty_config("continue-after-limit = true\n");
        assert!(on.continue_after_limit);
        let saved = AppConfig::parse_ghostty_config(&on.to_ghostty_config());
        assert!(saved.continue_after_limit);
    }

    #[test]
    fn tasks_never_start_by_themselves_until_that_is_turned_on() {
        let parse = AppConfig::parse_ghostty_config;
        let default = AppConfig::default();
        assert!(!default.start_tasks && default.tasks_at_once == 2 && default.briefing);
        let cfg = parse("start-tasks = true\ntasks-at-once = 0\nbriefing = false\n");
        let saved = parse(&cfg.to_ghostty_config());
        assert!(saved.start_tasks && saved.tasks_at_once == 1 && !saved.briefing);
    }

    #[test]
    fn the_limits_of_checkpoints_persist_and_stay_reasonable() {
        let parse = AppConfig::parse_ghostty_config;
        let limits = |cfg: &AppConfig| cfg.checkpoint_limits().map(|l| (l.days, l.megabytes));
        assert_eq!(limits(&AppConfig::default()), Some((7, 500)));
        let cfg = parse("checkpoint-days = 30\ncheckpoint-megabytes = 0\n");
        let saved = parse(&cfg.to_ghostty_config());
        assert_eq!(
            limits(&saved),
            Some((30, 10)),
            "never less than what is useful"
        );
        let off = parse("checkpoints = false\n");
        assert_eq!(limits(&parse(&off.to_ghostty_config())), None);
    }

    #[test]
    fn the_silence_before_a_notice_can_be_changed_or_turned_off() {
        let parse = AppConfig::parse_ghostty_config;
        let minutes = |cfg: &AppConfig| cfg.stall_after().map(|d| d.as_secs() / 60);
        assert_eq!(minutes(&AppConfig::default()), Some(8));
        let cfg = parse("stall-minutes = 20\nnotify-on-stalled = false\n");
        let saved = parse(&cfg.to_ghostty_config());
        assert_eq!(minutes(&saved), Some(20));
        assert!(!saved.should_notify(rulo_agents::NotificationTransition::Stalled));
        assert_eq!(minutes(&parse("stall-minutes = 0\n")), None);
    }

    #[test]
    fn the_worktree_setup_keeps_its_quotes_and_signs() {
        assert!(AppConfig::default().worktree_setup.is_empty());
        for raw in [
            r#"cp "$RULO_WORKTREE_SOURCE/.env" . && PORT=$((3000 + 1)) ./up.sh # go"#,
            r#""/my scripts/up.sh" "$RULO_WORKTREE_PATH""#,
        ] {
            let cfg = AppConfig::parse_ghostty_config(&format!("worktree-setup = {raw}\n"));
            assert_eq!(cfg.worktree_setup, raw);
            let saved = AppConfig::parse_ghostty_config(&cfg.to_ghostty_config());
            assert_eq!(saved.worktree_setup, raw);
        }
    }

    #[test]
    fn update_preferences_persist() {
        let saved = |text: &str| {
            let cfg = AppConfig::parse_ghostty_config(text);
            let cfg = AppConfig::parse_ghostty_config(&cfg.to_ghostty_config());
            (cfg.check_for_updates, cfg.skipped_update)
        };
        assert_eq!(saved(""), (true, String::new()));
        assert_eq!(
            saved("check-for-updates = false\nskipped-update = 1.2.3"),
            (false, "1.2.3".to_string())
        );
    }

    #[test]
    fn balloon_preferences_persist_within_their_range() {
        let saved = |text: &str| {
            let cfg = AppConfig::parse_ghostty_config(text);
            let cfg = AppConfig::parse_ghostty_config(&cfg.to_ghostty_config());
            (cfg.answer_balloons, cfg.answer_balloon_secs)
        };
        assert_eq!(saved(""), (true, 12));
        let off = "answer-balloons = false\nanswer-balloon-seconds = 30";
        assert_eq!(saved(off), (false, 30));
        assert_eq!(saved("answer-balloon-seconds = 1"), (true, 4));
        assert_eq!(saved("answer-balloon-seconds = 200"), (true, 60));
        assert_eq!(saved("answer-balloon-seconds = soon"), (true, 12));
    }

    #[test]
    fn liquid_glass_is_opt_in_and_round_trips_independent_options() {
        let parse = AppConfig::parse_ghostty_config;
        let defaults = parse("");
        assert!(!defaults.glass.enabled);
        for tone in ["theme", "dark", "light"] {
            let cfg = parse(&format!(
                "liquid-glass = true\nglass-style = clear\nglass-level = 3\nglass-tone = {tone}\n"
            ));
            assert!(cfg.glass.enabled && cfg.glass.clear);
            assert_eq!(cfg.glass.level, 3);
            assert_eq!(cfg.glass.tone_name(), tone);
            assert_eq!(parse(&cfg.to_ghostty_config()).glass, cfg.glass);
        }
        assert_eq!(parse("glass-level = 0").glass.level, 1);
        assert_eq!(parse("glass-level = 99").glass.level, 3);
        assert_eq!(parse("glass-tone = unknown").glass, defaults.glass);
    }

    #[test]
    fn theme_defaults_and_round_trips_for_every_builtin_name() {
        assert_eq!(AppConfig::default().theme, "rulo-dark");
        for info in crate::themes::theme_infos() {
            let mut cfg = AppConfig::default();
            cfg.theme = info.name.to_string();
            cfg.terminal_bg_tint = 0.1;
            cfg.accent_color = String::new();
            let back = AppConfig::parse_ghostty_config(&cfg.to_ghostty_config());
            assert_eq!(back.theme, info.name);
            assert_eq!(back.accent_color, "");
            assert!((back.terminal_bg_tint - 0.1).abs() < 1e-6);
        }
    }

    #[test]
    fn unknown_theme_name_falls_back_to_default_without_crashing() {
        let cfg = AppConfig::parse_ghostty_config("theme = definitely-not-a-theme\n");
        assert_eq!(cfg.theme, "rulo-dark");
        let cfg = AppConfig::parse_ghostty_config("theme = Neon_City\n");
        assert_eq!(cfg.theme, "neon-city");
    }

    #[test]
    fn should_notify_honors_master_switch_and_per_transition_flags() {
        use rulo_agents::NotificationTransition::*;
        let mut cfg = AppConfig::default();
        assert!(cfg.should_notify(Complete));
        assert!(cfg.should_notify(Blocked));
        assert!(cfg.should_notify(Failed));
        assert!(cfg.should_notify(RateLimited));
        assert!(cfg.should_notify(Test));

        cfg.notify_on_complete = false;
        cfg.notify_on_rate_limit = false;
        assert!(!cfg.should_notify(Complete));
        assert!(cfg.should_notify(Blocked));
        assert!(cfg.should_notify(Failed));
        assert!(!cfg.should_notify(RateLimited));

        cfg.notifications_enabled = false;
        assert!(!cfg.should_notify(Blocked));
        assert!(!cfg.should_notify(Failed));
        assert!(!cfg.should_notify(Test));
    }

    #[test]
    fn existing_color_keys_still_parse_after_theme_support() {
        let cfg = AppConfig::parse_ghostty_config(
            "background = \"#102030\"\naccent-color = \"#112233\"\nterminal-bg-tint = 9\n",
        );
        assert_eq!(cfg.background, "#102030");
        assert_eq!(cfg.accent_color, "#112233");
        assert_eq!(cfg.terminal_bg_tint, 0.2);
    }

    #[test]
    fn app_icon_defaults_round_trips_and_falls_back_to_classic() {
        assert_eq!(AppConfig::default().app_icon, "classic");
        for name in APP_ICON_NAMES {
            let mut cfg = AppConfig::default();
            cfg.app_icon = name.to_string();
            let back = AppConfig::parse_ghostty_config(&cfg.to_ghostty_config());
            assert_eq!(back.app_icon, name);
        }
        let cfg = AppConfig::parse_ghostty_config("app-icon = nope\n");
        assert_eq!(cfg.app_icon, "classic");
    }

    #[test]
    fn right_click_action_defaults_to_menu_and_round_trips() {
        assert_eq!(
            AppConfig::default().right_click_action,
            RightClickAction::Menu
        );
        for a in [
            RightClickAction::Menu,
            RightClickAction::Paste,
            RightClickAction::Select,
        ] {
            let mut cfg = AppConfig::default();
            cfg.right_click_action = a;
            let back = AppConfig::parse_ghostty_config(&cfg.to_ghostty_config());
            assert_eq!(back.right_click_action, a);
        }
        let cfg = AppConfig::parse_ghostty_config("right-click-action = bogus\n");
        assert_eq!(cfg.right_click_action, RightClickAction::Menu);
    }

    #[test]
    fn input_mode_and_option_as_alt_still_parse_next_to_right_click_action() {
        let cfg = AppConfig::parse_ghostty_config(
            "input-mode = warp\nwarp-dock-style = floating\nmacos-option-as-alt = left\nright-click-action = paste\n",
        );
        assert_eq!(cfg.input_mode, TerminalInputMode::Warp);
        assert_eq!(cfg.warp_dock_style, WarpDockStyle::Floating);
        assert_eq!(AppConfig::default().warp_dock_style, WarpDockStyle::Docked);
        assert_eq!(cfg.macos_option_as_alt, MacosOptionAsAlt::Left);
        assert_eq!(cfg.right_click_action, RightClickAction::Paste);
    }

    fn scratch_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "rulo-config-test-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn parses_and_round_trips_macos_option_as_alt() {
        assert_eq!(
            AppConfig::default().macos_option_as_alt,
            MacosOptionAsAlt::False
        );
        for (raw, expected) in [
            ("false", MacosOptionAsAlt::False),
            ("left", MacosOptionAsAlt::Left),
            ("right", MacosOptionAsAlt::Right),
            ("true", MacosOptionAsAlt::True),
        ] {
            let cfg = AppConfig::parse_ghostty_config(&format!("macos-option-as-alt = {raw}\n"));
            assert_eq!(cfg.macos_option_as_alt, expected, "{raw}");
            let reparsed = AppConfig::parse_ghostty_config(&cfg.to_ghostty_config());
            assert_eq!(reparsed.macos_option_as_alt, expected, "{raw} round trip");
        }
        let invalid = AppConfig::parse_ghostty_config("macos-option-as-alt = sideways\n");
        assert_eq!(invalid.macos_option_as_alt, MacosOptionAsAlt::False);
    }

    // Pins the macOS (Cmd-based) default keybinds; other platforms use ctrl+shift defaults.
    #[cfg(target_os = "macos")]
    #[test]
    fn equalize_splits_default_does_not_shadow_font_size_increase() {
        let defaults = default_keybinds();
        assert!(defaults.contains(&"super+ctrl+equal=equalize_splits".to_string()));
        assert!(!defaults.contains(&"super+shift+equal=equalize_splits".to_string()));
        // Configs saved by older versions carry the old default; migrate it.
        let cfg = AppConfig::parse_ghostty_config(
            "keybind = super+shift+equal=equalize_splits\nkeybind = super+d=split_vertical\n",
        );
        assert_eq!(
            cfg.keybinds,
            vec![
                "super+ctrl+equal=equalize_splits".to_string(),
                "super+d=split_vertical".to_string()
            ]
        );
        // A user binding of super+shift+equal to another action is left alone.
        let custom = AppConfig::parse_ghostty_config("keybind = super+shift+equal=new_tab\n");
        assert_eq!(
            custom.keybinds,
            vec!["super+shift+equal=new_tab".to_string()]
        );
    }

    #[test]
    fn unreadable_config_is_not_overwritten_with_defaults() {
        let dir = scratch_dir("unreadable");
        let path = dir.join("config");
        // Invalid UTF-8 makes read_to_string fail with InvalidData, not NotFound.
        let original: &[u8] = b"font-size = 15\n\xff\xfe broken\n";
        std::fs::write(&path, original).unwrap();

        let cfg = AppConfig::load_from(&path);

        assert_eq!(std::fs::read(&path).unwrap(), original);
        assert_eq!(cfg.font_size, AppConfig::default().font_size);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn saved_configs_get_shortcuts_added_after_they_were_written() {
        let load = |raw: &str| {
            let path = scratch_dir("new-shortcuts").join("config");
            std::fs::write(&path, raw).unwrap();
            let cfg = AppConfig::load_from(&path);
            let _ = std::fs::remove_dir_all(path.parent().unwrap());
            cfg
        };
        let shortcut = |action: &str| {
            AppConfig::default()
                .trigger_for_action(action)
                .unwrap_or_else(|| panic!("{action} has no default"))
        };
        let actions = NEW_KEYBIND_ACTIONS;

        let old = load("keybind = super+d=split_vertical\n");
        assert_eq!(old.keybinds[0], "super+d=split_vertical");
        for action in actions {
            assert_eq!(old.trigger_for_action(action), Some(shortcut(action)));
        }
        assert_eq!(old.trigger_for_action("new_tab"), None, "only new actions");

        // The user's own choice for the action or for its keys wins, however it is spelled.
        let moved = load("keybind = super+j=toggle_activity\n");
        assert_eq!(
            moved.trigger_for_action("toggle_activity").as_deref(),
            Some("super+j")
        );
        let keys = shortcut("toggle_focus");
        let mut parts: Vec<&str> = keys.split('+').collect();
        parts.reverse();
        let respelled = parts.join("+").replace("super", "Cmd");
        for action in ["new_tab", "unbind"] {
            let taken = load(&format!("keybind = {respelled}={action}\n"));
            assert_eq!(taken.trigger_for_action("toggle_focus"), None, "{action}");
        }
    }

    #[test]
    fn the_working_animation_is_kept_while_it_is_off() {
        let usual = AppConfig::parse_ghostty_config("font-size = 14\n");
        assert!(usual.working_animation);
        assert_eq!(usual.working_animation_style, WorkingAnimation::Aurora);
        for style in WorkingAnimation::ALL {
            let raw = format!(
                "working-animation = off\nworking-animation-style = {}\n",
                style.label()
            );
            let read = AppConfig::parse_ghostty_config(&raw);
            let again = AppConfig::parse_ghostty_config(&read.to_ghostty_config());
            for cfg in [read, again] {
                assert!(!cfg.working_animation);
                assert_eq!(cfg.working_animation_style, style);
            }
        }
        let unknown = AppConfig::parse_ghostty_config("working-animation-style = disco\n");
        assert_eq!(unknown.working_animation_style, WorkingAnimation::Aurora);

        let tuned = AppConfig::parse_ghostty_config(
            "working-animation-style = horizon\n\
             working-animation-position = top\n\
             working-animation-intensity = 1.45\n\
             working-animation-speed = 1.8\n\
             working-animation-scale = 1.3\n",
        );
        let round = AppConfig::parse_ghostty_config(&tuned.to_ghostty_config());
        assert_eq!(round.working_animation_style, WorkingAnimation::Horizon);
        assert_eq!(
            round.working_animation_position,
            WorkingAnimationPosition::Top
        );
        assert!((round.working_animation_intensity - 1.45).abs() < 0.01);
        assert!((round.working_animation_speed - 1.8).abs() < 0.01);
        assert!((round.working_animation_scale - 1.3).abs() < 0.01);
    }

    #[test]
    fn language_defaults_to_en_and_round_trips() {
        let def = AppConfig::parse_ghostty_config("font-size = 13\n");
        assert_eq!(def.language, crate::i18n::Language::En);
        let es = AppConfig::parse_ghostty_config("language = es\n");
        assert_eq!(es.language, crate::i18n::Language::Es);
        let round = AppConfig::parse_ghostty_config(&es.to_ghostty_config());
        assert_eq!(round.language, crate::i18n::Language::Es);
    }

    #[test]
    fn missing_config_is_created_on_first_run() {
        let dir = scratch_dir("missing");
        let path = dir.join("config");

        let cfg = AppConfig::load_from(&path);

        assert!(path.exists());
        assert!(!cfg.keybinds.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn shell_integration_defaults_true_and_parses_ghostty_values() {
        assert!(AppConfig::default().shell_integration);
        assert!(!AppConfig::parse_ghostty_config("shell-integration = none\n").shell_integration);
        assert!(!AppConfig::parse_ghostty_config("shell-integration = false\n").shell_integration);
        assert!(AppConfig::parse_ghostty_config("shell-integration = detect\n").shell_integration);
        assert!(AppConfig::parse_ghostty_config("shell-integration = zsh\n").shell_integration);

        let cfg = AppConfig {
            shell_integration: false,
            ..AppConfig::default()
        };
        let round = AppConfig::parse_ghostty_config(&cfg.to_ghostty_config());
        assert!(!round.shell_integration);
    }

    #[test]
    fn supervisor_tour_seen_defaults_false_and_round_trips() {
        let def = AppConfig::default();
        assert!(!def.supervisor_tour_seen);
        assert!(!def.to_ghostty_config().contains("supervisor-tour-seen"));

        let seen = AppConfig {
            supervisor_tour_seen: true,
            ..AppConfig::default()
        };
        let saved = seen.to_ghostty_config();
        assert!(saved.contains("supervisor-tour-seen = true"));
        assert!(AppConfig::parse_ghostty_config(&saved).supervisor_tour_seen);
        assert!(
            !AppConfig::parse_ghostty_config("supervisor-tour-seen = false\n").supervisor_tour_seen
        );
    }
}
