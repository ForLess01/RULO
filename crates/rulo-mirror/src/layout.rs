//! Character-cell layout for single-pane and split-pane mirror views.
//!
//! Converts `SplitNode` trees into integer cell rectangles plus 1-cell Unicode box-drawing
//! dividers (`│`, `─`, `┼`, `├`, `┤`, `┬`, `┴`). On narrow portrait screens, `SplitViewMode::Auto`
//! keeps the focused pane full screen so text stays readable; users can toggle split viewing
//! explicitly at any time (`Ctrl+B z` or tapping the split toggle in the status bar).

use rulo_core::ipc::{TabView, WorkspaceView};
use rulo_core::workspace::{SplitDirection, SplitNode};

/// Minimum viewport dimensions for automatically showing splits in `SplitViewMode::Auto`.
const AUTO_MIN_VIEWPORT_COLS: usize = 60;
const AUTO_MIN_VIEWPORT_ROWS: usize = 10;
const AUTO_MIN_LEAF_COLS: usize = 16;
const AUTO_MIN_LEAF_ROWS: usize = 4;

/// Absolute minimum per-pane dimensions when the user explicitly forces split view.
const FORCE_MIN_LEAF_COLS: usize = 8;
const FORCE_MIN_LEAF_ROWS: usize = 3;

const DIR_UP: u8 = 1 << 0;
const DIR_DOWN: u8 = 1 << 1;
const DIR_LEFT: u8 = 1 << 2;
const DIR_RIGHT: u8 = 1 << 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SplitViewMode {
    /// Show splits when the terminal is wide enough; otherwise focus a single pane.
    #[default]
    Auto,
    /// Show splits whenever every pane fits at least `FORCE_MIN_LEAF_*` cells.
    Splits,
    /// Always show only the focused pane full screen.
    Single,
}

impl SplitViewMode {
    /// Toggles between multi-pane and single-pane views based on whether splits are currently visible.
    pub fn toggle(self, currently_split: bool) -> Self {
        if currently_split {
            Self::Single
        } else {
            Self::Splits
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CellRect {
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub h: usize,
}

impl CellRect {
    pub fn contains(&self, col: usize, row: usize) -> bool {
        col >= self.x && col < self.x + self.w && row >= self.y && row < self.y + self.h
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaneLayout {
    pub pane_id: String,
    pub rect: CellRect,
    pub focused: bool,
}

#[derive(Debug, Clone)]
pub struct ScreenLayout {
    pub cols: usize,
    pub rows: usize,
    /// Columns to the left of the panes that belong to the session list.
    pub left: usize,
    pub panes: Vec<PaneLayout>,
    /// Flat row-major grid of `cols * rows`: `Some((glyph, touches_focused))` on divider cells.
    dividers: Vec<Option<(char, bool)>>,
    pub is_split_active: bool,
    pub has_splits: bool,
}

impl ScreenLayout {
    pub fn compute(
        view: Option<&WorkspaceView>,
        cols: usize,
        pane_rows: usize,
        mode: SplitViewMode,
    ) -> Self {
        let cols = cols.max(1);
        let pane_rows = pane_rows.max(1);
        let Some(tab) = view.and_then(|v| v.active_tab()) else {
            return Self::empty(cols, pane_rows);
        };
        Self::for_tab(tab, cols, pane_rows, mode)
    }

    pub fn for_tab(tab: &TabView, cols: usize, pane_rows: usize, mode: SplitViewMode) -> Self {
        let cols = cols.max(1);
        let pane_rows = pane_rows.max(1);
        let pane_count = tab.root.pane_ids().len();
        let has_splits = pane_count > 1;

        let try_splits = has_splits
            && !tab.zoomed
            && match mode {
                SplitViewMode::Single => false,
                SplitViewMode::Auto => {
                    cols >= AUTO_MIN_VIEWPORT_COLS && pane_rows >= AUTO_MIN_VIEWPORT_ROWS
                }
                SplitViewMode::Splits => true,
            };

        if try_splits {
            let (min_w, min_h) = match mode {
                SplitViewMode::Auto => (AUTO_MIN_LEAF_COLS, AUTO_MIN_LEAF_ROWS),
                SplitViewMode::Splits | SplitViewMode::Single => {
                    (FORCE_MIN_LEAF_COLS, FORCE_MIN_LEAF_ROWS)
                }
            };
            if let Some(layout) =
                build_split_layout(&tab.root, &tab.focused_pane, cols, pane_rows, min_w, min_h)
            {
                return layout;
            }
        }

        // Single focused pane occupying the entire viewport.
        let panes = vec![PaneLayout {
            pane_id: tab.focused_pane.clone(),
            rect: CellRect {
                x: 0,
                y: 0,
                w: cols,
                h: pane_rows,
            },
            focused: true,
        }];
        Self {
            cols,
            rows: pane_rows,
            left: 0,
            panes,
            dividers: Vec::new(),
            is_split_active: false,
            has_splits,
        }
    }

    fn empty(cols: usize, rows: usize) -> Self {
        Self {
            cols,
            rows,
            left: 0,
            panes: Vec::new(),
            dividers: Vec::new(),
            is_split_active: false,
            has_splits: false,
        }
    }

    /// Moves the panes right, to leave `left` columns for the session list.
    pub fn beside(mut self, left: usize) -> Self {
        self.left = left;
        for pane in &mut self.panes {
            pane.rect.x += left;
        }
        self
    }

    pub fn pane_at(&self, col: usize, row: usize) -> Option<&PaneLayout> {
        self.panes.iter().find(|p| p.rect.contains(col, row))
    }

    pub fn focused_pane(&self) -> Option<&PaneLayout> {
        self.panes.iter().find(|p| p.focused)
    }

    #[inline]
    pub fn divider_at(&self, col: usize, row: usize) -> Option<(char, bool)> {
        if self.dividers.is_empty() {
            return None;
        }
        let col = col.checked_sub(self.left)?;
        if col < self.cols && row < self.rows {
            self.dividers.get(row * self.cols + col).copied().flatten()
        } else {
            None
        }
    }
}

fn build_split_layout(
    root: &SplitNode,
    focused_pane: &str,
    cols: usize,
    rows: usize,
    min_w: usize,
    min_h: usize,
) -> Option<ScreenLayout> {
    let mut panes = Vec::new();
    let mut masks = vec![0u8; cols * rows];
    let bounds = CellRect {
        x: 0,
        y: 0,
        w: cols,
        h: rows,
    };
    if !layout_node(
        root,
        focused_pane,
        bounds,
        cols,
        rows,
        min_w,
        min_h,
        &mut panes,
        &mut masks,
    ) {
        return None;
    }

    let focused_rect = panes.iter().find(|p| p.focused).map(|p| p.rect);
    let mut dividers = vec![None; cols * rows];
    for r in 0..rows {
        for c in 0..cols {
            let mask = masks[r * cols + c];
            if mask == 0 {
                continue;
            }
            let ch = mask_to_box_char(mask);
            let touches_focused = focused_rect.is_some_and(|fr| cell_adjacent_to(c, r, fr));
            dividers[r * cols + c] = Some((ch, touches_focused));
        }
    }

    Some(ScreenLayout {
        cols,
        rows,
        left: 0,
        is_split_active: panes.len() > 1,
        has_splits: panes.len() > 1,
        panes,
        dividers,
    })
}

#[allow(clippy::too_many_arguments)]
fn layout_node(
    node: &SplitNode,
    focused_pane: &str,
    bounds: CellRect,
    total_cols: usize,
    total_rows: usize,
    min_w: usize,
    min_h: usize,
    panes: &mut Vec<PaneLayout>,
    masks: &mut [u8],
) -> bool {
    match node {
        SplitNode::Leaf(id) => {
            if bounds.w < min_w || bounds.h < min_h {
                return false;
            }
            panes.push(PaneLayout {
                pane_id: id.clone(),
                rect: bounds,
                focused: id == focused_pane,
            });
            true
        }
        SplitNode::Split {
            direction,
            ratio,
            first,
            second,
        } => {
            let r = ratio.clamp(0.15, 0.85);
            match direction {
                SplitDirection::Vertical => {
                    if bounds.w < min_w * 2 + 1 {
                        return false;
                    }
                    let usable = bounds.w - 1;
                    let first_w = ((usable as f32) * r)
                        .round()
                        .clamp(min_w as f32, (usable - min_w) as f32)
                        as usize;
                    let second_w = usable - first_w;
                    let div_x = bounds.x + first_w;

                    for row in bounds.y..bounds.y + bounds.h {
                        masks[row * total_cols + div_x] |= DIR_UP | DIR_DOWN;
                    }
                    // Connect smoothly into any parent horizontal divider immediately above/below.
                    if bounds.y > 0 {
                        let above = (bounds.y - 1) * total_cols + div_x;
                        if masks[above] != 0 {
                            masks[above] |= DIR_DOWN;
                            masks[bounds.y * total_cols + div_x] |= DIR_UP;
                        }
                    }
                    if bounds.y + bounds.h < total_rows {
                        let below = (bounds.y + bounds.h) * total_cols + div_x;
                        if masks[below] != 0 {
                            masks[below] |= DIR_UP;
                            masks[(bounds.y + bounds.h - 1) * total_cols + div_x] |= DIR_DOWN;
                        }
                    }

                    let first_rect = CellRect {
                        x: bounds.x,
                        y: bounds.y,
                        w: first_w,
                        h: bounds.h,
                    };
                    let second_rect = CellRect {
                        x: div_x + 1,
                        y: bounds.y,
                        w: second_w,
                        h: bounds.h,
                    };
                    layout_node(
                        first,
                        focused_pane,
                        first_rect,
                        total_cols,
                        total_rows,
                        min_w,
                        min_h,
                        panes,
                        masks,
                    ) && layout_node(
                        second,
                        focused_pane,
                        second_rect,
                        total_cols,
                        total_rows,
                        min_w,
                        min_h,
                        panes,
                        masks,
                    )
                }
                SplitDirection::Horizontal => {
                    if bounds.h < min_h * 2 + 1 {
                        return false;
                    }
                    let usable = bounds.h - 1;
                    let first_h = ((usable as f32) * r)
                        .round()
                        .clamp(min_h as f32, (usable - min_h) as f32)
                        as usize;
                    let second_h = usable - first_h;
                    let div_y = bounds.y + first_h;

                    for col in bounds.x..bounds.x + bounds.w {
                        masks[div_y * total_cols + col] |= DIR_LEFT | DIR_RIGHT;
                    }
                    // Connect smoothly into any parent vertical divider immediately left/right.
                    if bounds.x > 0 {
                        let left = div_y * total_cols + (bounds.x - 1);
                        if masks[left] != 0 {
                            masks[left] |= DIR_RIGHT;
                            masks[div_y * total_cols + bounds.x] |= DIR_LEFT;
                        }
                    }
                    if bounds.x + bounds.w < total_cols {
                        let right = div_y * total_cols + (bounds.x + bounds.w);
                        if masks[right] != 0 {
                            masks[right] |= DIR_LEFT;
                            masks[div_y * total_cols + (bounds.x + bounds.w - 1)] |= DIR_RIGHT;
                        }
                    }

                    let first_rect = CellRect {
                        x: bounds.x,
                        y: bounds.y,
                        w: bounds.w,
                        h: first_h,
                    };
                    let second_rect = CellRect {
                        x: bounds.x,
                        y: div_y + 1,
                        w: bounds.w,
                        h: second_h,
                    };
                    layout_node(
                        first,
                        focused_pane,
                        first_rect,
                        total_cols,
                        total_rows,
                        min_w,
                        min_h,
                        panes,
                        masks,
                    ) && layout_node(
                        second,
                        focused_pane,
                        second_rect,
                        total_cols,
                        total_rows,
                        min_w,
                        min_h,
                        panes,
                        masks,
                    )
                }
            }
        }
    }
}

fn mask_to_box_char(mask: u8) -> char {
    match mask {
        m if m == (DIR_UP | DIR_DOWN | DIR_LEFT | DIR_RIGHT) => '┼',
        m if m == (DIR_UP | DIR_DOWN | DIR_RIGHT) => '├',
        m if m == (DIR_UP | DIR_DOWN | DIR_LEFT) => '┤',
        m if m == (DIR_DOWN | DIR_LEFT | DIR_RIGHT) => '┬',
        m if m == (DIR_UP | DIR_LEFT | DIR_RIGHT) => '┴',
        m if (m & (DIR_LEFT | DIR_RIGHT)) != 0 => '─',
        _ => '│',
    }
}

fn cell_adjacent_to(col: usize, row: usize, rect: CellRect) -> bool {
    let horiz =
        row >= rect.y && row < rect.y + rect.h && (col + 1 == rect.x || col == rect.x + rect.w);
    let vert =
        col >= rect.x && col < rect.x + rect.w && (row + 1 == rect.y || row == rect.y + rect.h);
    horiz || vert
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tab_with(root: SplitNode, focused: &str) -> TabView {
        TabView {
            id: "t1".into(),
            space_id: String::new(),
            root,
            focused_pane: focused.into(),
            zoomed: false,
        }
    }

    #[test]
    fn vertical_split_places_divider_and_two_panes() {
        let root = SplitNode::Split {
            direction: SplitDirection::Vertical,
            ratio: 0.5,
            first: Box::new(SplitNode::Leaf("p1".into())),
            second: Box::new(SplitNode::Leaf("p2".into())),
        };
        let layout = ScreenLayout::for_tab(&tab_with(root, "p2"), 81, 20, SplitViewMode::Auto);
        assert!(layout.is_split_active);
        assert_eq!(layout.panes.len(), 2);
        assert_eq!(
            layout.panes[0].rect,
            CellRect {
                x: 0,
                y: 0,
                w: 40,
                h: 20
            }
        );
        assert_eq!(
            layout.panes[1].rect,
            CellRect {
                x: 41,
                y: 0,
                w: 40,
                h: 20
            }
        );
        assert_eq!(layout.divider_at(40, 5), Some(('│', true)));
        assert_eq!(layout.pane_at(10, 5).unwrap().pane_id, "p1");
        assert_eq!(layout.pane_at(50, 5).unwrap().pane_id, "p2");
        assert!(layout.pane_at(40, 5).is_none());
    }

    #[test]
    fn nested_split_produces_t_junction_on_parent_divider() {
        let root = SplitNode::Split {
            direction: SplitDirection::Vertical,
            ratio: 0.5,
            first: Box::new(SplitNode::Leaf("left".into())),
            second: Box::new(SplitNode::Split {
                direction: SplitDirection::Horizontal,
                ratio: 0.5,
                first: Box::new(SplitNode::Leaf("top_right".into())),
                second: Box::new(SplitNode::Leaf("bot_right".into())),
            }),
        };
        let layout = ScreenLayout::for_tab(&tab_with(root, "left"), 81, 21, SplitViewMode::Auto);
        assert!(layout.is_split_active);
        assert_eq!(layout.panes.len(), 3);
        // Column 40 is the vertical divider; row 10 is the right-hand horizontal divider.
        assert_eq!(layout.divider_at(40, 10), Some(('├', true)));
        assert_eq!(layout.divider_at(55, 10), Some(('─', false)));
    }

    #[test]
    fn auto_mode_collapses_splits_on_narrow_phone_screens_but_explicit_splits_shows_them() {
        let root = SplitNode::Split {
            direction: SplitDirection::Vertical,
            ratio: 0.5,
            first: Box::new(SplitNode::Leaf("p1".into())),
            second: Box::new(SplitNode::Leaf("p2".into())),
        };
        let tab = tab_with(root, "p1");

        let auto = ScreenLayout::for_tab(&tab, 42, 20, SplitViewMode::Auto);
        assert!(!auto.is_split_active);
        assert!(auto.has_splits);
        assert_eq!(auto.panes.len(), 1);
        assert_eq!(auto.panes[0].pane_id, "p1");

        let forced = ScreenLayout::for_tab(&tab, 42, 20, SplitViewMode::Splits);
        assert!(forced.is_split_active);
        assert_eq!(forced.panes.len(), 2);
    }

    #[test]
    fn single_mode_always_shows_only_focused_pane() {
        let root = SplitNode::Split {
            direction: SplitDirection::Horizontal,
            ratio: 0.5,
            first: Box::new(SplitNode::Leaf("p1".into())),
            second: Box::new(SplitNode::Leaf("p2".into())),
        };
        let layout = ScreenLayout::for_tab(&tab_with(root, "p2"), 120, 40, SplitViewMode::Single);
        assert!(!layout.is_split_active);
        assert!(layout.has_splits);
        assert_eq!(layout.panes.len(), 1);
        assert_eq!(layout.panes[0].pane_id, "p2");
    }

    #[test]
    fn zoomed_tab_never_renders_unstreamed_split_panes() {
        let root = SplitNode::Split {
            direction: SplitDirection::Vertical,
            ratio: 0.5,
            first: Box::new(SplitNode::Leaf("p1".into())),
            second: Box::new(SplitNode::Leaf("p2".into())),
        };
        let mut tab = tab_with(root, "p1");
        tab.zoomed = true;
        let layout = ScreenLayout::for_tab(&tab, 120, 40, SplitViewMode::Splits);
        assert!(!layout.is_split_active);
        assert!(layout.has_splits);
        assert_eq!(layout.panes.len(), 1);
        assert_eq!(layout.panes[0].pane_id, "p1");
    }
}
