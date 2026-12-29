//! When RULO looks for a newer version, and how it says so.

use crate::*;

const UPDATE_TOAST: Duration = Duration::from_secs(6);

/// Asks the app to look for updates now and then, for as long as it runs.
pub(crate) fn start_update_timer(proxy: EventLoopProxy<AppEvent>) {
    let spawned = thread::Builder::new()
        .name("rulo-update-timer".to_string())
        .spawn(move || {
            thread::sleep(update::FIRST_CHECK);
            while proxy.send_event(AppEvent::UpdateCheckDue).is_ok() {
                thread::sleep(update::CHECK_EVERY);
            }
        });
    if let Err(err) = spawned {
        tracing::warn!("failed to spawn update timer: {err}");
    }
}

/// The version to show after a check: a skipped one shows only when the user asks.
fn version_to_show(found: Option<String>, skipped: &str, asked: bool) -> Option<String> {
    found.filter(|version| asked || version != skipped)
}

impl RuloApp {
    pub(crate) fn check_for_updates(&mut self, asked: bool) {
        if !asked && !self.config.check_for_updates {
            return;
        }
        if asked {
            self.show_toast(rulo_core::tr(
                "Checking for updates…",
                "Buscando actualizaciones…",
            ));
        }
        let proxy = self.proxy.clone();
        let spawned = thread::Builder::new()
            .name("rulo-update-check".to_string())
            .spawn(move || {
                let result = update::check();
                let _ = proxy.send_event(AppEvent::UpdateChecked { asked, result });
            });
        if let Err(err) = spawned {
            tracing::warn!("failed to spawn update check: {err}");
        }
    }

    pub(crate) fn finish_update_check(
        &mut self,
        asked: bool,
        result: Result<Option<String>, String>,
    ) {
        let found = match result {
            Ok(found) => found,
            Err(err) => {
                tracing::warn!("update check failed: {err}");
                if asked {
                    self.show_toast(rulo_core::tr(
                        "Could not check for updates",
                        "No se pudieron buscar actualizaciones",
                    ));
                }
                return;
            }
        };
        // Turned off while the answer was on its way.
        if !asked && !self.config.check_for_updates {
            return;
        }
        let show = version_to_show(found, &self.config.skipped_update, asked);
        let message = match &show {
            Some(version) if asked || self.chrome.update != show => Some(if rulo_core::is_es() {
                format!("RULO {version} está disponible")
            } else {
                format!("RULO {version} is available")
            }),
            None if asked => Some(if rulo_core::is_es() {
                format!("RULO {} es la última versión", update::CURRENT)
            } else {
                format!("RULO {} is the latest version", update::CURRENT)
            }),
            _ => None,
        };
        self.chrome.update = show;
        if let Some(message) = message {
            self.toast = Some((message, Instant::now() + UPDATE_TOAST));
        }
        self.request_redraw();
    }

    pub(crate) fn show_update_menu(&mut self) {
        let Some(version) = self.chrome.update.clone() else {
            return;
        };
        let homebrew = update::installed_with_homebrew();
        self.show_context_menu(context_menu::update_menu_entries(&version, homebrew), None);
    }

    pub(crate) fn skip_update(&mut self) {
        if let Some(version) = self.chrome.update.take() {
            self.config.skipped_update = version;
            self.apply_config_and_save();
        }
    }

    pub(crate) fn toggle_update_checks(&mut self) {
        self.config.check_for_updates = !self.config.check_for_updates;
        self.apply_config_and_save();
        if self.config.check_for_updates {
            self.check_for_updates(false);
        } else {
            self.chrome.update = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::version_to_show;

    #[test]
    fn a_skipped_version_stays_quiet_until_asked_or_replaced() {
        let found = |version: &str| Some(version.to_string());
        assert_eq!(version_to_show(found("0.3.0"), "0.3.0", false), None);
        assert_eq!(
            version_to_show(found("0.3.0"), "0.3.0", true),
            found("0.3.0")
        );
        assert_eq!(
            version_to_show(found("0.3.1"), "0.3.0", false),
            found("0.3.1")
        );
        assert_eq!(version_to_show(None, "0.3.0", true), None);
    }
}
