use core_foundation::base::{CFRange, TCFType};
use core_foundation::string::{CFString, CFStringRef};
use core_graphics::color_space::CGColorSpace;
use core_graphics::context::CGContext;
use core_graphics::geometry::{CGPoint, CGRect, CGSize};
use core_text::font::{new_from_name, CTFont, CTFontRef};
use core_text::font_descriptor::kCTFontOrientationDefault;
use std::collections::HashMap;

#[link(name = "CoreText", kind = "framework")]
unsafe extern "C" {
    fn CTFontCreateForString(
        current_font: CTFontRef,
        string: CFStringRef,
        range: CFRange,
    ) -> CTFontRef;
}

fn ct_font_for_string(base: &CTFont, text: &str) -> CTFont {
    let cf = CFString::new(text);
    let range = CFRange::init(0, cf.char_len());
    unsafe {
        let ptr = CTFontCreateForString(base.as_concrete_TypeRef(), cf.as_concrete_TypeRef(), range);
        CTFont::wrap_under_create_rule(ptr)
    }
}

pub const ATLAS_SIZE: usize = 2048;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FontFace {
    TermRegular,
    TermBold,
    TermItalic,
    UiRegular,
    UiMedium,
    UiSmall,
    UiTiny,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct GlyphKey {
    face: FontFace,
    ch: char,
}

#[derive(Debug, Clone, Copy)]
pub struct CachedGlyph {
    pub uv_x: f32,
    pub uv_y: f32,
    pub uv_w: f32,
    pub uv_h: f32,
    /// Glyph bitmap dimensions in logical points
    pub width: f32,
    pub height: f32,
    /// Offset from cell/pen origin in logical points
    pub bearing_x: f32,
    pub bearing_y: f32,
    /// Horizontal advance in logical points
    pub advance: f32,
}

#[derive(Debug, Clone, Copy)]
pub struct CellMetrics {
    pub cell_w: f32,
    pub cell_h: f32,
    pub ascent: f32,
}

pub struct GlyphAtlas {
    fonts: HashMap<FontFace, CTFont>,
    cache: HashMap<GlyphKey, CachedGlyph>,
    pixels: Vec<u8>,
    cursor_x: usize,
    cursor_y: usize,
    row_height: usize,
    pub scale: f32,
    pub term_metrics: CellMetrics,
    pub dirty: bool,
}

impl GlyphAtlas {
    pub fn new(scale: f32) -> Self {
        let scale = scale.max(1.0);
        let term_pt = 13.5 * scale as f64;
        let term_regular = load_font_chain(
            &["Cascadia Code", "Cascadia Mono", "SFMono-Regular", "Menlo"],
            term_pt,
        );
        let term_bold = load_font_chain(
            &[
                "Cascadia Code Bold",
                "CascadiaCode-Bold",
                "SFMono-Bold",
                "Menlo-Bold",
                "Cascadia Code",
            ],
            term_pt,
        );
        let term_italic = load_font_chain(
            &[
                "Cascadia Code Italic",
                "CascadiaCode-Italic",
                "Menlo-Italic",
                "Cascadia Code",
            ],
            term_pt,
        );
        let ui_regular = load_font_chain(
            &[
                "SF Pro Text",
                "SFNSDisplay",
                "Helvetica Neue",
                "Arial",
            ],
            12.5 * scale as f64,
        );
        let ui_medium = load_font_chain(
            &[
                "SF Pro Text Medium",
                "SFProText-Medium",
                "HelveticaNeue-Medium",
                "Helvetica Neue Bold",
                "Helvetica Neue",
            ],
            12.5 * scale as f64,
        );
        let ui_small = load_font_chain(
            &["SF Pro Text", "Helvetica Neue", "Arial"],
            11.0 * scale as f64,
        );
        let ui_tiny = load_font_chain(
            &["SF Pro Text Medium", "HelveticaNeue-Medium", "Helvetica Neue"],
            10.5 * scale as f64,
        );

        let ascent = (term_regular.ascent() as f32) / scale;
        let descent = (term_regular.descent() as f32) / scale;
        let leading = (term_regular.leading() as f32) / scale;
        let cell_h = (ascent + descent + leading + 2.5).ceil().max(16.0);
        let cell_w = measure_char_advance(&term_regular, 'M', scale)
            .max(7.5)
            .ceil();

        let mut fonts = HashMap::new();
        fonts.insert(FontFace::TermRegular, term_regular);
        fonts.insert(FontFace::TermBold, term_bold);
        fonts.insert(FontFace::TermItalic, term_italic);
        fonts.insert(FontFace::UiRegular, ui_regular);
        fonts.insert(FontFace::UiMedium, ui_medium);
        fonts.insert(FontFace::UiSmall, ui_small);
        fonts.insert(FontFace::UiTiny, ui_tiny);

        Self {
            fonts,
            cache: HashMap::with_capacity(1024),
            pixels: vec![0u8; ATLAS_SIZE * ATLAS_SIZE],
            cursor_x: 1,
            cursor_y: 1,
            row_height: 0,
            scale,
            term_metrics: CellMetrics {
                cell_w,
                cell_h,
                ascent,
            },
            dirty: true,
        }
    }

    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    pub fn ascent(&self, face: FontFace) -> f32 {
        self.fonts
            .get(&face)
            .map(|f| (f.ascent() as f32) / self.scale)
            .unwrap_or(self.term_metrics.ascent)
    }

    pub fn measure_text(&mut self, face: FontFace, text: &str) -> f32 {
        let mut total = 0.0;
        for ch in text.chars() {
            let g = self.get_or_rasterize(face, ch);
            total += g.advance;
        }
        total
    }

    pub fn get_or_rasterize(&mut self, face: FontFace, ch: char) -> CachedGlyph {
        let key = GlyphKey { face, ch };
        if let Some(&g) = self.cache.get(&key) {
            return g;
        }

        let glyph = self.rasterize_glyph(face, ch);
        self.cache.insert(key, glyph);
        glyph
    }

    fn rasterize_glyph(&mut self, face: FontFace, ch: char) -> CachedGlyph {
        let base_font = self
            .fonts
            .get(&face)
            .expect("font face registered")
            .clone();

        let mut utf16 = [0u16; 2];
        let units = ch.encode_utf16(&mut utf16);

        let mut glyphs = [0u16; 2];
        let (font, glyph_id) = if unsafe {
            base_font.get_glyphs_for_characters(units.as_ptr(), glyphs.as_mut_ptr(), units.len() as isize)
        } && glyphs[0] != 0
        {
            (base_font, glyphs[0])
        } else {
            // CoreText automatic system fallback (symbols, arrows, CJK, emoji, box drawing)
            let s = ch.to_string();
            let fallback = ct_font_for_string(&base_font, &s);
            let mut fb_glyphs = [0u16; 2];
            let ok = unsafe {
                fallback.get_glyphs_for_characters(
                    units.as_ptr(),
                    fb_glyphs.as_mut_ptr(),
                    units.len() as isize,
                )
            };
            if ok && fb_glyphs[0] != 0 {
                (fallback, fb_glyphs[0])
            } else {
                return CachedGlyph {
                    uv_x: 0.0,
                    uv_y: 0.0,
                    uv_w: 0.0,
                    uv_h: 0.0,
                    width: 0.0,
                    height: 0.0,
                    bearing_x: 0.0,
                    bearing_y: 0.0,
                    advance: self.term_metrics.cell_w,
                };
            }
        };

        let mut advance_size = CGSize::new(0.0, 0.0);
        unsafe {
            font.get_advances_for_glyphs(
                kCTFontOrientationDefault,
                &glyph_id,
                &mut advance_size,
                1,
            );
        }
        let advance_pt = (advance_size.width as f32) / self.scale;

        if ch == ' ' {
            return CachedGlyph {
                uv_x: 0.0,
                uv_y: 0.0,
                uv_w: 0.0,
                uv_h: 0.0,
                width: 0.0,
                height: 0.0,
                bearing_x: 0.0,
                bearing_y: 0.0,
                advance: advance_pt.max(3.5),
            };
        }

        let bbox: CGRect = font.get_bounding_rects_for_glyphs(
            kCTFontOrientationDefault,
            &[glyph_id],
        );

        let pad = 2.0f64;
        let min_x = (bbox.origin.x - pad).floor();
        let min_y = (bbox.origin.y - pad).floor();
        let max_x = (bbox.origin.x + bbox.size.width + pad).ceil();
        let max_y = (bbox.origin.y + bbox.size.height + pad).ceil();

        let bmp_w = ((max_x - min_x) as usize).clamp(1, 256);
        let bmp_h = ((max_y - min_y) as usize).clamp(1, 256);

        let color_space = CGColorSpace::create_device_gray();
        let mut ctx = CGContext::create_bitmap_context(
            None,
            bmp_w,
            bmp_h,
            8,
            bmp_w,
            &color_space,
            core_graphics::base::kCGImageAlphaNone,
        );
        ctx.set_allows_antialiasing(true);
        ctx.set_should_antialias(true);
        ctx.set_allows_font_smoothing(true);
        ctx.set_should_smooth_fonts(true);
        ctx.set_gray_fill_color(0.0, 1.0);
        ctx.fill_rect(CGRect::new(
            &CGPoint::new(0.0, 0.0),
            &CGSize::new(bmp_w as f64, bmp_h as f64),
        ));
        ctx.set_gray_fill_color(1.0, 1.0);

        let draw_pt = CGPoint::new(-min_x, -min_y);
        font.draw_glyphs(&[glyph_id], &[draw_pt], ctx.clone());

        let data = ctx.data();

        // Pack into shelf atlas
        if self.cursor_x + bmp_w + 1 >= ATLAS_SIZE {
            self.cursor_x = 1;
            self.cursor_y += self.row_height + 1;
            self.row_height = 0;
        }
        if self.cursor_y + bmp_h + 1 >= ATLAS_SIZE {
            // Reset atlas when completely full
            self.pixels.fill(0);
            self.cache.clear();
            self.cursor_x = 1;
            self.cursor_y = 1;
            self.row_height = 0;
        }

        let ax = self.cursor_x;
        let ay = self.cursor_y;
        for row in 0..bmp_h {
            let src_start = row * bmp_w;
            let dst_start = (ay + row) * ATLAS_SIZE + ax;
            self.pixels[dst_start..dst_start + bmp_w]
                .copy_from_slice(&data[src_start..src_start + bmp_w]);
        }
        self.cursor_x += bmp_w + 1;
        self.row_height = self.row_height.max(bmp_h);
        self.dirty = true;

        let inv = 1.0 / ATLAS_SIZE as f32;
        CachedGlyph {
            uv_x: ax as f32 * inv,
            uv_y: ay as f32 * inv,
            uv_w: bmp_w as f32 * inv,
            uv_h: bmp_h as f32 * inv,
            width: bmp_w as f32 / self.scale,
            height: bmp_h as f32 / self.scale,
            bearing_x: min_x as f32 / self.scale,
            // Distance from baseline to top of bitmap in logical points
            bearing_y: max_y as f32 / self.scale,
            advance: advance_pt,
        }
    }
}

fn load_font_chain(names: &[&str], size: f64) -> CTFont {
    for name in names {
        if let Ok(font) = new_from_name(name, size) {
            return font;
        }
    }
    new_from_name("Menlo", size).expect("Menlo font must exist on macOS")
}

fn measure_char_advance(font: &CTFont, ch: char, scale: f32) -> f32 {
    let mut utf16 = [0u16; 2];
    let units = ch.encode_utf16(&mut utf16);
    let mut glyphs = [0u16; 2];
    let ok = unsafe {
        font.get_glyphs_for_characters(units.as_ptr(), glyphs.as_mut_ptr(), units.len() as isize)
    };
    if !ok || glyphs[0] == 0 {
        return 8.0;
    }
    let mut advance = CGSize::new(0.0, 0.0);
    unsafe {
        font.get_advances_for_glyphs(
            kCTFontOrientationDefault,
            &glyphs[0],
            &mut advance,
            1,
        );
    }
    (advance.width as f32) / scale
}
