//! Internationalization (i18n) primitives and neutral-Spanish UI translations.
//!
//! Uses a thread-local active [`Language`] so the main UI thread reads the configured
//! language in a single load with zero locks and zero heap allocations for static strings,
//! while parallel `cargo test` threads stay completely isolated from each other.

use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::cell::Cell;

/// Supported interface languages (`language = en | es`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Language {
    #[default]
    En,
    Es,
}

impl Language {
    pub const ALL: [Self; 2] = [Self::En, Self::Es];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::En => "en",
            Self::Es => "es",
        }
    }

    pub const fn native_name(self) -> &'static str {
        match self {
            Self::En => "English",
            Self::Es => "Español",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "en" | "en-us" | "en-gb" | "english" | "inglés" | "ingles" => Some(Self::En),
            "es" | "es-es" | "es-419" | "es-mx" | "es-ar" | "spanish" | "español" | "espanol" => {
                Some(Self::Es)
            }
            _ => None,
        }
    }
}

thread_local! {
    static ACTIVE_LANG: Cell<Language> = const { Cell::new(Language::En) };
}

/// Sets the active UI language for the current thread.
#[inline]
pub fn set_lang(lang: Language) {
    ACTIVE_LANG.with(|cell| cell.set(lang));
}

/// Returns the active UI language for the current thread.
#[inline]
pub fn current_lang() -> Language {
    ACTIVE_LANG.with(Cell::get)
}

/// Returns `true` when the active UI language is Spanish.
#[inline]
pub fn is_es() -> bool {
    current_lang() == Language::Es
}

/// Returns `en` or `es` depending on the active thread-local [`Language`].
#[inline]
pub fn tr(en: &'static str, es: &'static str) -> &'static str {
    match current_lang() {
        Language::En => en,
        Language::Es => es,
    }
}

/// Explicit-language variant of [`tr`].
#[inline]
pub const fn tr_lang(lang: Language, en: &'static str, es: &'static str) -> &'static str {
    match lang {
        Language::En => en,
        Language::Es => es,
    }
}

/// Translates known status/detail strings originating from the daemon or `rulo-agents`
/// so the GUI reflects the active language immediately without restarting the daemon.
pub fn translate_status_text(text: &str) -> Cow<'_, str> {
    if !is_es() {
        return Cow::Borrowed(text);
    }
    let trimmed = text.trim();
    let direct = match trimmed {
        "Ready" => Some("Listo"),
        "Idle" => Some("Inactivo"),
        "Working" => Some("Trabajando"),
        "Working…" | "Working..." => Some("Trabajando…"),
        "Waiting" => Some("Esperando"),
        "Waiting for you" => Some("Esperándote"),
        "Needs you" => Some("Te necesita"),
        "Approval needed" => Some("Aprobación requerida"),
        "Needs approval" => Some("Requiere aprobación"),
        "Waiting for approval" => Some("Esperando aprobación"),
        "Question" => Some("Pregunta"),
        "Question waiting" => Some("Pregunta pendiente"),
        "Sign-in required" => Some("Inicio de sesión requerido"),
        "Sign in" => Some("Iniciar sesión"),
        "Done" => Some("Listo"),
        "Finished" => Some("Finalizado"),
        "Completed" => Some("Completado"),
        "Failed" => Some("Falló"),
        "Error" => Some("Error"),
        "Rate limited" => Some("Límite alcanzado"),
        "Usage limit" => Some("Límite de uso"),
        "Usage limit reached" => Some("Límite de uso alcanzado"),
        "No visible progress" => Some("Sin progreso visible"),
        "Stalled" => Some("Detenido"),
        "Thinking" => Some("Pensando"),
        "Thinking…" | "Thinking..." => Some("Pensando…"),
        "Reading files" => Some("Leyendo archivos"),
        "Reading code" => Some("Leyendo código"),
        "Editing files" => Some("Editando archivos"),
        "Editing code" => Some("Editando código"),
        "Writing files" => Some("Escribiendo archivos"),
        "Searching codebase" => Some("Buscando en el código"),
        "Searching" => Some("Buscando"),
        "Running command" => Some("Ejecutando comando"),
        "Running tests" => Some("Ejecutando pruebas"),
        "Running build" => Some("Compilando"),
        "Planning" => Some("Planificando"),
        "Compacting" => Some("Compactando"),
        "Compacting context" => Some("Compactando contexto"),
        "Shell" => Some("Terminal"),
        "Terminal" => Some("Terminal"),
        "Verified" => Some("Verificado"),
        "Unverified" => Some("Sin verificar"),
        "Checks failed" => Some("Pruebas fallidas"),
        "Outdated" => Some("Desactualizado"),
        "Outdated checks" => Some("Pruebas desactualizadas"),
        "Review needed" => Some("Requiere revisión"),
        "Interrupted" => Some("Interrumpido"),
        "No active output" => Some("Sin salida activa"),
        _ => None,
    };
    if let Some(es) = direct {
        return Cow::Borrowed(es);
    }

    // Common dynamic prefixes emitted by rulo-agents detector
    if let Some(rest) = trimmed.strip_prefix("Running ") {
        return Cow::Owned(format!("Ejecutando {rest}"));
    }
    if let Some(rest) = trimmed.strip_prefix("Editing ") {
        return Cow::Owned(format!("Editando {rest}"));
    }
    if let Some(rest) = trimmed.strip_prefix("Reading ") {
        return Cow::Owned(format!("Leyendo {rest}"));
    }
    if let Some(rest) = trimmed.strip_prefix("Writing ") {
        return Cow::Owned(format!("Escribiendo {rest}"));
    }
    if let Some(rest) = trimmed.strip_prefix("Updating ") {
        return Cow::Owned(format!("Actualizando {rest}"));
    }
    if let Some(rest) = trimmed.strip_prefix("Searching ") {
        return Cow::Owned(format!("Buscando {rest}"));
    }
    if let Some(rest) = trimmed.strip_prefix("Checking ") {
        return Cow::Owned(format!("Verificando {rest}"));
    }
    if let Some(rest) = trimmed.strip_prefix("Waiting for ") {
        return Cow::Owned(format!("Esperando {rest}"));
    }
    if let Some(rest) = trimmed.strip_prefix("Resets ") {
        return Cow::Owned(format!("Se restablece {rest}"));
    }
    if let Some(rest) = trimmed.strip_prefix("Limit resets ") {
        return Cow::Owned(format!("Límite se restablece {rest}"));
    }
    if let Some(rest) = trimmed.strip_prefix("Auto-continue ") {
        return Cow::Owned(format!("Continuar automáticamente {rest}"));
    }
    if let Some(rest) = trimmed.strip_prefix("Stopped at ") {
        return Cow::Owned(format!("Detenido en {rest}"));
    }

    Cow::Borrowed(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_round_trips_and_parses_aliases() {
        assert_eq!(Language::default(), Language::En);
        for lang in Language::ALL {
            assert_eq!(Language::parse(lang.as_str()), Some(lang));
            assert_eq!(Language::parse(lang.native_name()), Some(lang));
        }
        assert_eq!(Language::parse("espanol"), Some(Language::Es));
        assert_eq!(Language::parse("Spanish"), Some(Language::Es));
        assert_eq!(Language::parse("en-US"), Some(Language::En));
        assert_eq!(Language::parse("unknown"), None);
    }

    #[test]
    fn thread_local_tr_switches_cleanly() {
        set_lang(Language::En);
        assert_eq!(tr("Settings", "Configuración"), "Settings");
        assert_eq!(translate_status_text("Working"), "Working");

        set_lang(Language::Es);
        assert_eq!(tr("Settings", "Configuración"), "Configuración");
        assert_eq!(translate_status_text("Working"), "Trabajando");
        assert_eq!(
            translate_status_text("Running cargo test"),
            "Ejecutando cargo test"
        );

        set_lang(Language::En);
    }
}
