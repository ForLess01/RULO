use super::*;
use crate::icons::LineIcon;
use crate::review::{FILE_ROW_H, ReviewContent, ReviewLayout, ReviewState};
use crate::syntax::token_style;
use rulo_core::review::{ChangeKind, DiffLine, FileChange, LineKind};

pub(crate) fn review_line_height(atlas: &GlyphAtlas) -> f32 {
    atlas.term_metrics.cell_h.max(14.0)
}

pub(super) fn draw_review(f: &mut Frame<'_>, pointer: (f32, f32)) {
    let Some(state) = &f.inp.chrome.review else {
        return;
    };
    let (width, height) = (f.inp.width, f.inp.height);
    let icons = f.inp.icons;
    let dl = &mut *f.inp.dl;
    let atlas = &mut *f.inp.atlas;
    let hits = &mut f.hits;
    let line_h = review_line_height(atlas);
    let layout = ReviewLayout::new(width, height, line_h);
    let full = Rect::new(0.0, 0.0, width, height);

    dl.end_panel();
    dl.rect(full, f.inp.theme.modal_scrim, None);
    hits.push(HitRegion {
        rect: full,
        target: HitTarget::ReviewBackdrop,
    });
    let theme = &popover_surface(dl, f.inp.theme, layout.card, SHEET_RADIUS);
    hits.push(HitRegion {
        rect: layout.card,
        target: HitTarget::ReviewCard,
    });

    draw_header(dl, atlas, icons, hits, theme, state, &layout, pointer);
    let hairline = |dl: &mut DrawList, r: Rect| dl.rect(r, theme.border, None);
    hairline(
        dl,
        Rect::new(layout.card.x, layout.files.y, layout.card.w, 1.0),
    );
    hairline(
        dl,
        Rect::new(layout.card.x, layout.footer.y, layout.card.w, 1.0),
    );

    let message: Option<std::borrow::Cow<'_, str>> = match &state.content {
        ReviewContent::Loading => Some(std::borrow::Cow::Borrowed(rulo_core::tr(
            "Reading the changes…",
            "Leyendo los cambios…",
        ))),
        ReviewContent::Failed(err) => Some(translate_review_error(err)),
        ReviewContent::Ready(review) if review.files.is_empty() => {
            Some(std::borrow::Cow::Borrowed(rulo_core::tr(
                "No changes since the last commit",
                "Sin cambios desde el último commit",
            )))
        }
        ReviewContent::Ready(_) => None,
    };
    if let Some(message) = message {
        let body = Rect::new(layout.card.x, layout.files.y, layout.card.w, layout.files.h);
        dl.text_centered_in(
            atlas,
            body,
            &message,
            FontFace::UiRegular,
            theme.text_secondary,
            Some(body),
        );
    }
    if let (Some(review), Some(file)) = (state.review(), state.file()) {
        hairline(
            dl,
            Rect::new(
                layout.file_header.x - 1.0,
                layout.files.y,
                1.0,
                layout.files.h,
            ),
        );
        draw_files(
            dl,
            atlas,
            hits,
            theme,
            &review.files,
            state,
            &layout,
            pointer,
        );
        draw_file_header(dl, atlas, hits, theme, file, state, &layout, pointer);
        draw_code(dl, atlas, theme, file, state, &layout, line_h);
    }
    draw_footer(dl, atlas, theme, state, &layout);
    if let Some(message) = f.inp.toast {
        overlays::draw_toast(dl, layout.card, message, theme, atlas);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_header(
    dl: &mut DrawList,
    atlas: &mut GlyphAtlas,
    icons: &IconAtlas,
    hits: &mut Vec<HitRegion>,
    theme: &Theme,
    state: &ReviewState,
    layout: &ReviewLayout,
    (mx, my): (f32, f32),
) {
    let bar = layout.header;
    let cy = bar.y + bar.h * 0.5;
    let mut right = bar.x + bar.w - 14.0;
    for (icon, target) in [
        (LineIcon::Close, HitTarget::ReviewClose),
        (LineIcon::Refresh, HitTarget::ReviewRefresh),
    ] {
        let rect = Rect::new(right - 24.0, cy - 12.0, 24.0, 24.0);
        if rect.contains(mx, my) {
            dl.rounded_rect(rect, 6.0, theme.pill_hover_bg, Rgba::TRANSPARENT, 0.0, None);
        }
        dl.icon_tinted(
            icons,
            rect.x + 12.0,
            cy,
            14.0,
            IconId::Line(icon),
            theme.text_secondary,
            Some(bar),
        );
        hits.push(HitRegion { rect, target });
        right = rect.x - 6.0;
    }

    let mut x = bar.x + 20.0;
    let mut say = |text: &str, face, color, gap: f32| {
        let room = right - x - 8.0;
        if room > 24.0 {
            dl.text_vcentered_truncated(atlas, x, cy, room, text, face, color, Some(bar));
            x += atlas.measure_text(face, text) + gap;
        }
    };
    say(
        rulo_core::tr("Changes", "Cambios"),
        FontFace::UiMedium,
        theme.text_primary,
        10.0,
    );
    if let Some(review) = state.review() {
        let (added, removed) = review.totals();
        let done = theme.status_done;
        say(&format!("+{added}"), FontFace::UiSmall, done, 6.0);
        let gone = theme.status_failed;
        say(&format!("-{removed}"), FontFace::UiSmall, gone, 12.0);
        if let Some(branch) = &review.branch {
            say(branch, FontFace::UiSmall, theme.text_secondary, 12.0);
        }
    }
    say(&state.title, FontFace::UiSmall, theme.text_muted, 0.0);
}

fn kind_mark(kind: ChangeKind, theme: &Theme) -> (&'static str, Rgba) {
    match kind {
        ChangeKind::Added => ("A", theme.status_done),
        ChangeKind::Modified => ("M", theme.accent_orange),
        ChangeKind::Deleted => ("D", theme.status_failed),
        ChangeKind::Renamed => ("R", theme.text_secondary),
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_files(
    dl: &mut DrawList,
    atlas: &mut GlyphAtlas,
    hits: &mut Vec<HitRegion>,
    theme: &Theme,
    files: &[FileChange],
    state: &ReviewState,
    layout: &ReviewLayout,
    (mx, my): (f32, f32),
) {
    let list = layout.files;
    let rows = layout.file_rows();
    // The selected file stays in the middle of a long list.
    let first = state
        .selected
        .saturating_sub(rows / 2)
        .min(files.len().saturating_sub(rows));
    for (row, (at, file)) in files.iter().enumerate().skip(first).take(rows).enumerate() {
        let rect = Rect::new(
            list.x + 8.0,
            list.y + 6.0 + row as f32 * FILE_ROW_H,
            list.w - 16.0,
            FILE_ROW_H - 2.0,
        );
        if at == state.selected {
            let line = theme.control_active_border;
            dl.rounded_rect(rect, 6.0, theme.pill_active_bg, line, 1.0, Some(list));
        } else if rect.contains(mx, my) {
            let none = Rgba::TRANSPARENT;
            dl.rounded_rect(rect, 6.0, theme.pill_hover_bg, none, 0.0, Some(list));
        }
        let cy = rect.y + rect.h * 0.5;
        let (mark, color) = kind_mark(file.kind, theme);
        let small = FontFace::UiTiny;
        dl.text_vcentered(atlas, rect.x + 9.0, cy, mark, small, color, Some(rect));
        let mut right = rect.x + rect.w - 8.0;
        for (count, sign, color) in [
            (file.removed, '-', theme.status_failed),
            (file.added, '+', theme.status_done),
        ] {
            if count > 0 {
                let text = format!("{sign}{}", titlebar::compact_count(count));
                right -= atlas.measure_text(small, &text);
                dl.text_vcentered(atlas, right, cy, &text, small, color, Some(rect));
                right -= 5.0;
            }
        }
        // The name says more than the folder, so it comes first.
        let (folder, name) = file.path.rsplit_once('/').unwrap_or(("", &file.path));
        let x = rect.x + 26.0;
        let color = if at == state.selected {
            theme.text_primary
        } else {
            theme.text_secondary
        };
        let face = FontFace::UiSmall;
        let room = (right - x - 4.0).max(12.0);
        dl.text_vcentered_truncated(atlas, x, cy, room, name, face, color, Some(rect));
        let name_end = x + atlas.measure_text(face, name) + 7.0;
        if !folder.is_empty() && right - name_end > 30.0 {
            dl.text_vcentered_truncated(
                atlas,
                name_end,
                cy,
                right - name_end - 4.0,
                folder,
                small,
                theme.text_dim,
                Some(rect),
            );
        }
        hits.push(HitRegion {
            rect,
            target: HitTarget::ReviewFile(at),
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_file_header(
    dl: &mut DrawList,
    atlas: &mut GlyphAtlas,
    hits: &mut Vec<HitRegion>,
    theme: &Theme,
    file: &FileChange,
    state: &ReviewState,
    layout: &ReviewLayout,
    (mx, my): (f32, f32),
) {
    let bar = layout.file_header;
    let cy = bar.y + bar.h * 0.5;
    let mut right = bar.x + bar.w - 14.0;
    if state.agent.is_ai_agent() {
        let label = rulo_core::tr("Mention in Prompt", "Mencionar en prompt");
        let w = atlas.measure_text(FontFace::UiSmall, label) + 20.0;
        let rect = Rect::new(right - w, cy - 11.0, w, 22.0);
        let fill = if rect.contains(mx, my) {
            theme.pill_hover_bg
        } else {
            theme.input_bg
        };
        dl.rounded_rect(rect, 6.0, fill, theme.border, 1.0, None);
        dl.text_centered_in(
            atlas,
            rect,
            label,
            FontFace::UiSmall,
            theme.text_primary,
            Some(rect),
        );
        hits.push(HitRegion {
            rect,
            target: HitTarget::ReviewMention,
        });
        right = rect.x - 10.0;
    }
    let name = match &file.was {
        Some(was) => format!("{was} → {}", file.path),
        None => file.path.clone(),
    };
    dl.text_vcentered_truncated(
        atlas,
        bar.x + 14.0,
        cy,
        (right - bar.x - 14.0).max(20.0),
        &name,
        FontFace::UiSmall,
        theme.text_primary,
        Some(bar),
    );
    dl.rect(
        Rect::new(bar.x, bar.y + bar.h - 1.0, bar.w, 1.0),
        theme.border,
        None,
    );
}

fn draw_code(
    dl: &mut DrawList,
    atlas: &mut GlyphAtlas,
    theme: &Theme,
    file: &FileChange,
    state: &ReviewState,
    layout: &ReviewLayout,
    line_h: f32,
) {
    let area = layout.code;
    if let Some(note) = file.note {
        dl.text_centered_in(
            atlas,
            area,
            translate_file_note(note),
            FontFace::UiRegular,
            theme.text_secondary,
            Some(area),
        );
        return;
    }
    let total = file.lines.len();
    let last = total.saturating_sub(layout.rows);
    let first = state.line.min(last);
    let end = (first + layout.rows).min(total);
    let shown = &file.lines[first..end];
    let all_tokens = state.highlighted_lines(file);
    let tokens = &all_tokens[first..end];

    let widest = file.lines.iter().rev().find_map(|l| l.new.max(l.old));
    let digits = widest.unwrap_or(1).to_string();
    let number_w = atlas.measure_text(FontFace::UiTiny, &digits) + 10.0;
    let sign_x = area.x + 8.0 + number_w * 2.0 + 4.0;
    let text_x = sign_x + 14.0;
    let max_x = area.x + area.w - 12.0;

    let mut y = area.y + 4.0;
    for (line, tokens) in shown.iter().zip(tokens) {
        let row = Rect::new(area.x, y, area.w, line_h);
        let cy = y + line_h * 0.5;
        y += line_h;
        let (tint, sign) = match line.kind {
            LineKind::Added => (Some(theme.status_done), "+"),
            LineKind::Removed => (Some(theme.status_failed), "-"),
            LineKind::Context => (None, ""),
            LineKind::Hunk => {
                draw_hunk(dl, atlas, theme, line, row, area);
                continue;
            }
        };
        if let Some(tint) = tint {
            dl.rect(row, tint.with_alpha(0.13), Some(area));
            let mark = FontFace::TermRegular;
            dl.text_vcentered(atlas, sign_x, cy, sign, mark, tint, Some(area));
        }
        for (column, number) in [line.old, line.new].into_iter().enumerate() {
            if let Some(number) = number {
                let text = number.to_string();
                let end = area.x + 8.0 + number_w * (column + 1) as f32 - 6.0;
                let x = end - atlas.measure_text(FontFace::UiTiny, &text);
                let face = FontFace::UiTiny;
                dl.text_vcentered(atlas, x, cy, &text, face, theme.text_dim, Some(area));
            }
        }
        let mut skip = state.column;
        let mut x = text_x;
        for token in tokens {
            let length = token.text.chars().count();
            if skip >= length {
                skip -= length;
                continue;
            }
            let from = token.text.char_indices().nth(skip).map_or(0, |(i, _)| i);
            skip = 0;
            let (color, face) = token_style(token.kind, theme);
            let text = &token.text[from..];
            let (next, cut) =
                dl.text_vcentered_advance(atlas, x, cy, max_x, text, face, color, Some(area));
            x = next;
            if cut {
                break;
            }
        }
    }
    overlays::draw_preview_scrollbar(dl, theme, area, first, last, layout.rows, total);
}

fn draw_hunk(
    dl: &mut DrawList,
    atlas: &mut GlyphAtlas,
    theme: &Theme,
    line: &DiffLine,
    row: Rect,
    area: Rect,
) {
    dl.rect(row, theme.overlay(0.05), Some(area));
    let line_word = rulo_core::tr("Line", "Línea");
    let text = match line.new {
        Some(at) if line.text.is_empty() => format!("{line_word} {at}"),
        Some(at) => format!("{line_word} {at}: {}", line.text),
        None => line.text.clone(),
    };
    dl.text_vcentered_truncated(
        atlas,
        row.x + 14.0,
        row.y + row.h * 0.5,
        row.w - 28.0,
        &text,
        FontFace::UiTiny,
        theme.text_muted,
        Some(area),
    );
}

fn draw_footer(
    dl: &mut DrawList,
    atlas: &mut GlyphAtlas,
    theme: &Theme,
    state: &ReviewState,
    layout: &ReviewLayout,
) {
    let bar = layout.footer;
    if state.review().is_some_and(|r| r.truncated) {
        dl.text_vcentered_truncated(
            atlas,
            bar.x + 20.0,
            bar.y + bar.h * 0.5,
            bar.w - 40.0,
            rulo_core::tr(
                "Too many changes: some are not shown",
                "Demasiados cambios: algunos no se muestran",
            ),
            FontFace::UiTiny,
            theme.status_waiting,
            Some(bar),
        );
        return;
    }
    let keys = [
        ("↑ ↓", rulo_core::tr("File", "Archivo")),
        (
            rulo_core::tr("Space", "Espacio"),
            rulo_core::tr("Scroll", "Desplazar"),
        ),
        ("Enter", rulo_core::tr("Mention", "Mencionar")),
        ("R", rulo_core::tr("Refresh", "Actualizar")),
        ("Esc", rulo_core::tr("Close", "Cerrar")),
    ];
    super::panel::draw_keys(dl, atlas, theme, bar.x + 20.0, bar, &keys);
}

fn translate_file_note(note: &'static str) -> &'static str {
    if !rulo_core::is_es() {
        return note;
    }
    match note {
        "Too many changes to show" => "Demasiados cambios para mostrar",
        "Not a regular file" => "No es un archivo regular",
        "Too large to show" => "Demasiado grande para mostrar",
        "Binary file" => "Archivo binario",
        "Empty file" => "Archivo vacío",
        "Could not be read" => "No se pudo leer",
        "Only its permissions changed" => "Solo cambiaron sus permisos",
        "It was empty" => "Estaba vacío",
        "Only its name changed" => "Solo cambió su nombre",
        other => other,
    }
}

fn translate_review_error(err: &str) -> std::borrow::Cow<'_, str> {
    if !rulo_core::is_es() {
        return std::borrow::Cow::Borrowed(err);
    }
    if err == "This folder is not a Git repository" {
        return std::borrow::Cow::Borrowed("Esta carpeta no es un repositorio Git");
    }
    if let Some(rest) = err.strip_prefix("Git could not compare the changes: ") {
        return std::borrow::Cow::Owned(format!("Git no pudo comparar los cambios: {rest}"));
    }
    std::borrow::Cow::Borrowed(err)
}
