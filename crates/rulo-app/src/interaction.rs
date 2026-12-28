//! Transient pointer, drag, hover and selection state, grouped so it can be reset in one place.

use crate::path_preview::DetectedUrl;
use crate::selection::Selection;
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

/// Row the dragged session swaps places with when the pointer is at `my`, and how far the dragged
/// row moves. `rows` are `(pane, group, rect)` in display order; heights may differ.
pub(crate) fn session_drop_target<'a>(
    rows: &'a [(String, String, Rect)],
    pane_id: &str,
    group: &str,
    my: f32,
) -> Option<(&'a str, f32)> {
    let cur = rows.iter().position(|(id, _, _)| id == pane_id)?;
    let own = rows[cur].2;
    rows.iter().enumerate().find_map(|(i, (id, g, r))| {
        if i == cur || g != group {
            return None;
        }
        let mid = r.y + r.h * 0.5;
        if i > cur && my > mid {
            Some((id.as_str(), r.y + r.h - (own.y + own.h)))
        } else if i < cur && my < mid {
            Some((id.as_str(), r.y - own.y))
        } else {
            None
        }
    })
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
    pub(crate) selection: Option<Selection>,
    pub(crate) selecting_pane: bool,
    /// When the text may scroll again under a selection dragged past its edge.
    pub(crate) edge_scroll_at: Option<Instant>,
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
    /// A button is held on something that follows the pointer.
    pub(crate) fn is_dragging(&self) -> bool {
        self.dragging_divider.is_some()
            || self.dragging_tab.is_some()
            || self.dragging_session.is_some()
            || self.dragging_sidebar
            || self.selecting_pane
            || self.selecting_warp_dock.is_some()
            || self.mouse_down_in_tui.is_some()
    }

    /// Clears the in-progress pointer gestures (drags, selection drag, TUI motion tracking).
    /// `mouse_down_in_tui` is left to the caller, which owes the TUI a matching release first.
    pub(crate) fn reset_pointer(&mut self) {
        self.last_tui_motion_cell = None;
        self.dragging_divider = None;
        self.dragging_tab = None;
        self.dragging_session = None;
        self.selecting_pane = false;
        self.edge_scroll_at = None;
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

    #[test]
    fn a_dragged_row_lands_flush_whatever_the_row_heights() {
        let row = |id: &str, g: &str, y: f32, h: f32| {
            (id.to_string(), g.to_string(), Rect::new(0.0, y, 100.0, h))
        };
        // Tall agent, short shell, tall agent, then another project.
        let rows = [
            row("a", "x", 0.0, 38.0),
            row("sh", "x", 40.0, 26.0),
            row("b", "x", 68.0, 38.0),
            row("c", "y", 140.0, 38.0),
        ];
        let drop = |id, my| session_drop_target(&rows, id, "x", my);
        assert_eq!(drop("a", 50.0), None);
        assert_eq!(drop("a", 54.0), Some(("sh", 28.0)));
        assert_eq!(drop("sh", 88.0), Some(("b", 40.0)));
        assert_eq!(drop("sh", 10.0), Some(("a", -40.0)));
        assert_eq!(drop("b", 160.0), None, "other project");
    }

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
            selection: Some(Selection::default()),
            selecting_pane: true,
            edge_scroll_at: Some(Instant::now()),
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
