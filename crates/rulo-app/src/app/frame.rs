use crate::*;

impl RuloApp {
    pub(crate) fn on_redraw_requested(&mut self) {
        if self.window_occluded {
            return;
        }
        self.deferred_redraw = self.frame_pacer.too_early(Instant::now());
        if self.deferred_redraw.is_some() {
            return;
        }
        self.tick_balloon();
        // The input mode may have changed since the screens came.
        for pid in ui::fill_agent_panes(&mut self.view, self.config.input_mode) {
            self.pane_cell_cache.mark_pane_dirty(&pid, None);
        }
        let modal = self.modal_open();
        let Some(renderer) = &mut self.renderer else {
            return;
        };
        #[cfg(all(target_os = "macos", not(feature = "wgpu-backend")))]
        if let Some(window) = self.window.as_ref() {
            renderer.configure_glass(window, self.config.glass);
        }
        let (w, h) = renderer.logical_size();
        let sel_ref = self.interaction.selection.as_ref();
        let now = Instant::now();
        if let Some(img) = self
            .active_preview
            .as_ref()
            .filter(|p| !modal && now >= p.show_after)
            .and_then(|p| p.data.as_ref())
            .and_then(|d| d.preview_image())
        {
            renderer.set_preview_image(img.key, img.width, img.height, &img.pixels);
        } else {
            renderer.clear_preview_image();
        }
        let preview_ref = self.active_preview.as_ref().map(|p| HoverPreviewView {
            detected: &p.detected,
            card: (now >= p.show_after)
                .then_some(p.data.as_ref())
                .flatten()
                .map(|data| (data, p.scroll_offset)),
            anchor_rect: p.anchor_rect,
        });
        let toast_ref = self
            .toast
            .as_ref()
            .and_then(|(msg, exp)| if now < *exp { Some(msg.as_str()) } else { None });
        let anim_time = self.anim_epoch.elapsed().as_secs_f32();
        self.frame_pacer.mark_rendered(now);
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
            .map(|u| (u.pane_id.as_str(), u.spans.as_slice()));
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
            notification_auth: self.notifier.auth_status(),
            selection: sel_ref,
            hover_preview: preview_ref,
            hovered_url: hovered_url_ref,
            toast: toast_ref,
            anim_time_secs: anim_time,
            reduce_motion: crate::orbital::system_reduce_motion(),
            arc_anim: &mut self.arc_anim,
            remote_ui: &mut self.remote_ui,
            dragging_tab: dragging_tab_param,
            dragging_session: dragging_session_param,
            app_metrics: self.app_metrics,
            warp_prompts: &self.warp_prompts,
            warp_blocks: &mut self.warp_blocks,
            ime_preedit: Some(self.ime.preedit()).filter(|p| !p.is_empty()),
            pane_cell_cache: &mut self.pane_cell_cache,
            context_menu: self.context_menu.as_ref(),
        });
        self.hit_regions = frame.hit_regions;
        self.controls = frame.controls;
        self.sidebar_list_rect = frame.sidebar_list_rect;
        self.sidebar_max_scroll = frame.sidebar_max_scroll;
        self.tab_rects = frame.tab_rects;
        self.session_row_rects = frame.session_row_rects;
        self.filter_anim_interval_ms = frame.filter_anim_interval_ms;
        self.smooth_anim = frame.smooth_anim;
        self.settings_move = frame.settings_move;
        self.main_rect = frame.main_rect;
        self.pane_rects = frame.pane_rects;
        self.pane_output_layouts = frame.pane_output_layouts;
        self.warp_dock_layouts = frame.warp_dock_layouts;
        self.warp_palette_rect = frame.warp_palette_rect;
        self.search_ime_anchor = frame.search_ime_anchor;
        if let Some(ref mut preview) = self.active_preview {
            preview.popover_rect = frame.preview_popover_rect;
        }

        let view = &self.view;
        let changed = self.pane_size_sync.changes(
            self.client.connection_generation(),
            frame.pane_sizes,
            |pid| view.session(pid).is_some(),
        );
        for (pane_id, cols, rows) in changed {
            self.client.send(ClientRequest::ResizePane {
                pane_id,
                cols,
                rows,
            });
        }

        if renderer.render(&mut self.draw_list, self.theme.window_bg) {
            self.frame_pacer.mark_presented(now);
        }
        self.update_ime_cursor_area();
        self.drop_missing_control();
        // The list can shrink under the current offset (closed sessions, rail toggle, resize).
        if self.chrome.sidebar_scroll > self.sidebar_max_scroll {
            self.chrome.sidebar_scroll = self.sidebar_max_scroll;
            self.request_redraw();
        }

        // The text may have moved under the pointer.
        if self.interaction.selecting_pane && self.extend_selection_to_pointer() {
            self.request_redraw();
        }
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
                        .map(|n| {
                            if rulo_core::is_es() {
                                format!("Adjuntado {}", n.to_string_lossy())
                            } else {
                                format!("Attached {}", n.to_string_lossy())
                            }
                        })
                        .unwrap_or_else(|| {
                            rulo_core::tr("Attached file", "Archivo adjuntado").to_string()
                        })
                } else if rulo_core::is_es() {
                    format!("{} archivos adjuntados", paths.len())
                } else {
                    format!("Attached {} files", paths.len())
                };
                self.show_toast(label);
            }
        }

        let now = Instant::now();
        let mut next_wakeup: Option<Instant> = None;
        let mut need_redraw = false;

        if let Some(at) = self.deferred_redraw {
            if now >= at {
                self.deferred_redraw = None;
                self.request_redraw();
            } else {
                next_wakeup = Some(at);
            }
        }

        if let Some((_, exp)) = self.toast {
            if now >= exp {
                self.toast = None;
                need_redraw = true;
            } else {
                next_wakeup = Some(next_wakeup.map_or(exp, |cur| cur.min(exp)));
            }
        }

        let mut spawn_preview: Option<(u64, std::path::PathBuf, Option<usize>, Option<usize>)> =
            None;
        if let Some(ref mut preview) = self.active_preview {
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
            } else if preview.popover_rect.is_none() {
                if now >= preview.show_after {
                    if preview.data.is_some() {
                        need_redraw = true;
                    } else if !preview.load_started {
                        preview.load_started = true;
                        spawn_preview = Some((
                            preview.request_id,
                            preview.detected.resolved_path.clone(),
                            preview.detected.line_number,
                            preview.detected.end_line,
                        ));
                    }
                } else {
                    next_wakeup = Some(match next_wakeup {
                        Some(cur) => cur.min(preview.show_after),
                        None => preview.show_after,
                    });
                }
            }
        }
        if let Some((request_id, path, line_number, end_line)) = spawn_preview {
            let proxy = self.proxy.clone();
            let lang = self.config.language;
            thread::spawn(move || {
                rulo_core::i18n::set_lang(lang);
                let data = build_file_preview(&path, line_number, end_line);
                let _ = proxy.send_event(AppEvent::PathPreviewLoaded {
                    request_id,
                    path,
                    line_number,
                    end_line,
                    data,
                });
            });
        }

        if let Some(at) = self.scroll_at_selection_edge(now) {
            next_wakeup = Some(next_wakeup.map_or(at, |cur| cur.min(at)));
        }

        // Smoothly fade native macOS traffic lights in on top-left corner hover, and back out at rest.
        // Skip the AppKit FFI hit-test completely when traffic lights are already hidden and the
        // cursor is outside the topbar zone. Native NSWindowButtons are composited by AppKit,
        // so animating their alpha never needs a GPU `request_redraw()`.
        let mut animate_traffic_lights = false;
        if cfg!(target_os = "macos")
            && !self.window_occluded
            && self.window_focused
            && (self.traffic_lights_alpha > 0.01 || self.mouse_pos.1 <= ui::TOPBAR_H + 14.0)
            && let Some(ref w) = self.window
        {
            let tl_dt = now
                .saturating_duration_since(self.last_tl_tick)
                .as_secs_f32()
                .clamp(0.001, 0.05);
            self.last_tl_tick = now;
            let in_zone =
                !self.modal_open() && platform::is_pointer_in_traffic_lights_zone(w, ui::TOPBAR_H);
            let target_tl = if in_zone { 1.0f32 } else { 0.0f32 };
            let k = (tl_dt * 20.0).min(1.0);
            let diff = target_tl - self.traffic_lights_alpha;
            if diff.abs() <= 0.01 {
                if (self.traffic_lights_alpha - target_tl).abs() > f32::EPSILON {
                    self.traffic_lights_alpha = target_tl;
                    platform::set_macos_traffic_lights_alpha(w, target_tl as f64);
                }
            } else {
                self.traffic_lights_alpha += diff * k;
                platform::set_macos_traffic_lights_alpha(w, self.traffic_lights_alpha as f64);
                animate_traffic_lights = true;
            }
            // While revealed, poll lightly so leaving upward past NSThemeFrame always fades them out.
            if self.traffic_lights_alpha > 0.01 && !animate_traffic_lights {
                let check_at = now + Duration::from_millis(120);
                next_wakeup = Some(match next_wakeup {
                    Some(cur) => cur.min(check_at),
                    None => check_at,
                });
            }
        } else {
            self.last_tl_tick = now;
        }
        if animate_traffic_lights {
            let tl_wake = now + Duration::from_millis(16);
            next_wakeup = Some(match next_wakeup {
                Some(cur) => cur.min(tl_wake),
                None => tl_wake,
            });
        }

        // Finite interactive transitions (orbital arc easing, attention countdown) run at
        // display Hz; continuous ambient indicators (loading borders, sidebar spinners) use
        // the interval the frame asked for, 20 Hz at most.
        let smooth_ui_anim =
            !self.window_occluded && self.window_focused && !self.modal_open() && self.smooth_anim;
        if smooth_ui_anim {
            let (due, wake_at) = self.frame_pacer.pace(now, None);
            if due {
                self.request_redraw();
            }
            next_wakeup = Some(match next_wakeup {
                Some(cur) => cur.min(wake_at),
                None => wake_at,
            });
        } else if !self.window_occluded
            && self.window_focused
            && (!self.modal_open() || self.settings_move)
        {
            if let Some(interval_ms) = self.filter_anim_interval_ms {
                let (due, wake_at) = self
                    .frame_pacer
                    .pace(now, Some(Duration::from_millis(interval_ms)));
                if due {
                    self.request_redraw();
                }
                next_wakeup = Some(match next_wakeup {
                    Some(cur) => cur.min(wake_at),
                    None => wake_at,
                });
            }
        }

        // Low-frequency (3s) native GUI + Metal GPU telemetry sampling (zero wakeups when occluded/unfocused)
        // Always poll when focused & visible because the telemetry pill lives in the top titlebar
        // and remains visible when the sidebar is collapsed or Focus mode is active.
        if !self.window_occluded && self.window_focused {
            let metrics_interval = Duration::from_secs(3);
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

                let temp_c = self.thermometer.poll();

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
