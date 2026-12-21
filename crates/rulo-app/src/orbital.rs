//! Orbital quota indicator: logo in the centre, two independent arcs (left = 5-hour window,
//! right = weekly window) and two inset numbers. One component serves every provider; the pure
//! parts (value conversion, state, geometry, animation, popover rows) are unit tested, only
//! `draw_orbital` / `draw_quota_popover` touch the GPU draw list.

use crate::glyphs::{FontFace, GlyphAtlas};
use crate::icons::IconAtlas;
use crate::renderer::DrawList;
use rulo_agents::AgentKind;
use rulo_agents::quota::{QuotaWindow, WindowSlot, slot_for_label};
use rulo_core::{QuotaView, Rect, Rgba, Theme};
use std::collections::HashMap;
use std::f32::consts::{PI, TAU};

/// Reference arc radius (design coordinates, logo at the origin).
pub const REF_ARC_R: f32 = 25.18;
/// Half of the 6 px gap between the two arcs, at the top and at the bottom.
pub const REF_GAP_HALF: f32 = 3.0;
/// Reference value centre (x is mirrored for the left value).
pub const REF_VALUE_X: f32 = 20.0;
pub const REF_VALUE_Y: f32 = 21.0;
/// Arc stroke at the reference scale (2..2.6 px).
pub const REF_STROKE: f32 = 2.3;
/// Weekly arc opacity (58..65 %).
pub const WEEKLY_ALPHA: f32 = 0.62;
/// Duration of the arc-length transition (150..200 ms).
pub const ARC_ANIM_SECS: f32 = 0.18;
/// A snapshot older than this is shown as stale.
pub const STALE_AFTER_SECS: u64 = 600;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Side {
    Left,
    Right,
}

/// What a source percentage means. `Remaining` is for sources that already report availability.
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Basis {
    Used,
    Remaining,
}

/// Available quota as a whole percentage. `remaining = 100 - used` only when the source gives
/// the used share; a value that is already "remaining" is taken as is.
pub fn remaining_percent(value: f32, basis: Basis) -> u8 {
    let v = value.clamp(0.0, 100.0);
    let rem = match basis {
        Basis::Used => 100.0 - v,
        Basis::Remaining => v,
    };
    rem.round().clamp(0.0, 100.0) as u8
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrbitalState {
    Available,
    Reduced,
    Critical,
    Exhausted,
    Syncing,
    NoData,
    Disconnected,
    Stale,
}

/// Classifies one window. Connection problems and staleness outrank the quota level so they are
/// never confused with an exhausted quota.
pub fn classify(
    remaining: Option<u8>,
    stale: bool,
    syncing: bool,
    disconnected: bool,
) -> OrbitalState {
    if disconnected {
        return OrbitalState::Disconnected;
    }
    let Some(rem) = remaining else {
        return if syncing {
            OrbitalState::Syncing
        } else {
            OrbitalState::NoData
        };
    };
    if syncing {
        return OrbitalState::Syncing;
    }
    if stale {
        return OrbitalState::Stale;
    }
    match rem {
        0 => OrbitalState::Exhausted,
        1..=10 => OrbitalState::Critical,
        11..=25 => OrbitalState::Reduced,
        _ => OrbitalState::Available,
    }
}

/// Text inside a value bubble: the integer without `%`, or `—` when unavailable.
pub fn value_label(v: Option<u8>) -> String {
    match v {
        Some(n) => n.to_string(),
        None => "\u{2014}".to_string(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OrbitalModel {
    pub five_hour: Option<u8>,
    pub weekly: Option<u8>,
    pub five_hour_state: OrbitalState,
    pub weekly_state: OrbitalState,
}

impl OrbitalModel {
    pub fn from_quota(q: &QuotaView) -> Self {
        let mut five = q.five_hour.clone();
        let mut week = q.weekly.clone();
        // Older snapshots only carry the headline window: place it by its real label, never by guess.
        if let (None, None, Some(used), Some(slot)) = (
            &five,
            &week,
            q.used_percent,
            q.window_label.as_deref().and_then(slot_for_label),
        ) {
            let w = QuotaWindow {
                used_percent: used,
                resets_in: q.resets_in.clone(),
                resets_at: None,
            };
            match slot {
                WindowSlot::FiveHour => five = Some(w),
                WindowSlot::Weekly => week = Some(w),
            }
        }
        let stale = q.age_secs.is_some_and(|a| a > STALE_AFTER_SECS);
        let f = five
            .as_ref()
            .map(|w| remaining_percent(w.used_percent, Basis::Used));
        let w = week
            .as_ref()
            .map(|w| remaining_percent(w.used_percent, Basis::Used));
        Self {
            five_hour: f,
            weekly: w,
            five_hour_state: classify(f, stale, false, false),
            weekly_state: classify(w, stale, false, false),
        }
    }

    /// Whether any quota window is known, i.e. there are numbers worth showing.
    pub fn has_data(&self) -> bool {
        self.five_hour.is_some() || self.weekly.is_some()
    }

    pub fn value(&self, side: Side) -> Option<u8> {
        match side {
            Side::Left => self.five_hour,
            Side::Right => self.weekly,
        }
    }

    pub fn state(&self, side: Side) -> OrbitalState {
        match side {
            Side::Left => self.five_hour_state,
            Side::Right => self.weekly_state,
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Geometry
// ---------------------------------------------------------------------------------------------

/// Angle (rad, clockwise from 12 o'clock) of the arc ends next to the top/bottom gap.
pub fn gap_angle() -> f32 {
    (REF_GAP_HALF / REF_ARC_R).asin()
}

/// Full angular extent of one arc (the arc spans top gap to bottom gap on its side).
pub fn full_sweep() -> f32 {
    PI - 2.0 * gap_angle()
}

/// Start angle and sweep (clockwise interval) of the progress arc for `fraction` of the track.
/// Both arcs fill from the top downwards.
pub fn arc_interval(side: Side, fraction: f32) -> (f32, f32) {
    let sweep = full_sweep() * fraction.clamp(0.0, 1.0);
    match side {
        Side::Right => (gap_angle(), sweep),
        Side::Left => (TAU - gap_angle() - sweep, sweep),
    }
}

#[cfg(test)]
/// Point on a circle of radius `r` at clockwise-from-top `angle`, y pointing down.
pub fn point_at(r: f32, angle: f32) -> (f32, f32) {
    (r * angle.sin(), -r * angle.cos())
}

/// Centre of the value bubble relative to the logo centre, scaled by `scale`.
pub fn value_center(side: Side, scale: f32) -> (f32, f32) {
    let x = match side {
        Side::Left => -REF_VALUE_X,
        Side::Right => REF_VALUE_X,
    };
    (x * scale, REF_VALUE_Y * scale)
}

/// Bubble size: the 20x14 reference scaled, never smaller than its text, and wide enough for
/// two digits always and three when the value is 100.
pub fn bubble_size(scale: f32, digit_w: f32, cap_h: f32, cells: usize) -> (f32, f32) {
    let text_w = digit_w * cells as f32;
    (
        (20.0 * scale).max(text_w + 2.0),
        (14.0 * scale).max(cap_h + 4.0),
    )
}

/// Extra space allowed between two neighbouring indicators beyond their number bubbles.
pub const FOOTER_MAX_SPACING: f32 = 14.0;
const FOOTER_MIN_R: f32 = 11.0;
const FOOTER_MAX_R: f32 = 22.0;

/// Horizontal layout of the four sidebar-footer indicators.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FooterLayout {
    /// Arc centre-line radius.
    pub ring_r: f32,
    /// Logo size, ~26/50 of the ring diameter as in the reference.
    pub logo: f32,
    /// Half-width of one indicator including its widest ("100") number bubble.
    pub edge: f32,
    /// Distance between neighbouring centres.
    pub stride: f32,
    /// Whether the inset numbers fit; otherwise they only appear in the popover.
    pub numbers: bool,
}

/// Half-width an indicator of radius `r` occupies: the ring alone, or counting a 3-digit
/// number bubble when numbers are shown.
fn indicator_half_width(r: f32, digit_w: f32, numbers: bool) -> f32 {
    let scale = r / REF_ARC_R;
    let stroke = (REF_STROKE * scale).max(1.5);
    let ring = r + stroke * 0.5 + 1.0;
    if !numbers {
        return ring;
    }
    let (bw, _) = bubble_size(scale, digit_w, 0.0, 3);
    ring.max(REF_VALUE_X * scale + bw * 0.5)
}

fn largest_fitting_r(avail_w: f32, digit_w: f32, numbers: bool) -> Option<f32> {
    let mut r = FOOTER_MAX_R;
    while r >= FOOTER_MIN_R {
        if 8.0 * indicator_half_width(r, digit_w, numbers) + 6.0 <= avail_w {
            return Some(r);
        }
        r -= 0.25;
    }
    None
}

/// Largest ring that fits four indicators in `avail_w` without any number bubble touching a
/// neighbour (the reference proportions: 50 px ring with 10-11 px numbers), spread evenly.
/// When even the smallest ring cannot fit its numbers (very narrow sidebar), the numbers are
/// left to the hover popover and only the arcs are drawn.
pub fn footer_layout(avail_w: f32, digit_w: f32) -> FooterLayout {
    let (r, numbers) = match largest_fitting_r(avail_w, digit_w, true) {
        Some(r) => (r, true),
        None => (
            largest_fitting_r(avail_w, digit_w, false).unwrap_or(FOOTER_MIN_R),
            false,
        ),
    };
    let edge = indicator_half_width(r, digit_w, numbers);
    let stride =
        ((avail_w - 2.0 * edge) / 3.0).clamp(2.0 * edge + 2.0, 2.0 * edge + FOOTER_MAX_SPACING);
    FooterLayout {
        ring_r: r,
        logo: (r * 1.04).clamp(12.0, 24.0),
        edge,
        stride,
        numbers,
    }
}

/// Number of digit cells reserved for a label: 2 minimum (`—`, 0..99), 3 for 100.
pub fn label_cells(v: Option<u8>) -> usize {
    match v {
        Some(100) => 3,
        _ => 2,
    }
}

// ---------------------------------------------------------------------------------------------
// Animation
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
struct Tween {
    from: f32,
    to: f32,
    start: f32,
}

/// Eases the displayed arc value between two real values (~180 ms). Unchanged values never
/// animate, so a quiet UI needs no extra redraws.
pub struct ArcAnimator {
    tweens: HashMap<(AgentKind, Side), Tween>,
    reduce_motion: fn() -> bool,
}

impl Default for ArcAnimator {
    fn default() -> Self {
        Self::new(system_reduce_motion)
    }
}

fn ease_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t) * (1.0 - t)
}

impl ArcAnimator {
    pub fn new(reduce_motion: fn() -> bool) -> Self {
        Self {
            tweens: HashMap::new(),
            reduce_motion,
        }
    }

    /// Value (0..100) to draw now. `None` target = unavailable: nothing to draw.
    pub fn displayed(
        &mut self,
        agent: AgentKind,
        side: Side,
        target: Option<u8>,
        now: f32,
    ) -> Option<f32> {
        let key = (agent, side);
        let Some(t) = target.map(f32::from) else {
            self.tweens.remove(&key);
            return None;
        };
        match self.tweens.get_mut(&key) {
            None => {
                self.tweens.insert(
                    key,
                    Tween {
                        from: t,
                        to: t,
                        start: now,
                    },
                );
                Some(t)
            }
            Some(tw) => {
                if (tw.to - t).abs() > f32::EPSILON {
                    let current = Self::value_at(tw, now);
                    tw.from = if (self.reduce_motion)() { t } else { current };
                    tw.to = t;
                    tw.start = now;
                }
                Some(Self::value_at(tw, now))
            }
        }
    }

    fn value_at(tw: &Tween, now: f32) -> f32 {
        if tw.from == tw.to {
            return tw.to;
        }
        let k = ease_out((now - tw.start) / ARC_ANIM_SECS);
        tw.from + (tw.to - tw.from) * k
    }

    /// True while any arc is still moving (the caller keeps scheduling frames only then).
    pub fn is_animating(&self, now: f32) -> bool {
        self.tweens
            .values()
            .any(|tw| tw.from != tw.to && now - tw.start < ARC_ANIM_SECS)
    }
}

/// macOS "Reduce motion" accessibility preference (always false elsewhere).
#[cfg(target_os = "macos")]
pub fn system_reduce_motion() -> bool {
    use objc2::runtime::{AnyObject, Bool};
    use objc2::{class, msg_send};
    unsafe {
        let ws: *mut AnyObject = msg_send![class!(NSWorkspace), sharedWorkspace];
        if ws.is_null() {
            return false;
        }
        let b: Bool = msg_send![ws, accessibilityDisplayShouldReduceMotion];
        b.as_bool()
    }
}

#[cfg(not(target_os = "macos"))]
pub fn system_reduce_motion() -> bool {
    false
}

// ---------------------------------------------------------------------------------------------
// Colours
// ---------------------------------------------------------------------------------------------

/// Identity colour of the arcs (design reference values).
pub fn arc_color(agent: AgentKind) -> Rgba {
    match agent {
        AgentKind::Claude => Rgba::from_hex(0xDB9276),
        AgentKind::Codex => Rgba::from_hex(0xE7E7EC),
        AgentKind::Agy => Rgba::from_hex(0x82A9EA),
        AgentKind::OpenCode => Rgba::from_hex(0xC7C7D0),
        _ => {
            let [r, g, b] = agent.brand_rgb();
            Rgba::new(r, g, b, 1.0)
        }
    }
}

/// Opacity multiplier of a progress arc: stale data is dimmed, never recoloured.
pub fn arc_alpha(side: Side, state: OrbitalState) -> f32 {
    let base = match side {
        Side::Left => 1.0,
        Side::Right => WEEKLY_ALPHA,
    };
    match state {
        OrbitalState::Stale => base * 0.55,
        OrbitalState::Syncing => base * 0.7,
        _ => base,
    }
}

/// Number colour: alerts live in the number, never in the logo.
pub fn number_color(state: OrbitalState, theme: &Theme) -> Rgba {
    match state {
        OrbitalState::Critical => theme.status_waiting,
        OrbitalState::Exhausted => theme.status_failed,
        OrbitalState::NoData | OrbitalState::Stale | OrbitalState::Disconnected => theme.text_dim,
        _ => theme.text_secondary,
    }
}

// ---------------------------------------------------------------------------------------------
// Drawing
// ---------------------------------------------------------------------------------------------

/// Draws one Orbital indicator centred on `(cx, cy)`. `arc_r` is the centre-line radius of the
/// arcs in logical px; every other dimension scales from it. `displayed` are the (animated)
/// values for the left and right arcs; `bg` is the container colour used behind the numbers.
#[allow(clippy::too_many_arguments)]
pub fn draw_orbital(
    dl: &mut DrawList,
    atlas: &mut GlyphAtlas,
    icons: &IconAtlas,
    theme: &Theme,
    agent: AgentKind,
    cx: f32,
    cy: f32,
    arc_r: f32,
    logo_size: f32,
    model: &OrbitalModel,
    displayed: [Option<f32>; 2],
    bg: Rgba,
    logo_alpha: f32,
    show_numbers: bool,
) {
    let scale = arc_r / REF_ARC_R;
    let stroke = (REF_STROKE * scale).max(1.5);
    let identity = theme.visible_mark(arc_color(agent));
    let sides = [Side::Left, Side::Right];

    for (i, side) in sides.into_iter().enumerate() {
        let (t_start, t_sweep) = arc_interval(side, 1.0);
        dl.arc(
            cx,
            cy,
            arc_r,
            stroke,
            t_start,
            t_sweep,
            theme.quota_track,
            None,
        );
        if let Some(v) = displayed[i] {
            let (start, sweep) = arc_interval(side, v / 100.0);
            let a = arc_alpha(side, model.state(side));
            dl.arc(
                cx,
                cy,
                arc_r,
                stroke,
                start,
                sweep,
                identity.with_alpha(a),
                None,
            );
        }
    }

    dl.agent_icon(icons, cx, cy, logo_size, agent, logo_alpha, None);

    if !show_numbers || !model.has_data() {
        return;
    }
    // Numbers: opaque container-coloured bubble drawn after the arcs, digits in fixed cells.
    let face = FontFace::UiTiny;
    let digit_w = atlas.measure_text(face, "0").max(4.0);
    let cap_h = atlas.cap_height(face);
    for side in sides {
        let v = model.value(side);
        let label = value_label(v);
        let cells = label_cells(v);
        let (bw, bh) = bubble_size(scale, digit_w, cap_h, cells);
        let (ox, oy) = value_center(side, scale);
        let rect = Rect::new(cx + ox - bw * 0.5, cy + oy - bh * 0.5, bw, bh);
        dl.rounded_rect(
            rect,
            (3.0 * scale).max(2.0),
            bg,
            Rgba::new(0.0, 0.0, 0.0, 0.0),
            0.0,
            None,
        );
        let color = number_color(model.state(side), theme);
        let n = label.chars().count();
        let text_w = digit_w * n as f32;
        let mut x = rect.x + (rect.w - text_w) * 0.5;
        for ch in label.chars() {
            let cell = Rect::new(x, rect.y, digit_w, rect.h);
            dl.text_centered_in(atlas, cell, &ch.to_string(), face, color, None);
            x += digit_w;
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Popover (hover details)
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub enum PopoverRow {
    Header {
        name: String,
        plan: Option<String>,
    },
    Window {
        label: String,
        remaining: u8,
        resets_in: Option<String>,
        resets_at: Option<String>,
    },
    Line {
        label: String,
        value: String,
    },
    Footer {
        updated: Option<String>,
        status: String,
    },
}

/// "2d 3h" / "1h 47m" / "12m" from seconds.
pub fn format_remaining(secs: u64) -> String {
    let d = secs / 86_400;
    let h = (secs % 86_400) / 3_600;
    let m = (secs % 3_600) / 60;
    if d > 0 {
        format!("{d}d {h}h")
    } else if h > 0 {
        format!("{h}h {m}m")
    } else {
        format!("{}m", m.max(1))
    }
}

pub fn format_age(secs: u64) -> String {
    if secs < 60 {
        "just now".to_string()
    } else {
        format!("{} ago", format_remaining(secs))
    }
}

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// `Dec 13, 22:00` from local-time components.
pub fn format_local(month: u32, day: u32, hour: u32, min: u32) -> String {
    let m = MONTHS[(month.clamp(1, 12) - 1) as usize];
    format!("{m} {day}, {hour:02}:{min:02}")
}

#[cfg(unix)]
pub fn local_reset_text(epoch: u64) -> String {
    #[repr(C)]
    struct Tm {
        sec: i32,
        min: i32,
        hour: i32,
        mday: i32,
        mon: i32,
        year: i32,
        wday: i32,
        yday: i32,
        isdst: i32,
        gmtoff: i64,
        zone: *const std::os::raw::c_char,
    }
    unsafe extern "C" {
        fn localtime_r(t: *const i64, out: *mut Tm) -> *mut Tm;
    }
    let t = epoch as i64;
    let mut tm = Tm {
        sec: 0,
        min: 0,
        hour: 0,
        mday: 0,
        mon: 0,
        year: 0,
        wday: 0,
        yday: 0,
        isdst: 0,
        gmtoff: 0,
        zone: std::ptr::null(),
    };
    // SAFETY: `t` and `tm` are valid for the call; `Tm` matches the C `struct tm` layout on
    // macOS and glibc (nine ints, long gmtoff, char* zone).
    let ok = unsafe { !localtime_r(&t, &mut tm).is_null() };
    if ok {
        format_local(
            (tm.mon + 1) as u32,
            tm.mday as u32,
            tm.hour as u32,
            tm.min as u32,
        )
    } else {
        String::new()
    }
}

#[cfg(not(unix))]
pub fn local_reset_text(_epoch: u64) -> String {
    String::new()
}

fn window_row(
    label: &str,
    w: &QuotaWindow,
    now_epoch: u64,
    local: &dyn Fn(u64) -> String,
) -> PopoverRow {
    let (resets_in, resets_at) = match w.resets_at {
        Some(at) if at > now_epoch => (Some(format_remaining(at - now_epoch)), Some(local(at))),
        Some(at) => (Some("resetting".to_string()), Some(local(at))),
        None => (w.resets_in.clone(), None),
    };
    PopoverRow::Window {
        label: label.to_string(),
        remaining: remaining_percent(w.used_percent, Basis::Used),
        resets_in,
        resets_at: resets_at.filter(|s| !s.is_empty()),
    }
}

/// Rows of the hover popover: only fields the source really reported.
pub fn popover_rows(
    name: &str,
    q: &QuotaView,
    now_epoch: u64,
    local: &dyn Fn(u64) -> String,
) -> Vec<PopoverRow> {
    let mut rows = vec![PopoverRow::Header {
        name: name.to_string(),
        plan: q.plan.clone(),
    }];
    let mut has_window = false;
    if let Some(w) = &q.five_hour {
        rows.push(window_row("5-hour", w, now_epoch, local));
        has_window = true;
    }
    if let Some(w) = &q.weekly {
        rows.push(window_row("Weekly", w, now_epoch, local));
        has_window = true;
    }
    for e in &q.extra {
        rows.push(window_row(&e.title, &e.window, now_epoch, local));
        has_window = true;
    }
    if let (false, None, Some(used)) = (has_window, &q.cost, q.used_percent) {
        let w = QuotaWindow {
            used_percent: used,
            resets_in: q.resets_in.clone(),
            resets_at: None,
        };
        let label = q
            .window_label
            .clone()
            .unwrap_or_else(|| "Quota".to_string());
        rows.push(window_row(&label, &w, now_epoch, local));
    }
    if let Some(c) = &q.cost {
        let period = c.period.clone().unwrap_or_else(|| "Cost cap".to_string());
        rows.push(PopoverRow::Line {
            label: period,
            value: format!("{:.0} / {:.0} {}", c.used, c.limit, c.currency),
        });
    }
    if let Some(cr) = q.credits {
        rows.push(PopoverRow::Line {
            label: "Credits".to_string(),
            value: format!("{cr:.2}"),
        });
    }
    let status = match q.age_secs {
        None => "No live quota yet",
        Some(a) if a > STALE_AFTER_SECS => "Stale",
        Some(_) => "Connected",
    };
    rows.push(PopoverRow::Footer {
        updated: q.age_secs.map(format_age),
        status: status.to_string(),
    });
    rows
}

const POP_W: f32 = 236.0;
const POP_PAD: f32 = 11.0;

fn row_height(r: &PopoverRow) -> f32 {
    match r {
        PopoverRow::Header { .. } => 26.0,
        PopoverRow::Window {
            resets_in,
            resets_at,
            ..
        } => {
            16.0 + 8.0
                + if resets_in.is_some() || resets_at.is_some() {
                    14.0
                } else {
                    0.0
                }
                + 4.0
        }
        PopoverRow::Line { .. } => 18.0,
        PopoverRow::Footer { .. } => 20.0,
    }
}

/// Height of the popover for `rows`.
pub fn popover_height(rows: &[PopoverRow]) -> f32 {
    rows.iter().map(row_height).sum::<f32>() + POP_PAD
}

pub fn popover_width() -> f32 {
    POP_W
}

/// Draws the popover into `rect` (size from `popover_width` / `popover_height`).
#[allow(clippy::too_many_arguments)]
pub fn draw_quota_popover(
    dl: &mut DrawList,
    atlas: &mut GlyphAtlas,
    icons: &IconAtlas,
    theme: &Theme,
    agent: AgentKind,
    rows: &[PopoverRow],
    rect: Rect,
) {
    dl.rounded_rect(
        rect,
        8.0,
        Rgba::from_hex(0x181820).with_alpha(0.98),
        Rgba::from_hex(0x323240),
        1.0,
        None,
    );
    let ident = theme.visible_mark(arc_color(agent));
    let x0 = rect.x + POP_PAD;
    let inner_w = rect.w - POP_PAD * 2.0;
    let mut y = rect.y + POP_PAD * 0.5;
    let clip = Some(rect);
    for row in rows {
        let h = row_height(row);
        match row {
            PopoverRow::Header { name, plan } => {
                let cy = y + h * 0.5 + 2.0;
                dl.agent_icon(icons, x0 + 7.0, cy, 14.0, agent, 1.0, clip);
                dl.text_vcentered(
                    atlas,
                    x0 + 22.0,
                    cy,
                    name,
                    FontFace::UiSmall,
                    theme.text_primary,
                    clip,
                );
                if let Some(p) = plan {
                    let pw = atlas.measure_text(FontFace::UiTiny, p);
                    dl.text_vcentered(
                        atlas,
                        x0 + inner_w - pw,
                        cy,
                        p,
                        FontFace::UiTiny,
                        theme.text_muted,
                        clip,
                    );
                }
            }
            PopoverRow::Window {
                label,
                remaining,
                resets_in,
                resets_at,
            } => {
                let ly = y + 8.0;
                dl.text_vcentered(
                    atlas,
                    x0,
                    ly,
                    label,
                    FontFace::UiTiny,
                    theme.text_secondary,
                    clip,
                );
                let pct = format!("{remaining}% available");
                let pw = atlas.measure_text(FontFace::UiTiny, &pct);
                let state = classify(Some(*remaining), false, false, false);
                dl.text_vcentered(
                    atlas,
                    x0 + inner_w - pw,
                    ly,
                    &pct,
                    FontFace::UiTiny,
                    number_color(state, theme),
                    clip,
                );
                let by = y + 16.0 + 1.0;
                let bar = Rect::new(x0, by, inner_w, 4.0);
                dl.rounded_rect(
                    bar,
                    2.0,
                    theme.quota_track,
                    Rgba::new(0.0, 0.0, 0.0, 0.0),
                    0.0,
                    clip,
                );
                if *remaining > 0 {
                    let fw = (inner_w * f32::from(*remaining) / 100.0).max(4.0);
                    dl.rounded_rect(
                        Rect::new(x0, by, fw, 4.0),
                        2.0,
                        ident,
                        Rgba::new(0.0, 0.0, 0.0, 0.0),
                        0.0,
                        clip,
                    );
                }
                if resets_in.is_some() || resets_at.is_some() {
                    let mut t = String::new();
                    if let Some(i) = resets_in {
                        t.push_str(&format!("Resets in {i}"));
                    }
                    if let Some(a) = resets_at {
                        if !t.is_empty() {
                            t.push_str("  \u{b7}  ");
                        }
                        t.push_str(a);
                    }
                    dl.text_vcentered_truncated(
                        atlas,
                        x0,
                        by + 4.0 + 8.0,
                        inner_w,
                        &t,
                        FontFace::UiTiny,
                        theme.text_muted,
                        clip,
                    );
                }
            }
            PopoverRow::Line { label, value } => {
                let cy = y + h * 0.5;
                dl.text_vcentered(
                    atlas,
                    x0,
                    cy,
                    label,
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
            PopoverRow::Footer { updated, status } => {
                let cy = y + h * 0.5 + 2.0;
                dl.rect(Rect::new(x0, y, inner_w, 1.0), theme.border, clip);
                let left = match updated {
                    Some(u) => format!("Updated {u}"),
                    None => String::new(),
                };
                dl.text_vcentered(
                    atlas,
                    x0,
                    cy,
                    &left,
                    FontFace::UiTiny,
                    theme.text_muted,
                    clip,
                );
                let sw = atlas.measure_text(FontFace::UiTiny, status);
                dl.text_vcentered(
                    atlas,
                    x0 + inner_w - sw,
                    cy,
                    status,
                    FontFace::UiTiny,
                    theme.text_muted,
                    clip,
                );
            }
        }
        y += h;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn footer_layout_uses_reference_proportions_in_the_default_sidebar() {
        // Default 260 px sidebar leaves ~214 px for the four indicators (the outer number
        // bubbles may use the side padding); UiTiny (10.5 pt) digits are ~6.3 px.
        let l = footer_layout(214.0, 6.3);
        assert!(l.numbers);
        assert!(l.ring_r >= 18.5, "ring too small: {}", l.ring_r);
        assert!(l.ring_r <= REF_ARC_R);
    }

    #[test]
    fn footer_layout_never_overlaps_neighbouring_numbers_or_overflows() {
        // Narrowest sidebar (190 px) leaves ~130 px; widest (440 px) ~380 px.
        for avail in (130..=420).step_by(5) {
            let avail = avail as f32;
            let l = footer_layout(avail, 6.3);
            // Worst case: "100" on both neighbours.
            assert!(l.stride >= 2.0 * l.edge + 2.0, "avail {avail}: {l:?}");
            assert!(
                2.0 * l.edge + 3.0 * l.stride <= avail + 0.01,
                "avail {avail}: {l:?}"
            );
            // Never wider than the rest of the footer needs.
            assert!(
                l.stride <= 2.0 * l.edge + FOOTER_MAX_SPACING + 0.01,
                "avail {avail}: {l:?}"
            );
        }
        // Too narrow for numbers: arcs only, still no overlap.
        let narrow = footer_layout(130.0, 6.3);
        assert!(!narrow.numbers);
    }
    use rulo_agents::quota::{QuotaCost, QuotaNamedWindow};

    fn win(used: f32) -> QuotaWindow {
        QuotaWindow {
            used_percent: used,
            resets_in: Some("2h 5m".into()),
            resets_at: None,
        }
    }

    #[test]
    fn used_is_converted_to_remaining() {
        assert_eq!(remaining_percent(0.0, Basis::Used), 100);
        assert_eq!(remaining_percent(91.0, Basis::Used), 9);
        assert_eq!(remaining_percent(50.0, Basis::Used), 50);
        assert_eq!(remaining_percent(1.0, Basis::Used), 99);
        assert_eq!(remaining_percent(100.0, Basis::Used), 0);
    }

    #[test]
    fn remaining_source_is_not_converted() {
        assert_eq!(remaining_percent(37.0, Basis::Remaining), 37);
        assert_eq!(remaining_percent(100.0, Basis::Remaining), 100);
        assert_eq!(remaining_percent(0.0, Basis::Remaining), 0);
    }

    #[test]
    fn sweep_is_proportional_for_reference_values() {
        for v in [0u8, 9, 50, 99, 100] {
            let (_, sweep) = arc_interval(Side::Right, f32::from(v) / 100.0);
            let expect = full_sweep() * f32::from(v) / 100.0;
            assert!((sweep - expect).abs() < 1e-6, "value {v}");
            let (_, left) = arc_interval(Side::Left, f32::from(v) / 100.0);
            assert!((left - expect).abs() < 1e-6, "left value {v}");
        }
        assert_eq!(arc_interval(Side::Right, 0.0).1, 0.0);
    }

    #[test]
    fn unavailable_is_dash_and_draws_nothing_not_zero() {
        assert_eq!(value_label(None), "\u{2014}");
        assert_eq!(value_label(Some(0)), "0");
        let mut a = ArcAnimator::new(|| false);
        assert_eq!(a.displayed(AgentKind::Claude, Side::Left, None, 0.0), None);
        assert_eq!(
            a.displayed(AgentKind::Claude, Side::Left, Some(0), 0.0),
            Some(0.0)
        );
        let m = OrbitalModel::from_quota(&QuotaView::default());
        assert_eq!(m.five_hour, None);
        assert_eq!(m.five_hour_state, OrbitalState::NoData);
    }

    #[test]
    fn labels_never_contain_percent() {
        for v in [None, Some(0), Some(9), Some(50), Some(99), Some(100)] {
            assert!(!value_label(v).contains('%'));
        }
    }

    #[test]
    fn state_thresholds() {
        assert_eq!(
            classify(Some(80), false, false, false),
            OrbitalState::Available
        );
        assert_eq!(
            classify(Some(26), false, false, false),
            OrbitalState::Available
        );
        assert_eq!(
            classify(Some(25), false, false, false),
            OrbitalState::Reduced
        );
        assert_eq!(
            classify(Some(11), false, false, false),
            OrbitalState::Reduced
        );
        assert_eq!(
            classify(Some(10), false, false, false),
            OrbitalState::Critical
        );
        assert_eq!(
            classify(Some(1), false, false, false),
            OrbitalState::Critical
        );
        assert_eq!(
            classify(Some(0), false, false, false),
            OrbitalState::Exhausted
        );
        assert_eq!(classify(None, false, false, false), OrbitalState::NoData);
        assert_eq!(classify(None, false, true, false), OrbitalState::Syncing);
        assert_eq!(classify(Some(0), true, false, false), OrbitalState::Stale);
        assert_eq!(
            classify(Some(50), false, false, true),
            OrbitalState::Disconnected
        );
    }

    #[test]
    fn arc_endpoints_match_reference_geometry() {
        let r = REF_ARC_R;
        // Right arc: starts at the top (3, -25), ends at the bottom (3, 25).
        let (s, sw) = arc_interval(Side::Right, 1.0);
        let (x0, y0) = point_at(r, s);
        let (x1, y1) = point_at(r, s + sw);
        assert!(
            (x0 - 3.0).abs() < 0.01 && (y0 + 25.0).abs() < 0.01,
            "{x0},{y0}"
        );
        assert!(
            (x1 - 3.0).abs() < 0.01 && (y1 - 25.0).abs() < 0.01,
            "{x1},{y1}"
        );
        // Left arc mirrored: top (-3, -25), bottom (-3, 25); fills from the top.
        let (s, sw) = arc_interval(Side::Left, 1.0);
        let (bx, by) = point_at(r, s);
        let (tx, ty) = point_at(r, s + sw);
        assert!(
            (tx + 3.0).abs() < 0.01 && (ty + 25.0).abs() < 0.01,
            "{tx},{ty}"
        );
        assert!(
            (bx + 3.0).abs() < 0.01 && (by - 25.0).abs() < 0.01,
            "{bx},{by}"
        );
        // A half-filled left arc still starts at the top.
        let (s, sw) = arc_interval(Side::Left, 0.5);
        let (tx, ty) = point_at(r, s + sw);
        assert!((tx + 3.0).abs() < 0.01 && (ty + 25.0).abs() < 0.01);
    }

    #[test]
    fn value_centres_scale_proportionally() {
        assert_eq!(value_center(Side::Left, 1.0), (-20.0, 21.0));
        assert_eq!(value_center(Side::Right, 1.0), (20.0, 21.0));
        let (x, y) = value_center(Side::Right, 0.5);
        assert_eq!((x, y), (10.0, 10.5));
        // Three digits fit without shrinking the text.
        let (w3, _) = bubble_size(0.5, 6.0, 7.0, label_cells(Some(100)));
        let (w2, _) = bubble_size(0.5, 6.0, 7.0, label_cells(Some(50)));
        assert!(w3 > w2);
        assert_eq!(label_cells(None), 2);
    }

    #[test]
    fn animation_reaches_target_within_200ms_and_idles() {
        let mut a = ArcAnimator::new(|| false);
        let k = (AgentKind::Codex, Side::Right);
        assert_eq!(a.displayed(k.0, k.1, Some(80), 0.0), Some(80.0));
        assert!(!a.is_animating(0.0), "unchanged value must not animate");
        let mid = a.displayed(k.0, k.1, Some(40), 1.0).unwrap();
        assert!((mid - 80.0).abs() < 1e-3, "starts from the old value");
        assert!(a.is_animating(1.05));
        let half = a.displayed(k.0, k.1, Some(40), 1.09).unwrap();
        assert!(half < 80.0 && half > 40.0);
        let end = a.displayed(k.0, k.1, Some(40), 1.2).unwrap();
        assert_eq!(end, 40.0);
        assert!(!a.is_animating(1.2));
    }

    #[test]
    fn reduce_motion_skips_animation() {
        let mut a = ArcAnimator::new(|| true);
        a.displayed(AgentKind::Claude, Side::Left, Some(80), 0.0);
        let v = a
            .displayed(AgentKind::Claude, Side::Left, Some(20), 1.0)
            .unwrap();
        assert_eq!(v, 20.0);
        assert!(!a.is_animating(1.0));
    }

    #[test]
    fn model_converts_used_windows_and_keeps_them_independent() {
        let q = QuotaView {
            five_hour: Some(win(91.0)),
            weekly: Some(win(40.0)),
            age_secs: Some(5),
            ..Default::default()
        };
        let m = OrbitalModel::from_quota(&q);
        assert_eq!((m.five_hour, m.weekly), (Some(9), Some(60)));
        assert_eq!(m.five_hour_state, OrbitalState::Critical);
        assert_eq!(m.weekly_state, OrbitalState::Available);
        // Only a weekly window exists: the 5h arc is unavailable, not zero.
        let q = QuotaView {
            weekly: Some(win(100.0)),
            ..Default::default()
        };
        let m = OrbitalModel::from_quota(&q);
        assert_eq!((m.five_hour, m.weekly), (None, Some(0)));
        assert_eq!(m.weekly_state, OrbitalState::Exhausted);
    }

    #[test]
    fn legacy_headline_is_placed_only_by_its_real_label() {
        let q = QuotaView {
            used_percent: Some(15.0),
            window_label: Some("week".into()),
            ..Default::default()
        };
        let m = OrbitalModel::from_quota(&q);
        assert_eq!((m.five_hour, m.weekly), (None, Some(85)));
        let q = QuotaView {
            used_percent: Some(15.0),
            window_label: Some("codex".into()),
            ..Default::default()
        };
        let m = OrbitalModel::from_quota(&q);
        assert_eq!((m.five_hour, m.weekly), (None, None));
    }

    #[test]
    fn stale_snapshot_is_not_exhausted() {
        let q = QuotaView {
            five_hour: Some(win(100.0)),
            age_secs: Some(STALE_AFTER_SECS + 1),
            ..Default::default()
        };
        assert_eq!(
            OrbitalModel::from_quota(&q).five_hour_state,
            OrbitalState::Stale
        );
    }

    fn no_local(_: u64) -> String {
        "Dec 13, 22:00".to_string()
    }

    #[test]
    fn popover_shows_only_present_fields() {
        let empty = popover_rows("Claude Code", &QuotaView::default(), 1000, &no_local);
        assert_eq!(empty.len(), 2, "header + footer only: {empty:?}");
        assert!(
            matches!(&empty[1], PopoverRow::Footer { updated: None, status } if status == "No live quota yet")
        );

        let q = QuotaView {
            five_hour: Some(QuotaWindow {
                used_percent: 25.0,
                resets_in: None,
                resets_at: Some(1000 + 3 * 3600 + 120),
            }),
            plan: Some("Pro".into()),
            cost: Some(QuotaCost {
                used: 8.0,
                limit: 40.0,
                currency: "USD".into(),
                period: Some("Monthly cap".into()),
            }),
            extra: vec![QuotaNamedWindow {
                title: "Gemini weekly".into(),
                window: win(10.0),
            }],
            age_secs: Some(30),
            ..Default::default()
        };
        let rows = popover_rows("Claude Code", &q, 1000, &no_local);
        assert!(matches!(&rows[0], PopoverRow::Header { plan: Some(p), .. } if p == "Pro"));
        assert_eq!(
            rows[1],
            PopoverRow::Window {
                label: "5-hour".into(),
                remaining: 75,
                resets_in: Some("3h 2m".into()),
                resets_at: Some("Dec 13, 22:00".into()),
            }
        );
        // No weekly row, no credits row.
        assert!(
            !rows
                .iter()
                .any(|r| matches!(r, PopoverRow::Window { label, .. } if label == "Weekly"))
        );
        assert!(
            !rows
                .iter()
                .any(|r| matches!(r, PopoverRow::Line { label, .. } if label == "Credits"))
        );
        assert!(rows.iter().any(|r| matches!(r, PopoverRow::Window { label, remaining: 90, .. } if label == "Gemini weekly")));
        assert!(
            rows.iter()
                .any(|r| matches!(r, PopoverRow::Line { value, .. } if value == "8 / 40 USD"))
        );
        assert!(
            matches!(rows.last().unwrap(), PopoverRow::Footer { updated: Some(u), status } if u == "just now" && status == "Connected")
        );
    }

    #[test]
    fn time_formatting() {
        assert_eq!(format_remaining(90_000), "1d 1h");
        assert_eq!(format_remaining(6_300), "1h 45m");
        assert_eq!(format_remaining(10), "1m");
        assert_eq!(format_local(12, 3, 9, 5), "Dec 3, 09:05");
    }

    #[test]
    fn identity_colours_match_the_design_reference() {
        assert_eq!(arc_color(AgentKind::Claude), Rgba::from_hex(0xDB9276));
        assert_eq!(arc_color(AgentKind::Agy), Rgba::from_hex(0x82A9EA));
        assert!(
            arc_alpha(Side::Right, OrbitalState::Available)
                < arc_alpha(Side::Left, OrbitalState::Available)
        );
        assert!((0.58..=0.65).contains(&WEEKLY_ALPHA));
    }

    #[test]
    fn numbers_show_only_when_some_quota_is_known() {
        let mut m = OrbitalModel::from_quota(&QuotaView::default());
        assert!(!m.has_data());
        m.weekly = Some(40);
        assert!(m.has_data());
    }
}
