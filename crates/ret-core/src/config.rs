use serde::{Deserialize, Serialize};
use std::path::PathBuf;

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

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    // Appearance & Terminal
    pub font_family: String,
    pub font_size: f32,
    pub sidebar_width: f32,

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
    pub notify_on_complete: bool,
    pub notify_on_blocked: bool,
    pub notify_on_failed: bool,
    pub notify_on_rate_limit: bool,

    // Agent Quota Rings
    pub quota_ring_mode: QuotaRingMode,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            font_family: "Cascadia Code".to_string(),
            font_size: 13.5,
            sidebar_width: 260.0,
            unfocused_split_dim: 0.24,
            focus_follows_mouse: true,
            copy_on_select: true,
            pane_padding: 12.0,
            active_pane_border: true,
            notifications_enabled: true,
            sound_enabled: true,
            sound_volume: 0.55,
            notify_on_complete: true,
            notify_on_blocked: true,
            notify_on_failed: true,
            notify_on_rate_limit: true,
            quota_ring_mode: QuotaRingMode::Remaining,
        }
    }
}

impl AppConfig {
    pub fn config_path() -> Option<PathBuf> {
        let home = std::env::var("HOME").ok()?;
        Some(PathBuf::from(home).join(".config").join("ret").join("config.json"))
    }

    pub fn load() -> Self {
        let Some(path) = Self::config_path() else {
            return Self::default();
        };
        let Ok(raw) = std::fs::read_to_string(&path) else {
            return Self::default();
        };
        match serde_json::from_str::<Self>(&raw) {
            Ok(mut cfg) => {
                cfg.clamp();
                cfg
            }
            Err(err) => {
                tracing::warn!("invalid config at {:?}: {}", path, err);
                Self::default()
            }
        }
    }

    pub fn save(&self) {
        let Some(path) = Self::config_path() else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string_pretty(self) {
            if let Err(err) = std::fs::write(&path, json) {
                tracing::warn!("failed to save config to {:?}: {}", path, err);
            }
        }
    }

    pub fn clamp(&mut self) {
        self.font_size = self.font_size.clamp(10.0, 22.0);
        self.sidebar_width = self.sidebar_width.clamp(210.0, 360.0);
        self.sound_volume = self.sound_volume.clamp(0.0, 1.0);
        self.unfocused_split_dim = self.unfocused_split_dim.clamp(0.0, 0.55);
        self.pane_padding = self.pane_padding.clamp(6.0, 24.0);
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
