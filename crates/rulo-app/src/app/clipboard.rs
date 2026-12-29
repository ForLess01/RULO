use crate::*;

impl RuloApp {
    pub(crate) fn handle_paste_clipboard(&mut self) {
        let Some(payload) = read_clipboard_payload() else {
            return;
        };

        if self.chrome.search_focused {
            match payload {
                ClipboardPayload::Text(text) => self.chrome.search_query.push_str(&text),
                ClipboardPayload::Files(paths) => {
                    if let Some(name) = paths.first().and_then(|p| p.file_name()) {
                        self.chrome.search_query.push_str(&name.to_string_lossy());
                    }
                }
                ClipboardPayload::Media { .. } => {}
            }
            return;
        }

        let Some(pid) = self.view.focused_pane_id().map(str::to_string) else {
            return;
        };
        self.interaction.selection = None;
        self.active_preview = None;
        let to_warp_dock = self.is_pane_warp_dock_active(&pid);

        match payload {
            ClipboardPayload::Text(text) => {
                if to_warp_dock {
                    self.warp_prompts.get_mut(&pid).insert_str(&text);
                    self.request_redraw();
                } else {
                    self.client
                        .send(ClientRequest::PasteText { pane_id: pid, text });
                }
            }
            ClipboardPayload::Files(paths) => {
                let formatted = format_paths_for_paste(&paths);
                if to_warp_dock {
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
                                format!("Pegado {}", n.to_string_lossy())
                            } else {
                                format!("Pasted {}", n.to_string_lossy())
                            }
                        })
                        .unwrap_or_else(|| {
                            rulo_core::tr("Pasted file", "Archivo pegado").to_string()
                        })
                } else if rulo_core::is_es() {
                    format!("Pegados {} archivos", paths.len())
                } else {
                    format!("Pasted {} files", paths.len())
                };
                self.show_toast(label);
            }
            ClipboardPayload::Media { ext, bytes } => {
                // Encoding (TIFF -> PNG) and writing the file can take long for big screenshots:
                // do it on a worker and finish the paste when the event comes back.
                let proxy = self.proxy.clone();
                thread::spawn(move || {
                    let result = materialize_clipboard_media(ext, &bytes);
                    let _ = proxy.send_event(AppEvent::ClipboardMedia {
                        pane_id: pid,
                        ext: if ext == "pdf" { "pdf" } else { "png" },
                        result,
                    });
                });
            }
        }
    }

    pub(crate) fn finish_clipboard_media(
        &mut self,
        pid: String,
        ext: &'static str,
        result: Result<PathBuf, String>,
    ) {
        match result {
            Ok(path) => {
                let formatted = format_paths_for_paste(&[path]);
                if self.is_pane_warp_dock_active(&pid) {
                    self.warp_prompts.get_mut(&pid).insert_str(&formatted);
                    self.request_redraw();
                } else {
                    self.client.send(ClientRequest::PasteText {
                        pane_id: pid,
                        text: formatted,
                    });
                }
                self.show_toast(if ext == "pdf" {
                    rulo_core::tr("Pasted PDF", "PDF pegado")
                } else {
                    rulo_core::tr("Pasted image", "Imagen pegada")
                });
            }
            Err(err) => {
                tracing::warn!("failed to save clipboard media: {}", err);
                self.show_toast(rulo_core::tr(
                    "Could not paste image",
                    "No se pudo pegar la imagen",
                ));
            }
        }
    }

    pub(crate) fn request_copy_active_selection(&mut self) {
        let Some(selection) = &self.interaction.selection else {
            return;
        };
        let Some(snap) = self.view.visible_panes.get(&selection.pane_id) else {
            return;
        };
        match selection.copied(snap) {
            Copied::Text(text) => {
                if !text.trim().is_empty() && copy_to_clipboard(&text) {
                    self.show_toast(rulo_core::tr("Copied", "Copiado"));
                }
            }
            Copied::Ask(start, end) => self.client.send(ClientRequest::ExtractLines {
                pane_id: selection.pane_id.clone(),
                start,
                end,
            }),
        }
    }
}
