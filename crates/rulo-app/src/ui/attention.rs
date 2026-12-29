//! Marks for the sessions that need the user, and the balloon that answers one of them from the
//! sidebar.

use super::*;
use rulo_agents::PendingPrompt;
use std::collections::HashMap;

/// How long a new alert moves. After that its mark stays still, so waiting costs no redraws.
const PULSE_SECS: f32 = 4.8;
const PULSE_PERIOD: f32 = 1.2;
/// How long a balloon stays when the pointer asked for it.
const HOVER_SECS: f32 = 3.0;
/// A balloon can appear under a click meant for something else; its buttons wait this long.
const ARM_SECS: f32 = 0.6;

/// What the user has not dealt with yet. Times are on the clock of `anim_time_secs`.
#[derive(Debug, Clone, Default)]
pub struct Attention {
    /// When each session last called for attention.
    alerts: HashMap<String, f32>,
    /// Sessions that finished or failed since the user last looked at them.
    unseen: HashSet<String>,
    /// Questions already shown in a balloon or in the focused pane.
    offered: HashMap<String, u64>,
    balloon: Option<Balloon>,
    /// How long a balloon stays, or `None` when the user turned them off.
    balloon_secs: Option<f32>,
}

/// A question shown next to its session. When its time is up it only goes away: nothing is
/// answered.
#[derive(Debug, Clone, PartialEq)]
pub struct Balloon {
    pub pane: String,
    pub menu: u64,
    opened: f32,
    left: f32,
    total: f32,
    ticked: f32,
    /// Opened for the pointer, not by itself.
    peeked: bool,
    /// The pointer came to it. One that was already there does not stop the clock.
    touched: bool,
}

impl Balloon {
    /// Part of its time still left, from 1 to 0.
    fn remaining(&self) -> f32 {
        (self.left / self.total).clamp(0.0, 1.0)
    }
}

impl Attention {
    /// `seen` means the user was looking at the session when it happened.
    pub fn alert(&mut self, pane: &str, now: f32, seen: bool) {
        self.alerts.insert(pane.to_owned(), now);
        if !seen {
            self.unseen.insert(pane.to_owned());
        }
    }

    /// Moves every pending mark again, for a user who comes back to the window.
    pub fn replay(&mut self, view: &WorkspaceView, now: f32) {
        for s in view.sessions.iter().filter(|s| !s.archived) {
            if s.status == AgentStatus::Blocked || self.unseen.contains(&s.pane_id) {
                self.alerts.insert(s.pane_id.clone(), now);
            }
        }
    }

    /// Follows the sessions: forgets what is over and offers the next question. `looking` means
    /// the window has the keyboard; `balloon_secs` is how long a balloon stays, if they are on.
    pub fn sync(
        &mut self,
        view: &WorkspaceView,
        looking: bool,
        balloon_secs: Option<f32>,
        now: f32,
    ) {
        self.balloon_secs = balloon_secs;
        let live = |id: &str| view.session(id).filter(|s| !s.archived);
        let menu_of = |id: &str| live(id).and_then(|s| s.prompt.as_ref()).map(|p| p.menu);
        self.alerts.retain(|id, _| live(id).is_some());
        self.unseen
            .retain(|id| live(id).is_some_and(|s| s.status != AgentStatus::Working));
        self.offered.retain(|id, menu| menu_of(id) == Some(*menu));

        let focused = view.focused_pane_id();
        if let Some(id) = focused {
            if looking {
                self.unseen.remove(id);
            }
            if let Some(menu) = menu_of(id) {
                self.offered.insert(id.to_owned(), menu);
            }
        }
        if self
            .balloon
            .as_ref()
            .is_some_and(|b| focused == Some(b.pane.as_str()) || menu_of(&b.pane) != Some(b.menu))
        {
            self.balloon = None;
        }
        let Some(secs) = balloon_secs else {
            self.balloon = None;
            // Turned on again, they start with whatever is still waiting.
            self.offered.clear();
            return;
        };
        if self.balloon.is_none() {
            let next = questions(view)
                .filter(|(s, p)| self.offered.get(&s.pane_id) != Some(&p.menu))
                .max_by(|(a, _), (b, _)| a.elapsed_secs.total_cmp(&b.elapsed_secs));
            if let Some((s, p)) = next {
                self.open(&s.pane_id, p.menu, secs, now);
            }
        }
    }

    fn open(&mut self, pane: &str, menu: u64, secs: f32, now: f32) {
        // One that opened by itself comes back after a look at another session.
        if let Some(old) = self.balloon.take()
            && !old.peeked
        {
            self.offered.remove(&old.pane);
        }
        self.offered.insert(pane.to_owned(), menu);
        self.balloon = Some(Balloon {
            pane: pane.to_owned(),
            menu,
            opened: now,
            left: secs,
            total: secs,
            ticked: now,
            peeked: false,
            touched: false,
        });
    }

    fn open_peeked(&mut self, pane: &str, menu: u64, now: f32) {
        self.open(pane, menu, HOVER_SECS, now);
        if let Some(b) = &mut self.balloon {
            b.peeked = true;
            b.touched = true;
        }
    }

    /// Shows the question of the session under the pointer. Returns whether it just opened.
    pub fn peek(&mut self, view: &WorkspaceView, pane: &str, now: f32) -> bool {
        if self.balloon.as_ref().is_some_and(|b| b.pane == pane) {
            self.touch();
            return false;
        }
        if self.balloon_secs.is_none() {
            return false;
        }
        let found = questions(view).find(|(s, _)| s.pane_id == pane);
        if let Some((_, p)) = found {
            self.open_peeked(pane, p.menu, now);
        }
        found.is_some()
    }

    /// Shows the oldest question again. Returns whether there is one.
    pub fn recall(&mut self, view: &WorkspaceView, now: f32) -> bool {
        let oldest =
            questions(view).max_by(|(a, _), (b, _)| a.elapsed_secs.total_cmp(&b.elapsed_secs));
        if let (None, Some((s, p)), Some(secs)) = (&self.balloon, oldest, self.balloon_secs) {
            self.open(&s.pane_id, p.menu, secs, now);
        }
        self.balloon.is_some()
    }

    /// The pointer moved over the balloon or its session.
    pub fn touch(&mut self) {
        if let Some(b) = &mut self.balloon {
            b.touched = true;
        }
    }

    pub fn touched(&self) -> bool {
        self.balloon.as_ref().is_some_and(|b| b.touched)
    }

    /// Counts the balloon's time down unless it is `held`. Returns whether it just ran out.
    pub fn tick(&mut self, now: f32, held: bool) -> bool {
        let Some(b) = &mut self.balloon else {
            return false;
        };
        // Frames stop while the window is hidden, and that time does not count.
        let dt = (now - b.ticked).clamp(0.0, 0.6);
        b.ticked = now;
        if !held {
            b.left -= dt;
        }
        let over = b.left <= 0.0;
        if over {
            self.balloon = None;
        }
        over
    }

    pub fn balloon(&self) -> Option<&Balloon> {
        self.balloon.as_ref()
    }

    pub fn close_balloon(&mut self) -> bool {
        self.balloon.take().is_some()
    }

    /// Whether the balloon has been on screen long enough to be clicked on purpose.
    pub fn armed(&self, now: f32) -> bool {
        let balloon = self.balloon.as_ref();
        balloon.is_some_and(|b| now - b.opened >= ARM_SECS)
    }

    /// Whether this exact question is the one on screen, and can be answered already.
    pub fn can_answer(&self, pane: &str, menu: u64, now: f32) -> bool {
        let balloon = self.balloon.as_ref();
        self.armed(now) && balloon.is_some_and(|b| b.pane == pane && b.menu == menu)
    }

    pub(super) fn mark(
        &self,
        theme: &Theme,
        s: &SessionView,
        now: f32,
        still: bool,
    ) -> Option<Mark> {
        let (rank, color) = match s.status {
            AgentStatus::Blocked => (3, theme.status_waiting),
            AgentStatus::Failed | AgentStatus::RateLimited => (2, theme.status_failed),
            AgentStatus::Working => return None,
            _ => (1, theme.status_done),
        };
        let pending = s.status == AgentStatus::Blocked || self.unseen.contains(&s.pane_id);
        let age = self
            .alerts
            .get(&s.pane_id)
            .map(|at| now - at)
            .filter(|age| !still && (0.0..PULSE_SECS).contains(age));
        let pulse = age.map_or(0.0, |age| {
            let wave = 0.5 - 0.5 * (age / PULSE_PERIOD * std::f32::consts::TAU).cos();
            wave * (1.0 - age / PULSE_SECS)
        });
        (pending || age.is_some()).then_some(Mark {
            rank,
            color,
            pulse,
            pending,
            moving: age.is_some(),
        })
    }
}

/// Sessions with a question that can be answered here, other than the one in front of the user.
fn questions(view: &WorkspaceView) -> impl Iterator<Item = (&SessionView, &PendingPrompt)> {
    let focused = view.focused_pane_id();
    view.sessions
        .iter()
        .filter(move |s| !s.archived && focused != Some(s.pane_id.as_str()))
        .filter_map(|s| s.prompt.as_ref().map(|p| (s, p)))
}

/// How a session that needs the user stands out.
#[derive(Debug, Clone, Copy)]
pub(super) struct Mark {
    rank: u8,
    pub color: Rgba,
    /// From 0 at rest to 1 at the top of a beat.
    pulse: f32,
    /// It stays after the movement ends.
    pub pending: bool,
    pub moving: bool,
}

impl Mark {
    pub fn fill(&self) -> Rgba {
        let rest = if self.pending { 0.10 } else { 0.0 };
        self.color.with_alpha(rest + 0.14 * self.pulse)
    }

    pub fn line(&self) -> Rgba {
        let rest = if self.pending { 0.32 } else { 0.0 };
        self.color.with_alpha(rest + 0.55 * self.pulse)
    }

    /// The most urgent of two marks, moving if either does.
    pub fn stronger(self, other: Mark) -> Mark {
        let key = |m: &Mark| (m.pending, m.rank);
        let mut top = if key(&other) > key(&self) {
            other
        } else {
            self
        };
        top.moving = self.moving || other.moving;
        top
    }
}

/// The mark of a whole tab: that of its most urgent pane.
pub(super) fn tab_mark(
    view: &WorkspaceView,
    chrome: &UiChromeState,
    theme: &Theme,
    tab: &rulo_core::ipc::TabView,
    now: f32,
    still: bool,
) -> Option<Mark> {
    tab.root
        .pane_ids()
        .iter()
        .filter_map(|id| view.session(id))
        .filter_map(|s| chrome.attention.mark(theme, s, now, still))
        .reduce(Mark::stronger)
}

/// Breaks `text` into lines of at most `max_w`, at spaces when it can. Every space is kept, since
/// in a command they matter.
pub(super) fn wrap_text(
    atlas: &mut GlyphAtlas,
    face: FontFace,
    text: &str,
    max_w: f32,
) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split_inclusive(' ') {
        let joined = format!("{line}{word}");
        if atlas.measure_text(face, joined.trim_end()) <= max_w {
            line = joined;
            continue;
        }
        if !line.trim().is_empty() {
            lines.push(std::mem::take(&mut line));
        }
        for ch in word.chars() {
            line.push(ch);
            if line.chars().count() > 1 && atlas.measure_text(face, line.trim_end()) > max_w {
                line.pop();
                lines.push(std::mem::replace(&mut line, ch.to_string()));
            }
        }
    }
    if !line.trim().is_empty() {
        lines.push(line);
    }
    lines
}

/// A stretch of the outline of a rounded rectangle.
#[derive(Debug, Clone, Copy, PartialEq)]
enum OutlinePiece {
    Line(Rect),
    /// Corner centre, start angle and sweep, clockwise from 12 o'clock.
    Arc(f32, f32, f32, f32),
}

/// The first `part` (0 to 1) of an outline, clockwise from the middle of its top edge.
fn outline_part(r: Rect, radius: f32, stroke: f32, part: f32) -> Vec<OutlinePiece> {
    use std::f32::consts::FRAC_PI_2;
    let (w, h) = (r.w - radius * 2.0, r.h - radius * 2.0);
    let corner = FRAC_PI_2 * radius;
    let half = stroke * 0.5;
    let (x0, y0, x1, y1) = (
        r.x + radius,
        r.y + radius,
        r.x + radius + w,
        r.y + radius + h,
    );
    let mut left = part.clamp(0.0, 1.0) * (2.0 * (w + h) + 4.0 * corner);
    let mut out = Vec::new();
    let sides = [
        (w * 0.5, None),
        (h, Some((x1, y0))),
        (w, Some((x1, y1))),
        (h, Some((x0, y1))),
        (w * 0.5, Some((x0, y0))),
    ];
    for (i, (len, corner_before)) in sides.into_iter().enumerate() {
        if let Some((cx, cy)) = corner_before {
            let run = left.min(corner);
            if run <= 0.0 {
                break;
            }
            let start = (i - 1) as f32 * FRAC_PI_2;
            out.push(OutlinePiece::Arc(cx, cy, start, run / radius));
            left -= run;
        }
        let run = left.min(len);
        if run <= 0.0 {
            break;
        }
        out.push(OutlinePiece::Line(match i {
            0 => Rect::new(x0 + w * 0.5, r.y - half, run, stroke),
            1 => Rect::new(r.x + r.w - half, y0, stroke, run),
            2 => Rect::new(x1 - run, r.y + r.h - half, run, stroke),
            3 => Rect::new(r.x - half, y1 - run, stroke, run),
            _ => Rect::new(x0, r.y - half, run, stroke),
        }));
        left -= run;
    }
    out
}

/// Where a session shows in the sidebar: its row, or its project's header when it is folded.
fn sidebar_anchor(f: &Frame<'_>, s: &SessionView) -> Rect {
    let space = f
        .inp
        .view
        .tabs
        .iter()
        .find(|t| t.id == s.tab_id)
        .map(|t| t.space_id.as_str());
    let find = |want: &dyn Fn(&HitTarget) -> bool| {
        let hit = f.hits.iter().find(|h| want(&h.target));
        hit.map(|h| h.rect)
    };
    find(&|t| {
        matches!(t, HitTarget::SessionRow(id) | HitTarget::ActivityRow(id) if *id == s.pane_id)
    })
    .or_else(|| find(&|t| matches!(t, HitTarget::SelectProject(id) if Some(id.as_str()) == space)))
    .unwrap_or_else(|| {
        let list = f.sidebar_list_rect;
        list.map_or(Rect::new(0.0, TOPBAR_H, f.sidebar_w, 40.0), |r| {
            Rect::new(r.x, r.y, r.w, 40.0)
        })
    })
}

const BALLOON_W: f32 = 340.0;
const PAD: f32 = 14.0;
const TAIL: f32 = 7.0;
const LINE_H: f32 = 16.0;
const DETAIL_H: f32 = 14.0;
/// Lines of context a balloon shows before it sends the user to the chat for the rest.
const MAX_BODY_LINES: usize = 10;

pub(super) fn draw_balloon(f: &mut Frame<'_>) {
    let chrome = f.inp.chrome;
    let view = f.inp.view;
    let Some(balloon) = chrome.attention.balloon().filter(|_| !f.inp.settings_open) else {
        return;
    };
    let Some((s, prompt)) = view
        .session(&balloon.pane)
        .and_then(|s| Some((s, s.prompt.as_ref()?)))
        .filter(|(_, p)| p.menu == balloon.menu)
    else {
        return;
    };
    let anchor = sidebar_anchor(f, s);
    let (mx, my) = (f.mx, f.my);
    let icons = f.inp.icons;
    let window_theme = f.inp.theme;
    let armed = chrome
        .attention
        .can_answer(&balloon.pane, balloon.menu, f.inp.anim_time_secs);
    let others = questions(view)
        .filter(|(o, _)| o.pane_id != s.pane_id)
        .count();
    let dl = &mut *f.inp.dl;
    let atlas = &mut *f.inp.atlas;

    let x = f.sidebar_w + TAIL + 5.0;
    let w = BALLOON_W.min(f.inp.width - x - 8.0).max(200.0);
    let inner = w - PAD * 2.0;

    let (question, context) = match prompt.lines.split_last() {
        Some((last, rest)) => (last.text.as_str(), rest),
        None => (review_reason(s), &[][..]),
    };
    let question = wrap_text(atlas, FontFace::UiMedium, question, inner);
    let buttons: Vec<(Vec<String>, Vec<String>)> = prompt
        .options
        .iter()
        .map(|o| {
            (
                wrap_text(atlas, FontFace::UiSmall, &o.label, inner - 20.0),
                wrap_text(atlas, FontFace::UiTiny, &o.detail, inner - 20.0),
            )
        })
        .collect();
    let button_h = |(label, detail): &(Vec<String>, Vec<String>)| {
        12.0 + label.len() as f32 * LINE_H + detail.len() as f32 * DETAIL_H
    };
    let fixed_h = PAD
        + 24.0
        + question.len() as f32 * LINE_H
        + buttons.iter().map(|b| button_h(b) + 6.0).sum::<f32>()
        + PAD
        + 4.0;

    // The command matters most: explanations go first when there is no room for everything.
    let mut body: Vec<(String, bool)> = Vec::new();
    for line in context {
        let room = if line.code { inner - 16.0 } else { inner };
        let wrapped = wrap_text(atlas, FontFace::UiSmall, &line.text, room);
        body.extend(wrapped.into_iter().map(|l| (l, line.code)));
    }
    let room = f.inp.height - TOPBAR_H - 12.0 - fixed_h - 44.0;
    let max_lines = ((room / LINE_H).max(0.0) as usize).min(MAX_BODY_LINES);
    let cut = body.len() > max_lines || prompt.clipped;
    while body.len() > max_lines {
        match body.iter().position(|(_, code)| !code) {
            Some(i) => drop(body.remove(i)),
            None => drop(body.pop()),
        }
    }
    let code_blocks = (0..body.len())
        .filter(|&i| body[i].1 && (i == 0 || !body[i - 1].1))
        .count();
    let h = fixed_h
        + body.len() as f32 * LINE_H
        + code_blocks as f32 * 20.0
        + if body.is_empty() { 0.0 } else { 6.0 }
        + if cut { LINE_H } else { 0.0 };

    let anchor_y = anchor.y + anchor.h * 0.5;
    let top = TOPBAR_H + 6.0;
    let y = (anchor_y - 28.0).min(f.inp.height - h - 6.0).max(top);
    let card = Rect::new(x, y, w, h);

    // The tail points at the session; it sits on the window, under the balloon itself.
    let tip = anchor_y.clamp(
        card.y + SURFACE_RADIUS + TAIL,
        (card.y + card.h - SURFACE_RADIUS - TAIL).max(card.y + SURFACE_RADIUS + TAIL),
    );
    let warn = window_theme.status_waiting;
    for step in 0..(TAIL * 2.0) as usize {
        let dx = step as f32 * 0.5;
        let half = dx + 0.5;
        let at = card.x - TAIL + dx;
        dl.rect(Rect::new(at, tip - half, 0.5, half * 2.0), warn, None);
    }

    let theme = &popover_surface(dl, window_theme, card, SURFACE_RADIUS);
    f.hits.push(HitRegion {
        rect: card,
        target: HitTarget::AnswerCard,
    });

    // The outline is the clock: what is left of it is the time left.
    let stroke = 2.0;
    let edge = Rect::new(card.x + 1.0, card.y + 1.0, card.w - 2.0, card.h - 2.0);
    let radius = SURFACE_RADIUS - 1.0;
    dl.rounded_rect(
        card,
        SURFACE_RADIUS,
        Rgba::TRANSPARENT,
        warn.with_alpha(0.18),
        stroke,
        None,
    );
    let part = if f.inp.reduce_motion {
        1.0
    } else {
        balloon.remaining()
    };
    for piece in outline_part(edge, radius, stroke, part) {
        match piece {
            OutlinePiece::Line(r) => dl.rect(r, warn, None),
            OutlinePiece::Arc(cx, cy, start, sweep) => {
                dl.arc(cx, cy, radius, stroke, start, sweep, warn, None)
            }
        }
    }

    // Header: which chat asks. It opens that chat.
    let header = Rect::new(card.x + 8.0, card.y + 8.0, card.w - 42.0, 24.0);
    let cy = header.y + header.h * 0.5;
    let left = card.x + PAD;
    if header.contains(mx, my) {
        dl.rounded_rect(
            header,
            6.0,
            theme.overlay(0.06),
            Rgba::TRANSPARENT,
            0.0,
            None,
        );
    }
    dl.agent_icon(icons, left + 7.0, cy, 14.0, s.agent, 1.0, None);
    let more = if others > 0 {
        format!("+{others}")
    } else {
        String::new()
    };
    let more_w = atlas.measure_text(FontFace::UiTiny, &more);
    let title = match s.display_title() {
        "" => s.project.as_str(),
        title => title,
    };
    dl.text_vcentered_truncated(
        atlas,
        left + 21.0,
        cy,
        header.x + header.w - left - 21.0 - more_w - 12.0,
        title,
        FontFace::UiMedium,
        theme.text_primary,
        None,
    );
    dl.text_vcentered(
        atlas,
        header.x + header.w - more_w - 6.0,
        cy,
        &more,
        FontFace::UiTiny,
        theme.text_muted,
        None,
    );
    f.hits.push(HitRegion {
        rect: header,
        target: HitTarget::AnswerOpenChat(s.pane_id.clone()),
    });
    let close = Rect::new(card.x + card.w - 32.0, card.y + 8.0, 24.0, 24.0);
    let close_hover = close.contains(mx, my);
    if close_hover {
        dl.rounded_rect(
            close,
            6.0,
            theme.overlay(0.10),
            Rgba::TRANSPARENT,
            0.0,
            None,
        );
    }
    let ink = if close_hover {
        theme.text_primary
    } else {
        theme.text_muted
    };
    dl.glyph_centered_in(atlas, close, '×', FontFace::UiMedium, ink, None);
    f.hits.push(HitRegion {
        rect: close,
        target: HitTarget::AnswerClose,
    });

    let mut y = card.y + PAD + 24.0;
    let mut i = 0;
    while i < body.len() {
        let code = body[i].1;
        let end = (i..body.len())
            .find(|&n| body[n].1 != code)
            .unwrap_or(body.len());
        let block_h = (end - i) as f32 * LINE_H;
        let (dx, color) = if code {
            y += 4.0;
            let well = Rect::new(left, y, inner, block_h + 12.0);
            dl.rounded_rect(well, 6.0, theme.overlay(0.07), Rgba::TRANSPARENT, 0.0, None);
            y += 6.0;
            (8.0, theme.text_primary)
        } else {
            (0.0, theme.text_secondary)
        };
        for (text, _) in &body[i..end] {
            let mid = y + LINE_H * 0.5;
            dl.text_vcentered(atlas, left + dx, mid, text, FontFace::UiSmall, color, None);
            y += LINE_H;
        }
        y += if code { 10.0 } else { 0.0 };
        i = end;
    }
    if cut {
        let row = Rect::new(left, y, inner, LINE_H);
        let line = rulo_core::tr("See the rest in the chat", "Ver el resto en el chat");
        let ink = theme.link_blue;
        dl.text_vcentered(
            atlas,
            left,
            y + LINE_H * 0.5,
            line,
            FontFace::UiSmall,
            ink,
            None,
        );
        f.hits.push(HitRegion {
            rect: row,
            target: HitTarget::AnswerOpenChat(s.pane_id.clone()),
        });
        y += LINE_H;
    }
    if !body.is_empty() {
        y += 6.0;
    }
    for line in &question {
        let mid = y + LINE_H * 0.5;
        let ink = theme.text_primary;
        dl.text_vcentered(atlas, left, mid, line, FontFace::UiMedium, ink, None);
        y += LINE_H;
    }
    y += 4.0;

    let mut controls = Vec::new();
    for (n, (option, text)) in prompt.options.iter().zip(&buttons).enumerate() {
        let rect = Rect::new(left, y + 3.0, inner, button_h(text));
        let control = ChromeControl::Answer(n);
        let focused = chrome.control_focus == Some(control);
        let hover = focused || rect.contains(mx, my);
        dl.rounded_rect(
            rect,
            7.0,
            theme.overlay(if hover && armed { 0.16 } else { 0.08 }),
            Rgba::TRANSPARENT,
            0.0,
            None,
        );
        if focused {
            surface::focus_outline(dl, theme, rect, window_theme.terminal_bg);
        }
        let ink = if armed {
            theme.text_primary
        } else {
            theme.text_secondary
        };
        let mut line_y = rect.y + 6.0;
        for line in &text.0 {
            let mid = line_y + LINE_H * 0.5;
            dl.text_vcentered(atlas, left + 10.0, mid, line, FontFace::UiSmall, ink, None);
            line_y += LINE_H;
        }
        for line in &text.1 {
            let mid = line_y + DETAIL_H * 0.5;
            let ink = theme.text_muted;
            dl.text_vcentered(atlas, left + 10.0, mid, line, FontFace::UiTiny, ink, None);
            line_y += DETAIL_H;
        }
        let target = HitTarget::AnswerOption {
            pane: s.pane_id.clone(),
            menu: prompt.menu,
            id: option.id.clone(),
        };
        f.hits.push(HitRegion {
            rect,
            target: target.clone(),
        });
        controls.push((control, target));
        y += rect.h + 6.0;
    }
    dl.end_panel();
    // The keyboard reaches the answers before the smaller controls.
    controls.append(&mut f.controls);
    f.controls = controls;

    let paused = balloon.touched && card.contains(mx, my);
    if !paused {
        if f.inp.reduce_motion {
            f.filter_anim_interval_ms =
                Some(f.filter_anim_interval_ms.map_or(500, |ms| ms.min(500)));
        } else {
            f.needs_smooth_anim = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn length(pieces: &[OutlinePiece], radius: f32, stroke: f32) -> f32 {
        pieces
            .iter()
            .map(|p| match p {
                OutlinePiece::Line(r) if r.h == stroke => r.w,
                OutlinePiece::Line(r) => r.h,
                OutlinePiece::Arc(_, _, _, sweep) => sweep * radius,
            })
            .sum()
    }

    #[test]
    fn the_outline_shrinks_evenly_with_the_time_left() {
        let r = Rect::new(10.0, 20.0, 300.0, 160.0);
        let whole = length(&outline_part(r, 11.0, 2.0, 1.0), 11.0, 2.0);
        assert_eq!(outline_part(r, 11.0, 2.0, 1.0).len(), 9);
        for part in [0.75, 0.5, 0.33, 0.1] {
            let got = length(&outline_part(r, 11.0, 2.0, part), 11.0, 2.0);
            assert!((got - whole * part).abs() < 0.1, "{part}: {got}");
        }
        assert!(outline_part(r, 11.0, 2.0, 0.0).is_empty());
    }

    #[test]
    fn a_held_balloon_keeps_its_time() {
        let mut a = Attention::default();
        a.open("p", 1, HOVER_SECS, 10.0);
        for i in 1..=100 {
            assert!(!a.tick(10.0 + i as f32 * 0.05, true));
        }
        assert_eq!(a.balloon().unwrap().remaining(), 1.0);
        // Hours with the window hidden count as one step.
        assert!(!a.tick(9000.0, false));
        assert!(a.balloon().unwrap().remaining() > 0.75);
        let ran_out = (1..=100).any(|i| a.tick(9000.0 + i as f32 * 0.05, false));
        assert!(ran_out && a.balloon().is_none());
    }

    #[test]
    fn a_look_at_another_question_does_not_lose_the_first() {
        let mut a = Attention::default();
        a.open("p", 1, 12.0, 10.0);
        assert!(!a.touched());
        a.open_peeked("q", 2, 11.0);
        assert!(a.touched());
        assert!(!a.offered.contains_key("p"), "p is offered again");
        assert!(a.offered.contains_key("q"));
    }

    #[test]
    fn wrapped_commands_keep_every_character() {
        let mut atlas = GlyphAtlas::new(2.0, "", 13.0);
        let text = "    printf 'a  b' && rm -rf /a/very/long/path/that/does/not/fit/on/one/line";
        let lines = wrap_text(&mut atlas, FontFace::UiSmall, text, 120.0);
        assert!(lines.len() > 2);
        assert_eq!(lines.concat(), text);
    }

    #[test]
    fn a_balloon_takes_no_answer_until_it_can_be_read() {
        let mut a = Attention::default();
        a.open("p", 1, 12.0, 10.0);
        assert!(!a.can_answer("p", 1, 10.1));
        assert!(a.can_answer("p", 1, 11.0));
        assert!(!a.can_answer("p", 2, 11.0), "another question");
        assert!(!a.can_answer("q", 1, 11.0), "another session");
    }
}
