use crate::*;

impl RuloApp {
    #[inline]
    pub(crate) fn link_modifier_held(&self) -> bool {
        #[cfg(target_os = "macos")]
        {
            self.modifiers.super_key()
        }
        #[cfg(not(target_os = "macos"))]
        {
            self.modifiers.control_key()
        }
    }

    /// Updates Cmd+Hover (macOS) / Ctrl+Hover (Linux & Windows) URL detection under the cursor.
    pub(crate) fn update_hovered_url(&mut self) -> bool {
        if !self.link_modifier_held()
            || self.settings_open
            || self.interaction.dragging_sidebar
            || self.interaction.dragging_divider.is_some()
            || self.interaction.selecting_pane
        {
            let had = self.interaction.hovered_url.is_some();
            self.interaction.hovered_url = None;
            return had;
        }
        let (mx, my) = self.mouse_pos;
        let next = self
            .pane_rects
            .iter()
            .find(|(_, r)| r.contains(mx, my))
            .and_then(|(pid, _)| {
                let (row, col) = self.cell_at_point(pid, mx, my)?;
                let snap = self.view.visible_panes.get(pid)?;
                detect_url_at(pid, snap, row, col)
            });
        if next != self.interaction.hovered_url {
            self.interaction.hovered_url = next;
            true
        } else {
            false
        }
    }

    pub(crate) fn is_pane_warp_dock_active(&self, pane_id: &str) -> bool {
        self.config.input_mode == TerminalInputMode::Warp
            && self.warp_dock_layouts.iter().any(|l| l.pane_id == pane_id)
    }

    pub(crate) fn cell_at_point(&self, pane_id: &str, px: f32, py: f32) -> Option<(usize, usize)> {
        let renderer = self.renderer.as_ref()?;
        let cell_w = renderer.atlas.term_metrics.cell_w;
        let cell_h = renderer.atlas.term_metrics.cell_h;
        let multi_pane = self.pane_rects.len() > 1;
        let (pad_x, pad_y) = ui::effective_pane_padding(self.config.pane_padding, multi_pane);
        let (origin_x, origin_y) = if let Some((_, out_rect, oy)) = self
            .pane_output_layouts
            .iter()
            .find(|(id, _, _)| id == pane_id)
        {
            (out_rect.x + pad_x, *oy)
        } else {
            let (_, prect) = self.pane_rects.iter().find(|(id, _)| id == pane_id)?;
            (prect.x + pad_x, prect.y + pad_y)
        };
        let col = ((px - origin_x) / cell_w).floor().max(0.0) as usize;
        let row = ((py - origin_y) / cell_h).floor().max(0.0) as usize;
        Some((row, col))
    }

    pub(crate) fn span_rect_for_path(&self, detected: &DetectedPath) -> Option<Rect> {
        let renderer = self.renderer.as_ref()?;
        let cell_w = renderer.atlas.term_metrics.cell_w;
        let cell_h = renderer.atlas.term_metrics.cell_h;
        let multi_pane = self.pane_rects.len() > 1;
        let (pad_x, pad_y) = ui::effective_pane_padding(self.config.pane_padding, multi_pane);
        let (origin_x, origin_y) = if let Some((_, out_rect, oy)) = self
            .pane_output_layouts
            .iter()
            .find(|(id, _, _)| id == &detected.pane_id)
        {
            (out_rect.x + pad_x, *oy)
        } else {
            let (_, prect) = self
                .pane_rects
                .iter()
                .find(|(id, _)| id == &detected.pane_id)?;
            (prect.x + pad_x, prect.y + pad_y)
        };
        let x = origin_x + detected.col_start as f32 * cell_w;
        let y = origin_y + detected.row as f32 * cell_h;
        let cols = (detected.col_end.saturating_sub(detected.col_start) + 1) as f32;
        Some(Rect::new(x, y, (cols * cell_w).max(cell_w), cell_h))
    }

    /// Updates the hovered filesystem-path preview card. Returns `true` if visual state changed.
    pub(crate) fn update_hover_preview(&mut self) -> bool {
        if self.settings_open
            || self.interaction.dragging_sidebar
            || self.interaction.dragging_divider.is_some()
            || self.interaction.selecting_pane
        {
            self.interaction.last_hover_cell = None;
            let had = self.active_preview.is_some();
            self.active_preview = None;
            return had;
        }

        let (mx, my) = self.mouse_pos;

        // If cursor is currently inside the open popover card, keep it pinned & interactive!
        if let Some(ref mut preview) = self.active_preview {
            if let Some(pop) = preview.popover_rect {
                let padded = Rect::new(pop.x - 4.0, pop.y - 4.0, pop.w + 8.0, pop.h + 8.0);
                if padded.contains(mx, my) {
                    preview.left_at = None;
                    return false;
                }
            }
        }

        // Check if hovering a terminal pane cell that contains an existing filesystem path
        let hovered_pane = self
            .pane_rects
            .iter()
            .find(|(_, r)| r.contains(mx, my))
            .map(|(id, _)| id.clone());

        if let Some(pane_id) = hovered_pane {
            if let Some((row, col)) = self.cell_at_point(&pane_id, mx, my) {
                let cell_key = (pane_id.clone(), row, col);
                // Fast path: subpixel mouse motion inside the exact same terminal cell never changes
                // path detection results unless the pane content changed (which clears last_hover_cell).
                if self.interaction.last_hover_cell.as_ref() == Some(&cell_key) {
                    if let Some(ref mut preview) = self.active_preview {
                        if point_keeps_preview_open(
                            mx,
                            my,
                            preview.anchor_rect,
                            preview.popover_rect,
                        ) {
                            preview.left_at = None;
                        } else if preview.left_at.is_none() {
                            preview.left_at = Some(Instant::now());
                        }
                    }
                    return false;
                }
                self.interaction.last_hover_cell = Some(cell_key);

                if let (Some(snap), Some(sess)) = (
                    self.view.visible_panes.get(&pane_id),
                    self.view.session(&pane_id),
                ) {
                    let cwd = sess.cwd.clone();
                    if let Some(detected) =
                        self.path_cache.detect_at(&pane_id, snap, row, col, &cwd)
                    {
                        if let Some(anchor_rect) = self.span_rect_for_path(&detected) {
                            let is_same = self
                                .active_preview
                                .as_ref()
                                .map(|p| p.detected == detected)
                                .unwrap_or(false);
                            if is_same {
                                if let Some(ref mut p) = self.active_preview {
                                    p.anchor_rect = anchor_rect;
                                    p.left_at = None;
                                }
                                return false;
                            } else {
                                let data = self
                                    .path_cache
                                    .load_preview(&detected.resolved_path, detected.line_number);
                                self.active_preview = Some(ActivePathPreview {
                                    detected,
                                    anchor_rect,
                                    popover_rect: None,
                                    data,
                                    left_at: None,
                                });
                                return true;
                            }
                        }
                    }
                }
            }
        } else {
            self.interaction.last_hover_cell = None;
        }

        // Cursor is not directly on a path: keep open if inside bridge corridor, else start grace timer
        if let Some(ref mut preview) = self.active_preview {
            if point_keeps_preview_open(mx, my, preview.anchor_rect, preview.popover_rect) {
                preview.left_at = None;
            } else if preview.left_at.is_none() {
                preview.left_at = Some(Instant::now());
            }
        }
        false
    }

    pub(crate) fn update_cursor_icon(&self) {
        let Some(ref w) = self.window else {
            return;
        };
        if self.settings_open {
            w.set_cursor(CursorIcon::Default);
            return;
        }
        if self
            .interaction
            .dragging_tab
            .as_ref()
            .map(|d| d.active)
            .unwrap_or(false)
            || self
                .interaction
                .dragging_session
                .as_ref()
                .map(|d| d.active)
                .unwrap_or(false)
        {
            w.set_cursor(CursorIcon::Grabbing);
            return;
        }
        if self.interaction.dragging_sidebar {
            w.set_cursor(CursorIcon::ColResize);
            return;
        }
        if let Some(ref drag) = self.interaction.dragging_divider {
            w.set_cursor(match drag.direction {
                SplitDirection::Vertical => CursorIcon::ColResize,
                SplitDirection::Horizontal => CursorIcon::RowResize,
            });
            return;
        }
        let (mx, my) = self.mouse_pos;
        if let Some(hr) = self
            .hit_regions
            .iter()
            .rev()
            .find(|h| h.rect.contains(mx, my))
        {
            let icon = match hr.target {
                HitTarget::SidebarResize => CursorIcon::ColResize,
                HitTarget::Divider { direction, .. } => match direction {
                    SplitDirection::Vertical => CursorIcon::ColResize,
                    SplitDirection::Horizontal => CursorIcon::RowResize,
                },
                HitTarget::Pane(ref pid) => {
                    let over_path = self
                        .active_preview
                        .as_ref()
                        .map(|p| p.anchor_rect.contains(mx, my))
                        .unwrap_or(false);
                    let over_url = self
                        .interaction
                        .hovered_url
                        .as_ref()
                        .map(|u| u.pane_id == *pid)
                        .unwrap_or(false);
                    if over_path || over_url {
                        CursorIcon::Pointer
                    } else if self.pane_mouse_reporting(pid) && !self.modifiers.shift_key() {
                        CursorIcon::Default
                    } else {
                        CursorIcon::Text
                    }
                }
                HitTarget::WarpDock(_) => CursorIcon::Text,
                HitTarget::PreviewCard | HitTarget::TitlebarDrag | HitTarget::AppMetrics => {
                    CursorIcon::Default
                }
                _ => CursorIcon::Pointer,
            };
            w.set_cursor(icon);
        } else {
            w.set_cursor(CursorIcon::Default);
        }
    }
}

pub(crate) fn point_keeps_preview_open(
    mx: f32,
    my: f32,
    anchor: Rect,
    popover: Option<Rect>,
) -> bool {
    let anchor_pad = Rect::new(
        anchor.x - 4.0,
        anchor.y - 4.0,
        anchor.w + 8.0,
        anchor.h + 8.0,
    );
    if anchor_pad.contains(mx, my) {
        return true;
    }
    let Some(pop) = popover else {
        return false;
    };
    let pop_pad = Rect::new(pop.x - 6.0, pop.y - 6.0, pop.w + 12.0, pop.h + 12.0);
    if pop_pad.contains(mx, my) {
        return true;
    }
    // Bridge corridor between anchor and popover so moving straight to the buttons never dismisses it
    let bridge_left = anchor.x.min(pop.x) - 6.0;
    let bridge_right = (anchor.x + anchor.w).max(pop.x + pop.w) + 6.0;
    let (bridge_top, bridge_bot) = if pop.y + pop.h <= anchor.y {
        (pop.y + pop.h - 2.0, anchor.y + 2.0)
    } else {
        (anchor.y + anchor.h - 2.0, pop.y + 2.0)
    };
    mx >= bridge_left && mx <= bridge_right && my >= bridge_top && my <= bridge_bot
}
