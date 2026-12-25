use crate::*;

impl RuloApp {
    /// Pixel rect (x, y, w, h) of the focused text cursor, for IME candidate placement.
    pub(crate) fn focused_cursor_rect(&self) -> Option<(f32, f32, f32, f32)> {
        let renderer = self.renderer.as_ref()?;
        let cell_w = renderer.atlas.term_metrics.cell_w;
        let cell_h = renderer.atlas.term_metrics.cell_h;
        let pid = self.view.focused_pane_id()?;
        if self.is_pane_warp_dock_active(pid) {
            let layout = self.warp_dock_layouts.iter().find(|l| l.pane_id == pid)?;
            let state = self.warp_prompts.get(pid)?;
            let (line, col) = state.cursor_visual_pos(layout.max_cols);
            let (x, y) = ui::dock_caret_xy(
                layout.text_origin_x,
                layout.text_origin_y,
                layout.scroll_line,
                line,
                col,
                cell_w,
                cell_h,
            );
            return Some((x, y, cell_w, cell_h));
        }
        let compact = self.view.visible_panes.get(pid)?;
        let (_, out_rect, oy) = self
            .pane_output_layouts
            .iter()
            .find(|(id, _, _)| id == pid)?;
        let (pad_x, _) =
            ui::effective_pane_padding(self.config.pane_padding, self.pane_rects.len() > 1);
        Some((
            out_rect.x + pad_x + compact.cursor_col as f32 * cell_w,
            *oy + compact.cursor_row as f32 * cell_h,
            cell_w,
            cell_h,
        ))
    }

    /// Positions the OS IME candidate window next to the focused cursor.
    pub(crate) fn update_ime_cursor_area(&mut self) {
        if self.modal_open() {
            return;
        }
        let rect = if self.chrome.search_focused {
            self.search_ime_anchor.map(|(x, y, h)| (x, y, 1.0, h))
        } else {
            self.focused_cursor_rect()
        };
        let (Some(w), Some(area)) = (self.window.as_ref(), rect) else {
            return;
        };
        if !self.ime.move_cursor_area(area) {
            return;
        }
        let (x, y, cw, ch) = area;
        w.set_ime_cursor_area(LogicalPosition::new(x, y), LogicalSize::new(cw, ch));
    }

    /// Delivers IME-committed text to whichever input target currently has focus.
    pub(crate) fn deliver_ime_commit(&mut self, text: String) {
        if self.modal_open() {
            self.panel_write(&text);
            return;
        }
        if self.chrome.search_focused {
            self.chrome
                .search_query
                .extend(text.chars().filter(|c| !c.is_control()));
        } else if let Some(pid) = self.view.focused_pane_id().map(str::to_string) {
            if self.is_pane_warp_dock_active(&pid) {
                self.warp_prompts.insert_committed_text(&pid, &text);
            } else {
                self.interaction.selection = None;
                self.active_preview = None;
                self.client.send(ClientRequest::WriteBytes {
                    pane_id: pid,
                    bytes: text.into_bytes(),
                });
            }
        }
        self.request_redraw();
    }
}
