//! What a phone shows: its home, the bar at the bottom, and cards that come up from it.

use super::*;
use crate::home::{Group, Home, body_rows};
use crate::overlay::{Menu, MenuItem, PHONE_HELP_ENTRIES};

const BTN_HINT: &str = "\x1b[0;48;2;27;27;35;38;2;156;158;170m";
const ACCENT_HINT: &str = "\x1b[0;48;2;217;119;87;38;2;58;30;20m";
const WARN_HINT: &str = "\x1b[0;48;2;245;158;11;38;2;66;42;4m";
const SHEET_TITLE: &str = "\x1b[0;1;48;2;27;27;35;38;2;236;236;241m";

/// The project and its state keep at least this much of the bar.
const MIN_LABEL_COLS: usize = 9;
const MAX_SHEET_COLS: usize = 64;

/// A button of the bar: its name, and a hint below when the bar has two rows.
struct Button {
    label: String,
    hint: String,
    styles: (&'static str, &'static str),
    action: StatusBarAction,
    /// Lower ones leave first when there is no room.
    priority: u8,
}

const PLAIN: (&str, &str) = (BTN_BG, BTN_HINT);
const ACCENT: (&str, &str) = (ACCENT_BG, ACCENT_HINT);
const WARN: (&str, &str) = (WARN_BG, WARN_HINT);

impl Button {
    fn new(
        label: impl Into<String>,
        hint: impl Into<String>,
        styles: (&'static str, &'static str),
        action: StatusBarAction,
        priority: u8,
    ) -> Self {
        Self {
            label: label.into(),
            hint: hint.into(),
            styles,
            action,
            priority,
        }
    }

    fn width(&self, rows: usize) -> usize {
        let hint = if rows > 1 { text_width(&self.hint) } else { 0 };
        text_width(&self.label).max(hint) + 2
    }

    fn text(&self, row: usize) -> (&'static str, &str) {
        match row {
            0 => (self.styles.0, &self.label),
            1 => (self.styles.1, &self.hint),
            _ => (self.styles.1, ""),
        }
    }
}

/// The rows of a bar being drawn from left to right.
struct Bar {
    rows: Vec<String>,
    col: usize,
    cols: usize,
    hits: Vec<StatusBarHit>,
}

impl Bar {
    fn new(cols: usize, rows: usize) -> Self {
        Self {
            rows: vec![String::new(); rows],
            col: 0,
            cols,
            hits: Vec::new(),
        }
    }

    fn space(&mut self, width: usize) {
        let width = width.min(self.cols - self.col);
        for row in &mut self.rows {
            row.push_str(BAR_BG);
            row.extend(std::iter::repeat_n(' ', width));
        }
        self.col += width;
    }

    fn button(&mut self, button: &Button, width: usize) {
        let width = width.min(self.cols - self.col);
        for (i, row) in self.rows.iter_mut().enumerate() {
            let (style, text) = button.text(i);
            row.push_str(style);
            row.push_str(&centered(text, width));
        }
        self.hits.push(StatusBarHit {
            col_start: self.col,
            col_end: self.col + width,
            action: button.action,
        });
        self.col += width;
    }

    fn finish(mut self) -> (Vec<String>, Vec<StatusBarHit>) {
        self.space(self.cols - self.col);
        for row in &mut self.rows {
            row.push_str("\x1b[0m");
        }
        (self.rows, self.hits)
    }
}

fn centered(text: &str, width: usize) -> String {
    let (text, used) = truncate_to_width(text, width);
    let left = (width - used) / 2;
    let right = width - used - left;
    format!("{}{text}{}", " ".repeat(left), " ".repeat(right))
}

/// `runs` over `fill`, exactly `cols` wide.
fn filled(runs: &[(&str, &str)], cols: usize, fill: &str) -> String {
    let mut out = String::new();
    let used = push_styled_runs(&mut out, runs, cols);
    out.push_str(fill);
    out.extend(std::iter::repeat_n(' ', cols - used));
    out.push_str("\x1b[0m");
    out
}

/// The bar at home: three buttons that share the width.
pub(super) fn home_bar(
    cols: usize,
    rows: usize,
    searching: bool,
    overlay: Option<&ActiveOverlay>,
) -> (Vec<String>, Vec<StatusBarHit>) {
    let menu_open = matches!(overlay, Some(ActiveOverlay::Menu(_)));
    let buttons = [
        Button::new(
            "+ New",
            "shell or agent",
            ACCENT,
            StatusBarAction::OpenLauncher,
            0,
        ),
        Button::new(
            if searching { "✕ Search" } else { "Search" },
            if searching { "clear" } else { "just type" },
            PLAIN,
            StatusBarAction::Search,
            0,
        ),
        Button::new(
            "⋯",
            "more",
            if menu_open { ACCENT } else { PLAIN },
            StatusBarAction::OpenMenu,
            0,
        ),
    ];
    let mut bar = Bar::new(cols, rows);
    // The last one says little and takes less.
    let last = (cols / 5).max(5).min(cols);
    let each = cols.saturating_sub(last + 2) / 2;
    for button in &buttons[..2] {
        bar.button(button, each);
        bar.space(1);
    }
    bar.button(&buttons[2], cols - bar.col);
    bar.finish()
}

/// The bar of a session: the way back, where you are, and what needs you elsewhere.
pub(super) fn session_bar(
    view: Option<&WorkspaceView>,
    (cols, rows): (usize, usize),
    prefix_pending: bool,
    scroll_offset: usize,
    question_hidden: bool,
    overlay: Option<&ActiveOverlay>,
) -> (Vec<String>, Vec<StatusBarHit>) {
    let mut bar = Bar::new(cols, rows);
    let session = view.and_then(|v| v.focused_session());
    let (all, waiting, ..) = view.map(|v| v.counts()).unwrap_or_default();
    // The session in front shows its own state.
    let here = session.is_some_and(|s| !s.archived && s.status.is_waiting());
    let waiting = waiting.saturating_sub(usize::from(here));

    let back = Button::new(
        "‹ Sessions",
        format!("{all} open"),
        PLAIN,
        StatusBarAction::OpenPicker,
        0,
    );
    let mut right = Vec::new();
    if question_hidden {
        let action = StatusBarAction::ShowQuestion;
        right.push(Button::new("Answer", "show", ACCENT, action, 95));
    }
    if scroll_offset > 0 {
        let action = StatusBarAction::ScrollToBottom;
        right.push(Button::new("↓", "end", ACCENT, action, 90));
    }
    if waiting > 0 {
        let label = format!("Next ▲{waiting}");
        let action = StatusBarAction::NextWaitingAgent;
        right.push(Button::new(label, "waiting", WARN, action, 100));
    }
    let menu_open = matches!(overlay, Some(ActiveOverlay::Menu(_)));
    right.push(Button::new(
        "⋯",
        "more",
        if menu_open { ACCENT } else { PLAIN },
        StatusBarAction::OpenMenu,
        80,
    ));

    let back_w = back.width(rows).min(cols);
    let width = |buttons: &[Button]| buttons.iter().map(|b| b.width(rows) + 1).sum::<usize>();
    while !right.is_empty() && back_w + MIN_LABEL_COLS + width(&right) > cols {
        let least = right.iter().map(|b| b.priority).min();
        right.retain(|b| Some(b.priority) != least);
    }

    bar.button(&back, back_w);
    let room = cols - back_w - width(&right);
    if prefix_pending {
        for (i, row) in bar.rows.iter_mut().enumerate() {
            let text = if i == 0 { " ^B + key" } else { "" };
            row.push_str(&filled(&[(ACCENT_BG, text)], room, ACCENT_BG));
        }
    } else {
        for (i, text) in label(session, room, rows).into_iter().enumerate() {
            bar.rows[i].push_str(&text);
        }
        // Next to the button that does the same, so a tap that falls short still works.
        bar.hits[0].col_end += room;
    }
    bar.col += room;
    for button in &right {
        bar.space(1);
        bar.button(button, button.width(rows));
    }
    bar.finish()
}

/// `text` in `room` columns, with an ellipsis when it does not fit.
fn clipped(text: &str, room: usize) -> String {
    if text_width(text) <= room {
        text.to_string()
    } else if room == 0 {
        String::new()
    } else {
        truncate_to_width(text, room - 1).0 + "…"
    }
}

fn label(session: Option<&SessionView>, cols: usize, rows: usize) -> Vec<String> {
    let Some(s) = session else {
        let mut out = vec![filled(&[(BAR_BG, " RULO")], cols, BAR_BG)];
        out.resize(rows, filled(&[], cols, BAR_BG));
        return out;
    };
    let shell = s.agent == AgentKind::Shell;
    let state_style = fg_on_bg(status_rgb(s.status, s.agent), BAR_BG_RGB, true);
    let name_style = fg_on_bg((236, 236, 241), BAR_BG_RGB, true);
    let muted = fg_on_bg((156, 158, 170), BAR_BG_RGB, false);
    let glyph = if shell {
        String::new()
    } else {
        format!("{} ", status_glyph(s.status))
    };
    let room = cols.saturating_sub(1);
    if rows == 1 {
        let name = clipped(&s.project, room.saturating_sub(text_width(&glyph)));
        let runs = [
            (BAR_BG, " "),
            (&*state_style, &*glyph),
            (&name_style, &name),
        ];
        return vec![filled(&runs, cols, BAR_BG)];
    }
    let name = clipped(&s.project, room);
    let state = match shell {
        true => filled(
            &[(BAR_BG, " "), (&muted, &clipped(s.display_title(), room))],
            cols,
            BAR_BG,
        ),
        false => filled(
            &[
                (BAR_BG, " "),
                (&state_style, &glyph),
                (&state_style, s.status.label()),
            ],
            cols,
            BAR_BG,
        ),
    };
    vec![
        filled(&[(BAR_BG, " "), (&name_style, &name)], cols, BAR_BG),
        state,
    ]
}

/// What the session asks, does, or is about.
fn summary(s: &SessionView) -> String {
    if let Some(question) = s.prompt.as_ref().and_then(|p| p.lines.last()) {
        return question.text.clone();
    }
    let detail = s.display_status_detail();
    let state = s.status.label();
    if s.agent == AgentKind::Shell {
        // An idle shell only says which one it is; where it stands tells more.
        let idle = detail.is_empty() || detail.eq_ignore_ascii_case(s.agent.display_name());
        return if idle {
            short_path(&s.cwd)
        } else {
            detail.into()
        };
    }
    if s.status.is_working() {
        return if detail.is_empty() { state } else { detail }.into();
    }
    if detail.is_empty() || detail.eq_ignore_ascii_case(state) {
        state.into()
    } else {
        format!("{state} · {detail}")
    }
}

fn short_path(path: &std::path::Path) -> String {
    match path.strip_prefix(rulo_core::home_dir()) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".into(),
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => path.display().to_string(),
    }
}

/// Fills `lines` with the list of sessions.
pub(super) fn draw_home(
    lines: &mut Vec<String>,
    view: Option<&WorkspaceView>,
    (cols, pane_rows): (usize, usize),
    home: &mut Home,
    frame_layout: &mut FrameLayout,
) {
    let entries = home.entries(view);
    let body = body_rows(pane_rows);
    let rows = Home::rows(&entries, body);
    home.list.clamp_selection(entries.len(), body, &rows);
    let list = &home.list;

    lines.push(home_header(view, cols, home, frame_layout));
    for vis in 0..body {
        let Some(row) = rows.get(list.scroll + vis) else {
            let text = match (vis, view) {
                (1, None) => "  Connecting…",
                (1, Some(_)) if entries.is_empty() => "  No sessions match",
                _ => "",
            };
            lines.push(filled(&[(CARD_MUTED, text)], cols, CARD_BG));
            continue;
        };
        let entry_idx = match row {
            PickerRow::Header { title, count } => {
                let needs_you = *title == Group::NeedsYou.title();
                let style = if needs_you { CARD_WARN } else { CARD_MUTED };
                let count = format!(" {count} ");
                let rule = "─".repeat(cols);
                let runs = [
                    (style, " "),
                    (style, title.as_str()),
                    (CARD_DIM, &count),
                    (CARD_BORDER, &rule),
                ];
                lines.push(filled(&runs, cols, CARD_BG));
                continue;
            }
            PickerRow::Session { entry_idx, .. }
            | PickerRow::Detail { entry_idx }
            | PickerRow::Space { entry_idx } => *entry_idx,
        };
        let (s, _) = entries[entry_idx];
        frame_layout.overlay_hits.push(OverlayHit {
            row: lines.len(),
            col_start: 0,
            col_end: cols,
            action: OverlayHitAction::SelectSession(s.pane_id.clone()),
        });
        if matches!(row, PickerRow::Space { .. }) {
            lines.push(filled(&[], cols, CARD_BG));
            continue;
        }
        let first = matches!(row, PickerRow::Session { .. });
        lines.push(home_row(s, first, entry_idx == list.selected, cols));
    }
    if pane_rows > 2 {
        let below = rows.len().saturating_sub(list.scroll + body);
        let text = match below {
            0 => String::new(),
            _ => " ▼ more below".into(),
        };
        lines.push(filled(&[(CARD_DIM, &text)], cols, CARD_BG));
    }
    lines.truncate(pane_rows);
}

fn home_header(
    view: Option<&WorkspaceView>,
    cols: usize,
    home: &Home,
    frame_layout: &mut FrameLayout,
) -> String {
    if home.searching || !home.list.filter.is_empty() {
        const CLEAR: &str = " ✕ ";
        let clear_at = cols.saturating_sub(text_width(CLEAR));
        frame_layout.overlay_hits.push(OverlayHit {
            row: 0,
            col_start: clear_at,
            col_end: cols,
            action: OverlayHitAction::ClearSearch,
        });
        let hint = if home.list.filter.is_empty() {
            " Project, agent or state"
        } else {
            ""
        };
        let field = [
            (CARD_ACCENT, " / "),
            (CARD_HEADER, home.list.filter.as_str()),
            (CARD_ACCENT, "▎"),
            (CARD_DIM, hint),
        ];
        return filled(&field, clear_at, CARD_BG)
            + &filled(&[(CARD_BTN, CLEAR)], cols - clear_at, "");
    }
    let (all, waiting, working, _) = view.map(|v| v.counts()).unwrap_or_default();
    let mut parts = Vec::new();
    if waiting > 0 {
        parts.push((CARD_WARN, format!("▲ {waiting} waiting ")));
    }
    if working > 0 {
        parts.push((CARD_MUTED, format!("● {working} working ")));
    }
    if parts.is_empty() && all > 0 {
        parts.push((CARD_MUTED, format!("{all} open ")));
    }
    let used = parts.iter().map(|(_, t)| text_width(t)).sum::<usize>();
    let gap = " ".repeat(cols.saturating_sub(5 + used));
    let mut runs = vec![(CARD_HEADER, " RULO"), (CARD_BG, &*gap)];
    runs.extend(parts.iter().map(|(style, text)| (*style, text.as_str())));
    filled(&runs, cols, CARD_BG)
}

fn home_row(s: &SessionView, first: bool, selected: bool, cols: usize) -> String {
    let (fill, muted, bg) = if selected {
        (CARD_SEL_BG, CARD_SEL_MUTED, CARD_SEL_RGB)
    } else {
        (CARD_BG, CARD_MUTED, CARD_BG_RGB)
    };
    let (bar, bar_style) = if selected {
        ("▎", CARD_SEL_ACCENT)
    } else {
        (" ", CARD_BG)
    };
    if !first {
        let style = if s.status.is_waiting() {
            fg_on_bg((245, 200, 120), bg, false)
        } else {
            muted.to_string()
        };
        let text = clipped(&summary(s), cols.saturating_sub(4));
        let runs = [(bar_style, bar), (fill, "  "), (&style, &text)];
        return filled(&runs, cols, fill);
    }
    let glyph = match s.agent {
        AgentKind::Shell => "❯ ".to_string(),
        _ => format!("{} ", status_glyph(s.status)),
    };
    let glyph_style = fg_on_bg(status_rgb(s.status, s.agent), bg, true);
    let name_style = fg_on_bg((244, 244, 248), bg, true);
    let agent = format!(" {} ", s.agent.display_name());
    let agent_style = fg_on_bg(agent_rgb(s.agent), bg, false);
    let title = match s.display_title() {
        "" => String::new(),
        title if title == s.project || title == s.agent.display_name() => String::new(),
        title => format!(" · {title}"),
    };
    let left = cols.saturating_sub(text_width(&agent));
    let project = clipped(&s.project, left.saturating_sub(3));
    let title = clipped(&title, left.saturating_sub(3 + text_width(&project)));
    let title = if text_width(&title) > 4 {
        title
    } else {
        String::new()
    };
    let runs = [
        (bar_style, bar),
        (&*glyph_style, &*glyph),
        (&name_style, &project),
        (muted, &title),
    ];
    filled(&runs, left, fill) + &filled(&[(&agent_style, &agent)], cols - left, fill)
}

/// A row of a sheet.
struct SheetItem {
    glyph: &'static str,
    rgb: (u8, u8, u8),
    label: String,
    detail: String,
    action: Option<OverlayHitAction>,
}

/// Draws `overlay` as a sheet that comes up from the bar.
pub(super) fn draw_sheet(
    lines: &mut [String],
    view: Option<&WorkspaceView>,
    cols: usize,
    overlay: &mut ActiveOverlay,
    frame_layout: &mut FrameLayout,
) {
    const NEUTRAL: (u8, u8, u8) = (161, 161, 170);
    const RED: (u8, u8, u8) = (248, 113, 113);
    match overlay {
        ActiveOverlay::Launcher(launcher) => {
            let items: Vec<_> = launcher
                .items()
                .iter()
                .map(|item| {
                    let (glyph, rgb) = launcher_glyph(*item);
                    SheetItem {
                        glyph,
                        rgb,
                        label: item.label().into(),
                        detail: match item.subtitle() {
                            same if same == item.label() => "Coding agent".into(),
                            subtitle => subtitle.into(),
                        },
                        action: Some(OverlayHitAction::Launch(*item)),
                    }
                })
                .collect();
            let project = view
                .and_then(|v| v.focused_session())
                .map_or("RULO", |s| s.project.as_str());
            let title = format!("New in {project}");
            let step = Sheet::step(lines.len(), items.len());
            launcher.clamp_scroll(Sheet::visible(lines.len(), items.len(), step));
            let selected = Some(launcher.selected);
            sheet(
                lines,
                cols,
                &title,
                &items,
                selected,
                launcher.scroll,
                frame_layout,
            );
        }
        ActiveOverlay::Menu(Menu {
            items: entries,
            selected,
            scroll,
        }) => {
            let items: Vec<_> = entries
                .iter()
                .map(|item| SheetItem {
                    glyph: menu_glyph(*item),
                    rgb: if *item == MenuItem::Close {
                        RED
                    } else {
                        NEUTRAL
                    },
                    label: item.label().into(),
                    detail: item.subtitle().into(),
                    action: Some(OverlayHitAction::Menu(*item)),
                })
                .collect();
            let step = Sheet::step(lines.len(), items.len());
            let visible = Sheet::visible(lines.len(), items.len(), step);
            *scroll = (*scroll).min(items.len() - visible.min(items.len()));
            let title = match view.and_then(|v| v.focused_session()) {
                Some(s) if entries.contains(&MenuItem::Close) => s.project.as_str(),
                _ => "RULO",
            };
            sheet(
                lines,
                cols,
                title,
                &items,
                Some(*selected),
                *scroll,
                frame_layout,
            );
        }
        ActiveOverlay::ConfirmClose { pane_id, label } => {
            let items = [
                SheetItem {
                    glyph: "✕",
                    rgb: RED,
                    label: "Close session".into(),
                    detail: "What runs in it will end".into(),
                    action: Some(OverlayHitAction::ConfirmClose(pane_id.clone())),
                },
                SheetItem {
                    glyph: "‹",
                    rgb: NEUTRAL,
                    label: "Cancel".into(),
                    detail: "Keep it open".into(),
                    action: Some(OverlayHitAction::Dismiss),
                },
            ];
            let title = format!("Close {label}?");
            sheet(lines, cols, &title, &items, None, 0, frame_layout);
        }
        ActiveOverlay::Help { scroll } => {
            let items: Vec<_> = PHONE_HELP_ENTRIES
                .iter()
                .map(|(label, detail)| SheetItem {
                    glyph: "·",
                    rgb: ACCENT_BG_RGB,
                    label: (*label).into(),
                    detail: (*detail).into(),
                    action: None,
                })
                .collect();
            let step = Sheet::step(lines.len(), items.len());
            let visible = Sheet::visible(lines.len(), items.len(), step);
            *scroll = (*scroll).min(items.len() - visible.min(items.len()));
            sheet(lines, cols, "Help", &items, None, *scroll, frame_layout);
        }
        ActiveOverlay::Briefing(card) => {
            let lines_of = card.lines.iter().map(|(kind, text)| SheetItem {
                glyph: "·",
                rgb: ACCENT_BG_RGB,
                label: text.clone(),
                detail: (*kind).into(),
                action: None,
            });
            let mut items: Vec<_> = lines_of.collect();
            items.push(SheetItem {
                glyph: "✕",
                rgb: NEUTRAL,
                label: "Close".into(),
                detail: "Go on in the session".into(),
                action: Some(OverlayHitAction::Dismiss),
            });
            let visible = sheet_rows(lines.len(), items.len());
            card.scroll = card.scroll.min(items.len() - visible.min(items.len()));
            let title = card.title();
            sheet(lines, cols, &title, &items, None, card.scroll, frame_layout);
        }
        // The list is a place of its own on a phone.
        ActiveOverlay::Picker(_) => {}
    }
}

fn menu_glyph(item: MenuItem) -> &'static str {
    match item {
        MenuItem::New => "+",
        MenuItem::Copy => "≡",
        MenuItem::NextPane => "›",
        MenuItem::ShowSplits => "⊞",
        MenuItem::OnePane => "▢",
        MenuItem::Split => "=",
        MenuItem::Close => "✕",
        MenuItem::Help => "?",
        MenuItem::Disconnect => "←",
    }
}

struct Sheet;

impl Sheet {
    /// Rows of each item: two when they all fit, or when the screen is tall anyway.
    fn step(pane_rows: usize, items: usize) -> usize {
        if items * 2 < pane_rows || pane_rows >= 16 {
            2
        } else {
            1
        }
    }

    fn visible(pane_rows: usize, items: usize, step: usize) -> usize {
        (pane_rows.saturating_sub(1) / step).clamp(1, items.max(1))
    }
}

/// How many items a sheet shows at once, to scroll it.
pub(crate) fn sheet_rows(pane_rows: usize, items: usize) -> usize {
    Sheet::visible(pane_rows, items, Sheet::step(pane_rows, items))
}

fn sheet(
    lines: &mut [String],
    cols: usize,
    title: &str,
    items: &[SheetItem],
    selected: Option<usize>,
    scroll: usize,
    frame_layout: &mut FrameLayout,
) {
    let step = Sheet::step(lines.len(), items.len());
    let visible = Sheet::visible(lines.len(), items.len(), step);
    let width = cols.min(MAX_SHEET_COLS);
    let left = (cols - width) / 2;
    let height = 1 + visible * step;
    let top = lines.len().saturating_sub(height);
    frame_layout.overlay_card = Some((left, top, width, height));

    let mut put = |row: usize, text: String| {
        if let Some(line) = lines.get_mut(row) {
            *line = overlay_full_row(left, &text, cols - left - width);
        }
    };
    const DISMISS: &str = " ✕ ";
    let below = items.len() - scroll - visible;
    let more = match (scroll > 0, below > 0) {
        (false, false) => "",
        (true, false) => "▲ more ",
        (false, true) => "▼ more ",
        (true, true) => "▲▼ more ",
    };
    let tail = text_width(more) + text_width(DISMISS);
    let title = format!(" {title}");
    put(
        top,
        filled(&[(SHEET_TITLE, &title)], width - tail, SHEET_TITLE)
            + &filled(&[(BTN_HINT, more), (SHEET_TITLE, DISMISS)], tail, ""),
    );
    frame_layout.overlay_hits.push(OverlayHit {
        row: top,
        col_start: left + width - text_width(DISMISS),
        col_end: left + width,
        action: OverlayHitAction::Dismiss,
    });

    for (i, item) in items.iter().enumerate().skip(scroll).take(visible) {
        let selected = selected == Some(i);
        let (fill, muted, bg) = if selected {
            (CARD_SEL_BG, CARD_SEL_MUTED, CARD_SEL_RGB)
        } else {
            (CARD_BG, CARD_MUTED, CARD_BG_RGB)
        };
        let glyph = format!(" {} ", item.glyph);
        let glyph_style = fg_on_bg(item.rgb, bg, true);
        let label_style = fg_on_bg((244, 244, 248), bg, true);
        let row = top + 1 + (i - scroll) * step;
        if step == 2 {
            let runs = [(&*glyph_style, &*glyph), (&label_style, &item.label)];
            put(row, filled(&runs, width, fill));
            let runs = [(muted, "   "), (muted, &*item.detail)];
            put(row + 1, filled(&runs, width, fill));
        } else {
            let label = format!("{:<20} ", item.label);
            let runs = [
                (&*glyph_style, &*glyph),
                (&label_style, &label),
                (muted, &item.detail),
            ];
            put(row, filled(&runs, width, fill));
        }
        if let Some(action) = &item.action {
            for row in row..row + step {
                frame_layout.overlay_hits.push(OverlayHit {
                    row,
                    col_start: left,
                    col_end: left + width,
                    action: action.clone(),
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::SplitViewMode;
    use crate::overlay::QuickLauncher;
    use crate::render::question::tests::asking;
    use crate::render::tests::strip_escapes;
    use std::time::Instant;

    const SIZES: [(usize, usize); 5] = [(46, 40), (38, 19), (32, 24), (59, 9), (100, 16)];

    /// Every row of the screen, as text, and what can be tapped.
    fn screen(
        view: &WorkspaceView,
        (cols, rows): (usize, usize),
        renderer: &mut Renderer,
        overlay: Option<ActiveOverlay>,
    ) -> (Vec<String>, FrameLayout) {
        let (pane_cols, pane_rows) = pane_size(cols, rows);
        let layout = ScreenLayout::compute(Some(view), pane_cols, pane_rows, SplitViewMode::Auto);
        let (_, frame) = renderer.render(Some(view), &layout, cols, rows, false, &mut { overlay });
        let lines = renderer.prev_rows.iter();
        (lines.map(|l| strip_escapes(l)).collect(), frame)
    }

    fn at_home(view: &WorkspaceView) -> Renderer {
        let mut renderer = Renderer::default();
        renderer.home.open(Some(view), Instant::now());
        renderer
    }

    fn two_sessions() -> WorkspaceView {
        let mut view = asking(40);
        view.sessions[0].project = "api-gateway".into();
        view.sessions[1].project = "storefront".into();
        view.sessions[1].status = AgentStatus::Working;
        view.sessions[1].status_detail = "Running tests".into();
        view
    }

    #[test]
    fn home_says_who_asks_what_and_both_rows_open_it() {
        let view = two_sessions();
        let (lines, frame) = screen(&view, (46, 40), &mut at_home(&view), None);
        assert!(lines[0].contains("RULO") && lines[0].contains("▲ 1 waiting"));
        assert!(lines[1].contains("Needs you 1"), "{}", lines[1]);
        assert!(lines[2].contains("▲ api-gateway") && lines[2].contains("Claude"));
        assert!(lines[3].contains("Do you want to proceed?"), "{}", lines[3]);
        assert!(lines[5].contains("Working 1"));
        assert!(lines[7].contains("Running tests"));
        let open = OverlayHitAction::SelectSession("p1".into());
        let rows: Vec<_> = frame
            .overlay_hits
            .iter()
            .filter(|h| h.action == open)
            .collect();
        assert_eq!(rows.iter().map(|h| h.row).collect::<Vec<_>>(), [2, 3, 4]);
        assert!(rows.iter().all(|h| (h.col_start, h.col_end) == (0, 46)));
        // Nothing is answered from here.
        assert!(frame.question_hits.is_empty());
        let bar: Vec<_> = frame.status_hits.iter().map(|h| h.action).collect();
        use StatusBarAction::*;
        assert_eq!(bar, [OpenLauncher, Search, OpenMenu]);
    }

    #[test]
    fn an_idle_shell_says_where_it_is() {
        let mut view = two_sessions();
        let shell = &mut view.sessions[1];
        shell.agent = AgentKind::Shell;
        shell.status = AgentStatus::Idle;
        shell.status_detail = "zsh".into();
        shell.cwd = rulo_core::home_dir().join("work/storefront");
        assert_eq!(summary(shell), "~/work/storefront");
        shell.status_detail = "npm test".into();
        assert_eq!(summary(shell), "npm test");
    }

    #[test]
    fn a_session_has_its_way_back_on_the_left_and_next_only_when_it_helps() {
        let mut view = two_sessions();
        let (lines, frame) = screen(&view, (46, 40), &mut Renderer::default(), None);
        assert!(lines[38].contains("‹ Sessions") && lines[38].contains("api-gateway"));
        assert!(lines[39].contains("2 open") && lines[39].contains("Waiting"));
        assert!(
            !lines[38].contains("Next"),
            "only this one waits: {}",
            lines[38]
        );
        assert_eq!(frame.status_hits[0].action, StatusBarAction::OpenPicker);
        assert_eq!(frame.status_hits[0].col_start, 0);
        assert!(!frame.question_hits.is_empty(), "the answers show here");

        view.sessions[1].status = AgentStatus::Blocked;
        let (lines, frame) = screen(&view, (46, 40), &mut Renderer::default(), None);
        assert!(lines[38].contains("Next ▲1"), "{}", lines[38]);
        let next = StatusBarAction::NextWaitingAgent;
        assert!(frame.status_hits.iter().any(|h| h.action == next));
    }

    #[test]
    fn answers_also_show_on_a_phone_on_its_side() {
        let view = two_sessions();
        let answers = |size| {
            let (_, frame) = screen(&view, size, &mut Renderer::default(), None);
            !frame.question_hits.is_empty()
        };
        assert!(answers((105, 21)));
        assert!(!answers((105, 40)), "a computer keeps the agent's own menu");
    }

    #[test]
    fn urgent_buttons_stay_on_the_narrowest_bar() {
        let mut view = two_sessions();
        view.sessions[1].status = AgentStatus::Blocked;
        let size = (38, 1);
        let (rows, hits) = session_bar(Some(&view), size, false, 42, true, None);
        assert_eq!(text_width(&strip_escapes(&rows[0])), 38);
        let has = |action| hits.iter().any(|h| h.action == action);
        assert!(has(StatusBarAction::OpenPicker) && has(StatusBarAction::NextWaitingAgent));
    }

    #[test]
    fn everything_fits_every_phone() {
        let mut view = two_sessions();
        view.sessions[0].project = "a-very-long-project-name-that-never-fits".into();
        view.sessions[1].project = "日本語のプロジェクト名はとても長いです".into();
        let menu = Menu::in_session(&ScreenLayout::compute(None, 40, 20, SplitViewMode::Auto));
        let overlays = [
            None,
            Some(ActiveOverlay::Launcher(QuickLauncher::default())),
            Some(ActiveOverlay::Menu(menu)),
            Some(ActiveOverlay::Help { scroll: 99 }),
            Some(ActiveOverlay::confirm_close(&view.sessions[0])),
        ];
        for size in SIZES {
            for overlay in &overlays {
                for mut renderer in [Renderer::default(), at_home(&view)] {
                    renderer.home.searching = true;
                    let (lines, frame) = screen(&view, size, &mut renderer, overlay.clone());
                    assert_eq!(lines.len(), size.1, "{size:?} {overlay:?}");
                    if renderer.home.is_open() {
                        for line in &lines {
                            assert_eq!(text_width(line), size.0, "{size:?} {line:?}");
                        }
                    }
                    for hit in &frame.overlay_hits {
                        assert!(hit.row < size.1 && hit.col_end <= size.0);
                        assert!(hit.col_start < hit.col_end);
                    }
                    if overlay.is_some() {
                        // The list below a card cannot be tapped through it.
                        let under =
                            |h: &OverlayHit| matches!(h.action, OverlayHitAction::SelectSession(_));
                        assert!(!frame.overlay_hits.iter().any(under));
                    }
                }
            }
        }
    }

    #[test]
    fn the_last_item_of_a_card_can_be_reached_on_a_short_screen() {
        let view = two_sessions();
        let launcher = QuickLauncher {
            selected: 7,
            ..Default::default()
        };
        let overlay = Some(ActiveOverlay::Launcher(launcher));
        let (_, frame) = screen(&view, (56, 8), &mut Renderer::default(), overlay);
        let last = OverlayHitAction::Launch(LauncherItem::SplitHorizontal);
        assert!(frame.overlay_hits.iter().any(|h| h.action == last));
    }
}
