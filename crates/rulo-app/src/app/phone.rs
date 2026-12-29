//! Opening the "Connect phone" sheet and what its buttons do.

use crate::phone_setup::{Checks, PhoneAction, PhoneSetup};
use crate::*;

impl RuloApp {
    pub(crate) fn open_phone_setup(&mut self) {
        self.settings_open = false;
        self.chrome.review = None;
        self.chrome.panel = None;
        self.chrome.search_focused = false;
        self.remote_ui.global_open = false;
        self.chrome.phone = Some(PhoneSetup::default());
        self.check_phone_setup();
    }

    /// Checks again on a worker thread. What was known stays on screen meanwhile.
    pub(crate) fn check_phone_setup(&mut self) {
        let proxy = self.proxy.clone();
        let spawned = thread::Builder::new()
            .name("rulo-phone-setup".to_string())
            .spawn(move || {
                let checks = Checks::run(&rulo_core::home_dir());
                let _ = proxy.send_event(AppEvent::PhoneChecked(checks));
            });
        if let (Err(err), Some(setup)) = (spawned, &mut self.chrome.phone) {
            setup.error = Some(if rulo_core::is_es() {
                format!("No se pudo comprobar: {err}")
            } else {
                format!("Could not check: {err}")
            });
        }
        self.request_redraw();
    }

    pub(crate) fn finish_phone_checks(&mut self, checks: Checks) {
        if let Some(setup) = &mut self.chrome.phone {
            setup.checks = Some(checks);
            self.request_redraw();
        }
    }

    pub(crate) fn phone_action(&mut self, action: PhoneAction) {
        let Some(setup) = &mut self.chrome.phone else {
            return;
        };
        setup.error = None;
        match action {
            PhoneAction::OpenSharing => {
                if !crate::platform::open_sharing_settings() {
                    setup.error = Some(
                        rulo_core::tr(
                            "Open System Settings › General › Sharing",
                            "Abre Ajustes del Sistema › General › Compartir",
                        )
                        .into(),
                    );
                }
            }
            PhoneAction::GetTailscale => {
                if !crate::platform::open_url("https://tailscale.com/download") {
                    setup.error = Some(
                        rulo_core::tr(
                            "Could not open the browser",
                            "No se pudo abrir el navegador",
                        )
                        .into(),
                    );
                }
            }
            PhoneAction::CopyCommand => {
                if let Some(checks) = &setup.checks {
                    setup.copied = copy_to_clipboard(&checks.command());
                }
            }
            PhoneAction::CreateLink => {
                let linked = std::env::current_exe()
                    .map_err(|e| {
                        if rulo_core::is_es() {
                            format!("No se encontró esta app: {e}")
                        } else {
                            format!("Could not find this app: {e}")
                        }
                    })
                    .and_then(|exe| crate::phone_setup::create_link(&rulo_core::home_dir(), &exe));
                setup.error = linked.err();
                self.check_phone_setup();
            }
        }
        self.request_redraw();
    }
}
