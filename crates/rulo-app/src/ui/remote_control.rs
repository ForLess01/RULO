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
        Some(HitTarget::RemoteGlobal | HitTarget::RemoteCard | HitTarget::RemoteToggle(_))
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
        None => "Off".into(),
        Some(RemoteControlState::Connecting) => "Connecting".into(),
        Some(RemoteControlState::Connected) => "Connected".into(),
        Some(RemoteControlState::Running) => "Running".into(),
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
        rows.push(Row::Hint("Click the phone icon to turn it on".into()));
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
            lines.push(NO_OUTPUT.into());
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

fn card_style(dl: &mut DrawList, rect: Rect) {
    dl.rounded_rect(
        rect,
        8.0,
        Rgba::from_hex(0x181820).with_alpha(0.98),
        Rgba::from_hex(0x323240),
        1.0,
        None,
    );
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
    card_style(dl, rect);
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
                    "Capacity",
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
                    "Open in claude.ai",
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
                        "Hide console"
                    } else {
                        "Show console"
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

const GLOBAL_ROW_H: f32 = 26.0;
const GLOBAL_W: f32 = 250.0;

/// Size of the footer list popover.
pub(super) fn global_size(rows: &[GlobalRow]) -> (f32, f32) {
    let body = rows.len().max(1) as f32 * GLOBAL_ROW_H;
    (GLOBAL_W, 28.0 + body + POP_PAD * 0.5)
}

/// Draws the footer list of active services with an "Off" action per entry.
pub(super) fn draw_global_popover(
    dl: &mut DrawList,
    atlas: &mut GlyphAtlas,
    theme: &Theme,
    hits: &mut Vec<HitRegion>,
    rows: &[GlobalRow],
    rect: Rect,
    mouse: (f32, f32),
) {
    card_style(dl, rect);
    hits.push(HitRegion {
        rect,
        target: HitTarget::RemoteCard,
    });
    let clip = Some(rect);
    let x0 = rect.x + POP_PAD;
    dl.text_vcentered(
        atlas,
        x0,
        rect.y + 15.0,
        "Remote Control",
        FontFace::UiMedium,
        theme.text_primary,
        clip,
    );
    let mut y = rect.y + 28.0;
    if rows.is_empty() {
        dl.text_vcentered(
            atlas,
            x0,
            y + GLOBAL_ROW_H * 0.5,
            "No active services",
            FontFace::UiTiny,
            theme.text_muted,
            clip,
        );
        return;
    }
    for row in rows {
        let cy = y + GLOBAL_ROW_H * 0.5;
        let off = Rect::new(rect.x + rect.w - POP_PAD - 32.0, cy - 10.0, 32.0, 20.0);
        clickable(
            dl,
            hits,
            theme,
            mouse,
            off,
            rect,
            HitTarget::RemoteToggle(row.root.clone()),
        );
        dl.rounded_rect(off, 5.0, Rgba::TRANSPARENT, theme.border, 1.0, clip);
        dl.text_centered_in(
            atlas,
            off,
            "Off",
            FontFace::UiTiny,
            theme.text_secondary,
            clip,
        );
        dl.circle(x0 + 3.0, cy, 3.0, tone_color(theme, row.tone), clip);
        let label_w = atlas.measure_text(FontFace::UiTiny, &row.label).min(80.0);
        let name_w = (off.x - x0 - 14.0 - label_w - 14.0).max(30.0);
        dl.text_vcentered_truncated(
            atlas,
            x0 + 14.0,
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
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!(global_size(&[]).1 > 0.0);
    }
}
