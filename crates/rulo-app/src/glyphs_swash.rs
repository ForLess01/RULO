//! Cross-platform pure-Rust font discovery & glyph rasterization backend (`fontdb` + `swash`).
//! Used on Linux (Fontconfig/system fonts) and Windows 11 (system fonts), and opt-in on macOS via
//! `--features swash-glyphs` for local cross-backend testing.

use super::{
    ATLAS_SIZE, COLOR_ATLAS_SIZE, CachedGlyph, CellMetrics, FONT_FACE_COUNT, FontFace, GlyphKey,
    PendingGlyphUpload, ShelfPacker, is_nerd_symbol, next_atlas_generation,
};
use fontdb::{Database, Family, ID, Query, Style, Weight};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use swash::FontRef;
use swash::scale::image::Content;
use swash::scale::{Render, ScaleContext, Source, StrikeWith};
use swash::zeno::Format;

fn system_font_db() -> Arc<Database> {
    static DB: OnceLock<Arc<Database>> = OnceLock::new();
    Arc::clone(DB.get_or_init(|| {
        let mut db = Database::new();
        db.load_system_fonts();
        Arc::new(db)
    }))
}

#[derive(Clone)]
struct LoadedFont {
    data: Arc<Vec<u8>>,
    index: u32,
    size_px: f32,
}

impl LoadedFont {
    fn font_ref(&self) -> Option<FontRef<'_>> {
        FontRef::from_index(&self.data, self.index as usize)
    }
}

pub struct GlyphAtlas {
    db: Arc<Database>,
    face_cache: HashMap<ID, (Arc<Vec<u8>>, u32)>,
    fonts: [LoadedFont; FONT_FACE_COUNT],
    cap_heights: [f32; FONT_FACE_COUNT],
    nerd_fonts: [Option<LoadedFont>; FONT_FACE_COUNT],
    fallback_ids: Vec<ID>,
    scale_ctx: ScaleContext,
    /// O(1) zero-hash fast-path cache for ASCII characters across all 7 font faces.
    ascii_cache: [[Option<CachedGlyph>; 128]; FONT_FACE_COUNT],
    cache: HashMap<GlyphKey, CachedGlyph>,
    pending_uploads: Vec<PendingGlyphUpload>,
    needs_clear: bool,
    packer: ShelfPacker,
    /// RGBA (premultiplied) atlas for colour glyphs such as emoji.
    pending_color_uploads: Vec<PendingGlyphUpload>,
    needs_clear_color: bool,
    color_packer: ShelfPacker,
    consecutive_overflows: u8,
    generation: u64,
    pub scale: f32,
    pub term_metrics: CellMetrics,
}

impl GlyphAtlas {
    pub fn new(scale: f32, font_family: &str, font_size: f32) -> Self {
        let scale = scale.max(1.0);
        let term_px = font_size.clamp(10.0, 22.0) * scale;

        let db = system_font_db();

        let bundled_nf_bytes = load_bundled_nerd_font_bytes();
        let mut face_cache: HashMap<ID, (Arc<Vec<u8>>, u32)> = HashMap::new();

        let mono_candidates = [
            font_family,
            "Cascadia Code",
            "Cascadia Mono",
            "JetBrains Mono",
            "Consolas",
            "DejaVu Sans Mono",
            "Liberation Mono",
            "Ubuntu Mono",
            "Noto Sans Mono",
            "SF Mono",
            "Menlo",
            "Courier New",
        ];
        let (term_reg_id, resolved_mono_family) = find_font_id(
            &db,
            &mono_candidates,
            Weight::NORMAL,
            Style::Normal,
            Family::Monospace,
        );

        let term_bold_id = resolved_mono_family
            .as_deref()
            .and_then(|fam| {
                db.query(&Query {
                    families: &[Family::Name(fam)],
                    weight: Weight::BOLD,
                    style: Style::Normal,
                    ..Query::default()
                })
            })
            .unwrap_or(term_reg_id);

        let term_italic_id = resolved_mono_family
            .as_deref()
            .and_then(|fam| {
                db.query(&Query {
                    families: &[Family::Name(fam)],
                    weight: Weight::NORMAL,
                    style: Style::Italic,
                    ..Query::default()
                })
            })
            .unwrap_or(term_reg_id);

        // Bold-italic: same family; prefer a real bold-italic face, else italic, else bold.
        let term_bold_italic_id = resolved_mono_family
            .as_deref()
            .and_then(|fam| {
                db.query(&Query {
                    families: &[Family::Name(fam)],
                    weight: Weight::BOLD,
                    style: Style::Italic,
                    ..Query::default()
                })
            })
            .unwrap_or(if term_italic_id != term_reg_id {
                term_italic_id
            } else {
                term_bold_id
            });

        let ui_candidates = [
            "Segoe UI",
            "Inter",
            "Ubuntu",
            "Cantarell",
            "Noto Sans",
            "DejaVu Sans",
            "Liberation Sans",
            "SF Pro Text",
            "Helvetica Neue",
            "Arial",
        ];
        let (ui_reg_id, resolved_ui_family) = find_font_id(
            &db,
            &ui_candidates,
            Weight::NORMAL,
            Style::Normal,
            Family::SansSerif,
        );

        let ui_med_id = resolved_ui_family
            .as_deref()
            .and_then(|fam| {
                db.query(&Query {
                    families: &[Family::Name(fam)],
                    weight: Weight::SEMIBOLD,
                    style: Style::Normal,
                    ..Query::default()
                })
                .or_else(|| {
                    db.query(&Query {
                        families: &[Family::Name(fam)],
                        weight: Weight::BOLD,
                        style: Style::Normal,
                        ..Query::default()
                    })
                })
            })
            .unwrap_or(ui_reg_id);

        let load = |db: &Database,
                    cache: &mut HashMap<ID, (Arc<Vec<u8>>, u32)>,
                    id: ID,
                    size_px: f32|
         -> LoadedFont {
            let (data, index) =
                load_face_bytes(db, cache, id).unwrap_or_else(|| (Arc::new(Vec::new()), 0));
            LoadedFont {
                data,
                index,
                size_px,
            }
        };

        let term_regular = load(&db, &mut face_cache, term_reg_id, term_px);
        let term_bold = load(&db, &mut face_cache, term_bold_id, term_px);
        let term_italic = load(&db, &mut face_cache, term_italic_id, term_px);
        let term_bold_italic = load(&db, &mut face_cache, term_bold_italic_id, term_px);
        let ui_regular = load(&db, &mut face_cache, ui_reg_id, 12.5 * scale);
        let ui_medium = load(&db, &mut face_cache, ui_med_id, 12.5 * scale);
        let ui_small = load(&db, &mut face_cache, ui_reg_id, 11.2 * scale);
        let ui_tiny = load(&db, &mut face_cache, ui_reg_id, 10.5 * scale);

        let nerd_face: Option<(Arc<Vec<u8>>, u32)> =
            bundled_nf_bytes.map(|b| (Arc::new(b), 0u32)).or_else(|| {
                let nf_names = [
                    "Symbols Nerd Font Mono",
                    "Symbols Nerd Font",
                    "CaskaydiaCove Nerd Font Mono",
                    "JetBrainsMono Nerd Font Mono",
                    "MesloLGS NF",
                ];
                for name in nf_names {
                    if let Some(id) = db.query(&Query {
                        families: &[Family::Name(name)],
                        ..Query::default()
                    }) {
                        return load_face_bytes(&db, &mut face_cache, id);
                    }
                }
                None
            });

        let make_nf = |size_px: f32| -> Option<LoadedFont> {
            let (data, index) = nerd_face.as_ref()?;
            Some(LoadedFont {
                data: Arc::clone(data),
                index: *index,
                size_px,
            })
        };

        let nf_term = make_nf(term_px * 1.02);
        let nf_ui_reg = make_nf(13.5 * scale);
        let nf_ui_small = make_nf(12.5 * scale);
        let nf_ui_tiny = make_nf(12.0 * scale);
        let nerd_fonts = [
            nf_term.clone(),
            nf_term.clone(),
            nf_term.clone(),
            nf_ui_reg.clone(),
            nf_ui_reg,
            nf_ui_small,
            nf_ui_tiny,
            nf_term,
        ];

        // Pre-rank a bounded fallback list for symbols, CJK, and box-drawing glyphs.
        let mut fallback_ids = Vec::new();
        for name in [
            "Noto Sans Symbols 2",
            "Noto Sans Symbols",
            "Segoe UI Symbol",
            "Segoe UI Emoji",
            "DejaVu Sans",
            "DejaVu Sans Mono",
            "Noto Sans CJK SC",
            "Noto Sans",
            "Arial Unicode MS",
            "Apple Symbols",
        ] {
            if let Some(id) = db.query(&Query {
                families: &[Family::Name(name)],
                ..Query::default()
            }) {
                if !fallback_ids.contains(&id) {
                    fallback_ids.push(id);
                }
            }
        }
        // Include up to 24 additional normal-weight faces for broad Unicode coverage.
        for face in db.faces() {
            if fallback_ids.len() >= 32 {
                break;
            }
            if face.weight == Weight::NORMAL && face.style == Style::Normal {
                if !fallback_ids.contains(&face.id) {
                    fallback_ids.push(face.id);
                }
            }
        }

        let (ascent, descent, leading, raw_adv) = if let Some(fr) = term_regular.font_ref() {
            let m = fr.metrics(&[]).scale(term_px);
            let gm = fr.glyph_metrics(&[]).scale(term_px);
            let gid = fr.charmap().map('M');
            let adv = if gid != 0 {
                gm.advance_width(gid) / scale
            } else {
                font_size * 0.6
            };
            (
                (m.ascent / scale).max(8.0),
                (m.descent / scale).max(2.0),
                (m.leading / scale).max(0.0),
                adv.max(7.0),
            )
        } else {
            (font_size * 0.8, font_size * 0.2, 1.0, font_size * 0.6)
        };

        let cell_h = (((ascent + descent + leading + 2.0) * scale).round() / scale).max(16.0);
        let cell_w = ((raw_adv * scale).round() / scale).max(7.0);

        let fonts = [
            term_regular,
            term_bold,
            term_italic,
            ui_regular,
            ui_medium,
            ui_small,
            ui_tiny,
            term_bold_italic,
        ];

        let mut cap_heights = [ascent * 0.72; FONT_FACE_COUNT];
        for (i, f) in fonts.iter().enumerate() {
            if let Some(fr) = f.font_ref() {
                let m = fr.metrics(&[]).scale(f.size_px);
                let cap = m.cap_height / scale;
                cap_heights[i] = if cap > 2.0 {
                    cap
                } else {
                    (m.ascent / scale) * 0.72
                };
            }
        }

        Self {
            db,
            face_cache,
            fonts,
            cap_heights,
            nerd_fonts,
            fallback_ids,
            scale_ctx: ScaleContext::new(),
            ascii_cache: [[None; 128]; FONT_FACE_COUNT],
            cache: HashMap::with_capacity(512),
            pending_uploads: Vec::with_capacity(64),
            needs_clear: true,
            packer: ShelfPacker::new(ATLAS_SIZE),
            pending_color_uploads: Vec::new(),
            needs_clear_color: true,
            color_packer: ShelfPacker::new(COLOR_ATLAS_SIZE),
            consecutive_overflows: 0,
            generation: next_atlas_generation(),
            scale,
            term_metrics: CellMetrics {
                cell_w,
                cell_h,
                ascent,
            },
        }
    }

    #[inline]
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Whether the GPU atlases are out of date or a frame-end eviction is due, so the next
    /// frame must be rendered even if its draw list did not change.
    #[cfg_attr(
        any(not(target_os = "macos"), feature = "wgpu-backend"),
        allow(dead_code)
    )]
    pub fn has_pending_work(&self) -> bool {
        self.needs_clear
            || self.needs_clear_color
            || !self.pending_uploads.is_empty()
            || !self.pending_color_uploads.is_empty()
            || self.packer.overflowed()
            || self.color_packer.overflowed()
    }

    pub fn take_needs_clear(&mut self) -> bool {
        let was = self.needs_clear;
        self.needs_clear = false;
        was
    }

    pub fn drain_pending_uploads(&mut self) -> std::vec::Drain<'_, PendingGlyphUpload> {
        self.pending_uploads.drain(..)
    }

    pub fn take_needs_clear_color(&mut self) -> bool {
        std::mem::replace(&mut self.needs_clear_color, false)
    }

    pub fn drain_pending_color_uploads(&mut self) -> std::vec::Drain<'_, PendingGlyphUpload> {
        self.pending_color_uploads.drain(..)
    }

    /// Call once per frame after the frame's uploads were drained and drawn. If an atlas
    /// overflowed during the frame, evicts only the overflowing atlas(es) so the next frame
    /// re-rasterizes cleanly; guards against infinite 60/120Hz redraw storms.
    pub fn finish_frame(&mut self) -> bool {
        let mono_full = self.packer.overflowed();
        let color_full = self.color_packer.overflowed();
        if !(mono_full || color_full) {
            self.consecutive_overflows = 0;
            return false;
        }
        self.consecutive_overflows = self.consecutive_overflows.saturating_add(1);
        if mono_full {
            self.packer.reset();
            self.pending_uploads.clear();
            self.ascii_cache = [[None; 128]; FONT_FACE_COUNT];
            self.cache.retain(|_, g| g.is_color);
            self.needs_clear = true;
        }
        if color_full {
            self.color_packer.reset();
            self.pending_color_uploads.clear();
            self.cache.retain(|_, g| !g.is_color);
            self.needs_clear_color = true;
        }
        self.generation = next_atlas_generation();
        self.consecutive_overflows == 1
    }

    pub fn atlas_overflowed(&self) -> bool {
        self.packer.overflowed() || self.color_packer.overflowed()
    }

    #[inline]
    pub fn cap_height(&self, face: FontFace) -> f32 {
        self.cap_heights[face as usize]
    }

    pub fn measure_text(&mut self, face: FontFace, text: &str) -> f32 {
        let mut total = 0.0;
        for ch in text.chars() {
            let g = self.get_or_rasterize(face, ch);
            total += g.advance;
        }
        total
    }

    #[inline]
    pub fn get_or_rasterize(&mut self, face: FontFace, ch: char) -> CachedGlyph {
        let cp = ch as u32;
        if cp < 128 {
            let f_idx = face as usize;
            let c_idx = cp as usize;
            if let Some(g) = self.ascii_cache[f_idx][c_idx] {
                return g;
            }
            let glyph = self.rasterize_glyph(face, ch);
            if !self.packer.overflowed() {
                self.ascii_cache[f_idx][c_idx] = Some(glyph);
            }
            return glyph;
        }

        let key = GlyphKey { face, ch };
        if let Some(&g) = self.cache.get(&key) {
            return g;
        }

        let glyph = self.rasterize_glyph(face, ch);
        let overflowed = if glyph.is_color {
            self.color_packer.overflowed()
        } else {
            self.packer.overflowed()
        };
        if !overflowed {
            self.cache.insert(key, glyph);
        }
        glyph
    }

    fn resolve_glyph_font(&mut self, face: FontFace, ch: char) -> Option<(LoadedFont, u16)> {
        let base_size = self.fonts[face as usize].size_px;

        // 1. Prefer bundled Nerd Font for PUA / Powerline / Devicons / Material symbols.
        if is_nerd_symbol(ch) {
            if let Some(nf) = self.nerd_fonts[face as usize].as_ref() {
                if let Some(fr) = nf.font_ref() {
                    let gid = fr.charmap().map(ch);
                    if gid != 0 {
                        return Some((nf.clone(), gid));
                    }
                }
            }
        }

        // 2. Try primary face font.
        {
            let base = &self.fonts[face as usize];
            if let Some(fr) = base.font_ref() {
                let gid = fr.charmap().map(ch);
                if gid != 0 {
                    return Some((base.clone(), gid));
                }
            }
        }

        // 3. Try bundled Nerd Font for non-PUA icons missing from base font.
        if let Some(nf) = self.nerd_fonts[face as usize].as_ref() {
            if let Some(fr) = nf.font_ref() {
                let gid = fr.charmap().map(ch);
                if gid != 0 {
                    return Some((nf.clone(), gid));
                }
            }
        }

        // 4. System fallback cascade via fontdb.
        for i in 0..self.fallback_ids.len() {
            let id = self.fallback_ids[i];
            if let Some((data, index)) = load_face_bytes(&self.db, &mut self.face_cache, id) {
                if let Some(fr) = FontRef::from_index(&data, index as usize) {
                    let gid = fr.charmap().map(ch);
                    if gid != 0 {
                        return Some((
                            LoadedFont {
                                data,
                                index,
                                size_px: base_size,
                            },
                            gid,
                        ));
                    }
                }
            }
        }

        None
    }

    fn rasterize_glyph(&mut self, face: FontFace, ch: char) -> CachedGlyph {
        let Some((font, glyph_id)) = self.resolve_glyph_font(face, ch) else {
            return CachedGlyph::blank(self.term_metrics.cell_w);
        };

        let Some(fr) = font.font_ref() else {
            return CachedGlyph::blank(self.term_metrics.cell_w);
        };

        let advance_pt = fr
            .glyph_metrics(&[])
            .scale(font.size_px)
            .advance_width(glyph_id)
            / self.scale;

        if ch == ' ' {
            return CachedGlyph::blank(advance_pt.max(3.5));
        }

        let mut scaler = self
            .scale_ctx
            .builder(fr)
            .size(font.size_px)
            .hint(true)
            .build();

        let Some(img) = Render::new(&[
            Source::Outline,
            Source::Bitmap(StrikeWith::BestFit),
            Source::ColorOutline(0),
            Source::ColorBitmap(StrikeWith::BestFit),
        ])
        .format(Format::Alpha)
        .render(&mut scaler, glyph_id) else {
            return CachedGlyph::blank(advance_pt.max(3.5));
        };

        let src_w = img.placement.width as usize;
        let src_h = img.placement.height as usize;
        if src_w == 0 || src_h == 0 {
            return CachedGlyph::blank(advance_pt.max(3.5));
        }

        // Colour bitmaps / colour outlines come back as RGBA (`Content::Color`) and go to the
        // colour atlas untinted; everything else is a coverage mask for the R8 atlas.
        let is_color = img.content == Content::Color && img.data.len() >= src_w * src_h * 4;
        let full = if is_color {
            self.color_packer.overflowed()
        } else {
            self.packer.overflowed()
        };
        if full {
            // Atlas full this frame: stop inserting; the reset happens in `finish_frame`.
            return CachedGlyph::blank(advance_pt);
        }

        // Embedded color bitmap strikes (e.g. 128x128 Noto Color Emoji, 160x160 Apple sbix) are
        // returned at native strike size; downscale them to `font.size_px` using the true source
        // row stride (`src_w`) so emoji render at font size and never shear or overflow the atlas.
        let target_max = (font.size_px.ceil() as usize).clamp(8, 256);
        let (bmp_w, bmp_h, pixels, bearing_x_px, bearing_y_px) = if is_color {
            let downscale = src_w.max(src_h) > target_max;
            let (dst_w, dst_h, ratio) = if downscale {
                let r = target_max as f32 / src_w.max(src_h) as f32;
                (
                    ((src_w as f32 * r).round() as usize).clamp(1, 256),
                    ((src_h as f32 * r).round() as usize).clamp(1, 256),
                    r,
                )
            } else {
                (src_w.min(256), src_h.min(256), 1.0)
            };
            let mut out = vec![0u8; dst_w * dst_h * 4];
            if downscale {
                for dy in 0..dst_h {
                    let sy0 = (dy * src_h) / dst_h;
                    let sy1 = (((dy + 1) * src_h) / dst_h).max(sy0 + 1).min(src_h);
                    for dx in 0..dst_w {
                        let sx0 = (dx * src_w) / dst_w;
                        let sx1 = (((dx + 1) * src_w) / dst_w).max(sx0 + 1).min(src_w);
                        let (mut r_acc, mut g_acc, mut b_acc, mut a_acc, mut cnt) =
                            (0u32, 0u32, 0u32, 0u32, 0u32);
                        for sy in sy0..sy1 {
                            let row_off = sy * src_w * 4;
                            for sx in sx0..sx1 {
                                let off = row_off + sx * 4;
                                let a = img.data[off + 3] as u32;
                                r_acc += (img.data[off] as u32 * a + 127) / 255;
                                g_acc += (img.data[off + 1] as u32 * a + 127) / 255;
                                b_acc += (img.data[off + 2] as u32 * a + 127) / 255;
                                a_acc += a;
                                cnt += 1;
                            }
                        }
                        let dst_off = (dy * dst_w + dx) * 4;
                        out[dst_off] = (r_acc / cnt) as u8;
                        out[dst_off + 1] = (g_acc / cnt) as u8;
                        out[dst_off + 2] = (b_acc / cnt) as u8;
                        out[dst_off + 3] = (a_acc / cnt) as u8;
                    }
                }
            } else {
                for dy in 0..dst_h {
                    let src_row = dy * src_w * 4;
                    let dst_row = dy * dst_w * 4;
                    for dx in 0..dst_w {
                        let so = src_row + dx * 4;
                        let doff = dst_row + dx * 4;
                        let a = img.data[so + 3] as u32;
                        out[doff] = ((img.data[so] as u32 * a + 127) / 255) as u8;
                        out[doff + 1] = ((img.data[so + 1] as u32 * a + 127) / 255) as u8;
                        out[doff + 2] = ((img.data[so + 2] as u32 * a + 127) / 255) as u8;
                        out[doff + 3] = img.data[so + 3];
                    }
                }
            }
            (
                dst_w,
                dst_h,
                out,
                img.placement.left as f32 * ratio,
                img.placement.top as f32 * ratio,
            )
        } else {
            let dst_w = src_w.min(256);
            let dst_h = src_h.min(256);
            let mut out = vec![0u8; dst_w * dst_h];
            if img.data.len() == src_w * src_h * 4 {
                for dy in 0..dst_h {
                    for dx in 0..dst_w {
                        out[dy * dst_w + dx] = img.data[(dy * src_w + dx) * 4 + 3];
                    }
                }
            } else if img.data.len() >= src_w * src_h {
                for dy in 0..dst_h {
                    let src_off = dy * src_w;
                    out[dy * dst_w..(dy + 1) * dst_w]
                        .copy_from_slice(&img.data[src_off..src_off + dst_w]);
                }
            }
            (
                dst_w,
                dst_h,
                out,
                img.placement.left as f32,
                img.placement.top as f32,
            )
        };

        let atlas_size = if is_color {
            COLOR_ATLAS_SIZE
        } else {
            ATLAS_SIZE
        };
        let packer = if is_color {
            &mut self.color_packer
        } else {
            &mut self.packer
        };
        let Some((ax, ay)) = packer.alloc(bmp_w, bmp_h) else {
            return CachedGlyph::blank(advance_pt);
        };
        let upload = PendingGlyphUpload {
            x: ax,
            y: ay,
            w: bmp_w,
            h: bmp_h,
            pixels,
        };
        if is_color {
            self.pending_color_uploads.push(upload);
        } else {
            self.pending_uploads.push(upload);
        }

        let inv = 1.0 / atlas_size as f32;
        CachedGlyph {
            uv_x: ax as f32 * inv,
            uv_y: ay as f32 * inv,
            uv_w: bmp_w as f32 * inv,
            uv_h: bmp_h as f32 * inv,
            width: bmp_w as f32 / self.scale,
            height: bmp_h as f32 / self.scale,
            bearing_x: bearing_x_px / self.scale,
            bearing_y: bearing_y_px / self.scale,
            advance: advance_pt,
            is_color,
        }
    }
}

fn find_font_id(
    db: &Database,
    names: &[&str],
    weight: Weight,
    style: Style,
    fallback_generic: Family<'static>,
) -> (ID, Option<String>) {
    for &name in names {
        if name.trim().is_empty() {
            continue;
        }
        if let Some(id) = db.query(&Query {
            families: &[Family::Name(name)],
            weight,
            style,
            ..Query::default()
        }) {
            return (id, Some(name.to_string()));
        }
    }
    if let Some(id) = db.query(&Query {
        families: &[fallback_generic],
        weight,
        style,
        ..Query::default()
    }) {
        return (id, None);
    }
    let first = db
        .faces()
        .next()
        .map(|f| f.id)
        .expect("system must have at least one readable font");
    (first, None)
}

fn load_face_bytes(
    db: &Database,
    cache: &mut HashMap<ID, (Arc<Vec<u8>>, u32)>,
    id: ID,
) -> Option<(Arc<Vec<u8>>, u32)> {
    if let Some(hit) = cache.get(&id) {
        return Some(hit.clone());
    }
    let face = db.face(id)?;
    let index = face.index;
    let bytes = match &face.source {
        fontdb::Source::Binary(b) => b.as_ref().as_ref().to_vec(),
        fontdb::Source::File(path) => std::fs::read(path).ok()?,
        fontdb::Source::SharedFile(path, _) => std::fs::read(path).ok()?,
    };
    let entry = (Arc::new(bytes), index);
    cache.insert(id, entry.clone());
    Some(entry)
}

fn load_bundled_nerd_font_bytes() -> Option<Vec<u8>> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(exe_dir) = exe.parent() {
            candidates.push(
                exe_dir
                    .join("fonts")
                    .join("SymbolsNerdFontMono-Regular.ttf"),
            );
            candidates.push(
                exe_dir
                    .join("assets")
                    .join("fonts")
                    .join("SymbolsNerdFontMono-Regular.ttf"),
            );
            if let Some(parent) = exe_dir.parent() {
                candidates.push(
                    parent
                        .join("Resources")
                        .join("Fonts")
                        .join("SymbolsNerdFontMono-Regular.ttf"),
                );
                candidates.push(
                    parent
                        .join("share")
                        .join("rulo")
                        .join("fonts")
                        .join("SymbolsNerdFontMono-Regular.ttf"),
                );
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(
            cwd.join("assets")
                .join("fonts")
                .join("SymbolsNerdFontMono-Regular.ttf"),
        );
        candidates.push(
            cwd.join("..")
                .join("..")
                .join("assets")
                .join("fonts")
                .join("SymbolsNerdFontMono-Regular.ttf"),
        );
    }
    candidates.push(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("assets")
            .join("fonts")
            .join("SymbolsNerdFontMono-Regular.ttf"),
    );

    for path in candidates {
        if path.is_file() {
            if let Ok(bytes) = std::fs::read(&path) {
                if !bytes.is_empty() {
                    tracing::info!("loaded bundled Nerd Font symbols from {:?}", path);
                    return Some(bytes);
                }
            }
        }
    }
    None
}
