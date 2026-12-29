#[cfg(all(target_os = "macos", not(feature = "swash-glyphs")))]
mod coretext_helpers {
    use core_foundation::array::{CFArray, CFArrayRef};
    use core_foundation::base::{CFRange, TCFType};
    use core_foundation::string::{CFString, CFStringRef};
    use core_foundation::url::{CFURL, CFURLRef};
    use core_text::font::{CTFont, CTFontRef, new_from_name};
    use core_text::font_descriptor::{CTFontDescriptor, CTFontDescriptorRef, CTFontSymbolicTraits};
    use std::path::PathBuf;
    use std::ptr;

    #[link(name = "CoreText", kind = "framework")]
    unsafe extern "C" {
        fn CTFontCreateForString(
            current_font: CTFontRef,
            string: CFStringRef,
            range: CFRange,
        ) -> CTFontRef;

        fn CTFontCreateCopyWithSymbolicTraits(
            font: CTFontRef,
            size: f64,
            matrix: *const std::ffi::c_void,
            sym_trait_value: CTFontSymbolicTraits,
            sym_trait_mask: CTFontSymbolicTraits,
        ) -> CTFontRef;

        fn CTFontManagerCreateFontDescriptorsFromURL(file_url: CFURLRef) -> CFArrayRef;

        fn CTFontCreateWithFontDescriptor(
            descriptor: CTFontDescriptorRef,
            size: f64,
            matrix: *const std::ffi::c_void,
        ) -> CTFontRef;
    }

    pub(super) fn ct_font_for_string(base: &CTFont, text: &str) -> CTFont {
        let cf = CFString::new(text);
        let range = CFRange::init(0, cf.char_len());
        unsafe {
            let ptr =
                CTFontCreateForString(base.as_concrete_TypeRef(), cf.as_concrete_TypeRef(), range);
            CTFont::wrap_under_create_rule(ptr)
        }
    }

    pub(super) fn derive_font_with_trait(
        base: &CTFont,
        trait_bits: CTFontSymbolicTraits,
    ) -> Option<CTFont> {
        unsafe {
            let ptr = CTFontCreateCopyWithSymbolicTraits(
                base.as_concrete_TypeRef(),
                0.0,
                ptr::null(),
                trait_bits,
                trait_bits,
            );
            if ptr.is_null() {
                None
            } else {
                Some(CTFont::wrap_under_create_rule(ptr))
            }
        }
    }

    pub(super) enum NerdFontSource {
        Descriptor(CTFontDescriptor),
        SystemName(&'static str),
    }

    impl NerdFontSource {
        pub(super) fn at_size(&self, size: f64) -> Option<CTFont> {
            match self {
                Self::Descriptor(desc) => unsafe {
                    let ptr = CTFontCreateWithFontDescriptor(
                        desc.as_concrete_TypeRef(),
                        size,
                        ptr::null(),
                    );
                    if ptr.is_null() {
                        None
                    } else {
                        Some(CTFont::wrap_under_create_rule(ptr))
                    }
                },
                Self::SystemName(name) => new_from_name(name, size).ok(),
            }
        }
    }

    pub(super) fn find_bundled_nerd_font_source() -> Option<NerdFontSource> {
        let mut candidates: Vec<PathBuf> = Vec::new();
        if let Ok(exe) = std::env::current_exe() {
            if let Some(contents) = exe.parent().and_then(|p| p.parent()) {
                candidates.push(
                    contents
                        .join("Resources")
                        .join("Fonts")
                        .join("SymbolsNerdFontMono-Regular.ttf"),
                );
            }
        }
        if let Ok(cwd) = std::env::current_dir() {
            candidates.push(
                cwd.join("assets")
                    .join("fonts")
                    .join("SymbolsNerdFontMono-Regular.ttf"),
            );
        }

        for path in candidates {
            if path.is_file() {
                if let Some(cf_url) = CFURL::from_path(&path, false) {
                    unsafe {
                        let arr_ptr =
                            CTFontManagerCreateFontDescriptorsFromURL(cf_url.as_concrete_TypeRef());
                        if !arr_ptr.is_null() {
                            let arr: CFArray<CTFontDescriptor> =
                                CFArray::wrap_under_create_rule(arr_ptr);
                            if let Some(desc_ref) = arr.get(0) {
                                tracing::info!(
                                    "memory-mapped bundled Nerd Font symbols from {:?}",
                                    path
                                );
                                return Some(NerdFontSource::Descriptor(desc_ref.clone()));
                            }
                        }
                    }
                }
            }
        }

        // Fallback: try system-installed Symbols Nerd Font if present
        for &name in &[
            "SymbolsNerdFontMono-Regular",
            "Symbols Nerd Font Mono",
            "CaskaydiaCoveNFM-Regular",
            "MesloLGS NF",
        ] {
            if new_from_name(name, 12.0).is_ok() {
                return Some(NerdFontSource::SystemName(name));
            }
        }
        None
    }
}

/// Checks whether a Unicode scalar belongs to Nerd Fonts / Powerline / Private Use icon ranges.
pub(crate) fn is_nerd_symbol(ch: char) -> bool {
    let cp = ch as u32;
    matches!(
        cp,
        0x23FB..=0x23FE
            | 0x2665
            | 0x26A1
            | 0x2B58
            | 0xE000..=0xF8FF
            | 0xF0000..=0xFFFFD
            | 0x100000..=0x10FFFD
    )
}

#[repr(usize)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FontFace {
    TermRegular = 0,
    TermBold = 1,
    TermItalic = 2,
    UiRegular = 3,
    UiMedium = 4,
    UiSmall = 5,
    UiTiny = 6,
    TermBoldItalic = 7,
}

/// Terminal face for a cell's bold/italic flags.
pub(crate) fn term_face(bold: bool, italic: bool) -> FontFace {
    match (bold, italic) {
        (true, true) => FontFace::TermBoldItalic,
        (true, false) => FontFace::TermBold,
        (false, true) => FontFace::TermItalic,
        (false, false) => FontFace::TermRegular,
    }
}

/// `kCTFontColorGlyphsTrait`: the font carries colour glyphs (sbix/COLR, e.g. Apple Color Emoji).
#[cfg_attr(
    not(all(target_os = "macos", not(feature = "swash-glyphs"))),
    allow(dead_code)
)]
pub(crate) const CT_COLOR_GLYPHS_TRAIT: u32 = 1 << 13;

#[cfg_attr(
    not(all(target_os = "macos", not(feature = "swash-glyphs"))),
    allow(dead_code)
)]
pub(crate) fn traits_have_color(traits: u32) -> bool {
    traits & CT_COLOR_GLYPHS_TRAIT != 0
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct GlyphKey {
    pub face: FontFace,
    pub ch: char,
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
    /// True when the bitmap lives in the RGBA colour atlas (UVs index `COLOR_ATLAS_SIZE`)
    /// and must be drawn untinted.
    pub is_color: bool,
}

impl CachedGlyph {
    /// Invisible glyph that only advances the pen.
    pub(crate) fn blank(advance: f32) -> Self {
        Self {
            uv_x: 0.0,
            uv_y: 0.0,
            uv_w: 0.0,
            uv_h: 0.0,
            width: 0.0,
            height: 0.0,
            bearing_x: 0.0,
            bearing_y: 0.0,
            advance,
            is_color: false,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct CellMetrics {
    pub cell_w: f32,
    pub cell_h: f32,
    pub ascent: f32,
}

pub struct PendingGlyphUpload {
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub h: usize,
    pub pixels: Vec<u8>,
}

pub const ATLAS_SIZE: usize = 2048;
/// RGBA colour-glyph atlas edge (1024^2 * 4 = 4 MB, holds ~400 Retina emoji without eviction).
pub const COLOR_ATLAS_SIZE: usize = 1024;
pub(crate) const FONT_FACE_COUNT: usize = 8;

static NEXT_ATLAS_GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

pub(crate) fn next_atlas_generation() -> u64 {
    NEXT_ATLAS_GENERATION.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// Shelf allocator for one atlas texture.
///
/// When the texture is full the packer does NOT recycle space mid-frame (glyph instances already
/// pushed this frame would then sample a region about to be overwritten). It flips to a sticky
/// `overflowed` state, refusing every further allocation until `reset()` runs between frames.
#[derive(Debug)]
pub(crate) struct ShelfPacker {
    size: usize,
    cursor_x: usize,
    cursor_y: usize,
    row_height: usize,
    overflowed: bool,
}

impl ShelfPacker {
    pub(crate) fn new(size: usize) -> Self {
        Self {
            size,
            cursor_x: 1,
            cursor_y: 1,
            row_height: 0,
            overflowed: false,
        }
    }

    pub(crate) fn alloc(&mut self, w: usize, h: usize) -> Option<(usize, usize)> {
        if self.overflowed {
            return None;
        }
        if self.cursor_x + w + 1 >= self.size {
            self.cursor_x = 1;
            self.cursor_y += self.row_height + 1;
            self.row_height = 0;
        }
        if self.cursor_y + h + 1 >= self.size {
            self.overflowed = true;
            return None;
        }
        let at = (self.cursor_x, self.cursor_y);
        self.cursor_x += w + 1;
        self.row_height = self.row_height.max(h);
        Some(at)
    }

    pub(crate) fn overflowed(&self) -> bool {
        self.overflowed
    }

    pub(crate) fn reset(&mut self) {
        *self = Self::new(self.size);
    }
}

#[cfg(any(not(target_os = "macos"), feature = "swash-glyphs"))]
#[path = "glyphs_swash.rs"]
mod swash_backend;

#[cfg(all(target_os = "macos", not(feature = "swash-glyphs")))]
pub use coretext_atlas_impl::GlyphAtlas;
#[cfg(any(not(target_os = "macos"), feature = "swash-glyphs"))]
pub use swash_backend::GlyphAtlas;

#[cfg(all(target_os = "macos", not(feature = "swash-glyphs")))]
mod coretext_atlas_impl {
    use super::coretext_helpers::*;
    use super::*;
    use core_graphics::color_space::CGColorSpace;
    use core_graphics::context::CGContext;
    use core_graphics::geometry::{CGPoint, CGRect, CGSize};
    use core_text::font::{CTFont, new_from_name};
    use core_text::font_descriptor::{
        kCTFontBoldTrait, kCTFontItalicTrait, kCTFontOrientationDefault,
    };
    use std::collections::HashMap;

    pub struct GlyphAtlas {
        fonts: [CTFont; FONT_FACE_COUNT],
        cap_heights: [f32; FONT_FACE_COUNT],
        nerd_fonts: [Option<CTFont>; FONT_FACE_COUNT],
        /// O(1) zero-hash fast-path cache for ASCII characters across all 7 font faces.
        ascii_cache: [[Option<CachedGlyph>; 128]; FONT_FACE_COUNT],
        cache: HashMap<GlyphKey, CachedGlyph>,
        /// Direct per-glyph upload queue (eliminates permanent 4 MB CPU shadow buffer!).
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
            let term_pt = (font_size.clamp(10.0, 22.0) * scale) as f64;
            let term_regular = load_font_chain(
                &[
                    font_family,
                    "Cascadia Code",
                    "CascadiaCode-Regular",
                    "Cascadia Mono",
                    "SFMono-Regular",
                    "Menlo",
                ],
                term_pt,
            );
            // Derive Bold & Italic from the EXACT same base family (critical for variable fonts
            // like CascadiaCode-VariableFont_wght.ttf so cell widths match regular 1:1!)
            let term_bold = derive_font_with_trait(&term_regular, kCTFontBoldTrait)
                .unwrap_or_else(|| term_regular.clone());
            let term_italic = derive_font_with_trait(&term_regular, kCTFontItalicTrait)
                .unwrap_or_else(|| term_regular.clone());
            let term_bold_italic =
                derive_font_with_trait(&term_regular, kCTFontBoldTrait | kCTFontItalicTrait)
                    .or_else(|| derive_font_with_trait(&term_bold, kCTFontItalicTrait))
                    .unwrap_or_else(|| term_bold.clone());

            let nf_src = find_bundled_nerd_font_source();
            let nf_term = nf_src.as_ref().and_then(|s| s.at_size(term_pt * 1.02));
            let nf_ui_reg = nf_src.as_ref().and_then(|s| s.at_size(13.5 * scale as f64));
            let nf_ui_small = nf_src.as_ref().and_then(|s| s.at_size(12.5 * scale as f64));
            let nf_ui_tiny = nf_src.as_ref().and_then(|s| s.at_size(12.0 * scale as f64));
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

            let ui_regular = load_font_chain(
                &["SF Pro Text", "Helvetica Neue", "Arial"],
                12.5 * scale as f64,
            );
            let ui_medium =
                derive_font_with_trait(&ui_regular, kCTFontBoldTrait).unwrap_or_else(|| {
                    load_font_chain(
                        &[
                            "SF Pro Text Medium",
                            "HelveticaNeue-Medium",
                            "Helvetica Neue",
                        ],
                        12.5 * scale as f64,
                    )
                });
            let ui_small = load_font_chain(
                &["SF Pro Text", "Helvetica Neue", "Arial"],
                11.2 * scale as f64,
            );
            let ui_tiny = load_font_chain(
                &["SF Pro Text", "Helvetica Neue", "Arial"],
                10.5 * scale as f64,
            );

            let ascent = (term_regular.ascent() as f32) / scale;
            let descent = (term_regular.descent() as f32) / scale;
            let leading = (term_regular.leading() as f32) / scale;
            // Snap cell dimensions to physical Retina pixels for razor-sharp alignment
            let cell_h = (((ascent + descent + leading + 2.0) * scale).round() / scale).max(16.0);
            let raw_adv = measure_char_advance(&term_regular, 'M', scale).max(7.0);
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
                let cap = (f.cap_height() as f32) / scale;
                cap_heights[i] = if cap > 2.0 {
                    cap
                } else {
                    (f.ascent() as f32 / scale) * 0.72
                };
            }

            Self {
                fonts,
                cap_heights,
                nerd_fonts,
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

        /// Monotonic generation that bumps on atlas creation and overflow eviction, so cached
        /// terminal glyph batches never reuse stale UVs.
        #[inline]
        pub fn generation(&self) -> u64 {
            self.generation
        }

        /// Whether the GPU atlases are out of date or a frame-end eviction is due, so the next
        /// frame must be rendered even if its draw list did not change.
        #[cfg_attr(feature = "wgpu-backend", allow(dead_code))]
        pub fn has_pending_work(&self) -> bool {
            self.needs_clear
                || self.needs_clear_color
                || !self.pending_uploads.is_empty()
                || !self.pending_color_uploads.is_empty()
                || self.atlas_overflowed()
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
        /// re-rasterizes cleanly; guards against infinite 60/120Hz redraw storms when a single
        /// frame contains more unique glyphs than an atlas can hold.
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
            // Request an immediate retry redraw only on the first overflow; if the very next
            // frame overflows again, stop looping to prevent a 120Hz full-atlas thrash storm.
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
                // Never cache a placeholder produced by an overflowing mono atlas.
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

        fn resolve_glyph_font(&self, face: FontFace, ch: char) -> Option<(CTFont, u16)> {
            let base_font = &self.fonts[face as usize];
            let nerd_font = self.nerd_fonts[face as usize].as_ref();
            let mut utf16 = [0u16; 2];
            let units = ch.encode_utf16(&mut utf16);
            let mut glyphs = [0u16; 2];

            // 1. For Nerd Font / Powerline PUA icons, prefer bundled SymbolsNerdFontMono sized to `face`!
            if is_nerd_symbol(ch) {
                if let Some(nf) = nerd_font {
                    let ok = unsafe {
                        nf.get_glyphs_for_characters(
                            units.as_ptr(),
                            glyphs.as_mut_ptr(),
                            units.len() as isize,
                        )
                    };
                    if ok && glyphs[0] != 0 {
                        return Some((nf.clone(), glyphs[0]));
                    }
                }
            }

            // 2. Try primary font
            let ok = unsafe {
                base_font.get_glyphs_for_characters(
                    units.as_ptr(),
                    glyphs.as_mut_ptr(),
                    units.len() as isize,
                )
            };
            if ok && glyphs[0] != 0 {
                return Some((base_font.clone(), glyphs[0]));
            }

            // 3. Try bundled Nerd Font even for non-PUA glyphs missing from base font
            if let Some(nf) = nerd_font {
                let ok = unsafe {
                    nf.get_glyphs_for_characters(
                        units.as_ptr(),
                        glyphs.as_mut_ptr(),
                        units.len() as isize,
                    )
                };
                if ok && glyphs[0] != 0 {
                    return Some((nf.clone(), glyphs[0]));
                }
            }

            // 4. CoreText automatic macOS system cascade fallback (CJK, symbols, arrows, etc.)
            let s = ch.to_string();
            let fallback = ct_font_for_string(base_font, &s);
            let ok = unsafe {
                fallback.get_glyphs_for_characters(
                    units.as_ptr(),
                    glyphs.as_mut_ptr(),
                    units.len() as isize,
                )
            };
            if ok && glyphs[0] != 0 {
                return Some((fallback, glyphs[0]));
            }

            None
        }

        fn rasterize_glyph(&mut self, face: FontFace, ch: char) -> CachedGlyph {
            let Some((font, glyph_id)) = self.resolve_glyph_font(face, ch) else {
                return CachedGlyph::blank(self.term_metrics.cell_w);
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
                return CachedGlyph::blank(advance_pt.max(3.5));
            }

            let is_color = traits_have_color(font.symbolic_traits());
            let full = if is_color {
                self.color_packer.overflowed()
            } else {
                self.packer.overflowed()
            };
            if full {
                // Atlas full this frame: stop inserting; the reset happens in `finish_frame`.
                return CachedGlyph::blank(advance_pt);
            }

            let bbox: CGRect =
                font.get_bounding_rects_for_glyphs(kCTFontOrientationDefault, &[glyph_id]);

            let pad = 2.0f64;
            let min_x = (bbox.origin.x - pad).floor();
            let min_y = (bbox.origin.y - pad).floor();
            let max_x = (bbox.origin.x + bbox.size.width + pad).ceil();
            let max_y = (bbox.origin.y + bbox.size.height + pad).ceil();

            let bmp_w = ((max_x - min_x) as usize).clamp(1, 256);
            let bmp_h = ((max_y - min_y) as usize).clamp(1, 256);

            let bytes_pp = if is_color { 4 } else { 1 };
            let mut ctx = if is_color {
                CGContext::create_bitmap_context(
                    None,
                    bmp_w,
                    bmp_h,
                    8,
                    bmp_w * 4,
                    &CGColorSpace::create_device_rgb(),
                    core_graphics::base::kCGImageAlphaPremultipliedLast,
                )
            } else {
                CGContext::create_bitmap_context(
                    None,
                    bmp_w,
                    bmp_h,
                    8,
                    bmp_w,
                    &CGColorSpace::create_device_gray(),
                    core_graphics::base::kCGImageAlphaNone,
                )
            };
            ctx.set_allows_antialiasing(true);
            ctx.set_should_antialias(true);
            ctx.set_allows_font_smoothing(!is_color);
            ctx.set_should_smooth_fonts(!is_color);
            if !is_color {
                ctx.set_gray_fill_color(0.0, 1.0);
                ctx.fill_rect(CGRect::new(
                    &CGPoint::new(0.0, 0.0),
                    &CGSize::new(bmp_w as f64, bmp_h as f64),
                ));
                ctx.set_gray_fill_color(1.0, 1.0);
            }

            let draw_pt = CGPoint::new(-min_x, -min_y);
            font.draw_glyphs(&[glyph_id], &[draw_pt], ctx.clone());

            let data = ctx.data();

            // Pack into the shelf atlas; a full atlas is NOT recycled mid-frame (see `ShelfPacker`).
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
                pixels: data[..bmp_w * bmp_h * bytes_pp].to_vec(),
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
                bearing_x: min_x as f32 / self.scale,
                bearing_y: max_y as f32 / self.scale,
                advance: advance_pt,
                is_color,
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
            font.get_glyphs_for_characters(
                units.as_ptr(),
                glyphs.as_mut_ptr(),
                units.len() as isize,
            )
        };
        if !ok || glyphs[0] == 0 {
            return 8.0;
        }
        let mut advance = CGSize::new(0.0, 0.0);
        unsafe {
            font.get_advances_for_glyphs(kCTFontOrientationDefault, &glyphs[0], &mut advance, 1);
        }
        (advance.width as f32) / scale
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shelf_packer_places_glyphs_left_to_right_then_wraps() {
        let mut p = ShelfPacker::new(64);
        assert_eq!(p.alloc(10, 8), Some((1, 1)));
        assert_eq!(p.alloc(10, 12), Some((12, 1)));
        // 23 + 40 + 1 >= 64: wraps below the tallest glyph of the row.
        assert_eq!(p.alloc(40, 5), Some((1, 14)));
        assert!(!p.overflowed());
    }

    #[test]
    fn shelf_packer_overflow_never_reuses_space_until_reset() {
        let mut p = ShelfPacker::new(32);
        let mut placed: Vec<(usize, usize, usize, usize)> = Vec::new();
        while let Some((x, y)) = p.alloc(12, 12) {
            placed.push((x, y, 12, 12));
            assert!(placed.len() < 100, "packer must overflow");
        }
        assert!(p.overflowed());
        // Sticky: even a tiny glyph is refused for the rest of the frame.
        assert_eq!(p.alloc(1, 1), None);
        // No two glyphs handed out before the overflow overlap.
        for (i, a) in placed.iter().enumerate() {
            for b in &placed[i + 1..] {
                let disjoint =
                    a.0 + a.2 <= b.0 || b.0 + b.2 <= a.0 || a.1 + a.3 <= b.1 || b.1 + b.3 <= a.1;
                assert!(disjoint, "{a:?} overlaps {b:?}");
            }
        }
        p.reset();
        assert!(!p.overflowed());
        assert_eq!(p.alloc(12, 12), Some((1, 1)));
    }

    #[test]
    fn term_face_selects_bold_italic_when_both_flags_are_set() {
        assert_eq!(term_face(false, false), FontFace::TermRegular);
        assert_eq!(term_face(true, false), FontFace::TermBold);
        assert_eq!(term_face(false, true), FontFace::TermItalic);
        assert_eq!(term_face(true, true), FontFace::TermBoldItalic);
        assert!((FontFace::TermBoldItalic as usize) < FONT_FACE_COUNT);
    }

    #[test]
    fn colour_glyph_trait_detection() {
        assert!(traits_have_color(CT_COLOR_GLYPHS_TRAIT));
        assert!(traits_have_color(CT_COLOR_GLYPHS_TRAIT | 1 << 1));
        // Bold / italic / monospace traits alone never mark a font as colour.
        assert!(!traits_have_color(1 << 1));
        assert!(!traits_have_color(1));
        assert!(!traits_have_color(1 << 10));
        assert!(!traits_have_color(0));
    }

    #[cfg(all(target_os = "macos", not(feature = "swash-glyphs")))]
    #[test]
    fn mono_glyphs_stay_in_the_r8_atlas_and_emoji_go_to_the_colour_atlas() {
        let mut atlas = GlyphAtlas::new(2.0, "Menlo", 14.0);
        let a = atlas.get_or_rasterize(FontFace::TermRegular, 'A');
        assert!(!a.is_color && a.width > 0.0);
        let mono: Vec<_> = atlas.drain_pending_uploads().collect();
        assert_eq!(mono.len(), 1);
        assert_eq!(
            mono[0].pixels.len(),
            mono[0].w * mono[0].h,
            "R8: 1 byte per pixel"
        );
        assert_eq!(atlas.drain_pending_color_uploads().count(), 0);

        let e = atlas.get_or_rasterize(FontFace::TermRegular, '\u{1F600}');
        assert!(
            e.is_color && e.width > 0.0,
            "emoji must use the colour atlas"
        );
        let col: Vec<_> = atlas.drain_pending_color_uploads().collect();
        assert_eq!(col.len(), 1);
        assert_eq!(
            col[0].pixels.len(),
            col[0].w * col[0].h * 4,
            "RGBA8: 4 bytes per pixel"
        );
        assert!(col[0].pixels.chunks_exact(4).any(|p| p[3] > 0));
        assert_eq!(atlas.drain_pending_uploads().count(), 0);
        assert!(
            !atlas.finish_frame(),
            "no overflow: no reset, no redraw request"
        );
    }

    #[test]
    fn bundled_nerd_font_rasterizes_real_cpu_ram_gpu_glyphs() {
        let mut atlas = GlyphAtlas::new(2.0, "Menlo", 14.0);
        for (name, ch) in [
            ("nf-oct-cpu", '\u{f4bc}'),
            ("nf-fa-memory", '\u{efc5}'),
            ("nf-md-expansion_card", '\u{f08ae}'),
            ("nf-fa-thermometer_half", '\u{f2c9}'),
            ("nf-fa-cog", '\u{f013}'),
            ("nf-fa-columns", '\u{f0db}'),
            ("nf-fa-bell", '\u{f0f3}'),
            ("nf-fa-keyboard", '\u{f11c}'),
            ("nf-fa-volume_up", '\u{f028}'),
            ("nf-fa-repeat", '\u{f01e}'),
            ("nf-fa-music", '\u{f001}'),
            ("nf-fa-play", '\u{f04b}'),
            ("nf-fa-undo", '\u{f0e2}'),
            ("nf-fa-sliders", '\u{f1de}'),
            ("nf-fa-mouse_pointer", '\u{f245}'),
            ("nf-fa-copy", '\u{f0c5}'),
            ("nf-fa-window_maximize", '\u{f2d0}'),
        ] {
            let g = atlas.get_or_rasterize(FontFace::UiTiny, ch);
            assert!(
                g.width > 4.0 && g.height > 4.0,
                "Nerd Font glyph {name} (U+{:X}) failed to rasterize ({}x{})",
                ch as u32,
                g.width,
                g.height
            );
        }
    }
}
