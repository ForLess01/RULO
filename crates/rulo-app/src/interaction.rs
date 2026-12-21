//! Transient pointer, drag, hover and selection state, grouped so it can be reset in one place.

use crate::path_preview::DetectedUrl;
use crate::ui::HitTarget;
use rulo_core::{Rect, SplitDirection, TermMouseButton};
use std::time::Instant;

pub(crate) struct DividerDrag {
    pub(crate) path: Vec<bool>,
    pub(crate) direction: SplitDirection,
    pub(crate) container_rect: Rect,
}

pub(crate) struct TabDrag {
    pub(crate) tab_idx: usize,
    pub(crate) start_x: f32,
    pub(crate) current_x: f32,
    pub(crate) active: bool,
}

pub(crate) struct SessionDrag {
    pub(crate) pane_id: String,
    /// Project group of the dragged row; rows only reorder within their group.
    pub(crate) group: String,
    pub(crate) start_y: f32,
    pub(crate) current_y: f32,
    pub(crate) active: bool,
}

/// Everything the app remembers between pointer events. `Default` is the idle state.
#[derive(Default)]
pub(crate) struct InteractionState {
    pub(crate) dragging_divider: Option<DividerDrag>,
    pub(crate) last_divider_click: Option<Instant>,
    pub(crate) dragging_sidebar: bool,
    pub(crate) last_sidebar_border_click: Option<Instant>,
    pub(crate) dragging_tab: Option<TabDrag>,
    pub(crate) dragging_session: Option<SessionDrag>,
    pub(crate) selection: Option<(String, (usize, usize), (usize, usize))>,
    pub(crate) selecting_pane: bool,
    pub(crate) last_pane_click: Option<(Instant, String, (usize, usize), u8)>,
    pub(crate) selecting_warp_dock: Option<String>,
    pub(crate) last_dock_click: Option<(Instant, String, (usize, usize), u8)>,
    pub(crate) scroll_accum_y: f64,
    pub(crate) scroll_accum_pane: Option<String>,
    pub(crate) mouse_down_in_tui: Option<(String, TermMouseButton)>,
    pub(crate) last_tui_motion_cell: Option<(String, usize, usize)>,
    pub(crate) last_hover_cell: Option<(String, usize, usize)>,
    pub(crate) last_hovered_target: Option<HitTarget>,
    pub(crate) last_hovered_block: Option<(String, u64)>,
    pub(crate) hovered_url: Option<DetectedUrl>,
}

impl InteractionState {
    /// Clears the in-progress pointer gestures (drags, selection drag, TUI motion tracking).
    /// `mouse_down_in_tui` is left to the caller, which owes the TUI a matching release first.
    pub(crate) fn reset_pointer(&mut self) {
        self.last_tui_motion_cell = None;
        self.dragging_divider = None;
        self.dragging_tab = None;
        self.dragging_session = None;
        self.selecting_pane = false;
        self.selecting_warp_dock = None;
        self.dragging_sidebar = false;
    }

    #[cfg_attr(not(test), allow(dead_code))]
    /// Back to the idle state: every gesture, click timer, hover cache and selection cleared.
    pub(crate) fn reset(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn busy() -> InteractionState {
        InteractionState {
            dragging_divider: Some(DividerDrag {
                path: vec![true],
                direction: SplitDirection::Vertical,
                container_rect: Rect::new(0.0, 0.0, 10.0, 10.0),
            }),
            last_divider_click: Some(Instant::now()),
            dragging_sidebar: true,
            last_sidebar_border_click: Some(Instant::now()),
            dragging_tab: Some(TabDrag {
                tab_idx: 1,
                start_x: 0.0,
                current_x: 5.0,
                active: true,
            }),
            dragging_session: Some(SessionDrag {
                pane_id: "p".into(),
                group: "g".into(),
                start_y: 0.0,
                current_y: 4.0,
                active: true,
            }),
            selection: Some(("p".into(), (0, 0), (1, 1))),
            selecting_pane: true,
            last_pane_click: Some((Instant::now(), "p".into(), (0, 0), 2)),
            selecting_warp_dock: Some("p".into()),
            last_dock_click: Some((Instant::now(), "p".into(), (0, 0), 2)),
            scroll_accum_y: 3.5,
            scroll_accum_pane: Some("p".into()),
            mouse_down_in_tui: Some(("p".into(), TermMouseButton::Left)),
            last_tui_motion_cell: Some(("p".into(), 1, 2)),
            last_hover_cell: Some(("p".into(), 1, 2)),
            last_hovered_target: Some(HitTarget::SearchBox),
            last_hovered_block: Some(("p".into(), 1)),
            hovered_url: None,
        }
    }

    #[test]
    fn reset_clears_every_field() {
        let mut s = busy();
        s.reset();
        assert!(s.dragging_divider.is_none() && s.dragging_tab.is_none());
        assert!(s.dragging_session.is_none() && s.selection.is_none());
        assert!(s.last_divider_click.is_none() && s.last_sidebar_border_click.is_none());
        assert!(s.last_pane_click.is_none() && s.scroll_accum_pane.is_none());
        assert!(s.mouse_down_in_tui.is_none() && s.last_tui_motion_cell.is_none());
        assert!(s.last_hover_cell.is_none() && s.last_hovered_target.is_none());
        assert!(s.last_hovered_block.is_none());
        assert!(s.selecting_warp_dock.is_none() && s.last_dock_click.is_none());
        assert!(!s.dragging_sidebar && !s.selecting_pane);
        assert_eq!(s.scroll_accum_y, 0.0);
    }

    #[test]
    fn reset_pointer_keeps_selection_hover_and_click_history() {
        let mut s = busy();
        s.reset_pointer();
        assert!(s.dragging_divider.is_none() && s.dragging_tab.is_none());
        assert!(s.dragging_session.is_none() && s.last_tui_motion_cell.is_none());
        assert!(!s.dragging_sidebar && !s.selecting_pane && s.selecting_warp_dock.is_none());
        assert!(s.selection.is_some());
        assert!(s.last_hover_cell.is_some() && s.last_pane_click.is_some());
        assert!(s.mouse_down_in_tui.is_some());
    }
}
