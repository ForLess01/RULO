//! Remote Control service UI: header toggle state, hover popover and global indicator list.
//!
//! The pure parts (state mapping, row building, root lookup, hover geometry) live at the top and
//! are unit tested; the drawing helpers below only translate those rows into draw calls.

use super::*;
use rulo_core::{RemoteControlState, RemoteControlView, resolve_project_root};
use std::path::{Path, PathBuf};

/// Colour family of a service dot; resolved against the theme at draw time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Tone {
    Off,
    Amber,
    Green,
    Red,
}

/// Content row of the hover popover.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Row {
    Title(String),
    State { label: String, tone: Tone },
    Capacity(String),
    Hint(String),
    OpenUrl(String),
    ConsoleToggle { expanded: bool },
    Console(Vec<String>),
}

/// Transient GUI state for the Remote Control popovers, owned by the app and lent to each
/// frame through `UiFrameInput::remote_ui`.
#[derive(Debug, Default, Clone)]
pub struct RemoteUiState {
    /// Show the console tail inside the hover popover.
    pub console_open: bool,
    /// Project whose hover popover was drawn last frame, with its rect (keeps it open).
    pub popover: Option<(PathBuf, Rect)>,
    /// The global (footer) list popover is open.
    pub global_open: bool,
    /// Project root of each header cwd, so frames do not walk the filesystem every time.
    pub roots: std::collections::HashMap<PathBuf, PathBuf>,
}

/// Most cwds the root cache keeps before it starts over.
const ROOT_CACHE_MAX: usize = 256;

/// The project root of `cwd`, resolved once and then served from `cache`.
pub(super) fn cached_root(
    cache: &mut std::collections::HashMap<PathBuf, PathBuf>,
    cwd: &Path,
    resolve: impl Fn(&Path) -> PathBuf,
) -> PathBuf {
    if let Some(root) = cache.get(cwd) {
        return root.clone();
    }
    if cache.len() >= ROOT_CACHE_MAX {
        cache.clear();
    }
    let root = resolve(cwd);
    cache.insert(cwd.to_path_buf(), root.clone());
    root
}

/// True when a click on `target` leaves the footer list open: its indicator toggles it and
/// clicks inside the list (its body or an "Off" row) act on it.
pub fn keeps_global_list_open(target: Option<&HitTarget>) -> bool {
    matches!(
        target,
        Some(
            HitTarget::RemoteGlobal
                | HitTarget::RemoteCard
                | HitTarget::RemoteToggle(_)
                | HitTarget::MirrorDisconnect(_)
        )
    )
}

pub(super) fn tone_of(state: Option<&RemoteControlState>) -> Tone {
    match state {
        None => Tone::Off,
        Some(RemoteControlState::Connecting | RemoteControlState::Running) => Tone::Amber,
        Some(RemoteControlState::Connected) => Tone::Green,
        Some(RemoteControlState::Error(_)) => Tone::Red,
    }
}

pub(super) fn state_label(state: Option<&RemoteControlState>) -> String {
    match state {
        None => rulo_core::tr("Off", "Inactivo").into(),
        Some(RemoteControlState::Connecting) => rulo_core::tr("Connecting", "Conectando").into(),
        Some(RemoteControlState::Connected) => rulo_core::tr("Connected", "Conectado").into(),
        Some(RemoteControlState::Running) => rulo_core::tr("Running", "Ejecutando").into(),
        Some(RemoteControlState::Error(msg)) => format!("Error: {msg}"),
    }
}

/// Root and service view of the project whose working directory is `cwd`.
pub(super) fn lookup<'a>(
    views: &'a [RemoteControlView],
    roots: &mut std::collections::HashMap<PathBuf, PathBuf>,
    cwd: &Path,
) -> (PathBuf, Option<&'a RemoteControlView>) {
    let root = cached_root(roots, cwd, resolve_project_root);
    let found = views.iter().find(|v| v.root == root);
    (root, found)
}

pub(super) fn active_count(views: &[RemoteControlView]) -> usize {
    views.len()
}

/// Overall live status tone for the global Remote Control indicator in the footer,
/// combining attached `rulo mirror` / Moshi clients with per-project Remote Control services.
pub(super) fn global_tone(views: &[RemoteControlView], mirror_clients: usize) -> Tone {
    if mirror_clients > 0
        || views
            .iter()
            .any(|v| matches!(v.state, RemoteControlState::Connected))
    {
        Tone::Green
    } else if views.iter().any(|v| {
        matches!(
            v.state,
            RemoteControlState::Connecting | RemoteControlState::Running
        )
    }) {
        Tone::Amber
    } else if views
        .iter()
        .any(|v| matches!(v.state, RemoteControlState::Error(_)))
    {
        Tone::Red
    } else {
        Tone::Off
    }
}

/// Apple Continuity / AirDrop-style horizontal broadcast wave arcs radiating symmetrically
/// from `(cx, cy)` when `rulo mirror` / Moshi or Remote Control is live. Returns `true`
/// while animating; callers pass `reduce_motion` for the long-lived connected state, so only
/// the short connecting phase costs redraws.
pub(super) fn draw_signal_waves(
    dl: &mut DrawList,
    cx: f32,
    cy: f32,
    inner_r: f32,
    outer_r: f32,
    color: Rgba,
    anim_time_secs: f32,
    reduce_motion: bool,
    clip: Option<Rect>,
) -> bool {
    use std::f32::consts::{FRAC_PI_2, PI};
    let sweep = 0.78f32; // ~45 deg subtle wireless broadcast arc on each side
    let right_start = FRAC_PI_2 - sweep * 0.5;
    let left_start = (3.0 * FRAC_PI_2) - sweep * 0.5;

    if reduce_motion {
        for (frac, alpha) in [(0.25, 0.78), (0.72, 0.36)] {
            let r = inner_r + (outer_r - inner_r) * frac;
            dl.arc(
                cx,
                cy,
                r,
                1.2,
                right_start,
                sweep,
                color.with_alpha(alpha),
                clip,
            );
            dl.arc(
                cx,
                cy,
                r,
                1.2,
                left_start,
                sweep,
                color.with_alpha(alpha),
                clip,
            );
        }
        return false;
    }

    const PERIOD_SECS: f32 = 1.9;
    for wave_idx in 0..2 {
        let phase = (anim_time_secs / PERIOD_SECS + wave_idx as f32 * 0.5).rem_euclid(1.0);
        // Smooth ease-out expansion with gentle fade-in at birth and clean fade-out at outer edge
        let eased = 1.0 - (1.0 - phase).powi(2);
        let r = inner_r + (outer_r - inner_r) * eased;
        let fade_in = (phase / 0.15).min(1.0);
        let fade_out = (1.0 - phase).powf(1.55);
        let alpha = (fade_in * fade_out * 0.85).clamp(0.0, 0.85);
        if alpha > 0.02 {
            let stroke = 1.35 - 0.35 * eased;
            dl.arc(
                cx,
                cy,
                r,
                stroke,
                right_start,
                sweep,
                color.with_alpha(alpha),
                clip,
            );
            dl.arc(
                cx,
                cy,
                r,
                stroke,
                left_start,
                sweep,
                color.with_alpha(alpha),
                clip,
            );
        }
    }
    let _ = PI;
    true
}

/// Compact live wireless pulse glyph used inside the Remote Control popovers (replaces
/// static generic status dots).
fn draw_row_signal_indicator(
    dl: &mut DrawList,
    cx: f32,
    cy: f32,
    theme: &Theme,
    tone: Tone,
    anim_time_secs: f32,
    reduce_motion: bool,
    clip: Option<Rect>,
) -> bool {
    let col = tone_color(theme, tone);
    match tone {
        Tone::Green | Tone::Amber => {
            dl.circle(cx, cy, 2.2, col.with_alpha(0.95), clip);
            draw_signal_waves(
                dl,
                cx,
                cy,
                3.6,
                7.6,
                col,
                anim_time_secs,
                reduce_motion || tone == Tone::Green,
                clip,
            )
        }
        Tone::Red => {
            dl.circle(cx, cy, 2.6, col.with_alpha(0.92), clip);
            false
        }
        Tone::Off => {
            dl.circle(cx, cy, 2.2, col.with_alpha(0.45), clip);
            false
        }
    }
}

/// Only plain https links are handed to the system browser.
pub(super) fn openable_url(url: &str) -> Option<&str> {
    crate::platform::is_openable_url(url).then_some(url)
}

const NO_OUTPUT: &str = "(no output yet)";
/// Console lines kept in the popover (the daemon already sends only a short tail).
const CONSOLE_LINES: usize = 12;

pub(super) fn popover_rows(
    project: &str,
    view: Option<&RemoteControlView>,
    console_open: bool,
) -> Vec<Row> {
    let state = view.map(|v| &v.state);
    let mut rows = vec![
        Row::Title(project.to_string()),
        Row::State {
            label: state_label(state),
            tone: tone_of(state),
        },
    ];
    let Some(view) = view else {
        rows.push(Row::Hint(
            rulo_core::tr(
                "Click the phone icon to turn it on",
                "Haz clic en el icono del teléfono para activarlo",
            )
            .into(),
        ));
        return rows;
    };
    if let Some((used, total)) = view.capacity {
        rows.push(Row::Capacity(format!("{used}/{total}")));
    }
    if let Some(url) = view.url.as_deref().and_then(openable_url) {
        rows.push(Row::OpenUrl(url.to_string()));
    }
    rows.push(Row::ConsoleToggle {
        expanded: console_open,
    });
    if console_open {
        let skip = view.console_tail.len().saturating_sub(CONSOLE_LINES);
        let mut lines: Vec<String> = view.console_tail[skip..].to_vec();
        if lines.is_empty() {
            lines.push(rulo_core::tr(NO_OUTPUT, "(sin salida todavía)").into());
        }
        rows.push(Row::Console(lines));
    }
    rows
}

/// Whether the pointer keeps the hover popover open: on the icon, on the popover (with a small
/// margin) or on the bridge between them.
pub(super) fn keeps_open(mouse: (f32, f32), icon: Rect, popover: Rect) -> bool {
    let (mx, my) = mouse;
    let padded = Rect::new(
        popover.x - 4.0,
        popover.y - 4.0,
        popover.w + 8.0,
        popover.h + 8.0,
    );
    let bridge = Rect::new(icon.x, icon.y, (popover.x - icon.x).max(0.0), icon.h);
    icon.contains(mx, my) || padded.contains(mx, my) || bridge.contains(mx, my)
}

/// One entry of the footer list: an active service with its "Off" action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct GlobalRow {
    pub root: PathBuf,
    pub name: String,
    pub label: String,
    pub tone: Tone,
}

pub(super) fn global_rows(views: &[RemoteControlView]) -> Vec<GlobalRow> {
    views
        .iter()
        .map(|v| GlobalRow {
            root: v.root.clone(),
            name: v.name.clone(),
            label: state_label(Some(&v.state)),
            tone: tone_of(Some(&v.state)),
        })
        .collect()
}

/// One attached `rulo mirror` in the footer list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct MirrorRow {
    /// `None` when the daemon cannot tell its mirrors apart, so none can be disconnected.
    pub id: Option<u64>,
    pub name: String,
    pub detail: String,
}

/// The attached mirrors at `now` (seconds since the Unix epoch).
pub(super) fn mirror_rows(view: &WorkspaceView, now: u64) -> Vec<MirrorRow> {
    if view.mirrors.is_empty() && view.mirror_clients > 0 {
        return vec![MirrorRow {
            id: None,
            name: "Mirror / Moshi".into(),
            detail: if rulo_core::is_es() {
                if view.mirror_clients == 1 {
                    "1 conectado".into()
                } else {
                    format!("{} conectados", view.mirror_clients)
                }
            } else {
                format!("{} connected", view.mirror_clients)
            },
        }];
    }
    view.mirrors
        .iter()
        .map(|m| MirrorRow {
            id: Some(m.id),
            name: if m.name.is_empty() {
                "Mirror".into()
            } else {
                m.name.clone()
            },
            detail: connected_for(now.saturating_sub(m.since)),
        })
        .collect()
}

fn connected_for(secs: u64) -> String {
    match secs / 60 {
        0 => rulo_core::tr("just now", "ahora").into(),
        m @ 1..60 => format!("{m} min"),
        m @ 60..1440 => format!("{} h", m / 60),
        m => format!("{} d", m / 1440),
    }
}

pub(super) fn tone_color(theme: &Theme, tone: Tone) -> Rgba {
    match tone {
        Tone::Off => theme.text_dim,
        Tone::Amber => theme.status_waiting,
        Tone::Green => theme.status_done,
        Tone::Red => theme.status_failed,
    }
}

const POP_PAD: f32 = 10.0;
const POP_W: f32 = 232.0;
const POP_W_CONSOLE: f32 = 380.0;
const LINE_H: f32 = 14.0;

fn row_height(row: &Row) -> f32 {
    match row {
        Row::Title(_) => 26.0,
        Row::State { .. } | Row::Capacity(_) | Row::Hint(_) => 20.0,
        Row::OpenUrl(_) | Row::ConsoleToggle { .. } => 24.0,
        Row::Console(lines) => lines.len() as f32 * LINE_H + 8.0,
    }
}

/// Size of the hover popover for `rows`.
pub(super) fn popover_size(rows: &[Row]) -> (f32, f32) {
    let wide = rows.iter().any(|r| matches!(r, Row::Console(_)));
    let h: f32 = rows.iter().map(row_height).sum::<f32>() + POP_PAD;
    (if wide { POP_W_CONSOLE } else { POP_W }, h)
}

fn clickable(
    dl: &mut DrawList,
    hits: &mut Vec<HitRegion>,
    theme: &Theme,
    mouse: (f32, f32),
    rect: Rect,
    clip: Rect,
    target: HitTarget,
) -> bool {
    let hover = rect.contains(mouse.0, mouse.1);
    if hover {
        dl.rounded_rect(
            rect,
            5.0,
            theme.pill_hover_bg,
            Rgba::TRANSPARENT,
            0.0,
            Some(clip),
        );
    }
    hits.push(HitRegion { rect, target });
    hover
}

/// Draws the hover popover of one project into `rect` and registers its hit regions.
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_popover(
    dl: &mut DrawList,
    atlas: &mut GlyphAtlas,
    theme: &Theme,
    hits: &mut Vec<HitRegion>,
    rows: &[Row],
    rect: Rect,
    mouse: (f32, f32),
) {
    let theme = &popover_surface(dl, theme, rect, SURFACE_RADIUS);
    hits.push(HitRegion {
        rect,
        target: HitTarget::RemoteCard,
    });
    let x0 = rect.x + POP_PAD;
    let inner_w = rect.w - POP_PAD * 2.0;
    let mut y = rect.y + POP_PAD * 0.5;
    let clip = Some(rect);
    for row in rows {
        let h = row_height(row);
        let cy = y + h * 0.5;
        let line = Rect::new(rect.x + 4.0, y, rect.w - 8.0, h);
        match row {
            Row::Title(name) => dl.text_vcentered_truncated(
                atlas,
                x0,
                cy + 1.0,
                inner_w,
                name,
                FontFace::UiMedium,
                theme.text_primary,
                clip,
            ),
            Row::State { label, tone } => {
                dl.circle(x0 + 3.0, cy, 3.0, tone_color(theme, *tone), clip);
                dl.text_vcentered_truncated(
                    atlas,
                    x0 + 14.0,
                    cy,
                    inner_w - 14.0,
                    label,
                    FontFace::UiSmall,
                    theme.text_secondary,
                    clip,
                );
            }
            Row::Capacity(value) => {
                dl.text_vcentered(
                    atlas,
                    x0,
                    cy,
                    rulo_core::tr("Capacity", "Capacidad"),
                    FontFace::UiTiny,
                    theme.text_secondary,
                    clip,
                );
                let vw = atlas.measure_text(FontFace::UiTiny, value);
                dl.text_vcentered(
                    atlas,
                    x0 + inner_w - vw,
                    cy,
                    value,
                    FontFace::UiTiny,
                    theme.text_primary,
                    clip,
                );
            }
            Row::Hint(text) => dl.text_vcentered_truncated(
                atlas,
                x0,
                cy,
                inner_w,
                text,
                FontFace::UiTiny,
                theme.text_muted,
                clip,
            ),
            Row::OpenUrl(url) => {
                let hover = clickable(
                    dl,
                    hits,
                    theme,
                    mouse,
                    line,
                    rect,
                    HitTarget::RemoteOpenUrl(url.clone()),
                );
                dl.text_vcentered(
                    atlas,
                    x0,
                    cy,
                    rulo_core::tr("Open in claude.ai", "Abrir en claude.ai"),
                    FontFace::UiSmall,
                    if hover {
                        theme.text_primary
                    } else {
                        theme.accent_orange
                    },
                    clip,
                );
            }
            Row::ConsoleToggle { expanded } => {
                let hover = clickable(
                    dl,
                    hits,
                    theme,
                    mouse,
                    line,
                    rect,
                    HitTarget::RemoteConsoleToggle,
                );
                dl.text_vcentered(
                    atlas,
                    x0,
                    cy,
                    if *expanded {
                        rulo_core::tr("Hide console", "Ocultar consola")
                    } else {
                        rulo_core::tr("Show console", "Mostrar consola")
                    },
                    FontFace::UiSmall,
                    if hover {
                        theme.text_primary
                    } else {
                        theme.text_secondary
                    },
                    clip,
                );
            }
            Row::Console(lines) => {
                let area = Rect::new(x0 - 4.0, y + 2.0, inner_w + 8.0, h - 4.0);
                dl.rounded_rect(area, 5.0, theme.sidebar_bg, Rgba::TRANSPARENT, 0.0, clip);
                for (i, text) in lines.iter().enumerate() {
                    dl.text_vcentered_truncated(
                        atlas,
                        x0,
                        y + 4.0 + LINE_H * (i as f32 + 0.5),
                        inner_w,
                        text,
                        FontFace::TermRegular,
                        theme.text_muted,
                        Some(area),
                    );
                }
            }
        }
        y += h;
    }
}

const GLOBAL_ROW_H: f32 = 28.0;
const GLOBAL_W: f32 = 264.0;
/// Room for a device's name next to its time and button.
const GLOBAL_W_MIRRORS: f32 = 330.0;

/// The button under the list, where terminals can mirror this one.
const CONNECT_H: f32 = if cfg!(unix) { 36.0 } else { 0.0 };

/// Size of the footer list popover (accounts for live `rulo mirror` / Moshi clients + services).
pub(super) fn global_size(rows: &[GlobalRow], mirrors: &[MirrorRow]) -> (f32, f32) {
    let body = if mirrors.is_empty() && rows.is_empty() {
        38.0
    } else {
        let sep_h = if !mirrors.is_empty() && !rows.is_empty() {
            7.0
        } else {
            0.0
        };
        sep_h + (mirrors.len() + rows.len()) as f32 * GLOBAL_ROW_H
    };
    let w = if mirrors.iter().any(|m| m.id.is_some()) {
        GLOBAL_W_MIRRORS
    } else {
        GLOBAL_W
    };
    (w, 30.0 + body + CONNECT_H + POP_PAD * 0.7)
}

/// Small button at the right end of a row. Returns its rectangle.
#[allow(clippy::too_many_arguments)]
fn row_button(
    dl: &mut DrawList,
    atlas: &mut GlyphAtlas,
    theme: &Theme,
    hits: &mut Vec<HitRegion>,
    mouse: (f32, f32),
    card: Rect,
    cy: f32,
    label: &str,
    target: HitTarget,
) -> Rect {
    let w = atlas.measure_text(FontFace::UiTiny, label) + 18.0;
    let rect = Rect::new(card.x + card.w - POP_PAD - w, cy - 10.0, w, 20.0);
    let hover = clickable(dl, hits, theme, mouse, rect, card, target);
    dl.rounded_rect(
        rect,
        6.0,
        theme.overlay(if hover { 0.14 } else { 0.07 }),
        Rgba::TRANSPARENT,
        0.0,
        Some(card),
    );
    let color = if hover {
        theme.text_primary
    } else {
        theme.text_secondary
    };
    dl.text_centered_in(atlas, rect, label, FontFace::UiTiny, color, Some(card));
    rect
}

/// Draws the footer list of active `rulo mirror` / Moshi clients and Remote Control services,
/// with live Apple Continuity broadcast wave animations. Returns `true` when animating.
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_global_popover(
    dl: &mut DrawList,
    atlas: &mut GlyphAtlas,
    theme: &Theme,
    hits: &mut Vec<HitRegion>,
    rows: &[GlobalRow],
    mirrors: &[MirrorRow],
    rect: Rect,
    mouse: (f32, f32),
    anim_time_secs: f32,
    reduce_motion: bool,
) -> bool {
    let theme = &popover_surface(dl, theme, rect, SURFACE_RADIUS);
    hits.push(HitRegion {
        rect,
        target: HitTarget::RemoteCard,
    });
    let clip = Some(rect);
    let x0 = rect.x + POP_PAD + 2.0;
    let mut animating = false;

    dl.text_vcentered(
        atlas,
        x0,
        rect.y + 16.5,
        rulo_core::tr("Remote Control", "Control remoto"),
        FontFace::UiMedium,
        theme.text_primary,
        clip,
    );

    let active_any = !mirrors.is_empty() || !rows.is_empty();
    if active_any {
        let header_tone = if !mirrors.is_empty() || rows.iter().any(|r| r.tone == Tone::Green) {
            Tone::Green
        } else if rows.iter().any(|r| r.tone == Tone::Amber) {
            Tone::Amber
        } else {
            Tone::Red
        };
        let badge_txt = match header_tone {
            Tone::Green => rulo_core::tr("Live", "Activo"),
            Tone::Amber => rulo_core::tr("Syncing", "Sincronizando"),
            _ => rulo_core::tr("Issue", "Problema"),
        };
        let badge_col = tone_color(theme, header_tone);
        let bw = atlas.measure_text(FontFace::UiTiny, badge_txt);
        let right_x = rect.x + rect.w - POP_PAD - 2.0;
        dl.text_vcentered(
            atlas,
            right_x - bw,
            rect.y + 16.5,
            badge_txt,
            FontFace::UiTiny,
            badge_col.with_alpha(0.92),
            clip,
        );
        if draw_row_signal_indicator(
            dl,
            right_x - bw - 12.0,
            rect.y + 16.5,
            theme,
            header_tone,
            anim_time_secs,
            reduce_motion,
            clip,
        ) {
            animating = true;
        }
    }

    if CONNECT_H > 0.0 {
        let button = Rect::new(
            rect.x + POP_PAD,
            rect.y + rect.h - CONNECT_H,
            rect.w - POP_PAD * 2.0,
            26.0,
        );
        let hover = clickable(dl, hits, theme, mouse, button, rect, HitTarget::PhoneOpen);
        let fill = theme.overlay(if hover { 0.14 } else { 0.07 });
        dl.rounded_rect(button, 7.0, fill, Rgba::TRANSPARENT, 0.0, clip);
        let label = rulo_core::tr("Connect phone…", "Conectar teléfono…");
        dl.text_centered_in(
            atlas,
            button,
            label,
            FontFace::UiSmall,
            theme.text_primary,
            clip,
        );
    }

    let mut y = rect.y + 30.0;
    if !active_any {
        dl.text_vcentered(
            atlas,
            x0,
            y + 10.0,
            rulo_core::tr(
                "No active mirror or services",
                "Sin mirror ni servicios activos",
            ),
            FontFace::UiSmall,
            theme.text_secondary,
            clip,
        );
        dl.text_vcentered(
            atlas,
            x0,
            y + 26.0,
            rulo_core::tr(
                "See these sessions on your phone",
                "Mira estas sesiones en tu teléfono",
            ),
            FontFace::UiTiny,
            theme.text_dim,
            clip,
        );
        return false;
    }

    for (idx, mirror) in mirrors.iter().enumerate() {
        let cy = y + GLOBAL_ROW_H * 0.5;
        if draw_row_signal_indicator(
            dl,
            x0 + 6.0,
            cy,
            theme,
            Tone::Green,
            anim_time_secs + idx as f32 * 0.25,
            reduce_motion,
            clip,
        ) {
            animating = true;
        }
        let right_x = match mirror.id {
            Some(id) => {
                let target = HitTarget::MirrorDisconnect(id);
                let button = row_button(
                    dl,
                    atlas,
                    theme,
                    hits,
                    mouse,
                    rect,
                    cy,
                    rulo_core::tr("Disconnect", "Desconectar"),
                    target,
                );
                button.x - 8.0
            }
            None => rect.x + rect.w - POP_PAD - 4.0,
        };
        let detail_w = atlas.measure_text(FontFace::UiTiny, &mirror.detail);
        dl.text_vcentered(
            atlas,
            right_x - detail_w,
            cy,
            &mirror.detail,
            FontFace::UiTiny,
            theme.text_muted,
            clip,
        );
        dl.text_vcentered_truncated(
            atlas,
            x0 + 20.0,
            cy,
            (right_x - detail_w - (x0 + 20.0) - 8.0).max(40.0),
            &mirror.name,
            FontFace::UiSmall,
            theme.text_primary,
            clip,
        );
        y += GLOBAL_ROW_H;
    }
    if !mirrors.is_empty() && !rows.is_empty() {
        dl.rect(
            Rect::new(rect.x + 12.0, y + 3.0, rect.w - 24.0, 1.0),
            theme.overlay(0.07),
            clip,
        );
        y += 7.0;
    }

    for (idx, row) in rows.iter().enumerate() {
        let cy = y + GLOBAL_ROW_H * 0.5;
        let target = HitTarget::RemoteToggle(row.root.clone());
        let off = row_button(
            dl,
            atlas,
            theme,
            hits,
            mouse,
            rect,
            cy,
            rulo_core::tr("Off", "Apagar"),
            target,
        );
        if draw_row_signal_indicator(
            dl,
            x0 + 6.0,
            cy,
            theme,
            row.tone,
            anim_time_secs + (idx + 1) as f32 * 0.25,
            reduce_motion,
            clip,
        ) {
            animating = true;
        }
        let label_w = atlas.measure_text(FontFace::UiTiny, &row.label).min(80.0);
        let name_w = (off.x - (x0 + 20.0) - label_w - 10.0).max(30.0);
        dl.text_vcentered_truncated(
            atlas,
            x0 + 20.0,
            cy,
            name_w,
            &row.name,
            FontFace::UiSmall,
            theme.text_primary,
            clip,
        );
        dl.text_vcentered_truncated(
            atlas,
            off.x - 8.0 - label_w,
            cy,
            label_w,
            &row.label,
            FontFace::UiTiny,
            theme.text_muted,
            clip,
        );
        y += GLOBAL_ROW_H;
    }
    animating
}

#[cfg(test)]
mod tests {
    use super::*;
    use rulo_core::ipc::MirrorView;

    #[test]
    fn header_roots_are_resolved_once_per_cwd() {
        let calls = std::cell::Cell::new(0);
        let resolve = |cwd: &Path| {
            calls.set(calls.get() + 1);
            cwd.join("root")
        };
        let mut cache = std::collections::HashMap::new();
        let a = Path::new("/work/a");
        assert_eq!(cached_root(&mut cache, a, resolve), a.join("root"));
        assert_eq!(cached_root(&mut cache, a, resolve), a.join("root"));
        assert_eq!(calls.get(), 1);
        cached_root(&mut cache, Path::new("/work/b"), resolve);
        assert_eq!(calls.get(), 2);
    }

    #[test]
    fn the_root_cache_stays_bounded() {
        let mut cache = std::collections::HashMap::new();
        for i in 0..(ROOT_CACHE_MAX * 2) {
            cached_root(
                &mut cache,
                &PathBuf::from(format!("/w/{i}")),
                Path::to_path_buf,
            );
        }
        assert!(cache.len() <= ROOT_CACHE_MAX);
    }

    #[test]
    fn only_clicks_outside_the_footer_list_close_it() {
        assert!(keeps_global_list_open(Some(&HitTarget::RemoteGlobal)));
        assert!(keeps_global_list_open(Some(&HitTarget::RemoteCard)));
        assert!(keeps_global_list_open(Some(&HitTarget::MirrorDisconnect(
            1
        ))));
        assert!(keeps_global_list_open(Some(&HitTarget::RemoteToggle(
            PathBuf::from("/p")
        ))));
        assert!(!keeps_global_list_open(Some(
            &HitTarget::RemoteConsoleToggle
        )));
        assert!(!keeps_global_list_open(Some(&HitTarget::SoundToggleBtn)));
        assert!(!keeps_global_list_open(None));
    }

    fn view(state: RemoteControlState) -> RemoteControlView {
        RemoteControlView {
            root: PathBuf::from("/work/p"),
            name: "p".into(),
            state,
            capacity: None,
            url: None,
            console_tail: Vec::new(),
        }
    }

    #[test]
    fn tones_follow_the_service_state() {
        assert_eq!(tone_of(None), Tone::Off);
        assert_eq!(tone_of(Some(&RemoteControlState::Connecting)), Tone::Amber);
        assert_eq!(tone_of(Some(&RemoteControlState::Running)), Tone::Amber);
        assert_eq!(tone_of(Some(&RemoteControlState::Connected)), Tone::Green);
        assert_eq!(
            tone_of(Some(&RemoteControlState::Error("x".into()))),
            Tone::Red
        );
    }

    #[test]
    fn labels_name_every_state() {
        assert_eq!(state_label(None), "Off");
        assert_eq!(
            state_label(Some(&RemoteControlState::Connecting)),
            "Connecting"
        );
        assert_eq!(
            state_label(Some(&RemoteControlState::Connected)),
            "Connected"
        );
        assert_eq!(state_label(Some(&RemoteControlState::Running)), "Running");
        assert_eq!(
            state_label(Some(&RemoteControlState::Error("auth failed".into()))),
            "Error: auth failed"
        );
    }

    #[test]
    fn lookup_matches_the_project_root_of_a_nested_cwd() {
        let dir = std::env::temp_dir().join(format!("rulo-rc-lookup-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // Roots are canonical (macOS temp dirs sit behind a symlink).
        let dir = dir.canonicalize().unwrap();
        let nested = dir.join("repo/crates/app");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::create_dir_all(dir.join("repo/.git")).unwrap();
        let root = dir.join("repo");
        let mut v = view(RemoteControlState::Connected);
        v.root = root.clone();
        let views = vec![v];
        let mut roots = std::collections::HashMap::new();

        let (r, found) = lookup(&views, &mut roots, &nested);
        assert_eq!(r, root);
        assert!(found.is_some());

        let other = dir.join("elsewhere");
        std::fs::create_dir_all(&other).unwrap();
        let (r, found) = lookup(&views, &mut roots, &other);
        assert_eq!(r, other);
        assert!(found.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn active_count_counts_listed_services() {
        assert_eq!(active_count(&[]), 0);
        let views = vec![
            view(RemoteControlState::Connected),
            view(RemoteControlState::Error("x".into())),
        ];
        assert_eq!(active_count(&views), 2);
    }

    #[test]
    fn only_https_urls_open() {
        assert_eq!(
            openable_url("https://claude.ai/code?environment=e"),
            Some("https://claude.ai/code?environment=e")
        );
        assert_eq!(openable_url("http://claude.ai"), None);
        assert_eq!(openable_url("file:///etc/passwd"), None);
        assert_eq!(openable_url("-a Calculator"), None);
        assert_eq!(openable_url("https://x y"), None);
    }

    #[test]
    fn off_popover_explains_how_to_turn_it_on() {
        let rows = popover_rows("proj", None, false);
        assert_eq!(rows[0], Row::Title("proj".into()));
        assert_eq!(
            rows[1],
            Row::State {
                label: "Off".into(),
                tone: Tone::Off
            }
        );
        assert!(matches!(&rows[2], Row::Hint(h) if h.contains("Click")));
        assert_eq!(rows.len(), 3);
    }

    #[test]
    fn connected_popover_lists_capacity_url_and_console() {
        let mut v = view(RemoteControlState::Connected);
        v.capacity = Some((1, 32));
        v.url = Some("https://claude.ai/code?environment=e".into());
        v.console_tail = vec!["a".into(), "b".into()];

        let rows = popover_rows("p", Some(&v), false);
        assert!(rows.contains(&Row::Capacity("1/32".into())));
        assert!(rows.contains(&Row::OpenUrl("https://claude.ai/code?environment=e".into())));
        assert!(rows.contains(&Row::ConsoleToggle { expanded: false }));
        assert!(!rows.iter().any(|r| matches!(r, Row::Console(_))));

        let rows = popover_rows("p", Some(&v), true);
        assert!(rows.contains(&Row::ConsoleToggle { expanded: true }));
        assert_eq!(
            rows.last(),
            Some(&Row::Console(vec!["a".into(), "b".into()]))
        );
    }

    #[test]
    fn popover_skips_unknown_fields_and_unsafe_urls() {
        let mut v = view(RemoteControlState::Connecting);
        v.url = Some("javascript:alert(1)".into());
        let rows = popover_rows("p", Some(&v), false);
        assert!(
            !rows
                .iter()
                .any(|r| matches!(r, Row::Capacity(_) | Row::OpenUrl(_)))
        );
        assert!(rows.contains(&Row::ConsoleToggle { expanded: false }));
    }

    #[test]
    fn empty_console_shows_a_placeholder_line() {
        let v = view(RemoteControlState::Running);
        let rows = popover_rows("p", Some(&v), true);
        assert_eq!(
            rows.last(),
            Some(&Row::Console(vec!["(no output yet)".into()]))
        );
    }

    #[test]
    fn popover_stays_open_over_icon_bridge_and_card() {
        let icon = Rect::new(150.0, 100.0, 20.0, 20.0);
        let pop = Rect::new(268.0, 90.0, 220.0, 120.0);
        assert!(keeps_open((160.0, 110.0), icon, pop));
        assert!(keeps_open((220.0, 110.0), icon, pop), "bridge");
        assert!(keeps_open((300.0, 200.0), icon, pop), "card");
        assert!(keeps_open((266.0, 150.0), icon, pop), "card margin");
        assert!(!keeps_open((220.0, 300.0), icon, pop));
        assert!(!keeps_open((600.0, 110.0), icon, pop));
    }

    #[test]
    fn global_rows_mirror_the_active_services() {
        let mut v = view(RemoteControlState::Error("boom".into()));
        v.name = "alpha".into();
        let rows = global_rows(&[v.clone(), view(RemoteControlState::Connected)]);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].name, "alpha");
        assert_eq!(rows[0].label, "Error: boom");
        assert_eq!(rows[0].tone, Tone::Red);
        assert_eq!(rows[0].root, v.root);
        assert!(global_rows(&[]).is_empty());
    }

    #[test]
    fn popover_sizes_grow_with_the_console() {
        let narrow = popover_size(&popover_rows("p", None, false));
        let v = view(RemoteControlState::Running);
        let wide = popover_size(&popover_rows("p", Some(&v), true));
        assert!(wide.0 > narrow.0);
        assert!(global_size(&[], &[]).1 > 0.0);
    }

    #[test]
    fn mirror_clients_drive_live_tone_and_global_popover_size() {
        assert_eq!(global_tone(&[], 0), Tone::Off);
        assert_eq!(global_tone(&[], 1), Tone::Green);
        assert_eq!(
            global_tone(&[view(RemoteControlState::Connecting)], 0),
            Tone::Amber
        );
        assert_eq!(
            global_tone(&[view(RemoteControlState::Connecting)], 1),
            Tone::Green
        );
        let rows = global_rows(&[view(RemoteControlState::Connected)]);
        let mut ws = WorkspaceView {
            mirror_clients: 2,
            ..Default::default()
        };
        // A daemon that only counts its mirrors.
        let counted = mirror_rows(&ws, 0);
        assert_eq!(
            (counted[0].id, counted[0].detail.as_str()),
            (None, "2 connected")
        );
        ws.mirrors = ["Moshi (100.64.0.3)", ""]
            .into_iter()
            .zip(7..)
            .map(|(name, id)| MirrorView {
                id,
                name: name.into(),
                since: 1_000,
                sizes_panes: false,
            })
            .collect();
        let named = mirror_rows(&ws, 1_000 + 12 * 60);
        assert_eq!(named[0].name, "Moshi (100.64.0.3)");
        assert_eq!((named[0].id, named[0].detail.as_str()), (Some(7), "12 min"));
        assert_eq!(named[1].name, "Mirror");
        assert!(global_size(&rows, &named).1 > global_size(&rows, &[]).1);
    }

    #[test]
    fn says_since_when_a_device_is_connected() {
        for (secs, text) in [
            (0, "just now"),
            (59 * 60, "59 min"),
            (3 * 3600 + 5, "3 h"),
            (50 * 3600, "2 d"),
        ] {
            assert_eq!(connected_for(secs), text);
        }
    }
}
