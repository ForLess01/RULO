use crate::*;

impl RuloApp {
    /// Whether a held Alt/Option is sent to the PTY as Meta (ESC prefix). Off macOS
    /// Alt is always Meta; on macOS it follows `macos-option-as-alt`.
    pub(crate) fn alt_as_meta(&self) -> bool {
        if cfg!(target_os = "macos") {
            let (left, right) = self.alt_sides;
            option_acts_as_alt(self.config.macos_option_as_alt, left, right)
        } else {
            true
        }
    }

    /// Applies `macos-option-as-alt` to the window so AppKit stops composing
    /// characters for the Option key(s) that act as Alt.
    pub(crate) fn apply_option_as_alt(&self) {
        #[cfg(target_os = "macos")]
        if let Some(window) = self.window.as_ref() {
            use winit::platform::macos::WindowExtMacOS;
            window.set_option_as_alt(winit_option_as_alt(self.config.macos_option_as_alt));
        }
    }

    /// Applies `app-icon` to the Dock and the app bundle's Finder icon, only when it changed
    /// since the last application so unrelated settings clicks do not re-rasterize it.
    pub(crate) fn apply_app_icon(&mut self) {
        if self.applied_app_icon.as_deref() == Some(self.config.app_icon.as_str()) {
            return;
        }
        // At startup this also repairs the bundle icon (e.g. after a reinstall), cheaply: the
        // bundle is only rewritten when it does not already show the requested variant.
        crate::app_icon::apply_app_icon(&self.config.app_icon);
        self.applied_app_icon = Some(self.config.app_icon.clone());
    }

    pub(crate) fn apply_window_appearance(&self) {
        if let Some(ref window) = self.window {
            crate::platform::set_window_appearance(window, self.theme.is_light());
        }
    }

    pub(crate) fn sync_notifier_language(&self) {
        self.notifier.set_action_labels(
            rulo_core::tr("Reply", "Responder"),
            rulo_core::tr("Send", "Enviar"),
            rulo_core::tr("Focus", "Enfocar"),
        );
    }

    pub(crate) fn apply_config_and_save(&mut self) {
        rulo_core::i18n::set_lang(self.config.language);
        self.sync_notifier_language();
        self.apply_option_as_alt();
        self.config.clamp();
        self.chrome.sidebar_width = self.config.sidebar_width;
        self.keybinds = KeybindTable::from_config(&self.config.keybinds);
        self.theme = theme_from_config(&self.config);
        self.apply_window_appearance();
        self.apply_app_icon();
        if let Some(ref mut r) = self.renderer {
            r.set_font(&self.config.font_family, self.config.font_size);
        }
        self.config_dirty = true;
        self.flush_config_if_due();
        self.rebuild_menu_if_needed();
        self.request_redraw();
    }

    /// Saves the config when dirty and the debounce window has elapsed; otherwise `about_to_wait`
    /// schedules the save so rapid +/- clicks do not hit the disk every time.
    pub(crate) fn flush_config_if_due(&mut self) {
        let since = self.last_config_save.map(|t| t.elapsed());
        if config_save_step(self.config_dirty, since) == ConfigSaveStep::SaveNow {
            self.config.save();
            self.config_dirty = false;
            self.last_config_save = Some(Instant::now());
        }
    }

    /// (Re)builds the native menu so its labels and key equivalents follow the active config.
    pub(crate) fn rebuild_menu_if_needed(&mut self) {
        if self.window.is_none()
            || (self.menu_keybinds == self.config.keybinds
                && self.menu_language == self.config.language)
        {
            return;
        }
        rulo_core::i18n::set_lang(self.config.language);
        self.menu_keybinds = self.config.keybinds.clone();
        self.menu_language = self.config.language;
        let menu_proxy = self.proxy.clone();
        self._menu_bar = NativeMenuBar::install(
            Arc::new(move |act| {
                let _ = menu_proxy.send_event(AppEvent::Menu(act));
            }),
            &self.keybinds,
        );
    }

    pub(crate) fn reload_config(&mut self) {
        self.config = AppConfig::load();
        rulo_core::i18n::set_lang(self.config.language);
        self.sync_notifier_language();
        if !self.config.check_for_updates {
            self.chrome.update = None;
        }
        self.chrome.sidebar_width = self.config.sidebar_width;
        self.keybinds = KeybindTable::from_config(&self.config.keybinds);
        self.theme = theme_from_config(&self.config);
        self.apply_window_appearance();
        if let Some(ref mut r) = self.renderer {
            r.set_font(&self.config.font_family, self.config.font_size);
        }
        self.apply_option_as_alt();
        self.apply_app_icon();
        self.rebuild_menu_if_needed();
        self.rebuild_panel();
        self.show_toast(rulo_core::tr("Config reloaded", "Configuración recargada"));
        self.request_redraw();
    }
}

#[cfg(target_os = "macos")]
pub(crate) fn winit_option_as_alt(
    setting: rulo_core::MacosOptionAsAlt,
) -> winit::platform::macos::OptionAsAlt {
    use rulo_core::MacosOptionAsAlt;
    use winit::platform::macos::OptionAsAlt;
    match setting {
        MacosOptionAsAlt::False => OptionAsAlt::None,
        MacosOptionAsAlt::Left => OptionAsAlt::OnlyLeft,
        MacosOptionAsAlt::Right => OptionAsAlt::OnlyRight,
        MacosOptionAsAlt::True => OptionAsAlt::Both,
    }
}

pub(crate) fn theme_from_config(cfg: &AppConfig) -> Theme {
    let defaults = AppConfig::default();
    let is_default_theme = cfg.theme == rulo_core::themes::DEFAULT_THEME;
    let mut theme = rulo_core::themes::theme_by_name(&cfg.theme);
    // The default theme keeps its historical behaviour (config colours always win). On other
    // themes a colour only overrides when the user changed it from the stock default, so picking
    // a theme is not undone by the untouched default `background`/`cursor`/`accent` values.
    let wants = |value: &str, stock: &str| is_default_theme || !value.eq_ignore_ascii_case(stock);
    if wants(&cfg.background, &defaults.background) {
        if let Some(bg) = parse_hex_color(&cfg.background) {
            theme.terminal_bg = Rgba::from_hex(bg);
        }
    }
    if wants(&cfg.cursor_color, &defaults.cursor_color) {
        if let Some(cc) = parse_hex_color(&cfg.cursor_color) {
            theme.cursor_bg = Rgba::from_hex(cc);
        }
    }
    if wants(&cfg.cursor_text, &defaults.cursor_text) {
        if let Some(ct) = parse_hex_color(&cfg.cursor_text) {
            theme.cursor_fg = Rgba::from_hex(ct);
        }
    }
    if wants(&cfg.accent_color, &defaults.accent_color) {
        if let Some(ac) = parse_hex_color(&cfg.accent_color) {
            theme.accent_orange = Rgba::from_hex(ac);
        }
    }
    let accent = theme.accent_orange;
    rulo_core::themes::tint_terminal_background(&mut theme, accent, cfg.terminal_bg_tint);
    theme
}

pub(crate) const CONFIG_SAVE_DEBOUNCE: Duration = Duration::from_millis(500);

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ConfigSaveStep {
    Idle,
    SaveNow,
    Wait,
}

/// Debounce decision for persisting the config: save at most once per `CONFIG_SAVE_DEBOUNCE`.
pub(crate) fn config_save_step(dirty: bool, since_last_save: Option<Duration>) -> ConfigSaveStep {
    if !dirty {
        return ConfigSaveStep::Idle;
    }
    match since_last_save {
        Some(d) if d < CONFIG_SAVE_DEBOUNCE => ConfigSaveStep::Wait,
        _ => ConfigSaveStep::SaveNow,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_builds_the_unchanged_default_theme() {
        let t = theme_from_config(&AppConfig::default());
        let d = Theme::default();
        assert_eq!(t.window_bg, d.window_bg);
        assert_eq!(t.terminal_bg, d.terminal_bg);
        assert_eq!(t.cursor_bg, d.cursor_bg);
        // historical behaviour: the stock accent-color overrides the theme accent
        assert_eq!(t.accent_orange, Rgba::from_hex(0xE07A3D));
    }

    #[test]
    fn selecting_a_theme_is_not_undone_by_stock_colour_defaults() {
        let mut cfg = AppConfig::default();
        cfg.theme = "arctic".into();
        let t = theme_from_config(&cfg);
        let arctic = rulo_core::themes::theme_by_name("arctic");
        assert_eq!(t.terminal_bg, arctic.terminal_bg);
        assert_eq!(t.accent_orange, arctic.accent_orange);
        cfg.accent_color = "#112233".into();
        assert_eq!(
            theme_from_config(&cfg).accent_orange,
            Rgba::from_hex(0x112233)
        );
    }

    #[test]
    fn tint_moves_terminal_background_toward_the_accent() {
        let mut cfg = AppConfig::default();
        cfg.theme = "arctic".into();
        let base = theme_from_config(&cfg).terminal_bg;
        cfg.terminal_bg_tint = 0.2;
        assert_ne!(theme_from_config(&cfg).terminal_bg, base);
    }

    #[test]
    fn config_save_is_debounced() {
        assert_eq!(config_save_step(false, None), ConfigSaveStep::Idle);
        assert_eq!(config_save_step(true, None), ConfigSaveStep::SaveNow);
        assert_eq!(
            config_save_step(true, Some(Duration::from_millis(100))),
            ConfigSaveStep::Wait
        );
        assert_eq!(
            config_save_step(true, Some(Duration::from_millis(500))),
            ConfigSaveStep::SaveNow
        );
    }
}
