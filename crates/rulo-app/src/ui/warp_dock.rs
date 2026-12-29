use super::*;
use crate::warp_prompt::{
    CommandRisk, CompletionKind, DockPalette, PALETTE_VISIBLE_ROWS, PromptSpan, PromptTokenKind,
    detect_command_risk, tokenize_shell_command,
};
use rulo_core::tr;
use std::collections::HashSet;
use std::path::Path;

fn risk_label(r: CommandRisk) -> &'static str {
    match r.label() {
        "force push" => tr("force push", "push forzado"),
        "disk write" => tr("disk write", "escritura en disco"),
        "SQL drop" => tr("SQL drop", "borrado SQL"),
        other => other,
    }
}

/// Single source of truth for the Warp Command Dock's visual proportions.
pub(super) struct WarpDockMetrics;

impl WarpDockMetrics {
    pub const FLOATING_RADIUS: f32 = 12.0;
    pub const PAD_X: f32 = 14.0;
    pub const HEADER_H: f32 = 28.0;
    pub const EDITOR_TOP_PAD: f32 = 8.0;
    pub const EDITOR_BOT_PAD: f32 = 11.0;
    pub const GUTTER_W: f32 = 20.0;

    /// Computes `(output_rect, dock_card_rect, max_cols)` for a pane in Warp input mode.
    pub fn layout(
        prect: Rect,
        multi_pane: bool,
        style: WarpDockStyle,
        cell_w: f32,
        cell_h: f32,
        prompt: &WarpPromptState,
    ) -> (Rect, Rect, usize) {
        let inset = match style {
            WarpDockStyle::Docked => 0.0f32,
            WarpDockStyle::Floating => {
                if multi_pane {
                    6.0f32
                } else {
                    10.0f32
                }
            }
        };
        let card_w = (prect.w - inset * 2.0).max(80.0);
        let text_area_w = (card_w - Self::PAD_X * 2.0 - Self::GUTTER_W).max(cell_w * 8.0);
        let max_cols = (text_area_w / cell_w).floor().max(8.0) as usize;
        let line_count = if prompt.is_history_search_open() {
            1
        } else {
            prompt.wrapped_lines(max_cols).len().clamp(1, 6)
        };
        let desired_dock_h = Self::HEADER_H
            + 1.0
            + Self::EDITOR_TOP_PAD
            + (line_count as f32 * cell_h)
            + Self::EDITOR_BOT_PAD;
        let max_dock_h = (prect.h * 0.44).max(70.0);
        let dock_h = desired_dock_h.min(max_dock_h);
        let total_bottom = dock_h + inset;
        let out_h = (prect.h - total_bottom).max(cell_h * 3.0);
        let out_r = Rect::new(prect.x, prect.y, prect.w, out_h);
        let card_r = Rect::new(
            prect.x + inset,
            out_r.y + out_r.h,
            card_w,
            (prect.h - out_h - inset).max(58.0),
        );
        (out_r, card_r, max_cols)
    }
}

/// Bundled rendering inputs for `draw_warp_command_dock`.
pub(super) struct WarpDockInput<'a> {
    pub pane_id: &'a str,
    pub dock_rect: Rect,
    pub style: WarpDockStyle,
    pub max_cols: usize,
    pub focused: bool,
    pub mouse_pos: (f32, f32),
    pub settings_open: bool,
    pub session: Option<&'a SessionView>,
    pub prompt: &'a WarpPromptState,
    pub history: &'a CommandHistory,
    pub ime_preedit: Option<&'a str>,
}

/// Deferred floating History / Completions sheet rendered above panes in `overlays.rs`.
#[derive(Debug, Clone)]
pub(super) struct DeferredWarpPopover {
    pub pane_id: String,
    pub dock_rect: Rect,
}

fn prompt_token_style(kind: PromptTokenKind, theme: &Theme, is_light: bool) -> (Rgba, FontFace) {
    let color = if is_light {
        match kind {
            PromptTokenKind::CommandValid => Rgba::new(0.08, 0.48, 0.28, 1.0),
            PromptTokenKind::CommandUnknown => Rgba::new(0.76, 0.22, 0.22, 1.0),
            PromptTokenKind::Subcommand => Rgba::new(0.11, 0.36, 0.74, 1.0),
            PromptTokenKind::Flag => Rgba::new(0.13, 0.44, 0.62, 1.0),
            PromptTokenKind::String => Rgba::new(0.68, 0.36, 0.06, 1.0),
            PromptTokenKind::EnvVar => Rgba::new(0.54, 0.18, 0.68, 1.0),
            PromptTokenKind::Operator => Rgba::new(0.42, 0.44, 0.52, 1.0),
            PromptTokenKind::Number => Rgba::new(0.74, 0.32, 0.08, 1.0),
            PromptTokenKind::Comment => Rgba::new(0.48, 0.51, 0.57, 1.0),
            PromptTokenKind::Path => Rgba::new(0.09, 0.45, 0.52, 1.0),
            PromptTokenKind::Plain => theme.text_primary,
        }
    } else {
        match kind {
            PromptTokenKind::CommandValid => theme.status_done.mix(theme.text_primary, 0.18),
            PromptTokenKind::CommandUnknown => theme.status_failed.mix(theme.text_primary, 0.12),
            PromptTokenKind::Subcommand => Rgba::new(0.52, 0.76, 1.0, 1.0),
            PromptTokenKind::Flag => Rgba::new(0.56, 0.81, 0.96, 1.0),
            PromptTokenKind::String => Rgba::new(0.95, 0.79, 0.46, 1.0),
            PromptTokenKind::EnvVar => Rgba::new(0.78, 0.60, 0.99, 1.0),
            PromptTokenKind::Operator => Rgba::new(0.70, 0.74, 0.84, 1.0),
            PromptTokenKind::Number => Rgba::new(0.97, 0.68, 0.43, 1.0),
            PromptTokenKind::Comment => theme.text_muted,
            PromptTokenKind::Path => Rgba::new(0.48, 0.85, 0.79, 1.0),
            PromptTokenKind::Plain => theme.text_primary,
        }
    };
    let face = match kind {
        PromptTokenKind::CommandValid | PromptTokenKind::Operator => FontFace::TermBold,
        PromptTokenKind::Comment => FontFace::TermItalic,
        _ => FontFace::TermRegular,
    };
    (color, face)
}

fn token_kind_at_byte(spans: &[PromptSpan], byte_idx: usize) -> PromptTokenKind {
    match spans.binary_search_by(|s| {
        if byte_idx < s.start {
            std::cmp::Ordering::Greater
        } else if byte_idx >= s.end {
            std::cmp::Ordering::Less
        } else {
            std::cmp::Ordering::Equal
        }
    }) {
        Ok(i) => spans[i].kind,
        Err(_) => PromptTokenKind::Plain,
    }
}

pub(super) fn draw_warp_command_dock(
    dl: &mut DrawList,
    atlas: &mut GlyphAtlas,
    icons: &IconAtlas,
    theme: &Theme,
    hits: &mut Vec<HitRegion>,
    inp: WarpDockInput<'_>,
) -> WarpDockLayout {
    let dock_rect = inp.dock_rect;
    let focused = inp.focused;
    let (mx, my) = inp.mouse_pos;
    let interactive = !inp.settings_open;
    let is_light = crate::syntax::is_light_surface(theme.terminal_bg);
    let is_floating = inp.style == WarpDockStyle::Floating;

    let history_mode = inp.prompt.is_history_search_open();
    let risk = if let Some(DockPalette::HistorySearch(h)) = &inp.prompt.palette {
        h.matches
            .get(h.selected)
            .and_then(|m| detect_command_risk(&m.command))
    } else {
        detect_command_risk(&inp.prompt.text)
    };
    let risk_accent = risk.map(|r| {
        if r.is_destructive() {
            theme.status_failed
        } else {
            theme.status_waiting
        }
    });
    let primary_accent = risk_accent.unwrap_or(theme.accent_orange);

    // 1. Composer surface: flush edge-to-edge (Docked, default) or elevated capsule (Floating)
    let dock_fill = if is_light {
        if focused {
            theme.card_bg.with_alpha(0.98)
        } else {
            theme.dock_bg.with_alpha(0.94)
        }
    } else if is_floating {
        if focused {
            theme.dock_bg.mix(theme.card_bg, 0.62).with_alpha(0.96)
        } else {
            theme.dock_bg.with_alpha(0.86)
        }
    } else if focused {
        theme.dock_bg.mix(theme.topbar_bg, 0.55)
    } else {
        theme.dock_bg.mix(theme.terminal_bg, 0.35)
    };

    if is_floating {
        dl.rounded_rect(
            Rect::new(
                dock_rect.x - 2.0,
                dock_rect.y + 4.0,
                dock_rect.w + 4.0,
                dock_rect.h + 3.0,
            ),
            WarpDockMetrics::FLOATING_RADIUS + 2.0,
            Rgba::new(0.0, 0.0, 0.0, if is_light { 0.08 } else { 0.26 }),
            Rgba::TRANSPARENT,
            0.0,
            None,
        );

        let dock_rim = if let Some(rc) = risk_accent {
            rc.with_alpha(if focused { 0.62 } else { 0.30 })
        } else if history_mode {
            theme.accent_orange.with_alpha(0.66)
        } else if focused {
            if is_light {
                theme
                    .accent_orange
                    .mix(Rgba::new(0.0, 0.0, 0.0, 1.0), 0.55)
                    .with_alpha(0.24)
            } else {
                theme
                    .accent_orange
                    .mix(Rgba::new(1.0, 1.0, 1.0, 1.0), 0.62)
                    .with_alpha(0.22)
            }
        } else if is_light {
            Rgba::new(0.0, 0.0, 0.0, 0.10)
        } else {
            Rgba::new(1.0, 1.0, 1.0, 0.075)
        };

        dl.rounded_rect(
            dock_rect,
            WarpDockMetrics::FLOATING_RADIUS,
            dock_fill,
            dock_rim,
            1.0,
            None,
        );

        if focused {
            let spec_col = if let Some(rc) = risk_accent {
                rc.with_alpha(0.45)
            } else if history_mode {
                theme.accent_orange.with_alpha(0.45)
            } else if is_light {
                Rgba::new(1.0, 1.0, 1.0, 0.72)
            } else {
                Rgba::new(1.0, 1.0, 1.0, 0.16)
            };
            dl.rect(
                Rect::new(
                    dock_rect.x + WarpDockMetrics::FLOATING_RADIUS,
                    dock_rect.y + 0.5,
                    (dock_rect.w - WarpDockMetrics::FLOATING_RADIUS * 2.0).max(0.0),
                    1.0,
                ),
                spec_col,
                Some(dock_rect),
            );
        }
    } else {
        // Docked (non-floating): seamless full-width panel anchored flush to the bottom edge.
        dl.rect(dock_rect, dock_fill, Some(dock_rect));
        let top_border = if let Some(rc) = risk_accent {
            rc.with_alpha(if focused { 0.68 } else { 0.32 })
        } else if history_mode {
            theme.accent_orange.with_alpha(0.72)
        } else if focused {
            if is_light {
                Rgba::new(0.0, 0.0, 0.0, 0.14)
            } else {
                Rgba::new(1.0, 1.0, 1.0, 0.12)
            }
        } else if is_light {
            Rgba::new(0.0, 0.0, 0.0, 0.08)
        } else {
            Rgba::new(1.0, 1.0, 1.0, 0.06)
        };
        dl.rect(
            Rect::new(dock_rect.x, dock_rect.y, dock_rect.w, 1.0),
            top_border,
            Some(dock_rect),
        );
    }

    // Register base dock hit region FIRST so interactive header controls drawn on top win clicks.
    hits.push(HitRegion {
        rect: dock_rect,
        target: HitTarget::WarpDock(inp.pane_id.to_string()),
    });

    // 2. Top Context Telemetry Strip (bespoke Lucide vector icons, zero generic AI dots)
    let header_y = dock_rect.y + 1.0;
    let header_cy = header_y + WarpDockMetrics::HEADER_H * 0.5;
    let hover_pill_bg = if is_light {
        Rgba::new(0.0, 0.0, 0.0, 0.06)
    } else {
        Rgba::new(1.0, 1.0, 1.0, 0.07)
    };
    let keycap_bg = if is_light {
        Rgba::new(0.0, 0.0, 0.0, 0.045)
    } else {
        Rgba::new(1.0, 1.0, 1.0, 0.05)
    };
    let keycap_border = if is_light {
        Rgba::new(0.0, 0.0, 0.0, 0.11)
    } else {
        Rgba::new(1.0, 1.0, 1.0, 0.11)
    };

    let ghost = inp.prompt.ghost_suffix(inp.history);
    let lines = inp.prompt.wrapped_lines(inp.max_cols);

    // Right-to-left interactive action controls in the header strip
    let mut right_x = dock_rect.x + dock_rect.w - WarpDockMetrics::PAD_X;
    let pill_h = 20.0f32;
    let pill_y = (header_cy - pill_h * 0.5).round();

    if !history_mode && !inp.prompt.is_empty() && dock_rect.w >= 240.0 {
        // Run action pill (Lucide `corner-down-left` SVG + optional `Run`)
        let compact = dock_rect.w < 380.0;
        let run_label = tr("Run", "Ejecutar");
        let rw = if compact {
            24.0
        } else {
            (atlas.measure_text(FontFace::UiTiny, run_label) + 25.0).ceil()
        };
        let run_rect = Rect::new(right_x - rw, pill_y, rw, pill_h);
        let hover = interactive && run_rect.contains(mx, my);
        let fill = primary_accent.with_alpha(if hover { 0.30 } else { 0.18 });
        let border = primary_accent.with_alpha(if hover { 0.78 } else { 0.45 });
        let fg = if hover {
            theme.text_primary
        } else {
            primary_accent.mix(theme.text_primary, 0.35)
        };
        dl.rounded_rect(run_rect, 5.5, fill, border, 1.0, Some(dock_rect));
        if compact {
            dl.icon_centered(
                icons,
                run_rect.x + run_rect.w * 0.5,
                header_cy,
                11.0,
                IconId::ReturnKey,
                if hover { 1.0 } else { 0.88 },
                Some(run_rect),
            );
        } else {
            dl.icon_centered(
                icons,
                run_rect.x + 11.0,
                header_cy,
                10.5,
                IconId::ReturnKey,
                if hover { 1.0 } else { 0.88 },
                Some(run_rect),
            );
            dl.text_vcentered(
                atlas,
                run_rect.x + 20.0,
                header_cy,
                run_label,
                FontFace::UiTiny,
                fg,
                Some(run_rect),
            );
        }
        hits.push(HitRegion {
            rect: run_rect,
            target: HitTarget::WarpDockRun(inp.pane_id.to_string()),
        });
        right_x = run_rect.x - 5.0;

        // Clear button (Lucide `x-close` SVG)
        let clear_rect = Rect::new(right_x - 20.0, pill_y, 20.0, pill_h);
        let chover = interactive && clear_rect.contains(mx, my);
        if chover {
            dl.rounded_rect(
                clear_rect,
                5.5,
                hover_pill_bg,
                keycap_border,
                1.0,
                Some(dock_rect),
            );
        }
        dl.icon_centered(
            icons,
            clear_rect.x + clear_rect.w * 0.5,
            header_cy,
            10.5,
            IconId::ClearX,
            if chover { 0.96 } else { 0.62 },
            Some(clear_rect),
        );
        hits.push(HitRegion {
            rect: clear_rect,
            target: HitTarget::WarpDockClear(inp.pane_id.to_string()),
        });
        right_x = clear_rect.x - 5.0;
    }

    // Contextual right keycap: Tab ghost accept / line count
    if !history_mode && ghost.is_some() && dock_rect.w >= 310.0 {
        let label = "Tab";
        let tw = (atlas.measure_text(FontFace::UiTiny, label) + 14.0).ceil();
        let tab_rect = Rect::new(right_x - tw, pill_y, tw, pill_h);
        let hover = interactive && tab_rect.contains(mx, my);
        dl.rounded_rect(
            tab_rect,
            5.5,
            if hover { hover_pill_bg } else { keycap_bg },
            if hover {
                primary_accent.with_alpha(0.45)
            } else {
                keycap_border
            },
            1.0,
            Some(dock_rect),
        );
        dl.text_centered_in(
            atlas,
            tab_rect,
            label,
            FontFace::UiTiny,
            if hover {
                theme.text_primary
            } else {
                theme.text_secondary
            },
            Some(tab_rect),
        );
        hits.push(HitRegion {
            rect: tab_rect,
            target: HitTarget::WarpDockAcceptGhost(inp.pane_id.to_string()),
        });
        right_x = tab_rect.x - 5.0;
    } else if !history_mode && lines.len() > 1 && dock_rect.w >= 340.0 {
        let label = format!("{}L · ⇧⏎", lines.len());
        let lw = atlas.measure_text(FontFace::UiTiny, &label);
        dl.text_vcentered(
            atlas,
            right_x - lw,
            header_cy,
            &label,
            FontFace::UiTiny,
            theme.text_muted,
            Some(dock_rect),
        );
        right_x -= lw + 8.0;
    }

    // History Search toggle pill (Lucide `history` clock-counterclockwise SVG + `^R`)
    if dock_rect.w >= 260.0 {
        let show_key = dock_rect.w >= 300.0;
        let hlabel = if dock_rect.w >= 440.0 {
            tr("History  ^R", "Historial  ^R")
        } else {
            tr("History", "Historial")
        };
        let hw = if show_key {
            (atlas.measure_text(FontFace::UiTiny, hlabel) + 25.0).ceil()
        } else {
            24.0
        };
        let hist_rect = Rect::new(right_x - hw, pill_y, hw, pill_h);
        let hover = interactive && hist_rect.contains(mx, my);
        // Plain text at rest; the fill only shows that it can be clicked or is open.
        let (fill, fg, icon_alpha) = if history_mode {
            (
                theme.accent_orange.with_alpha(0.20),
                theme.accent_orange.mix(theme.text_primary, 0.30),
                0.98,
            )
        } else if hover {
            (hover_pill_bg, theme.text_primary, 0.94)
        } else {
            (Rgba::TRANSPARENT, theme.text_muted, 0.72)
        };
        dl.rounded_rect(
            hist_rect,
            5.5,
            fill,
            Rgba::TRANSPARENT,
            0.0,
            Some(dock_rect),
        );
        if show_key {
            dl.icon_centered(
                icons,
                hist_rect.x + 10.5,
                header_cy,
                11.0,
                IconId::History,
                icon_alpha,
                Some(hist_rect),
            );
            dl.text_vcentered(
                atlas,
                hist_rect.x + 19.5,
                header_cy,
                hlabel,
                FontFace::UiTiny,
                fg,
                Some(hist_rect),
            );
        } else {
            dl.icon_centered(
                icons,
                hist_rect.x + hist_rect.w * 0.5,
                header_cy,
                11.5,
                IconId::History,
                icon_alpha,
                Some(hist_rect),
            );
        }
        hits.push(HitRegion {
            rect: hist_rect,
            target: HitTarget::WarpDockHistoryBtn(inp.pane_id.to_string()),
        });
        right_x = hist_rect.x - 8.0;
    }

    // Left-to-right unified breadcrumb context strip (Lucide User · Folder · GitBranch)
    let right_limit = right_x;
    let mut cur_x = dock_rect.x + WarpDockMetrics::PAD_X;

    // Username with refined Lucide User icon (no generic green AI circle dot!)
    let username = current_username();
    if !username.is_empty() && dock_rect.w >= 560.0 && risk.is_none() {
        let icon_w = 11.0f32;
        let uw = atlas.measure_text(FontFace::UiTiny, username);
        if cur_x + icon_w + 5.0 + uw + 14.0 < right_limit {
            dl.icon_centered(
                icons,
                cur_x + icon_w * 0.5,
                header_cy,
                icon_w,
                IconId::User,
                if focused { 0.76 } else { 0.48 },
                Some(dock_rect),
            );
            cur_x += icon_w + 5.0;
            dl.text_vcentered(
                atlas,
                cur_x,
                header_cy,
                username,
                FontFace::UiTiny,
                if focused {
                    theme.text_secondary
                } else {
                    theme.text_muted
                },
                Some(dock_rect),
            );
            cur_x += uw + 7.0;
            dl.text_vcentered(
                atlas,
                cur_x,
                header_cy,
                "/",
                FontFace::UiTiny,
                theme.text_dim,
                Some(dock_rect),
            );
            cur_x += 9.0;
        }
    }

    // Reserve width for Git segment + optional Risk guard pill so CWD truncates gracefully.
    let branch_info = inp
        .session
        .filter(|_| !inp.focused && risk.is_none())
        .and_then(|s| {
            s.git_branch
                .as_deref()
                .filter(|b| !b.is_empty())
                .map(|b| (b, s.git_added, s.git_deleted))
        });
    let git_icon_w = 11.5f32;
    let risk_reserve = risk
        .map(|r| atlas.measure_text(FontFace::UiTiny, risk_label(r)) + 28.0)
        .unwrap_or(0.0);
    let branch_reserve = branch_info
        .map(|(b, a, d)| {
            let mut w = 14.0 + git_icon_w + 5.0 + atlas.measure_text(FontFace::UiSmall, b) + 12.0;
            if a > 0 {
                w += atlas.measure_text(FontFace::UiTiny, &format!("+{a}")) + 5.0;
            }
            if d > 0 {
                w += atlas.measure_text(FontFace::UiTiny, &format!("-{d}")) + 5.0;
            }
            w
        })
        .unwrap_or(0.0);

    // Interactive CWD breadcrumb segment
    let cwd_label = inp
        .session
        .map(|s| short_cwd_display(&s.cwd))
        .unwrap_or_else(|| "~".to_string());
    let folder_w = 11.5f32;
    let cwd_text_natural = atlas.measure_text(FontFace::UiSmall, &cwd_label);
    let cwd_pad = 5.0f32;
    let cwd_chrome_w = cwd_pad * 2.0 + folder_w + 5.0;
    let cwd_natural_w = (cwd_chrome_w + cwd_text_natural).ceil();
    let cwd_max_w = (right_limit - cur_x - branch_reserve - risk_reserve).max(if risk.is_some() {
        0.0
    } else {
        76.0
    });
    let cwd_pill_w = cwd_natural_w
        .min(cwd_max_w)
        .min((right_limit - cur_x).max(0.0));
    if cwd_pill_w >= 44.0 {
        let cwd_rect = Rect::new(cur_x - cwd_pad, pill_y, cwd_pill_w, pill_h);
        let hover = interactive && cwd_rect.contains(mx, my);
        if hover {
            dl.rounded_rect(
                cwd_rect,
                5.5,
                hover_pill_bg,
                Rgba::TRANSPARENT,
                0.0,
                Some(dock_rect),
            );
        }
        dl.icon_centered(
            icons,
            cwd_rect.x + cwd_pad + folder_w * 0.5,
            header_cy,
            folder_w,
            IconId::Folder,
            if hover || focused { 0.88 } else { 0.56 },
            Some(cwd_rect),
        );
        let tx = cwd_rect.x + cwd_pad + folder_w + 5.0;
        let tbudget = if cwd_pill_w >= cwd_natural_w {
            cwd_text_natural
        } else {
            (cwd_pill_w - cwd_chrome_w).max(16.0)
        };
        dl.text_vcentered_truncated(
            atlas,
            tx,
            header_cy,
            tbudget,
            &cwd_label,
            FontFace::UiSmall,
            if hover || focused {
                theme.text_primary
            } else {
                theme.text_secondary
            },
            Some(cwd_rect),
        );
        hits.push(HitRegion {
            rect: cwd_rect,
            target: HitTarget::WarpDockCwd(inp.pane_id.to_string()),
        });
        cur_x = cwd_rect.x + cwd_rect.w + 4.0;
    }

    // Interactive Git branch (Lucide `git-branch` SVG) + inline diff counters
    if let Some((branch, added, deleted)) = branch_info {
        if cur_x + 36.0 < right_limit {
            dl.text_vcentered(
                atlas,
                cur_x,
                header_cy,
                "·",
                FontFace::UiTiny,
                theme.text_dim,
                Some(dock_rect),
            );
            cur_x += 9.0;

            let bw = atlas.measure_text(FontFace::UiSmall, branch);
            let add_str = (added > 0).then(|| format!("+{added}"));
            let del_str = (deleted > 0).then(|| format!("-{deleted}"));
            let add_w = add_str
                .as_deref()
                .map(|s| atlas.measure_text(FontFace::UiTiny, s) + 5.0)
                .unwrap_or(0.0);
            let del_w = del_str
                .as_deref()
                .map(|s| atlas.measure_text(FontFace::UiTiny, s) + 5.0)
                .unwrap_or(0.0);
            let pad = 5.0f32;
            let chrome_w = pad * 2.0 + git_icon_w + 5.0 + add_w + del_w;
            let natural_w = (chrome_w + bw).ceil();
            let avail_w = (right_limit - cur_x - risk_reserve).max(0.0);
            let pill_w = natural_w.min(avail_w);

            if pill_w >= 34.0 {
                let git_rect = Rect::new(cur_x - pad, pill_y, pill_w, pill_h);
                let hover = interactive && git_rect.contains(mx, my);
                if hover {
                    dl.rounded_rect(
                        git_rect,
                        5.5,
                        hover_pill_bg,
                        Rgba::TRANSPARENT,
                        0.0,
                        Some(dock_rect),
                    );
                }
                dl.icon_centered(
                    icons,
                    git_rect.x + pad + git_icon_w * 0.5,
                    header_cy,
                    git_icon_w,
                    IconId::GitBranch,
                    if hover {
                        0.96
                    } else if focused {
                        0.78
                    } else {
                        0.50
                    },
                    Some(git_rect),
                );
                let bx = git_rect.x + pad + git_icon_w + 5.0;
                let b_budget = (pill_w - chrome_w).max(12.0).min(bw);
                dl.text_vcentered_truncated(
                    atlas,
                    bx,
                    header_cy,
                    b_budget,
                    branch,
                    FontFace::UiSmall,
                    if hover {
                        theme.text_primary
                    } else if focused {
                        theme.text_secondary
                    } else {
                        theme.text_muted
                    },
                    Some(git_rect),
                );
                let mut dx = bx + b_budget.min(bw) + 5.0;
                if let Some(ref s) = add_str {
                    if dx + add_w <= git_rect.x + git_rect.w {
                        dl.text_vcentered(
                            atlas,
                            dx,
                            header_cy,
                            s,
                            FontFace::UiTiny,
                            theme.status_done,
                            Some(git_rect),
                        );
                        dx += add_w;
                    }
                }
                if let Some(ref s) = del_str {
                    if dx + del_w <= git_rect.x + git_rect.w {
                        dl.text_vcentered(
                            atlas,
                            dx,
                            header_cy,
                            s,
                            FontFace::UiTiny,
                            theme.status_failed,
                            Some(git_rect),
                        );
                    }
                }
                hits.push(HitRegion {
                    rect: git_rect,
                    target: HitTarget::WarpDockGit(inp.pane_id.to_string()),
                });
                cur_x = git_rect.x + git_rect.w + 6.0;
            }
        }
    }

    // Dynamic Risk Guard badge (Lucide `shield-alert` SVG)
    if let Some(r) = risk {
        let rc = risk_accent.unwrap_or(theme.status_waiting);
        let label = risk_label(r);
        let rw = (atlas.measure_text(FontFace::UiTiny, label) + 25.0).ceil();
        if cur_x + rw <= right_limit {
            let guard_rect = Rect::new(cur_x, pill_y + 1.0, rw, pill_h - 2.0);
            dl.rounded_rect(
                guard_rect,
                5.0,
                rc.with_alpha(if is_light { 0.14 } else { 0.16 }),
                rc.with_alpha(if is_light { 0.36 } else { 0.42 }),
                1.0,
                Some(dock_rect),
            );
            dl.icon_centered(
                icons,
                guard_rect.x + 10.5,
                header_cy,
                11.0,
                IconId::ShieldAlert,
                0.96,
                Some(guard_rect),
            );
            dl.text_vcentered(
                atlas,
                guard_rect.x + 19.5,
                header_cy,
                label,
                FontFace::UiTiny,
                rc,
                Some(guard_rect),
            );
        }
    }

    // 3. Whisper hairline separating telemetry strip from command composer
    let sep_y = dock_rect.y + 1.0 + WarpDockMetrics::HEADER_H;
    let sep_inset = if is_floating {
        WarpDockMetrics::PAD_X
    } else {
        0.0
    };
    dl.rect(
        Rect::new(
            dock_rect.x + sep_inset,
            sep_y,
            (dock_rect.w - sep_inset * 2.0).max(0.0),
            1.0,
        ),
        if is_light {
            Rgba::new(0.0, 0.0, 0.0, 0.06)
        } else {
            Rgba::new(1.0, 1.0, 1.0, if focused { 0.055 } else { 0.035 })
        },
        Some(dock_rect),
    );

    // 4. Command Composer Editor Area
    let cell_w = atlas.term_metrics.cell_w;
    let cell_h = atlas.term_metrics.cell_h;
    let gutter_x = dock_rect.x + WarpDockMetrics::PAD_X;
    let text_origin_x = gutter_x + WarpDockMetrics::GUTTER_W;
    let text_origin_y = sep_y + 1.0 + WarpDockMetrics::EDITOR_TOP_PAD;
    let editor_clip = Rect::new(
        dock_rect.x + 2.0,
        text_origin_y - 2.0,
        (dock_rect.w - 4.0).max(1.0),
        (dock_rect.y + dock_rect.h - text_origin_y - WarpDockMetrics::EDITOR_BOT_PAD * 0.4 + 2.0)
            .max(cell_h + 2.0),
    );

    // Subtle left focus rail inside the editor band
    if focused {
        let bar_h = (dock_rect.y + dock_rect.h - text_origin_y - WarpDockMetrics::EDITOR_BOT_PAD)
            .max(cell_h - 4.0);
        let bar_x = if is_floating {
            dock_rect.x + 4.0
        } else {
            dock_rect.x
        };
        let bar_r = if is_floating { 1.25 } else { 0.0 };
        dl.rounded_rect(
            Rect::new(bar_x, text_origin_y + 2.0, 2.5, (bar_h - 2.0).max(8.0)),
            bar_r,
            primary_accent.with_alpha(if history_mode || risk.is_some() {
                0.92
            } else {
                0.72
            }),
            Rgba::TRANSPARENT,
            0.0,
            Some(dock_rect),
        );
    }

    // Case A: Inline Fuzzy History Search mode (`Ctrl+R`)
    if let Some(DockPalette::HistorySearch(ref h)) = inp.prompt.palette {
        let row_cy = text_origin_y + cell_h * 0.5;
        dl.icon_centered(
            icons,
            gutter_x + 7.0,
            row_cy,
            12.5,
            IconId::History,
            0.94,
            Some(dock_rect),
        );

        let tag = tr("History", "Historial");
        let tag_w = (atlas.measure_text(FontFace::UiTiny, tag) + 12.0).ceil();
        let tag_rect = Rect::new(text_origin_x, (row_cy - 8.5).round(), tag_w, 17.0);
        dl.rounded_rect(
            tag_rect,
            5.0,
            theme.accent_orange.with_alpha(0.18),
            theme.accent_orange.with_alpha(0.42),
            1.0,
            Some(dock_rect),
        );
        dl.text_centered_in(
            atlas,
            tag_rect,
            tag,
            FontFace::UiTiny,
            theme.accent_orange.mix(theme.text_primary, 0.25),
            Some(tag_rect),
        );

        let qx = tag_rect.x + tag_rect.w + 9.0;
        let count_str = if h.has_more {
            tr("Top 64", "Máx. 64").to_string()
        } else {
            format!("{} / {}", h.matches.len(), h.total_entries)
        };
        let cw = atlas.measure_text(FontFace::UiTiny, &count_str);
        let count_x = dock_rect.x + dock_rect.w - WarpDockMetrics::PAD_X - cw;
        dl.text_vcentered(
            atlas,
            count_x,
            row_cy,
            &count_str,
            FontFace::UiTiny,
            theme.text_muted,
            Some(dock_rect),
        );

        let query_clip = Rect::new(
            qx,
            text_origin_y - 2.0,
            (count_x - qx - 10.0).max(1.0),
            cell_h + 4.0,
        );
        if h.query.is_empty() {
            dl.text_vcentered(
                atlas,
                qx + 4.0,
                row_cy,
                tr(
                    "Type to fuzzy-search history…",
                    "Escribe para buscar en el historial…",
                ),
                FontFace::UiSmall,
                theme.text_dim,
                Some(query_clip),
            );
            dl.rounded_rect(
                Rect::new(qx, text_origin_y + 1.0, 2.0, (cell_h - 2.0).max(8.0)),
                1.0,
                theme.accent_orange,
                Rgba::TRANSPARENT,
                0.0,
                Some(query_clip),
            );
        } else {
            let cells: usize = h.query.chars().map(crate::warp_prompt::char_cells).sum();
            let origin = qx - (cells as f32 * cell_w + 3.0 - query_clip.w).max(0.0);
            let mut col_i = 0usize;
            for ch in h.query.chars() {
                let x = origin + col_i as f32 * cell_w;
                if x + 2.0 * cell_w >= qx && ch != ' ' && ch != '\0' && ch != '\t' {
                    dl.cell_char(
                        atlas,
                        x,
                        text_origin_y,
                        ch,
                        FontFace::TermRegular,
                        theme.text_primary,
                        query_clip,
                    );
                }
                col_i += crate::warp_prompt::char_cells(ch);
            }
            let caret_x = origin + col_i as f32 * cell_w;
            dl.rounded_rect(
                Rect::new(caret_x, text_origin_y + 1.0, 2.0, (cell_h - 2.0).max(8.0)),
                1.0,
                theme.accent_orange,
                Rgba::TRANSPARENT,
                0.0,
                Some(query_clip),
            );
        }

        return WarpDockLayout {
            pane_id: inp.pane_id.to_string(),
            text_origin_x,
            text_origin_y,
            max_cols: inp.max_cols,
            scroll_line: 0,
        };
    }

    // Case B: Normal syntax-highlighted shell command composer
    let max_vis_lines =
        ((dock_rect.y + dock_rect.h - text_origin_y - WarpDockMetrics::EDITOR_BOT_PAD + 2.0)
            / cell_h)
            .floor()
            .max(1.0) as usize;
    let (cur_line, cur_col) = inp.prompt.cursor_visual_pos(inp.max_cols);
    let scroll_line = if cur_line >= max_vis_lines {
        cur_line + 1 - max_vis_lines
    } else {
        0
    };

    // Leading Lucide chevron-right vector icon on first visual line
    let first_row_cy = text_origin_y + cell_h * 0.5;
    if scroll_line == 0 {
        dl.icon_centered(
            icons,
            gutter_x + 6.5,
            first_row_cy,
            13.0,
            IconId::PromptChevron,
            if focused { 0.90 } else { 0.42 },
            Some(dock_rect),
        );
    }

    if inp.prompt.is_empty() {
        let placeholder = if dock_rect.w >= 460.0 {
            tr(
                "Type a command…   ^R history · Tab complete",
                "Escribe un comando…   ^R historial · Tab completar",
            )
        } else {
            tr("Type a command…", "Escribe un comando…")
        };
        dl.text_vcentered_truncated(
            atlas,
            text_origin_x + 4.0,
            first_row_cy,
            (dock_rect.x + dock_rect.w - text_origin_x - WarpDockMetrics::PAD_X - 4.0).max(40.0),
            placeholder,
            FontFace::UiSmall,
            theme.text_dim.with_alpha(if focused { 0.72 } else { 0.52 }),
            Some(editor_clip),
        );
    } else {
        let cwd: &Path = inp
            .session
            .map(|s| s.cwd.as_path())
            .unwrap_or_else(|| Path::new("."));
        let spans = tokenize_shell_command(&inp.prompt.text, cwd, inp.history, !focused);
        let sel = inp.prompt.selection_range();
        let end_line = (scroll_line + max_vis_lines).min(lines.len());

        for (vis_i, line_idx) in (scroll_line..end_line).enumerate() {
            let line = &lines[line_idx];
            let ly = text_origin_y + vis_i as f32 * cell_h;

            if line_idx > 0 {
                dl.text_vcentered(
                    atlas,
                    gutter_x + 5.0,
                    ly + cell_h * 0.5,
                    "·",
                    FontFace::UiSmall,
                    theme.text_dim,
                    Some(dock_rect),
                );
            }

            if let Some((sel_s, sel_e)) = sel {
                if sel_e > line.byte_start && sel_s < line.byte_end {
                    let cs = sel_s.max(line.byte_start);
                    let ce = sel_e.min(line.byte_end);
                    let col_start =
                        crate::warp_prompt::str_cells(&inp.prompt.text[line.byte_start..cs]);
                    let col_end =
                        crate::warp_prompt::str_cells(&inp.prompt.text[line.byte_start..ce]);
                    if col_end > col_start {
                        dl.rounded_rect(
                            Rect::new(
                                text_origin_x + col_start as f32 * cell_w,
                                ly,
                                (col_end - col_start) as f32 * cell_w,
                                cell_h,
                            ),
                            2.5,
                            theme.selection_bg,
                            Rgba::TRANSPARENT,
                            0.0,
                            Some(editor_clip),
                        );
                    }
                }
            }

            let mut col_i = 0usize;
            for (rel_b, ch) in line.text.char_indices() {
                let abs_b = line.byte_start + rel_b;
                let w_cells = crate::warp_prompt::char_cells(ch);
                let kind = token_kind_at_byte(&spans, abs_b);
                if ch != ' ' && ch != '\0' && ch != '\t' {
                    let (fg, face) = prompt_token_style(kind, theme, is_light);
                    let gx = text_origin_x + col_i as f32 * cell_w;
                    dl.cell_char(atlas, gx, ly, ch, face, fg, editor_clip);
                    if kind == PromptTokenKind::CommandUnknown {
                        dl.rect(
                            Rect::new(gx, ly + cell_h - 1.5, w_cells as f32 * cell_w, 1.0),
                            fg.with_alpha(0.55),
                            Some(editor_clip),
                        );
                    }
                }
                col_i += w_cells;
            }

            if line_idx + 1 == lines.len() {
                if let Some(suffix) = ghost {
                    for ch in suffix.chars() {
                        if col_i >= inp.max_cols {
                            break;
                        }
                        if ch != ' ' && ch != '\0' && ch != '\t' {
                            dl.cell_char(
                                atlas,
                                text_origin_x + col_i as f32 * cell_w,
                                ly,
                                ch,
                                FontFace::TermRegular,
                                theme.text_dim.with_alpha(0.76),
                                editor_clip,
                            );
                        }
                        col_i += crate::warp_prompt::char_cells(ch);
                    }
                }
            }
        }
    }

    // Crisp accent-tinted beam caret inside the command editor
    let caret_vis_row = cur_line.saturating_sub(scroll_line);
    if caret_vis_row < max_vis_lines {
        let (caret_x, caret_row_y) = dock_caret_xy(
            text_origin_x,
            text_origin_y,
            scroll_line,
            cur_line,
            cur_col,
            cell_w,
            cell_h,
        );
        let caret_y = caret_row_y + 1.0;
        let caret_col = if focused {
            primary_accent.mix(theme.text_primary, 0.30)
        } else {
            theme.text_dim.with_alpha(0.45)
        };
        dl.rounded_rect(
            Rect::new(caret_x, caret_y, 2.0, (cell_h - 2.0).max(8.0)),
            1.0,
            caret_col,
            Rgba::TRANSPARENT,
            0.0,
            Some(editor_clip),
        );
        if let Some(pre) = inp.ime_preedit {
            draw_preedit_cells(
                dl,
                atlas,
                theme,
                pre,
                caret_x,
                caret_row_y,
                cell_w,
                cell_h,
                editor_clip,
            );
        }
    }

    WarpDockLayout {
        pane_id: inp.pane_id.to_string(),
        text_origin_x,
        text_origin_y,
        max_cols: inp.max_cols,
        scroll_line,
    }
}

/// Draws the floating History Search (`Ctrl+R`) or Smart Completions (`Tab`) sheet anchored
/// above the active Warp Command Dock. Rendered in `overlays.rs` so split panes never clip it.
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_warp_palette_popover(
    dl: &mut DrawList,
    hits: &mut Vec<HitRegion>,
    atlas: &mut GlyphAtlas,
    icons: &IconAtlas,
    theme: &Theme,
    pane_id: &str,
    dock_rect: Rect,
    palette: &DockPalette,
    width: f32,
    sidebar_w: f32,
    mouse_pos: (f32, f32),
) -> Rect {
    let (mx, my) = mouse_pos;
    let is_light = crate::syntax::is_light_surface(theme.terminal_bg);

    let header_h = 30.0f32;
    let row_h = 28.0f32;
    let pad_y = 6.0f32;
    let item_count = palette.len();
    let visible_rows = item_count.clamp(1, PALETTE_VISIBLE_ROWS);
    let pop_h = header_h + pad_y * 2.0 + visible_rows as f32 * row_h;

    let min_x = sidebar_w + 8.0;
    let avail_w = (width - min_x - 10.0).max(260.0);
    let pop_w = dock_rect.w.clamp(280.0, 640.0).min(avail_w);
    let pop_x = (dock_rect.x + 8.0)
        .clamp(min_x, (width - pop_w - 10.0).max(min_x))
        .round();
    let pop_y = (dock_rect.y - pop_h - 8.0).max(TOPBAR_H + 8.0).round();
    let card = Rect::new(pop_x, pop_y, pop_w, pop_h);

    let theme = &popover_surface(dl, theme, card, SHEET_RADIUS);
    hits.push(HitRegion {
        rect: card,
        target: HitTarget::WarpPaletteCard(pane_id.to_string()),
    });

    // Header bar
    let header_cy = card.y + header_h * 0.5;
    let (title, count_text, hints_text) = match palette {
        DockPalette::HistorySearch(h) => (
            if card.w >= 400.0 {
                tr("Command History", "Historial de comandos")
            } else {
                tr("History", "Historial")
            },
            if h.has_more {
                tr("Top 64", "Máx. 64").into()
            } else {
                h.matches.len().to_string()
            },
            if h.matches.get(h.selected).is_none() {
                if h.total_entries == 0 {
                    tr("Esc to return", "Esc para volver")
                } else if card.w >= 350.0 {
                    tr(
                        "Ctrl+U to clear · Esc to return",
                        "Ctrl+U limpiar · Esc volver",
                    )
                } else {
                    tr("^U Clear · Esc Back", "^U Limpiar · Esc Volver")
                }
            } else if card.w >= 430.0 {
                tr(
                    "↑↓ Select · Tab to edit · Enter to run · Esc",
                    "↑↓ Elegir · Tab editar · Enter ejecutar · Esc",
                )
            } else {
                tr("Tab Edit · Enter Run", "Tab Editar · Enter Ejecutar")
            },
        ),
        DockPalette::Completions(c) => (
            tr("Completions", "Sugerencias"),
            format!("{}", c.items.len()),
            if card.w >= 400.0 {
                tr(
                    "↑↓ / Tab Cycle · Enter Accept · Esc",
                    "↑↓ / Tab Cambiar · Enter Aceptar · Esc",
                )
            } else {
                "Tab · Enter · Esc"
            },
        ),
    };

    let mut lx = card.x + 12.0;
    let header_icon = match palette {
        DockPalette::HistorySearch(_) => IconId::History,
        DockPalette::Completions(_) => IconId::Shell,
    };
    dl.icon_centered(
        icons,
        lx + 6.0,
        header_cy,
        12.0,
        header_icon,
        0.86,
        Some(card),
    );
    lx += 19.0;
    dl.text_vcentered(
        atlas,
        lx,
        header_cy,
        title,
        FontFace::UiSmall,
        theme.text_primary,
        Some(card),
    );
    let tw = atlas.measure_text(FontFace::UiSmall, title);
    let badge_w = (atlas.measure_text(FontFace::UiTiny, &count_text) + 10.0).ceil();
    let badge_r = Rect::new(lx + tw + 7.0, (header_cy - 7.5).round(), badge_w, 15.0);
    dl.rounded_rect(
        badge_r,
        4.5,
        theme.accent_orange.with_alpha(0.16),
        theme.accent_orange.with_alpha(0.32),
        1.0,
        Some(card),
    );
    dl.text_centered_in(
        atlas,
        badge_r,
        &count_text,
        FontFace::UiTiny,
        theme.accent_orange.mix(theme.text_primary, 0.25),
        Some(badge_r),
    );

    let hw = atlas.measure_text(FontFace::UiTiny, hints_text);
    if card.x + card.w - hw - 12.0 > badge_r.x + badge_r.w + 8.0 {
        dl.text_vcentered(
            atlas,
            card.x + card.w - hw - 12.0,
            header_cy,
            hints_text,
            FontFace::UiTiny,
            theme.text_dim,
            Some(card),
        );
    }

    dl.rect(
        Rect::new(card.x + 1.0, card.y + header_h, card.w - 2.0, 1.0),
        theme.code_divider,
        Some(card),
    );

    let list_top = card.y + header_h + pad_y;
    let scroll = palette.scroll();
    let selected = palette.selected();
    let has_scrollbar = item_count > PALETTE_VISIBLE_ROWS;
    let right_pad = if has_scrollbar { 16.0 } else { 10.0 };

    if item_count == 0 {
        dl.text_vcentered(
            atlas,
            card.x + 14.0,
            list_top + row_h * 0.5,
            if matches!(palette, DockPalette::HistorySearch(h) if h.total_entries == 0) {
                tr("No commands yet", "Aún no hay comandos")
            } else {
                tr("No matching commands", "No hay comandos coincidentes")
            },
            FontFace::UiSmall,
            theme.text_muted,
            Some(card),
        );
        return card;
    }

    let sel_bg = if is_light {
        theme.accent_orange.with_alpha(0.12)
    } else {
        theme.accent_orange.with_alpha(0.15)
    };
    let hover_bg = if is_light {
        Rgba::new(0.0, 0.0, 0.0, 0.045)
    } else {
        Rgba::new(1.0, 1.0, 1.0, 0.05)
    };

    match palette {
        DockPalette::HistorySearch(h) => {
            let end = (scroll + PALETTE_VISIBLE_ROWS).min(h.matches.len());
            for (vis_i, idx) in (scroll..end).enumerate() {
                let m = &h.matches[idx];
                let ry = list_top + vis_i as f32 * row_h;
                let row_rect = Rect::new(card.x + 6.0, ry, card.w - 6.0 - right_pad, row_h);
                let is_sel = idx == selected;
                let is_hover = row_rect.contains(mx, my);
                if is_sel {
                    dl.rounded_rect(row_rect, 7.0, sel_bg, Rgba::TRANSPARENT, 0.0, Some(card));
                    dl.rounded_rect(
                        Rect::new(row_rect.x + 2.0, row_rect.y + 5.0, 2.5, row_rect.h - 10.0),
                        1.25,
                        theme.accent_orange,
                        Rgba::TRANSPARENT,
                        0.0,
                        Some(card),
                    );
                } else if is_hover {
                    dl.rounded_rect(row_rect, 7.0, hover_bg, Rgba::TRANSPARENT, 0.0, Some(card));
                }

                let row_cy = ry + row_h * 0.5;
                let text_x = row_rect.x + 12.0;
                let action_reserve = if is_sel || is_hover { 24.0 } else { 8.0 };
                let max_x = row_rect.x + row_rect.w - action_reserve;

                let match_set: HashSet<usize> = m.match_chars.iter().copied().collect();
                let mut pen_x = text_x;
                let ellip_w = atlas.measure_text(FontFace::TermRegular, "…");
                for (ci, ch) in m.command.chars().enumerate() {
                    let display_ch = if ch == '\n' { '↵' } else { ch };
                    let matched = match_set.contains(&ci);
                    let face = if matched {
                        FontFace::TermBold
                    } else {
                        FontFace::TermRegular
                    };
                    let fg = if matched {
                        theme.accent_orange
                    } else if is_sel {
                        theme.text_primary
                    } else {
                        theme.text_secondary
                    };
                    let mut buf = [0u8; 4];
                    let s = display_ch.encode_utf8(&mut buf);
                    let adv = atlas.measure_text(face, s);
                    if pen_x + adv + ellip_w > max_x {
                        dl.text_vcentered(
                            atlas,
                            pen_x,
                            row_cy,
                            "…",
                            FontFace::TermRegular,
                            theme.text_dim,
                            Some(row_rect),
                        );
                        break;
                    }
                    let (nx, _) = dl.text_vcentered_advance(
                        atlas,
                        pen_x,
                        row_cy,
                        max_x,
                        s,
                        face,
                        fg,
                        Some(row_rect),
                    );
                    pen_x = nx;
                }

                if is_sel || is_hover {
                    dl.icon_centered(
                        icons,
                        row_rect.x + row_rect.w - 12.0,
                        row_cy,
                        11.0,
                        IconId::ReturnKey,
                        if is_sel { 0.90 } else { 0.58 },
                        Some(row_rect),
                    );
                }

                hits.push(HitRegion {
                    rect: row_rect,
                    target: HitTarget::WarpPaletteItem(pane_id.to_string(), idx),
                });
            }
        }
        DockPalette::Completions(c) => {
            let end = (scroll + PALETTE_VISIBLE_ROWS).min(c.items.len());
            for (vis_i, idx) in (scroll..end).enumerate() {
                let item = &c.items[idx];
                let ry = list_top + vis_i as f32 * row_h;
                let row_rect = Rect::new(card.x + 6.0, ry, card.w - 6.0 - right_pad, row_h);
                let is_sel = idx == selected;
                let is_hover = row_rect.contains(mx, my);
                if is_sel {
                    dl.rounded_rect(row_rect, 7.0, sel_bg, Rgba::TRANSPARENT, 0.0, Some(card));
                    dl.rounded_rect(
                        Rect::new(row_rect.x + 2.0, row_rect.y + 5.0, 2.5, row_rect.h - 10.0),
                        1.25,
                        theme.accent_orange,
                        Rgba::TRANSPARENT,
                        0.0,
                        Some(card),
                    );
                } else if is_hover {
                    dl.rounded_rect(row_rect, 7.0, hover_bg, Rgba::TRANSPARENT, 0.0, Some(card));
                }

                let row_cy = ry + row_h * 0.5;
                let kind_col = completion_kind_color(item.kind, theme);
                let badge = match item.kind {
                    CompletionKind::File => tr("FILE", "ARCH"),
                    other => other.badge(),
                };
                let badge_w = 34.0f32;
                let badge_r = Rect::new(row_rect.x + 10.0, (row_cy - 7.5).round(), badge_w, 15.0);
                dl.rounded_rect(
                    badge_r,
                    4.0,
                    kind_col.with_alpha(if is_light { 0.14 } else { 0.16 }),
                    kind_col.with_alpha(0.32),
                    1.0,
                    Some(row_rect),
                );
                dl.text_centered_in(
                    atlas,
                    badge_r,
                    badge,
                    FontFace::UiTiny,
                    kind_col,
                    Some(badge_r),
                );

                let mut right_limit = row_rect.x + row_rect.w - 10.0;
                if let Some(ref detail) = item.detail {
                    let detail_str = match detail.as_str() {
                        "branch" => tr("branch", "rama"),
                        "history" => tr("history", "historial"),
                        other => other,
                    };
                    let dw = atlas.measure_text(FontFace::UiTiny, detail_str);
                    dl.text_vcentered(
                        atlas,
                        right_limit - dw,
                        row_cy,
                        detail_str,
                        FontFace::UiTiny,
                        theme.text_dim,
                        Some(row_rect),
                    );
                    right_limit -= dw + 10.0;
                }

                let text_x = badge_r.x + badge_r.w + 9.0;
                let max_w = (right_limit - text_x).max(40.0);
                dl.text_vcentered_truncated(
                    atlas,
                    text_x,
                    row_cy,
                    max_w,
                    &item.display,
                    if is_sel {
                        FontFace::TermBold
                    } else {
                        FontFace::TermRegular
                    },
                    if is_sel {
                        theme.text_primary
                    } else {
                        theme.text_secondary
                    },
                    Some(row_rect),
                );

                hits.push(HitRegion {
                    rect: row_rect,
                    target: HitTarget::WarpPaletteItem(pane_id.to_string(), idx),
                });
            }
        }
    }

    if has_scrollbar {
        let track_y = list_top + 2.0;
        let track_h = (visible_rows as f32 * row_h - 4.0).max(16.0);
        let max_scroll = item_count.saturating_sub(PALETTE_VISIBLE_ROWS).max(1);
        let thumb_h =
            ((PALETTE_VISIBLE_ROWS as f32 / item_count as f32) * track_h).clamp(20.0, track_h);
        let frac = (scroll as f32 / max_scroll as f32).clamp(0.0, 1.0);
        let thumb_y = track_y + frac * (track_h - thumb_h);
        dl.rounded_rect(
            Rect::new(card.x + card.w - 8.0, thumb_y, 3.5, thumb_h),
            1.75,
            if is_light {
                Rgba::new(0.0, 0.0, 0.0, 0.22)
            } else {
                Rgba::new(1.0, 1.0, 1.0, 0.22)
            },
            Rgba::TRANSPARENT,
            0.0,
            Some(card),
        );
    }

    card
}

fn completion_kind_color(kind: CompletionKind, theme: &Theme) -> Rgba {
    match kind {
        CompletionKind::Directory => theme.link_blue,
        CompletionKind::File => theme.text_secondary,
        CompletionKind::Branch => theme.status_done,
        CompletionKind::Subcommand => Rgba::new(0.68, 0.56, 0.98, 1.0),
        CompletionKind::Command => Rgba::new(0.32, 0.82, 0.86, 1.0),
        CompletionKind::History => theme.accent_orange,
    }
}
