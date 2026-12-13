use crate::*;

impl RuloApp {
    pub(crate) fn on_redraw_requested(&mut self) {
        if self.window_occluded {
            return;
        }
        let Some(renderer) = &mut self.renderer else {
            return;
        };
        let (w, h) = renderer.logical_size();
        let sel_ref = self
            .interaction
            .selection
            .as_ref()
            .map(|(pid, a, b)| (pid.as_str(), *a, *b));
        let preview_ref = self.active_preview.as_ref().map(|p| HoverPreviewView {
            detected: &p.detected,
            data: &p.data,
            anchor_rect: p.anchor_rect,
        });
        let now = Instant::now();
        let toast_ref = self
            .toast
            .as_ref()
            .and_then(|(msg, exp)| if now < *exp { Some(msg.as_str()) } else { None });
        let anim_time = self.anim_epoch.elapsed().as_secs_f32();
        self.last_anim_frame = now;
        let dragging_tab_param = self
            .interaction
            .dragging_tab
            .as_ref()
            .filter(|d| d.active)
            .map(|d| (d.tab_idx, d.current_x - d.start_x));
        let dragging_session_param = self
            .interaction
            .dragging_session
            .as_ref()
            .filter(|d| d.active)
            .map(|d| (d.pane_id.as_str(), d.current_y - d.start_y));
        let hovered_url_ref = self
            .interaction
            .hovered_url
            .as_ref()
            .map(|u| (u.pane_id.as_str(), u.row, u.col_start, u.col_end));
        let frame = build_ui_frame(UiFrameInput {
            dl: &mut self.draw_list,
            view: &self.view,
            chrome: &self.chrome,
            config: &self.config,
            theme: &self.theme,
            atlas: &mut renderer.atlas,
            icons: &renderer.icons,
            width: w,
            height: h,
            mouse_pos: self.mouse_pos,
            window_focused: self.window_focused,
            settings_open: self.settings_open,
            settings_tab: self.settings_tab,
            capturing_shortcut: self.capturing_shortcut.as_deref(),
            settings_scroll: self.settings_scroll,
            selection: sel_ref,
            hover_preview: preview_ref,
            hovered_url: hovered_url_ref,
            toast: toast_ref,
            anim_time_secs: anim_time,
            arc_anim: &mut self.arc_anim,
            dragging_tab: dragging_tab_param,
            dragging_session: dragging_session_param,
            app_metrics: self.app_metrics,
            warp_prompts: &self.warp_prompts,
            ime_preedit: Some(self.ime.preedit()).filter(|p| !p.is_empty()),
        });
        self.hit_regions = frame.hit_regions;
        self.sidebar_list_rect = frame.sidebar_list_rect;
        self.action_row_rects = frame.action_row_rects;
        self.tab_rects = frame.tab_rects;
        self.session_row_rects = frame.session_row_rects;
        self.filter_anim_interval_ms = frame.filter_anim_interval_ms;
        self.main_rect = frame.main_rect;
        self.pane_rects = frame.pane_rects;
        self.pane_output_layouts = frame.pane_output_layouts;
        self.warp_dock_layouts = frame.warp_dock_layouts;
        self.search_ime_anchor = frame.search_ime_anchor;
        if let Some(ref mut preview) = self.active_preview {
            preview.popover_rect = frame.preview_popover_rect;
        }

        // After a transparent re-attach the daemon knows nothing about this client's sizes.
        let generation = self.client.connection_generation();
        if generation != self.pane_sizes_generation {
            self.pane_sizes_generation = generation;
            self.last_pane_sizes.clear();
        }
        self.last_pane_sizes
            .retain(|pid, _| self.view.session(pid).is_some());
        // Notify daemon only when a visible pane's grid (cols, rows) changed
        for (pid, cols, rows) in frame.pane_sizes {
            if self.last_pane_sizes.get(&pid).copied() != Some((cols, rows)) {
                self.last_pane_sizes.insert(pid.clone(), (cols, rows));
                self.client.send(ClientRequest::ResizePane {
                    pane_id: pid,
                    cols,
                    rows,
                });
            }
        }

        renderer.render(&self.draw_list, self.theme.window_bg);
        self.update_ime_cursor_area();
    }

    pub(crate) fn on_about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if !self.pending_dropped_files.is_empty() {
            let paths = std::mem::take(&mut self.pending_dropped_files);
            let (mx, my) = self.mouse_pos;
            let target_pane = self
                .pane_rects
                .iter()
                .find(|(_, r)| r.contains(mx, my))
                .map(|(id, _)| id.clone())
                .or_else(|| self.view.focused_pane_id().map(str::to_string));
            if let Some(pid) = target_pane {
                self.interaction.selection = None;
                self.active_preview = None;
                self.client.send(ClientRequest::FocusPane {
                    pane_id: pid.clone(),
                });
                let formatted = format_paths_for_paste(&paths);
                if self.is_pane_warp_dock_active(&pid) {
                    self.warp_prompts.get_mut(&pid).insert_str(&formatted);
                    self.request_redraw();
                } else {
                    self.client.send(ClientRequest::PasteText {
                        pane_id: pid,
                        text: formatted,
                    });
                }
                let label = if paths.len() == 1 {
                    paths[0]
                        .file_name()
                        .map(|n| format!("Attached {}", n.to_string_lossy()))
                        .unwrap_or_else(|| "Attached file".to_string())
                } else {
                    format!("Attached {} files", paths.len())
                };
                self.show_toast(label);
            }
        }

        let now = Instant::now();
        let mut next_wakeup: Option<Instant> = None;
        let mut need_redraw = false;

        if let Some((_, exp)) = self.toast {
            if now >= exp {
                self.toast = None;
                need_redraw = true;
            } else {
                next_wakeup = Some(exp);
            }
        }

        if let Some(ref preview) = self.active_preview {
            if let Some(left_at) = preview.left_at {
                let close_at = left_at + Duration::from_millis(220);
                if now >= close_at {
                    self.active_preview = None;
                    need_redraw = true;
                } else {
                    next_wakeup = Some(match next_wakeup {
                        Some(cur) => cur.min(close_at),
                        None => close_at,
                    });
                }
            }
        }

        // Smooth 60fps hover-split animation for the full-width [New session | Search] row
        let mut animate_action_row = false;
        if !self.window_occluded && self.chrome.sidebar_expanded && !self.settings_open {
            let (mx, my) = self.mouse_pos;
            let (hover_new, hover_search) = match self.action_row_rects {
                Some((nr, sr)) => (nr.contains(mx, my), sr.contains(mx, my)),
                None => (false, false),
            };
            let target_split: f32 = if self.chrome.search_focused
                || !self.chrome.search_query.is_empty()
                || hover_search
            {
                1.0
            } else if hover_new {
                -1.0
            } else {
                0.0
            };

            let dt = now
                .saturating_duration_since(self.last_anim_frame)
                .as_secs_f32()
                .clamp(0.004, 0.05);
            let k = (dt * 18.0).min(1.0);
            let diff = target_split - self.chrome.action_split;
            if diff.abs() <= 0.008 {
                if (self.chrome.action_split - target_split).abs() > f32::EPSILON {
                    self.chrome.action_split = target_split;
                    need_redraw = true;
                }
            } else {
                self.chrome.action_split += diff * k;
                need_redraw = true;
                animate_action_row = true;
            }
        }

        // Drive smooth 60fps animation when compact rail has Working AI chat OR action row is easing
        let animate_compact_loader =
            !self.window_occluded
                && self.window_focused
                && !self.chrome.sidebar_expanded
                && !self.settings_open
                && self.view.sessions.iter().any(|s| {
                    !s.archived && s.agent.is_ai_agent() && s.status == AgentStatus::Working
                });
        if animate_compact_loader || animate_action_row {
            let next_frame = self.last_anim_frame + Duration::from_millis(16);
            let wake_at = if now >= next_frame {
                self.request_redraw();
                now + Duration::from_millis(16)
            } else {
                next_frame
            };
            next_wakeup = Some(match next_wakeup {
                Some(cur) => cur.min(wake_at),
                None => wake_at,
            });
        } else if !self.window_occluded && self.window_focused && !self.settings_open {
            if let Some(interval_ms) = self.filter_anim_interval_ms {
                let step = Duration::from_millis(interval_ms);
                let next_frame = self.last_anim_frame + step;
                let wake_at = if now >= next_frame {
                    self.request_redraw();
                    now + step
                } else {
                    next_frame
                };
                next_wakeup = Some(match next_wakeup {
                    Some(cur) => cur.min(wake_at),
                    None => wake_at,
                });
            }
        }

        // Low-frequency (2s) native GUI + Metal GPU telemetry sampling (zero wakeups when occluded/unfocused)
        if !self.window_occluded && self.window_focused && self.chrome.sidebar_expanded {
            let metrics_interval = Duration::from_secs(2);
            let next_sample = self.last_metrics_sample + metrics_interval;
            if now >= next_sample {
                let elapsed = now
                    .saturating_duration_since(self.last_metrics_sample)
                    .as_secs_f64();
                let usage = rulo_core::sample_pid_usage(std::process::id() as i32);
                let gui_cpu = if self.last_gui_cpu_ns > 0 {
                    rulo_core::compute_cpu_percent(self.last_gui_cpu_ns, usage.cpu_time_ns, elapsed)
                } else {
                    0.0
                };
                let (gpu_pct, gpu_vram) = self
                    .renderer
                    .as_mut()
                    .map(|r| r.sample_gpu_metrics(elapsed))
                    .unwrap_or((0.0, 0));

                let temp_c = rulo_core::sample_soc_temperature_c();

                let prev = self.app_metrics;
                self.app_metrics = AppResourceMetrics {
                    gui_rss_bytes: usage.rss_bytes,
                    gui_cpu_percent: gui_cpu,
                    gpu_percent: gpu_pct,
                    gpu_vram_bytes: gpu_vram,
                    temp_celsius: temp_c,
                };
                self.last_gui_cpu_ns = usage.cpu_time_ns;
                self.last_metrics_sample = now;

                let changed = (prev.gui_rss_bytes / (1024 * 1024))
                    != (usage.rss_bytes / (1024 * 1024))
                    || (prev.gui_cpu_percent.round() as u32) != (gui_cpu.round() as u32)
                    || (prev.gpu_percent.round() as u32) != (gpu_pct.round() as u32)
                    || (prev.gpu_vram_bytes / (1024 * 1024)) != (gpu_vram / (1024 * 1024))
                    || prev.temp_celsius.map(|t| t.round() as i32)
                        != temp_c.map(|t| t.round() as i32);
                if changed {
                    need_redraw = true;
                }
                let wake_at = now + metrics_interval;
                next_wakeup = Some(match next_wakeup {
                    Some(cur) => cur.min(wake_at),
                    None => wake_at,
                });
            } else {
                next_wakeup = Some(match next_wakeup {
                    Some(cur) => cur.min(next_sample),
                    None => next_sample,
                });
            }
        }

        if need_redraw {
            self.update_cursor_icon();
            self.request_redraw();
        }

        self.flush_config_if_due();
        if self.config_dirty {
            let due = self.last_config_save.unwrap_or(now) + CONFIG_SAVE_DEBOUNCE;
            next_wakeup = Some(next_wakeup.map_or(due, |cur| cur.min(due)));
        }

        if let Some(until) = next_wakeup {
            event_loop.set_control_flow(ControlFlow::WaitUntil(until));
        } else {
            event_loop.set_control_flow(ControlFlow::Wait);
        }
    }
}
