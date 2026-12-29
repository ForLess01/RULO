#[cfg(all(target_os = "macos", not(feature = "wgpu-backend")))]
use crate::glass::{self, GlassHost};
#[cfg(all(target_os = "macos", not(feature = "wgpu-backend")))]
use crate::glyphs::{ATLAS_SIZE, COLOR_ATLAS_SIZE};
use crate::glyphs::{FontFace, GlyphAtlas};
#[cfg(all(target_os = "macos", not(feature = "wgpu-backend")))]
use crate::icons::ICON_ATLAS_SIZE;
use crate::icons::{IconAtlas, IconId};
#[cfg(all(target_os = "macos", not(feature = "wgpu-backend")))]
use crate::platform::{attach_metal_layer, ns_view_from_window};
#[cfg(all(target_os = "macos", not(feature = "wgpu-backend")))]
use crate::shaders;
use bytemuck::{Pod, Zeroable};
#[cfg(all(target_os = "macos", not(feature = "wgpu-backend")))]
use objc2::rc::{Retained, autoreleasepool};
#[cfg(all(target_os = "macos", not(feature = "wgpu-backend")))]
use objc2::runtime::ProtocolObject;
#[cfg(all(target_os = "macos", not(feature = "wgpu-backend")))]
use objc2_foundation::{NSSize, NSString};
#[cfg(all(target_os = "macos", not(feature = "wgpu-backend")))]
use objc2_metal::{
    MTLBlendFactor, MTLBlendOperation, MTLBuffer, MTLClearColor, MTLCommandBuffer,
    MTLCommandBufferStatus, MTLCommandEncoder, MTLCommandQueue, MTLCreateSystemDefaultDevice,
    MTLDevice, MTLDrawable, MTLLibrary, MTLLoadAction, MTLOrigin, MTLPixelFormat, MTLPrimitiveType,
    MTLRegion, MTLRenderCommandEncoder, MTLRenderPassDescriptor, MTLRenderPipelineDescriptor,
    MTLRenderPipelineState, MTLResourceOptions, MTLSize, MTLStoreAction, MTLTexture,
    MTLTextureDescriptor, MTLTextureUsage, MTLViewport,
};
#[cfg(all(target_os = "macos", not(feature = "wgpu-backend")))]
use objc2_quartz_core::{CAMetalDrawable, CAMetalLayer, CATransaction};
use rulo_agents::AgentKind;
use rulo_core::{Rect, Rgba, WorkingAnimation, WorkingAnimationPosition};
#[cfg(all(target_os = "macos", not(feature = "wgpu-backend")))]
use std::ptr::NonNull;
#[cfg(all(target_os = "macos", not(feature = "wgpu-backend")))]
use std::sync::Arc;
#[cfg(all(target_os = "macos", not(feature = "wgpu-backend")))]
use winit::window::Window;

#[cfg(any(not(target_os = "macos"), feature = "wgpu-backend"))]
#[path = "renderer_wgpu.rs"]
mod wgpu_backend;

#[cfg(all(target_os = "macos", not(feature = "wgpu-backend")))]
pub type Renderer = MetalRenderer;
#[cfg(any(not(target_os = "macos"), feature = "wgpu-backend"))]
pub type Renderer = wgpu_backend::WgpuRenderer;

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct ViewportUniform {
    pub size: [f32; 2],
    pub _pad: [f32; 2],
}

/// Sentinel clip value meaning "no clip". A negative width can never be a real
/// clip (real clips have `w >= 0`), so a legitimately zero-width clip still clips.
pub const NO_CLIP: [f32; 4] = [0.0, 0.0, -1.0, 0.0];

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct QuadInstance {
    pub rect: [f32; 4],
    pub color: [f32; 4],
    pub border_color: [f32; 4],
    pub clip_rect: [f32; 4],
    pub params: [f32; 2],
    pub ring_params: [f32; 2],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct GlyphInstance {
    pub rect: [f32; 4],
    pub uv: [f32; 4],
    pub color: [f32; 4],
    pub clip_rect: [f32; 4],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DrawBatchKind {
    Quads,
    Glyphs,
    /// Colour glyphs (emoji) from the RGBA colour atlas, drawn untinted.
    ColorGlyphs,
    Icons,
    /// Dynamic RGBA preview image/PDF thumbnail uploaded for the active hover popover.
    PreviewImage,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DrawOp {
    pub kind: DrawBatchKind,
    pub start: usize,
    pub len: usize,
}

/// One floating element. macOS 26 puts system glass under its contents; elsewhere the opaque
/// surface drawn between `surface` and `content` is its background.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlassPanel {
    pub rect: Rect,
    pub radius: f32,
    /// Theme colour that tints the glass.
    pub tint: Rgba,
    /// First op of the fallback surface, first op of the contents, and the op after the last one.
    surface: usize,
    content: usize,
    end: usize,
}

pub struct DrawList {
    pub quads: Vec<QuadInstance>,
    pub glyphs: Vec<GlyphInstance>,
    pub color_glyphs: Vec<GlyphInstance>,
    pub icons: Vec<GlyphInstance>,
    pub preview_images: Vec<GlyphInstance>,
    pub ops: Vec<DrawOp>,
    /// Floating elements, from the lowest to the topmost.
    pub panels: Vec<GlassPanel>,
    /// Ops before this index are closed: later instances never join them.
    sealed: usize,
    /// Darkens neutral icons, whose artwork is light grey, on light themes.
    pub light_surface: bool,
}

/// `text`, or its longest prefix that fits `max_width` together with an ellipsis.
pub fn truncated_text<'a>(
    atlas: &mut GlyphAtlas,
    face: FontFace,
    text: &'a str,
    max_width: f32,
) -> std::borrow::Cow<'a, str> {
    if atlas.measure_text(face, text) <= max_width + 0.05 {
        return text.into();
    }
    let budget = (max_width - atlas.measure_text(face, "…")).max(0.0);
    let mut acc = String::new();
    let mut w = 0.0;
    for ch in text.chars() {
        let cw = atlas.get_or_rasterize(face, ch).advance;
        if w + cw > budget {
            break;
        }
        acc.push(ch);
        w += cw;
    }
    acc.push('…');
    acc.into()
}

/// Per-instance visual tuning passed to `quad.wgsl` for working-agent animations via `border_color.rgb`.
#[derive(Debug, Clone, Copy)]
pub struct WorkingAnimationParams {
    pub intensity: f32,
    pub position: WorkingAnimationPosition,
    pub scale: f32,
}

impl Default for WorkingAnimationParams {
    fn default() -> Self {
        Self {
            intensity: 1.0,
            position: WorkingAnimationPosition::Bottom,
            scale: 1.0,
        }
    }
}

/// Quad mode of [`DrawList::loading_border`] in `quad.wgsl`.
pub const fn loading_border_mode(style: WorkingAnimation) -> f32 {
    match style {
        WorkingAnimation::Comet => 7.0,
        WorkingAnimation::Aurora => 8.0,
        WorkingAnimation::Pixels => 9.0,
        WorkingAnimation::Liquid => 10.0,
        WorkingAnimation::Pulse => 11.0,
        WorkingAnimation::Mercury => 12.0,
        WorkingAnimation::Silk => 13.0,
        WorkingAnimation::Neuro => 14.0,
        WorkingAnimation::Rays => 15.0,
        WorkingAnimation::Contour => 16.0,
        WorkingAnimation::Prism => 17.0,
        WorkingAnimation::Electric => 18.0,
        WorkingAnimation::Brackets => 19.0,
        WorkingAnimation::Horizon => 20.0,
        WorkingAnimation::Dither => 21.0,
        WorkingAnimation::Orb => 22.0,
        WorkingAnimation::Mesh => 23.0,
        WorkingAnimation::Threads => 24.0,
        WorkingAnimation::Scanner => 25.0,
        WorkingAnimation::Ripple => 26.0,
    }
}

impl DrawList {
    pub fn new() -> Self {
        Self {
            quads: Vec::with_capacity(512),
            glyphs: Vec::with_capacity(4096),
            color_glyphs: Vec::new(),
            icons: Vec::with_capacity(64),
            preview_images: Vec::new(),
            ops: Vec::with_capacity(24),
            panels: Vec::new(),
            sealed: 0,
            light_surface: false,
        }
    }

    /// Whether both lists draw exactly the same instances in the same order (bitwise).
    #[cfg(all(target_os = "macos", not(feature = "wgpu-backend")))]
    pub fn same_as(&self, other: &DrawList) -> bool {
        fn same<T: Pod>(a: &[T], b: &[T]) -> bool {
            a.len() == b.len()
                && bytemuck::cast_slice::<T, u8>(a) == bytemuck::cast_slice::<T, u8>(b)
        }
        self.ops == other.ops
            && self.panels == other.panels
            && same(&self.quads, &other.quads)
            && same(&self.icons, &other.icons)
            && same(&self.glyphs, &other.glyphs)
            && same(&self.color_glyphs, &other.color_glyphs)
            && same(&self.preview_images, &other.preview_images)
    }

    /// Resets all draw buffers while preserving their allocated capacity for zero-alloc frames.
    pub fn clear(&mut self) {
        self.quads.clear();
        self.glyphs.clear();
        self.color_glyphs.clear();
        self.icons.clear();
        self.preview_images.clear();
        self.ops.clear();
        self.panels.clear();
        self.sealed = 0;
    }

    /// Adds `len` instances that start at `start` to the last batch, or opens a new one.
    #[inline]
    fn record(&mut self, kind: DrawBatchKind, start: usize, len: usize) {
        if self.ops.len() > self.sealed
            && let Some(last) = self.ops.last_mut()
            && last.kind == kind
            && last.start + last.len == start
        {
            last.len += len;
            return;
        }
        self.ops.push(DrawOp { kind, start, len });
    }

    /// Starts a floating element. Until [`Self::begin_panel_content`], draw the opaque surface it
    /// falls back to where there is no system glass.
    pub fn begin_panel(&mut self, rect: Rect, radius: f32, tint: Rgba) {
        self.end_panel();
        self.panels.push(GlassPanel {
            rect,
            radius,
            tint,
            surface: self.ops.len(),
            content: usize::MAX,
            end: usize::MAX,
        });
    }

    /// Everything drawn from here to the next panel (or [`Self::end_panel`]) is the element's
    /// contents and shows only inside its rectangle.
    pub fn begin_panel_content(&mut self) {
        self.sealed = self.ops.len();
        if let Some(panel) = self.panels.last_mut() {
            panel.content = self.sealed;
        }
    }

    /// Goes back to drawing on the window itself.
    pub fn end_panel(&mut self) {
        self.sealed = self.ops.len();
        if let Some(panel) = self.panels.last_mut() {
            panel.end = panel.end.min(self.sealed);
        }
    }

    /// Ops drawn on the window itself: neither in a panel nor in its fallback surface.
    #[cfg_attr(
        any(not(target_os = "macos"), feature = "wgpu-backend"),
        allow(dead_code)
    )]
    pub fn base_ops(&self) -> impl Iterator<Item = &DrawOp> {
        self.ops.iter().enumerate().filter_map(|(i, op)| {
            let in_panel = self.panels.iter().any(|p| i >= p.surface && i < p.end);
            (!in_panel).then_some(op)
        })
    }

    /// Contents of panel `i`, without its fallback surface.
    #[cfg_attr(
        any(not(target_os = "macos"), feature = "wgpu-backend"),
        allow(dead_code)
    )]
    pub fn panel_ops(&self, i: usize) -> &[DrawOp] {
        let p = &self.panels[i];
        &self.ops[p.content.min(self.ops.len())..p.end.min(self.ops.len())]
    }

    /// The instances `op` draws.
    #[cfg_attr(
        any(not(target_os = "macos"), feature = "wgpu-backend"),
        allow(dead_code)
    )]
    pub fn op_bytes(&self, op: &DrawOp) -> &[u8] {
        let range = op.start..op.start + op.len;
        match op.kind {
            DrawBatchKind::Quads => bytemuck::cast_slice(&self.quads[range]),
            DrawBatchKind::Glyphs => bytemuck::cast_slice(&self.glyphs[range]),
            DrawBatchKind::ColorGlyphs => bytemuck::cast_slice(&self.color_glyphs[range]),
            DrawBatchKind::Icons => bytemuck::cast_slice(&self.icons[range]),
            DrawBatchKind::PreviewImage => bytemuck::cast_slice(&self.preview_images[range]),
        }
    }

    #[inline]
    pub fn push_quad(&mut self, inst: QuadInstance) {
        let idx = self.quads.len();
        self.quads.push(inst);
        self.record(DrawBatchKind::Quads, idx, 1);
    }

    /// Bulk-appends a cached slice of quad instances in one contiguous copy + single DrawOp.
    pub fn extend_quads(&mut self, slice: &[QuadInstance]) {
        if slice.is_empty() {
            return;
        }
        let idx = self.quads.len();
        self.quads.extend_from_slice(slice);
        self.record(DrawBatchKind::Quads, idx, slice.len());
    }

    /// Bulk-appends a cached slice of monochrome glyph instances in one contiguous copy.
    pub fn extend_glyphs(&mut self, slice: &[GlyphInstance]) {
        if slice.is_empty() {
            return;
        }
        let idx = self.glyphs.len();
        self.glyphs.extend_from_slice(slice);
        self.record(DrawBatchKind::Glyphs, idx, slice.len());
    }

    /// Bulk-appends a cached slice of colour-glyph instances in one contiguous copy.
    pub fn extend_color_glyphs(&mut self, slice: &[GlyphInstance]) {
        if slice.is_empty() {
            return;
        }
        let idx = self.color_glyphs.len();
        self.color_glyphs.extend_from_slice(slice);
        self.record(DrawBatchKind::ColorGlyphs, idx, slice.len());
    }

    #[inline]
    pub fn push_glyph(&mut self, inst: GlyphInstance) {
        let idx = self.glyphs.len();
        self.glyphs.push(inst);
        self.record(DrawBatchKind::Glyphs, idx, 1);
    }

    #[inline]
    pub fn push_color_glyph(&mut self, inst: GlyphInstance) {
        let idx = self.color_glyphs.len();
        self.color_glyphs.push(inst);
        self.record(DrawBatchKind::ColorGlyphs, idx, 1);
    }

    /// Routes a text glyph to the tinted mono batch or the untinted colour batch.
    #[inline]
    fn push_text_glyph(&mut self, is_color: bool, inst: GlyphInstance) {
        if is_color {
            self.push_color_glyph(inst);
        } else {
            self.push_glyph(inst);
        }
    }

    #[inline]
    pub fn push_icon(&mut self, inst: GlyphInstance) {
        let idx = self.icons.len();
        self.icons.push(inst);
        self.record(DrawBatchKind::Icons, idx, 1);
    }

    #[inline]
    pub fn push_preview_image(&mut self, inst: GlyphInstance) {
        let idx = self.preview_images.len();
        self.preview_images.push(inst);
        self.record(DrawBatchKind::PreviewImage, idx, 1);
    }

    /// Renders the currently uploaded dynamic preview image texture into `r`.
    pub fn preview_image(&mut self, r: Rect, alpha: f32, clip: Option<Rect>) {
        let clip_arr = clip.map(|c| [c.x, c.y, c.w, c.h]).unwrap_or(NO_CLIP);
        self.push_preview_image(GlyphInstance {
            rect: [r.x, r.y, r.w, r.h],
            uv: [0.0, 0.0, 1.0, 1.0],
            color: [1.0, 1.0, 1.0, alpha],
            clip_rect: clip_arr,
        });
    }

    pub fn rect(&mut self, r: Rect, color: Rgba, clip: Option<Rect>) {
        self.rounded_rect(r, 0.0, color, Rgba::new(0.0, 0.0, 0.0, 0.0), 0.0, clip);
    }

    pub fn rounded_rect(
        &mut self,
        r: Rect,
        radius: f32,
        fill: Rgba,
        border_color: Rgba,
        border_width: f32,
        clip: Option<Rect>,
    ) {
        let clip_arr = clip.map(|c| [c.x, c.y, c.w, c.h]).unwrap_or(NO_CLIP);
        self.push_quad(QuadInstance {
            rect: [r.x, r.y, r.w, r.h],
            color: fill.to_array(),
            border_color: border_color.to_array(),
            clip_rect: clip_arr,
            params: [radius, border_width],
            ring_params: [0.0, 0.0],
        });
    }

    /// Renders a top-rounded folder tab (optional open bottom seam so active tab merges into terminal card).
    #[allow(dead_code)] // superseded by floating Apple glass pill tabs; kept in shaders
    pub fn folder_tab(
        &mut self,
        r: Rect,
        radius: f32,
        fill: Rgba,
        border_color: Rgba,
        border_width: f32,
        open_bottom: bool,
        clip: Option<Rect>,
    ) {
        let clip_arr = clip.map(|c| [c.x, c.y, c.w, c.h]).unwrap_or(NO_CLIP);
        self.push_quad(QuadInstance {
            rect: [r.x, r.y, r.w, r.h],
            color: fill.to_array(),
            border_color: border_color.to_array(),
            clip_rect: clip_arr,
            params: [radius, border_width],
            ring_params: [5.0, if open_bottom { 1.0 } else { 0.0 }],
        });
    }

    /// Moving light along or inside `r` with default visual tuning.
    #[allow(clippy::too_many_arguments)]
    pub fn loading_border(
        &mut self,
        style: WorkingAnimation,
        r: Rect,
        radius: f32,
        stroke: f32,
        color: Rgba,
        phase: f32,
        clip: Option<Rect>,
    ) {
        self.loading_border_tuned(
            style,
            r,
            radius,
            stroke,
            color,
            phase,
            WorkingAnimationParams::default(),
            clip,
        );
    }

    /// Moving light along or inside `r`. `phase` is the place in its loop (0..1).
    /// `params` packs `(intensity, position, scale)` into `border_color.rgb` (preserving `.a` for Comet).
    #[allow(clippy::too_many_arguments)]
    pub fn loading_border_tuned(
        &mut self,
        style: WorkingAnimation,
        r: Rect,
        radius: f32,
        stroke: f32,
        color: Rgba,
        phase: f32,
        params: WorkingAnimationParams,
        clip: Option<Rect>,
    ) {
        let clip_arr = clip.map(|c| [c.x, c.y, c.w, c.h]).unwrap_or(NO_CLIP);
        self.push_quad(QuadInstance {
            rect: [r.x, r.y, r.w, r.h],
            color: color.to_array(),
            border_color: [
                params.intensity.clamp(0.3, 1.6),
                params.position.shader_index(),
                params.scale.clamp(0.5, 1.6),
                color.a * 0.20,
            ],
            clip_rect: clip_arr,
            params: [radius, stroke],
            ring_params: [loading_border_mode(style), phase.rem_euclid(1.0)],
        });
    }

    #[allow(dead_code)] // superseded by `arc` for quota rings; mode 1 is kept in the shaders
    /// Renders a crisp outer-stroke circular progress ring (clockwise from 12 o'clock).
    pub fn progress_ring(
        &mut self,
        cx: f32,
        cy: f32,
        radius: f32,
        stroke_width: f32,
        progress: f32,
        track_color: Rgba,
        arc_color: Rgba,
        clip: Option<Rect>,
    ) {
        let clip_arr = clip.map(|c| [c.x, c.y, c.w, c.h]).unwrap_or(NO_CLIP);
        self.push_quad(QuadInstance {
            rect: [cx - radius, cy - radius, radius * 2.0, radius * 2.0],
            color: track_color.to_array(),
            border_color: arc_color.to_array(),
            clip_rect: clip_arr,
            params: [0.0, stroke_width],
            ring_params: [1.0, progress.clamp(0.0, 1.0)],
        });
    }

    /// Draws a round-capped circular arc (Orbital quota arcs). `start` and `sweep` are in radians,
    /// measured clockwise from 12 o'clock; `radius` is the centre-line radius of the stroke.
    pub fn arc(
        &mut self,
        cx: f32,
        cy: f32,
        radius: f32,
        stroke_width: f32,
        start: f32,
        sweep: f32,
        color: Rgba,
        clip: Option<Rect>,
    ) {
        if sweep <= 0.0 {
            return;
        }
        let half = radius + stroke_width * 0.5 + 1.0;
        self.push_quad(QuadInstance {
            rect: [cx - half, cy - half, half * 2.0, half * 2.0],
            color: color.to_array(),
            border_color: [0.0; 4],
            clip_rect: clip.map(|c| [c.x, c.y, c.w, c.h]).unwrap_or(NO_CLIP),
            params: [start, stroke_width],
            ring_params: [6.0, sweep],
        });
    }

    pub fn circle(&mut self, cx: f32, cy: f32, radius: f32, color: Rgba, clip: Option<Rect>) {
        self.rounded_rect(
            Rect::new(cx - radius, cy - radius, radius * 2.0, radius * 2.0),
            radius,
            color,
            Rgba::new(0.0, 0.0, 0.0, 0.0),
            0.0,
            clip,
        );
    }

    /// Renders a crisp full-color SVG icon centered at `(cx, cy)`.
    pub fn icon_centered(
        &mut self,
        icons: &IconAtlas,
        cx: f32,
        cy: f32,
        size: f32,
        id: IconId,
        alpha: f32,
        clip: Option<Rect>,
    ) {
        let ink = if self.light_surface && id.is_neutral() {
            0.38
        } else {
            1.0
        };
        let tint = Rgba::new(ink, ink, ink, alpha);
        self.icon_tinted(icons, cx, cy, size, id, tint, clip);
    }

    /// Like `icon_centered`, with the artwork multiplied by `tint`: icons drawn in white take
    /// the theme colour exactly.
    #[allow(clippy::too_many_arguments)]
    pub fn icon_tinted(
        &mut self,
        icons: &IconAtlas,
        cx: f32,
        cy: f32,
        size: f32,
        id: IconId,
        tint: Rgba,
        clip: Option<Rect>,
    ) {
        let uv = icons.uv(id);
        let clip_arr = clip.map(|c| [c.x, c.y, c.w, c.h]).unwrap_or(NO_CLIP);
        let x = (cx - size * 0.5).round();
        let y = (cy - size * 0.5).round();
        self.push_icon(GlyphInstance {
            rect: [x, y, size, size],
            uv: [uv.u, uv.v, uv.w, uv.h],
            color: [tint.r, tint.g, tint.b, tint.a],
            clip_rect: clip_arr,
        });
    }

    pub fn agent_icon(
        &mut self,
        icons: &IconAtlas,
        cx: f32,
        cy: f32,
        size: f32,
        agent: AgentKind,
        alpha: f32,
        clip: Option<Rect>,
    ) {
        self.icon_centered(icons, cx, cy, size, IconId::from_agent(agent), alpha, clip);
    }

    fn text_at_baseline(
        &mut self,
        atlas: &mut GlyphAtlas,
        x: f32,
        baseline: f32,
        text: &str,
        face: FontFace,
        color: Rgba,
        clip: Option<Rect>,
    ) {
        let scale = atlas.scale;
        let clip_arr = clip.map(|c| [c.x, c.y, c.w, c.h]).unwrap_or(NO_CLIP);
        let mut pen_x = x;

        for ch in text.chars() {
            let g = atlas.get_or_rasterize(face, ch);
            if g.width > 0.0 && g.height > 0.0 {
                let gx = ((pen_x + g.bearing_x) * scale).round() / scale;
                let gy = ((baseline - g.bearing_y) * scale).round() / scale;
                self.push_text_glyph(
                    g.is_color,
                    GlyphInstance {
                        rect: [gx, gy, g.width, g.height],
                        uv: [g.uv_x, g.uv_y, g.uv_w, g.uv_h],
                        color: color.to_array(),
                        clip_rect: clip_arr,
                    },
                );
            }
            pen_x += g.advance;
        }
    }

    /// Draws text optically vertically centered around `center_y` using exact CoreText cap-height.
    pub fn text_vcentered(
        &mut self,
        atlas: &mut GlyphAtlas,
        x: f32,
        center_y: f32,
        text: &str,
        face: FontFace,
        color: Rgba,
        clip: Option<Rect>,
    ) {
        let cap = atlas.cap_height(face);
        let baseline = center_y + cap * 0.5;
        self.text_at_baseline(atlas, x, baseline, text, face, color, clip);
    }

    /// Draws text optically vertically centered around `center_y`, stopping at `max_x`, and
    /// returns `(next_x, truncated)` so syntax-colored token runs flow in a single pass.
    #[allow(clippy::too_many_arguments)]
    pub fn text_vcentered_advance(
        &mut self,
        atlas: &mut GlyphAtlas,
        x: f32,
        center_y: f32,
        max_x: f32,
        text: &str,
        face: FontFace,
        color: Rgba,
        clip: Option<Rect>,
    ) -> (f32, bool) {
        let cap = atlas.cap_height(face);
        let baseline = center_y + cap * 0.5;
        let scale = atlas.scale;
        let clip_arr = clip.map(|c| [c.x, c.y, c.w, c.h]).unwrap_or(NO_CLIP);
        let mut pen_x = x;

        for ch in text.chars() {
            let g = atlas.get_or_rasterize(face, ch);
            if pen_x + g.advance > max_x {
                return (pen_x, true);
            }
            if g.width > 0.0 && g.height > 0.0 {
                let gx = ((pen_x + g.bearing_x) * scale).round() / scale;
                let gy = ((baseline - g.bearing_y) * scale).round() / scale;
                self.push_text_glyph(
                    g.is_color,
                    GlyphInstance {
                        rect: [gx, gy, g.width, g.height],
                        uv: [g.uv_x, g.uv_y, g.uv_w, g.uv_h],
                        color: color.to_array(),
                        clip_rect: clip_arr,
                    },
                );
            }
            pen_x += g.advance;
        }
        (pen_x, false)
    }

    /// Draws text optically centered both horizontally and vertically inside `rect`.
    pub fn text_centered_in(
        &mut self,
        atlas: &mut GlyphAtlas,
        rect: Rect,
        text: &str,
        face: FontFace,
        color: Rgba,
        clip: Option<Rect>,
    ) {
        let w = atlas.measure_text(face, text);
        let x = rect.x + (rect.w - w) * 0.5;
        let cy = rect.y + rect.h * 0.5;
        self.text_vcentered(atlas, x, cy, text, face, color, clip);
    }

    /// Draws a single symbol glyph (`+`, `×`, `−`, `/`) dead-center by its actual ink bounding box.
    pub fn glyph_centered_in(
        &mut self,
        atlas: &mut GlyphAtlas,
        rect: Rect,
        ch: char,
        face: FontFace,
        color: Rgba,
        clip: Option<Rect>,
    ) {
        let g = atlas.get_or_rasterize(face, ch);
        if g.width <= 0.0 || g.height <= 0.0 {
            return;
        }
        let scale = atlas.scale;
        let clip_arr = clip.map(|c| [c.x, c.y, c.w, c.h]).unwrap_or(NO_CLIP);
        let gx = ((rect.x + (rect.w - g.width) * 0.5) * scale).round() / scale;
        let gy = ((rect.y + (rect.h - g.height) * 0.5) * scale).round() / scale;
        self.push_text_glyph(
            g.is_color,
            GlyphInstance {
                rect: [gx, gy, g.width, g.height],
                uv: [g.uv_x, g.uv_y, g.uv_w, g.uv_h],
                color: color.to_array(),
                clip_rect: clip_arr,
            },
        );
    }

    /// Draws optically vertically-centered text with ellipsis truncation to fit `max_width`,
    /// avoiding double `measure_text` passes and heap `String` allocation when truncating.
    pub fn text_vcentered_truncated(
        &mut self,
        atlas: &mut GlyphAtlas,
        x: f32,
        center_y: f32,
        max_width: f32,
        text: &str,
        face: FontFace,
        color: Rgba,
        clip: Option<Rect>,
    ) {
        if max_width <= 6.0 || text.is_empty() {
            return;
        }
        let scale = atlas.scale;
        let baseline = (center_y + atlas.cap_height(face) * 0.5).round();
        let mut cursor = x;
        let limit = x + max_width + 0.05;
        let mut overflowed = false;
        let mut fit_prefix_bytes = 0usize;

        for (idx, ch) in text.char_indices() {
            let g = atlas.get_or_rasterize(face, ch);
            if cursor + g.advance > limit {
                overflowed = true;
                break;
            }
            cursor += g.advance;
            fit_prefix_bytes = idx + ch.len_utf8();
        }

        if !overflowed {
            self.text_vcentered(atlas, x, center_y, text, face, color, clip);
            return;
        }

        // Only when truncated: compute prefix that fits before '…' and emit directly without
        // allocating a heap String.
        let ellipsis_g = atlas.get_or_rasterize(face, '…');
        let avail = (max_width - ellipsis_g.advance).max(0.0);
        let clip_rect = clip
            .map(|c| [c.x, c.y, c.w, c.h])
            .unwrap_or([0.0, 0.0, 1e6, 1e6]);
        let col_arr = color.to_array();
        let mut pen = x;
        for ch in text[..fit_prefix_bytes].chars() {
            let g = atlas.get_or_rasterize(face, ch);
            if pen - x + g.advance > avail {
                break;
            }
            if g.width > 0.0 && g.height > 0.0 {
                let gx = ((pen + g.bearing_x) * scale).round() / scale;
                let gy = ((baseline - g.bearing_y) * scale).round() / scale;
                self.push_text_glyph(
                    g.is_color,
                    GlyphInstance {
                        rect: [gx, gy, g.width, g.height],
                        uv: [g.uv_x, g.uv_y, g.uv_w, g.uv_h],
                        color: col_arr,
                        clip_rect,
                    },
                );
            }
            pen += g.advance;
        }
        if ellipsis_g.width > 0.0 && ellipsis_g.height > 0.0 {
            let gx = ((pen + ellipsis_g.bearing_x) * scale).round() / scale;
            let gy = ((baseline - ellipsis_g.bearing_y) * scale).round() / scale;
            self.push_text_glyph(
                ellipsis_g.is_color,
                GlyphInstance {
                    rect: [gx, gy, ellipsis_g.width, ellipsis_g.height],
                    uv: [
                        ellipsis_g.uv_x,
                        ellipsis_g.uv_y,
                        ellipsis_g.uv_w,
                        ellipsis_g.uv_h,
                    ],
                    color: col_arr,
                    clip_rect,
                },
            );
        }
    }

    /// Builds a single snapped terminal cell glyph instance without pushing it to `self`, so
    /// `PaneCellCache` misses can batch mono and colour glyphs into 2 draw calls instead of
    /// interleaving pipeline switches per emoji.
    pub fn cell_glyph_instance(
        atlas: &mut GlyphAtlas,
        cell_x: f32,
        cell_y: f32,
        ch: char,
        face: FontFace,
        color: Rgba,
        clip: Rect,
    ) -> Option<(bool, GlyphInstance)> {
        if ch == ' ' || ch == '\0' {
            return None;
        }
        let g = atlas.get_or_rasterize(face, ch);
        if g.width <= 0.0 || g.height <= 0.0 {
            return None;
        }
        let scale = atlas.scale;
        let baseline = cell_y + atlas.term_metrics.ascent + 1.0;
        let gx = ((cell_x + g.bearing_x) * scale).round() / scale;
        let gy = ((baseline - g.bearing_y) * scale).round() / scale;
        Some((
            g.is_color,
            GlyphInstance {
                rect: [gx, gy, g.width, g.height],
                uv: [g.uv_x, g.uv_y, g.uv_w, g.uv_h],
                color: color.to_array(),
                clip_rect: [clip.x, clip.y, clip.w, clip.h],
            },
        ))
    }

    /// Fast terminal cell glyph drawing snapped to exact Retina sub-points.
    #[allow(dead_code)]
    pub fn cell_char(
        &mut self,
        atlas: &mut GlyphAtlas,
        cell_x: f32,
        cell_y: f32,
        ch: char,
        face: FontFace,
        color: Rgba,
        clip: Rect,
    ) {
        if let Some((is_color, inst)) =
            Self::cell_glyph_instance(atlas, cell_x, cell_y, ch, face, color, clip)
        {
            self.push_text_glyph(is_color, inst);
        }
    }
}

/// Three tiny vertex ring slots prevent CPU stalls waiting on GPU completion during 120Hz frames.
#[cfg(all(target_os = "macos", not(feature = "wgpu-backend")))]
const FRAME_SLOTS: usize = 3;

/// Remembers the frame on screen so an identical one is dropped before it costs a drawable,
/// a GPU pass and a compositor update.
#[cfg(all(target_os = "macos", not(feature = "wgpu-backend")))]
struct FrameGate {
    presented: DrawList,
    /// Something outside the draw list changed (size, atlas, texture): repaint regardless.
    stale: bool,
}

#[cfg(all(target_os = "macos", not(feature = "wgpu-backend")))]
impl FrameGate {
    fn new() -> Self {
        Self {
            presented: DrawList::new(),
            stale: true,
        }
    }

    fn invalidate(&mut self) {
        self.stale = true;
    }

    fn is_redundant(&self, next: &DrawList) -> bool {
        !self.stale && self.presented.same_as(next)
    }

    /// Records `next` as the frame on screen, handing back the old buffers for reuse.
    fn mark_presented(&mut self, next: &mut DrawList) {
        std::mem::swap(&mut self.presented, next);
        self.stale = false;
    }
}

/// Byte offsets of each kind of instance in the frame's ring buffer.
#[cfg(all(target_os = "macos", not(feature = "wgpu-backend")))]
struct InstanceOffsets {
    quads: usize,
    glyphs: usize,
    color_glyphs: usize,
    icons: usize,
    preview: usize,
}

#[cfg(all(target_os = "macos", not(feature = "wgpu-backend")))]
pub struct MetalRenderer {
    device: Retained<ProtocolObject<dyn MTLDevice>>,
    queue: Retained<ProtocolObject<dyn MTLCommandQueue>>,
    layer: Retained<CAMetalLayer>,
    quad_pipeline: Retained<ProtocolObject<dyn MTLRenderPipelineState>>,
    glyph_pipeline: Retained<ProtocolObject<dyn MTLRenderPipelineState>>,
    icon_pipeline: Retained<ProtocolObject<dyn MTLRenderPipelineState>>,
    color_glyph_pipeline: Retained<ProtocolObject<dyn MTLRenderPipelineState>>,
    atlas_texture: Retained<ProtocolObject<dyn MTLTexture>>,
    color_atlas_texture: Retained<ProtocolObject<dyn MTLTexture>>,
    icon_texture: Retained<ProtocolObject<dyn MTLTexture>>,
    preview_texture: Option<Retained<ProtocolObject<dyn MTLTexture>>>,
    preview_texture_key: u64,
    /// Reusable per-frame-in-flight GPU vertex ring buffers (eliminates per-frame MTLBuffer churn!)
    ring_buffers: [Option<Retained<ProtocolObject<dyn MTLBuffer>>>; FRAME_SLOTS],
    ring_caps: [usize; FRAME_SLOTS],
    /// Tracks the last committed command buffer for each ring slot so CPU writes never race with GPU reads.
    slot_cmd_bufs: [Option<Retained<ProtocolObject<dyn MTLCommandBuffer>>>; FRAME_SLOTS],
    frame_slot: usize,
    gate: FrameGate,
    /// System glass under the floating elements, on macOS versions that have it.
    glass: Option<GlassHost>,
    glass_config: rulo_core::config::GlassConfig,
    high_refresh: bool,
    gpu_active_secs: f64,
    pub atlas: GlyphAtlas,
    pub icons: IconAtlas,
    font_family: String,
    font_size: f32,
    logical_size: (f32, f32),
    scale: f32,
    /// Used to request a rebuild frame after a glyph-atlas overflow reset.
    window: Arc<Window>,
}

#[cfg(all(target_os = "macos", not(feature = "wgpu-backend")))]
impl MetalRenderer {
    pub fn new(window: Arc<Window>, font_family: &str, font_size: f32) -> Result<Self, String> {
        let window_handle = Arc::clone(&window);
        let window = &*window;
        let device = MTLCreateSystemDefaultDevice()
            .ok_or_else(|| "no Metal GPU device available".to_string())?;
        let queue = device
            .newCommandQueue()
            .ok_or_else(|| "failed to create Metal command queue".to_string())?;

        let scale = window.scale_factor() as f32;
        let inner = window.inner_size();
        let logical_w = (inner.width as f32 / scale).max(1.0);
        let logical_h = (inner.height as f32 / scale).max(1.0);

        let layer = CAMetalLayer::new();
        layer.setDevice(Some(&device));
        layer.setPixelFormat(MTLPixelFormat::BGRA8Unorm);
        layer.setFramebufferOnly(true);
        layer.setOpaque(false);
        layer.setDisplaySyncEnabled(true);
        let refresh_mhz = window
            .current_monitor()
            .and_then(|m| m.refresh_rate_millihertz());
        let high_refresh = crate::frame_pacing::is_high_refresh_mhz(refresh_mhz);
        // Keep double-buffered drawables (2 vs 3) even on 120Hz ProMotion: our single-pass UI
        // renders in <0.5ms and dropping the spare Retina IOSurface saves ~30 MB of GPU RAM.
        layer.setMaximumDrawableCount(2);
        layer.setContentsScale(scale as f64);
        layer.setDrawableSize(NSSize::new(inner.width as f64, inner.height as f64));
        attach_metal_layer(window, &layer)?;

        // WGSL is the single shader source; MSL is generated from it once, here.
        let quad_library = compile_msl_library(&device, shaders::QUAD_WGSL, "quad")?;
        let glyph_library = compile_msl_library(&device, shaders::GLYPH_WGSL, "glyph")?;

        let quad_pipeline = build_pipeline(
            &device,
            &quad_library,
            "quad_vertex",
            "quad_fragment",
            false,
        )?;
        let glyph_pipeline = build_pipeline(
            &device,
            &glyph_library,
            "glyph_vertex",
            "glyph_fragment",
            false,
        )?;
        let icon_pipeline = build_pipeline(
            &device,
            &glyph_library,
            "glyph_vertex",
            "icon_fragment",
            true,
        )?;
        let color_glyph_pipeline = build_pipeline(
            &device,
            &glyph_library,
            "glyph_vertex",
            "color_glyph_fragment",
            true,
        )?;

        // Text glyph atlas (R8Unorm, 1024x1024 = 1 MB)
        let tex_desc = unsafe {
            MTLTextureDescriptor::texture2DDescriptorWithPixelFormat_width_height_mipmapped(
                MTLPixelFormat::R8Unorm,
                ATLAS_SIZE,
                ATLAS_SIZE,
                false,
            )
        };
        tex_desc.setUsage(MTLTextureUsage::ShaderRead);
        let atlas_texture = device
            .newTextureWithDescriptor(&tex_desc)
            .ok_or_else(|| "failed to allocate glyph atlas texture".to_string())?;

        // Colour glyph atlas (premultiplied RGBA8, used only for emoji-style glyphs)
        let color_desc = unsafe {
            MTLTextureDescriptor::texture2DDescriptorWithPixelFormat_width_height_mipmapped(
                MTLPixelFormat::RGBA8Unorm,
                COLOR_ATLAS_SIZE,
                COLOR_ATLAS_SIZE,
                false,
            )
        };
        color_desc.setUsage(MTLTextureUsage::ShaderRead);
        let color_atlas_texture = device
            .newTextureWithDescriptor(&color_desc)
            .ok_or_else(|| "failed to allocate colour glyph atlas texture".to_string())?;

        // Full-color RGBA8 SVG Icon atlas — drop CPU pixel buffer immediately after GPU upload!
        let mut icons = IconAtlas::build();
        let icon_desc = unsafe {
            MTLTextureDescriptor::texture2DDescriptorWithPixelFormat_width_height_mipmapped(
                MTLPixelFormat::RGBA8Unorm,
                ICON_ATLAS_SIZE,
                ICON_ATLAS_SIZE,
                false,
            )
        };
        icon_desc.setUsage(MTLTextureUsage::ShaderRead);
        let icon_texture = device
            .newTextureWithDescriptor(&icon_desc)
            .ok_or_else(|| "failed to allocate SVG icon atlas texture".to_string())?;
        let icon_region = MTLRegion {
            origin: MTLOrigin { x: 0, y: 0, z: 0 },
            size: MTLSize {
                width: ICON_ATLAS_SIZE,
                height: ICON_ATLAS_SIZE,
                depth: 1,
            },
        };
        unsafe {
            let ptr = NonNull::new(icons.pixels().as_ptr() as *mut std::ffi::c_void)
                .expect("icon atlas non-null");
            icon_texture.replaceRegion_mipmapLevel_withBytes_bytesPerRow(
                icon_region,
                0,
                ptr,
                ICON_ATLAS_SIZE * 4,
            );
        }
        icons.release_cpu_pixels();

        let atlas = GlyphAtlas::new(scale, font_family, font_size);
        Ok(Self {
            device,
            queue,
            layer,
            quad_pipeline,
            glyph_pipeline,
            icon_pipeline,
            color_glyph_pipeline,
            atlas_texture,
            color_atlas_texture,
            icon_texture,
            preview_texture: None,
            preview_texture_key: 0,
            ring_buffers: [None, None, None],
            ring_caps: [0, 0, 0],
            slot_cmd_bufs: [None, None, None],
            frame_slot: 0,
            gate: FrameGate::new(),
            glass: None,
            glass_config: Default::default(),
            high_refresh,
            gpu_active_secs: 0.0,
            atlas,
            icons,
            font_family: font_family.to_string(),
            font_size,
            logical_size: (logical_w, logical_h),
            scale,
            window: window_handle,
        })
    }

    pub fn configure_glass(&mut self, window: &Window, config: rulo_core::config::GlassConfig) {
        if self.glass_config == config {
            return;
        }
        self.glass_config = config;
        self.glass = if config.enabled {
            ns_view_from_window(window)
                .ok()
                .and_then(|view| GlassHost::new(&view, self.device.clone(), config))
        } else {
            None
        };
        self.invalidate();
    }

    pub fn set_font(&mut self, font_family: &str, font_size: f32) {
        if self.font_family == font_family && (self.font_size - font_size).abs() < 0.05 {
            return;
        }
        self.font_family = font_family.to_string();
        self.font_size = font_size;
        self.atlas = GlyphAtlas::new(self.scale, &self.font_family, self.font_size);
        self.invalidate();
    }

    /// Forces the next frame to be presented even if nothing in it changed.
    pub fn invalidate(&mut self) {
        self.gate.invalidate();
        if let Some(glass) = &mut self.glass {
            glass.invalidate();
        }
    }

    pub fn resize(&mut self, phys_w: u32, phys_h: u32, scale: f32) {
        self.invalidate();
        let scale = scale.max(1.0);
        if (scale - self.scale).abs() > 0.05 {
            self.scale = scale;
            self.atlas = GlyphAtlas::new(scale, &self.font_family, self.font_size);
        }
        let w = phys_w.max(1);
        let h = phys_h.max(1);
        self.logical_size = (w as f32 / self.scale, h as f32 / self.scale);
        self.layer.setContentsScale(self.scale as f64);
        self.layer.setDrawableSize(NSSize::new(w as f64, h as f64));
    }

    pub fn set_high_refresh(&mut self, high_refresh: bool) {
        self.high_refresh = high_refresh;
    }

    pub fn logical_size(&self) -> (f32, f32) {
        self.logical_size
    }

    /// Uploads a premultiplied RGBA8 image for the active file preview popover (no-op if key matches).
    pub fn set_preview_image(&mut self, key: u64, width: u32, height: u32, pixels: &[u8]) {
        if key == 0 || width == 0 || height == 0 {
            self.clear_preview_image();
            return;
        }
        if self.preview_texture_key == key && self.preview_texture.is_some() {
            return;
        }
        let expected = (width as usize)
            .saturating_mul(height as usize)
            .saturating_mul(4);
        if pixels.len() < expected {
            return;
        }
        let desc = unsafe {
            MTLTextureDescriptor::texture2DDescriptorWithPixelFormat_width_height_mipmapped(
                MTLPixelFormat::RGBA8Unorm,
                width as usize,
                height as usize,
                false,
            )
        };
        desc.setUsage(MTLTextureUsage::ShaderRead);
        if let Some(tex) = self.device.newTextureWithDescriptor(&desc) {
            let region = MTLRegion {
                origin: MTLOrigin { x: 0, y: 0, z: 0 },
                size: MTLSize {
                    width: width as usize,
                    height: height as usize,
                    depth: 1,
                },
            };
            unsafe {
                let ptr = NonNull::new(pixels.as_ptr() as *mut std::ffi::c_void)
                    .expect("preview image buffer non-null");
                tex.replaceRegion_mipmapLevel_withBytes_bytesPerRow(
                    region,
                    0,
                    ptr,
                    width as usize * 4,
                );
            }
            self.preview_texture = Some(tex);
            self.preview_texture_key = key;
            self.gate.invalidate();
        }
    }

    pub fn clear_preview_image(&mut self) {
        if self.preview_texture.is_some() {
            self.gate.invalidate();
        }
        self.preview_texture = None;
        self.preview_texture_key = 0;
    }

    fn harvest_gpu_timing(&mut self) {
        for slot_buf in &mut self.slot_cmd_bufs {
            let done = slot_buf
                .as_ref()
                .map(|b| b.status() == MTLCommandBufferStatus::Completed)
                .unwrap_or(false);
            if done {
                if let Some(buf) = slot_buf.take() {
                    let start = buf.GPUStartTime();
                    let end = buf.GPUEndTime();
                    if start > 0.0 && end >= start {
                        self.gpu_active_secs += end - start;
                    }
                }
            }
        }
    }

    /// Samples Metal GPU utilization percentage over `elapsed_secs` and current GPU-allocated bytes.
    pub fn sample_gpu_metrics(&mut self, elapsed_secs: f64) -> (f32, u64) {
        self.harvest_gpu_timing();
        let gpu_pct = if elapsed_secs > 0.05 {
            ((self.gpu_active_secs / elapsed_secs) * 100.0).clamp(0.0, 100.0) as f32
        } else {
            0.0
        };
        self.gpu_active_secs = 0.0;
        let vram_bytes = self.device.currentAllocatedSize() as u64;
        (gpu_pct, vram_bytes)
    }

    /// Presents `draw_list` unless it matches the frame on screen. The buffers may be swapped
    /// with the previous frame's, so callers must rebuild the list before rendering again.
    /// Returns whether a frame went to the screen.
    pub fn render(&mut self, draw_list: &mut DrawList, _clear: Rgba) -> bool {
        if !self.atlas.has_pending_work() && self.gate.is_redundant(draw_list) {
            return false;
        }
        let presented = autoreleasepool(|_| self.render_inner(draw_list));
        if presented {
            self.gate.mark_presented(draw_list);
        } else {
            self.invalidate();
        }
        presented
    }

    /// Returns whether the frame was committed to the screen.
    fn render_inner(&mut self, draw_list: &DrawList) -> bool {
        if self.atlas.take_needs_clear() {
            let chunk_rows = 64usize;
            let zeros = vec![0u8; ATLAS_SIZE * chunk_rows];
            let ptr = NonNull::new(zeros.as_ptr() as *mut std::ffi::c_void)
                .expect("atlas clear buffer non-null");
            let mut y = 0usize;
            while y < ATLAS_SIZE {
                let h = chunk_rows.min(ATLAS_SIZE - y);
                let region = MTLRegion {
                    origin: MTLOrigin { x: 0, y, z: 0 },
                    size: MTLSize {
                        width: ATLAS_SIZE,
                        height: h,
                        depth: 1,
                    },
                };
                unsafe {
                    self.atlas_texture
                        .replaceRegion_mipmapLevel_withBytes_bytesPerRow(
                            region, 0, ptr, ATLAS_SIZE,
                        );
                }
                y += h;
            }
        }
        for up in self.atlas.drain_pending_uploads() {
            let region = MTLRegion {
                origin: MTLOrigin {
                    x: up.x,
                    y: up.y,
                    z: 0,
                },
                size: MTLSize {
                    width: up.w,
                    height: up.h,
                    depth: 1,
                },
            };
            unsafe {
                let ptr = NonNull::new(up.pixels.as_ptr() as *mut std::ffi::c_void)
                    .expect("glyph upload buffer non-null");
                self.atlas_texture
                    .replaceRegion_mipmapLevel_withBytes_bytesPerRow(region, 0, ptr, up.w);
            }
        }

        if self.atlas.take_needs_clear_color() {
            let chunk_rows = 64usize;
            let zeros = vec![0u8; COLOR_ATLAS_SIZE * 4 * chunk_rows];
            let ptr = NonNull::new(zeros.as_ptr() as *mut std::ffi::c_void)
                .expect("colour atlas clear buffer non-null");
            let mut y = 0usize;
            while y < COLOR_ATLAS_SIZE {
                let h = chunk_rows.min(COLOR_ATLAS_SIZE - y);
                let region = MTLRegion {
                    origin: MTLOrigin { x: 0, y, z: 0 },
                    size: MTLSize {
                        width: COLOR_ATLAS_SIZE,
                        height: h,
                        depth: 1,
                    },
                };
                unsafe {
                    self.color_atlas_texture
                        .replaceRegion_mipmapLevel_withBytes_bytesPerRow(
                            region,
                            0,
                            ptr,
                            COLOR_ATLAS_SIZE * 4,
                        );
                }
                y += h;
            }
        }
        for up in self.atlas.drain_pending_color_uploads() {
            let region = MTLRegion {
                origin: MTLOrigin {
                    x: up.x,
                    y: up.y,
                    z: 0,
                },
                size: MTLSize {
                    width: up.w,
                    height: up.h,
                    depth: 1,
                },
            };
            unsafe {
                let ptr = NonNull::new(up.pixels.as_ptr() as *mut std::ffi::c_void)
                    .expect("colour glyph upload buffer non-null");
                self.color_atlas_texture
                    .replaceRegion_mipmapLevel_withBytes_bytesPerRow(region, 0, ptr, up.w * 4);
            }
        }

        // Upload all Quads, Glyphs, and Icons in at most 5 contiguous memcpys into the ring buffer
        // BEFORE acquiring `nextDrawable()` so the drawable is held for the shortest possible window.
        let align16 = |n: usize| (n + 15) & !15;
        let quads_bytes = std::mem::size_of_val(draw_list.quads.as_slice());
        let glyphs_bytes = std::mem::size_of_val(draw_list.glyphs.as_slice());
        let color_glyphs_bytes = std::mem::size_of_val(draw_list.color_glyphs.as_slice());
        let icons_bytes = std::mem::size_of_val(draw_list.icons.as_slice());
        let preview_bytes = std::mem::size_of_val(draw_list.preview_images.as_slice());

        let quads_off = 0usize;
        let glyphs_off = align16(quads_bytes);
        let color_glyphs_off = glyphs_off + align16(glyphs_bytes);
        let icons_off = color_glyphs_off + align16(color_glyphs_bytes);
        let preview_off = icons_off + align16(icons_bytes);
        let ring_needed = preview_off + align16(preview_bytes);

        let slot = self.frame_slot % FRAME_SLOTS;
        self.frame_slot = self.frame_slot.wrapping_add(1);
        // Ensure the GPU finished reading this ring slot before the CPU overwrites it.
        if let Some(prev_cmd) = self.slot_cmd_bufs[slot].take() {
            if prev_cmd.status() != MTLCommandBufferStatus::Completed {
                prev_cmd.waitUntilCompleted();
            }
            let start = prev_cmd.GPUStartTime();
            let end = prev_cmd.GPUEndTime();
            if start > 0.0 && end >= start {
                self.gpu_active_secs += end - start;
            }
        }
        if ring_needed > self.ring_caps[slot] {
            let new_cap = ring_needed.max(64 * 1024).next_power_of_two();
            self.ring_buffers[slot] = self
                .device
                .newBufferWithLength_options(new_cap, MTLResourceOptions::StorageModeShared);
            self.ring_caps[slot] = if self.ring_buffers[slot].is_some() {
                new_cap
            } else {
                0
            };
        }

        if let Some(buf) = self.ring_buffers[slot].as_ref() {
            let base = buf.contents().as_ptr() as *mut u8;
            unsafe {
                if quads_bytes > 0 {
                    std::ptr::copy_nonoverlapping(
                        draw_list.quads.as_ptr() as *const u8,
                        base.add(quads_off),
                        quads_bytes,
                    );
                }
                if glyphs_bytes > 0 {
                    std::ptr::copy_nonoverlapping(
                        draw_list.glyphs.as_ptr() as *const u8,
                        base.add(glyphs_off),
                        glyphs_bytes,
                    );
                }
                if color_glyphs_bytes > 0 {
                    std::ptr::copy_nonoverlapping(
                        draw_list.color_glyphs.as_ptr() as *const u8,
                        base.add(color_glyphs_off),
                        color_glyphs_bytes,
                    );
                }
                if icons_bytes > 0 {
                    std::ptr::copy_nonoverlapping(
                        draw_list.icons.as_ptr() as *const u8,
                        base.add(icons_off),
                        icons_bytes,
                    );
                }
                if preview_bytes > 0 {
                    std::ptr::copy_nonoverlapping(
                        draw_list.preview_images.as_ptr() as *const u8,
                        base.add(preview_off),
                        preview_bytes,
                    );
                }
            }
        }
        let Some(buf) = self.ring_buffers[slot].clone() else {
            return false;
        };
        let offsets = InstanceOffsets {
            quads: quads_off,
            glyphs: glyphs_off,
            color_glyphs: color_glyphs_off,
            icons: icons_off,
            preview: preview_off,
        };

        // Floating elements first: their contents and the glass around them reach the screen
        // together, in this Core Animation transaction.
        let window_px = (
            (self.logical_size.0 * self.scale) as f64,
            (self.logical_size.1 * self.scale) as f64,
        );
        if let Some(mut glass) = self.glass.take() {
            if !draw_list.panels.is_empty() || glass.has_slots() {
                CATransaction::begin();
                CATransaction::setDisableActions(true);
                glass.place(&draw_list.panels, self.scale);
                for i in 0..draw_list.panels.len() {
                    let contents = glass::contents_hash(draw_list, i, self.preview_texture_key);
                    let Some((layer, viewport)) = glass.target(i, contents, window_px) else {
                        continue;
                    };
                    let (Some(panel_drawable), Some(panel_cmd)) =
                        (layer.nextDrawable(), self.queue.commandBuffer())
                    else {
                        continue;
                    };
                    let ops = draw_list.panel_ops(i).iter();
                    let target = panel_drawable.texture();
                    let veil = glass::veil(&draw_list.panels[i], self.glass_config);
                    if self.encode(
                        &panel_cmd,
                        &target,
                        Some(viewport),
                        veil,
                        ops,
                        &buf,
                        &offsets,
                    ) {
                        panel_cmd.commit();
                        panel_cmd.waitUntilScheduled();
                        panel_drawable.present();
                        glass.mark_drawn(i, contents);
                    }
                }
                CATransaction::commit();
            }
            self.glass = Some(glass);
        }

        let Some(drawable) = self.layer.nextDrawable() else {
            self.window.request_redraw();
            return false;
        };
        let Some(cmd_buf) = self.queue.commandBuffer() else {
            self.window.request_redraw();
            return false;
        };

        let target = drawable.texture();
        let drawn = if self.glass.is_some() {
            self.encode(
                &cmd_buf,
                &target,
                None,
                Rgba::TRANSPARENT,
                draw_list.base_ops(),
                &buf,
                &offsets,
            )
        } else {
            self.encode(
                &cmd_buf,
                &target,
                None,
                Rgba::TRANSPARENT,
                draw_list.ops.iter(),
                &buf,
                &offsets,
            )
        };
        if !drawn {
            return false;
        }
        let drawable_obj = ProtocolObject::from_ref(&*drawable);
        cmd_buf.presentDrawable(drawable_obj);
        cmd_buf.commit();
        self.slot_cmd_bufs[slot] = Some(cmd_buf);
        self.harvest_gpu_timing();
        // A glyph atlas filled up during this frame: it was drawn without the overflowing glyphs
        // and the atlases were reset; rebuild the frame with everything re-rasterized.
        if self.atlas.finish_frame() {
            self.window.request_redraw();
        }
        true
    }

    /// Clears `target` to `clear` and draws `ops` into it. `viewport` places the window on targets
    /// that show part of it.
    #[allow(clippy::too_many_arguments)]
    fn encode<'a>(
        &self,
        cmd_buf: &ProtocolObject<dyn MTLCommandBuffer>,
        target: &ProtocolObject<dyn MTLTexture>,
        viewport: Option<MTLViewport>,
        clear: Rgba,
        ops: impl Iterator<Item = &'a DrawOp>,
        buf: &ProtocolObject<dyn MTLBuffer>,
        offsets: &InstanceOffsets,
    ) -> bool {
        let pass = MTLRenderPassDescriptor::new();
        let color_att = unsafe { pass.colorAttachments().objectAtIndexedSubscript(0) };
        color_att.setTexture(Some(target));
        color_att.setLoadAction(MTLLoadAction::Clear);
        color_att.setStoreAction(MTLStoreAction::Store);
        color_att.setClearColor(MTLClearColor {
            red: clear.r as f64,
            green: clear.g as f64,
            blue: clear.b as f64,
            alpha: clear.a as f64,
        });
        let Some(encoder) = cmd_buf.renderCommandEncoderWithDescriptor(&pass) else {
            return false;
        };
        if let Some(viewport) = viewport {
            encoder.setViewport(viewport);
        }

        let vp = ViewportUniform {
            size: [self.logical_size.0, self.logical_size.1],
            _pad: [0.0, 0.0],
        };
        let vp_ptr = NonNull::from(&vp).cast::<std::ffi::c_void>();
        unsafe {
            encoder.setVertexBytes_length_atIndex(
                vp_ptr,
                std::mem::size_of::<ViewportUniform>(),
                shaders::MSL_VIEWPORT_BUFFER as usize,
            );
            // naga's `_buffer_sizes` argument; the shaders never read a runtime-array length.
            let sizes = [u32::MAX; 2];
            encoder.setVertexBytes_length_atIndex(
                NonNull::from(&sizes).cast::<std::ffi::c_void>(),
                std::mem::size_of_val(&sizes),
                shaders::MSL_SIZES_BUFFER as usize,
            );
        }

        let mut active_kind: Option<DrawBatchKind> = None;
        for op in ops {
            if op.len == 0 {
                continue;
            }
            if active_kind != Some(op.kind) {
                active_kind = Some(op.kind);
                match op.kind {
                    DrawBatchKind::Quads => {
                        encoder.setRenderPipelineState(&self.quad_pipeline);
                    }
                    DrawBatchKind::Glyphs => {
                        encoder.setRenderPipelineState(&self.glyph_pipeline);
                        unsafe {
                            encoder.setFragmentTexture_atIndex(
                                Some(&self.atlas_texture),
                                shaders::MSL_ATLAS_TEXTURE as usize,
                            );
                        }
                    }
                    DrawBatchKind::ColorGlyphs => {
                        encoder.setRenderPipelineState(&self.color_glyph_pipeline);
                        unsafe {
                            encoder.setFragmentTexture_atIndex(
                                Some(&self.color_atlas_texture),
                                shaders::MSL_ATLAS_TEXTURE as usize,
                            );
                        }
                    }
                    DrawBatchKind::Icons => {
                        encoder.setRenderPipelineState(&self.icon_pipeline);
                        unsafe {
                            encoder.setFragmentTexture_atIndex(
                                Some(&self.icon_texture),
                                shaders::MSL_ATLAS_TEXTURE as usize,
                            );
                        }
                    }
                    DrawBatchKind::PreviewImage => {
                        let Some(ref tex) = self.preview_texture else {
                            active_kind = None;
                            continue;
                        };
                        encoder.setRenderPipelineState(&self.color_glyph_pipeline);
                        unsafe {
                            encoder.setFragmentTexture_atIndex(
                                Some(tex),
                                shaders::MSL_ATLAS_TEXTURE as usize,
                            );
                        }
                    }
                }
            }
            if op.kind == DrawBatchKind::PreviewImage && self.preview_texture.is_none() {
                continue;
            }
            let byte_offset = match op.kind {
                DrawBatchKind::Quads => {
                    offsets.quads + op.start * std::mem::size_of::<QuadInstance>()
                }
                DrawBatchKind::Glyphs => {
                    offsets.glyphs + op.start * std::mem::size_of::<GlyphInstance>()
                }
                DrawBatchKind::ColorGlyphs => {
                    offsets.color_glyphs + op.start * std::mem::size_of::<GlyphInstance>()
                }
                DrawBatchKind::Icons => {
                    offsets.icons + op.start * std::mem::size_of::<GlyphInstance>()
                }
                DrawBatchKind::PreviewImage => {
                    offsets.preview + op.start * std::mem::size_of::<GlyphInstance>()
                }
            };
            unsafe {
                encoder.setVertexBuffer_offset_atIndex(
                    Some(buf),
                    byte_offset,
                    shaders::MSL_INSTANCE_BUFFER as usize,
                );
                encoder.drawPrimitives_vertexStart_vertexCount_instanceCount(
                    MTLPrimitiveType::Triangle,
                    0,
                    6,
                    op.len,
                );
            }
        }
        encoder.endEncoding();
        true
    }
}

#[cfg(all(target_os = "macos", not(feature = "wgpu-backend")))]
fn compile_msl_library(
    device: &ProtocolObject<dyn MTLDevice>,
    wgsl: &str,
    label: &str,
) -> Result<Retained<ProtocolObject<dyn MTLLibrary>>, String> {
    let msl = shaders::wgsl_to_msl(wgsl)
        .map_err(|e| format!("failed to translate {label} WGSL to MSL: {e}"))?;
    device
        .newLibraryWithSource_options_error(&NSString::from_str(&msl), None)
        .map_err(|e| format!("failed to compile {label} Metal shader library: {e:?}"))
}

#[cfg(all(target_os = "macos", not(feature = "wgpu-backend")))]
fn build_pipeline(
    device: &ProtocolObject<dyn MTLDevice>,
    library: &ProtocolObject<dyn MTLLibrary>,
    vert_name: &str,
    frag_name: &str,
    premultiplied: bool,
) -> Result<Retained<ProtocolObject<dyn MTLRenderPipelineState>>, String> {
    let vert = library
        .newFunctionWithName(&NSString::from_str(vert_name))
        .ok_or_else(|| format!("missing shader fn {vert_name}"))?;
    let frag = library
        .newFunctionWithName(&NSString::from_str(frag_name))
        .ok_or_else(|| format!("missing shader fn {frag_name}"))?;

    let desc = MTLRenderPipelineDescriptor::new();
    desc.setVertexFunction(Some(&vert));
    desc.setFragmentFunction(Some(&frag));

    let att = unsafe { desc.colorAttachments().objectAtIndexedSubscript(0) };
    att.setPixelFormat(MTLPixelFormat::BGRA8Unorm);
    att.setBlendingEnabled(true);
    att.setRgbBlendOperation(MTLBlendOperation::Add);
    att.setAlphaBlendOperation(MTLBlendOperation::Add);
    att.setSourceRGBBlendFactor(if premultiplied {
        MTLBlendFactor::One
    } else {
        MTLBlendFactor::SourceAlpha
    });
    att.setDestinationRGBBlendFactor(MTLBlendFactor::OneMinusSourceAlpha);
    att.setSourceAlphaBlendFactor(MTLBlendFactor::One);
    att.setDestinationAlphaBlendFactor(MTLBlendFactor::OneMinusSourceAlpha);

    device
        .newRenderPipelineStateWithDescriptor_error(&desc)
        .map_err(|e| format!("failed to build pipeline {vert_name}/{frag_name}: {e:?}"))
}

#[cfg(all(test, target_os = "macos", not(feature = "wgpu-backend")))]
mod frame_gate_tests {
    use super::*;

    fn list(x: f32) -> DrawList {
        let mut dl = DrawList::new();
        dl.rect(
            Rect::new(x, 0.0, 10.0, 10.0),
            Rgba::from_hex(0xFFFFFF),
            None,
        );
        dl
    }

    #[test]
    fn first_frame_is_always_presented() {
        assert!(!FrameGate::new().is_redundant(&DrawList::new()));
    }

    #[test]
    fn identical_frame_is_redundant_and_a_changed_one_is_not() {
        let mut gate = FrameGate::new();
        gate.mark_presented(&mut list(1.0));
        assert!(gate.is_redundant(&list(1.0)));
        assert!(!gate.is_redundant(&list(2.0)));
        assert!(!gate.is_redundant(&DrawList::new()));
    }

    #[test]
    fn invalidation_repaints_an_identical_frame_once() {
        let mut gate = FrameGate::new();
        gate.mark_presented(&mut list(1.0));
        gate.invalidate();
        assert!(!gate.is_redundant(&list(1.0)));
        gate.mark_presented(&mut list(1.0));
        assert!(gate.is_redundant(&list(1.0)));
    }

    #[test]
    fn draw_order_changes_are_not_redundant() {
        let (mut a, mut b) = (list(1.0), list(1.0));
        a.ops.push(DrawOp {
            kind: DrawBatchKind::Icons,
            start: 0,
            len: 0,
        });
        assert!(!a.same_as(&b));
        b.ops.push(a.ops[a.ops.len() - 1]);
        assert!(a.same_as(&b));
    }
}

#[cfg(all(test, target_os = "macos", not(feature = "wgpu-backend")))]
mod metal_shader_tests {
    use super::*;

    /// Builds every pipeline from the naga-generated MSL on the real Metal device; skipped when the
    /// machine has no GPU (headless CI).
    #[test]
    fn generated_msl_builds_all_pipelines_on_metal() {
        let Some(device) = MTLCreateSystemDefaultDevice() else {
            return;
        };
        let quad = compile_msl_library(&device, shaders::QUAD_WGSL, "quad").expect("quad library");
        let glyph =
            compile_msl_library(&device, shaders::GLYPH_WGSL, "glyph").expect("glyph library");
        build_pipeline(&device, &quad, "quad_vertex", "quad_fragment", false).expect("quad");
        build_pipeline(&device, &glyph, "glyph_vertex", "glyph_fragment", false).expect("glyph");
        build_pipeline(&device, &glyph, "glyph_vertex", "icon_fragment", true).expect("icon");
        build_pipeline(
            &device,
            &glyph,
            "glyph_vertex",
            "color_glyph_fragment",
            true,
        )
        .expect("color glyph");
    }
}

/// Windowless renderer for the UI gallery (`ui_gallery.rs`): same shaders and pipelines as
/// `MetalRenderer`, drawn into a CPU-readable texture.
#[cfg(all(test, target_os = "macos", not(feature = "wgpu-backend")))]
pub(crate) mod offscreen {
    use super::*;

    type Texture = Retained<ProtocolObject<dyn MTLTexture>>;

    pub(crate) struct OffscreenRenderer {
        device: Retained<ProtocolObject<dyn MTLDevice>>,
        queue: Retained<ProtocolObject<dyn MTLCommandQueue>>,
        quad: Retained<ProtocolObject<dyn MTLRenderPipelineState>>,
        glyph: Retained<ProtocolObject<dyn MTLRenderPipelineState>>,
        icon: Retained<ProtocolObject<dyn MTLRenderPipelineState>>,
        color_glyph: Retained<ProtocolObject<dyn MTLRenderPipelineState>>,
        icon_texture: Texture,
    }

    fn texture(
        device: &ProtocolObject<dyn MTLDevice>,
        format: MTLPixelFormat,
        w: usize,
        h: usize,
        usage: MTLTextureUsage,
    ) -> Texture {
        let desc = unsafe {
            MTLTextureDescriptor::texture2DDescriptorWithPixelFormat_width_height_mipmapped(
                format, w, h, false,
            )
        };
        desc.setUsage(usage);
        desc.setStorageMode(objc2_metal::MTLStorageMode::Shared);
        device.newTextureWithDescriptor(&desc).expect("texture")
    }

    fn region(x: usize, y: usize, width: usize, height: usize) -> MTLRegion {
        MTLRegion {
            origin: MTLOrigin { x, y, z: 0 },
            size: MTLSize {
                width,
                height,
                depth: 1,
            },
        }
    }

    fn upload(tex: &Texture, r: MTLRegion, pixels: &[u8], stride: usize) {
        assert!(pixels.len() >= stride * r.size.height);
        let ptr = NonNull::new(pixels.as_ptr() as *mut std::ffi::c_void).expect("pixels");
        unsafe { tex.replaceRegion_mipmapLevel_withBytes_bytesPerRow(r, 0, ptr, stride) }
    }

    // Metal devices, queues, pipelines and immutable textures are documented as thread-safe.
    unsafe impl Sync for OffscreenRenderer {}

    impl OffscreenRenderer {
        pub(crate) fn new(icons: &IconAtlas) -> Option<Self> {
            let device = MTLCreateSystemDefaultDevice()?;
            let quads = compile_msl_library(&device, shaders::QUAD_WGSL, "quad").ok()?;
            let glyphs = compile_msl_library(&device, shaders::GLYPH_WGSL, "glyph").ok()?;
            let glyph_pipe =
                |frag, premul| build_pipeline(&device, &glyphs, "glyph_vertex", frag, premul).ok();
            let icon_texture = texture(
                &device,
                MTLPixelFormat::RGBA8Unorm,
                ICON_ATLAS_SIZE,
                ICON_ATLAS_SIZE,
                MTLTextureUsage::ShaderRead,
            );
            upload(
                &icon_texture,
                region(0, 0, ICON_ATLAS_SIZE, ICON_ATLAS_SIZE),
                icons.pixels(),
                ICON_ATLAS_SIZE * 4,
            );
            Some(Self {
                queue: device.newCommandQueue()?,
                quad: build_pipeline(&device, &quads, "quad_vertex", "quad_fragment", false)
                    .ok()?,
                glyph: glyph_pipe("glyph_fragment", false)?,
                icon: glyph_pipe("icon_fragment", true)?,
                color_glyph: glyph_pipe("color_glyph_fragment", true)?,
                icon_texture,
                device,
            })
        }

        /// Draws `dl` at `scale` and returns `(width, height, RGBA8 pixels)`.
        pub(crate) fn render(
            &self,
            dl: &DrawList,
            atlas: &mut GlyphAtlas,
            size: (f32, f32),
            scale: f32,
        ) -> (u32, u32, Vec<u8>) {
            let read = MTLTextureUsage::ShaderRead;
            let text = texture(
                &self.device,
                MTLPixelFormat::R8Unorm,
                ATLAS_SIZE,
                ATLAS_SIZE,
                read,
            );
            let zeros = vec![0u8; ATLAS_SIZE * ATLAS_SIZE];
            upload(
                &text,
                region(0, 0, ATLAS_SIZE, ATLAS_SIZE),
                &zeros,
                ATLAS_SIZE,
            );
            for up in atlas.drain_pending_uploads() {
                upload(&text, region(up.x, up.y, up.w, up.h), &up.pixels, up.w);
            }
            let color = texture(
                &self.device,
                MTLPixelFormat::RGBA8Unorm,
                COLOR_ATLAS_SIZE,
                COLOR_ATLAS_SIZE,
                read,
            );
            for up in atlas.drain_pending_color_uploads() {
                upload(&color, region(up.x, up.y, up.w, up.h), &up.pixels, up.w * 4);
            }

            let (w, h) = ((size.0 * scale) as usize, (size.1 * scale) as usize);
            let target = texture(
                &self.device,
                MTLPixelFormat::BGRA8Unorm,
                w,
                h,
                MTLTextureUsage::RenderTarget,
            );
            let pass = MTLRenderPassDescriptor::new();
            let att = unsafe { pass.colorAttachments().objectAtIndexedSubscript(0) };
            att.setTexture(Some(&target));
            att.setLoadAction(MTLLoadAction::Clear);
            att.setStoreAction(MTLStoreAction::Store);
            // Opaque stand-in for the macOS vibrancy material behind the window.
            let grey = if dl.light_surface { 0.92 } else { 0.13 };
            att.setClearColor(MTLClearColor {
                red: grey,
                green: grey,
                blue: grey,
                alpha: 1.0,
            });
            let cmd = self.queue.commandBuffer().expect("command buffer");
            let enc = cmd
                .renderCommandEncoderWithDescriptor(&pass)
                .expect("encoder");
            let vp = ViewportUniform {
                size: [size.0, size.1],
                _pad: [0.0; 2],
            };
            let sizes = [u32::MAX; 2];
            unsafe {
                enc.setVertexBytes_length_atIndex(
                    NonNull::from(&vp).cast(),
                    std::mem::size_of_val(&vp),
                    shaders::MSL_VIEWPORT_BUFFER as usize,
                );
                enc.setVertexBytes_length_atIndex(
                    NonNull::from(&sizes).cast(),
                    std::mem::size_of_val(&sizes),
                    shaders::MSL_SIZES_BUFFER as usize,
                );
            }
            for op in dl.ops.iter().filter(|op| op.len > 0) {
                let range = op.start..op.start + op.len;
                let (pipeline, tex, bytes): (_, Option<&Texture>, &[u8]) = match op.kind {
                    DrawBatchKind::Quads => {
                        (&self.quad, None, bytemuck::cast_slice(&dl.quads[range]))
                    }
                    DrawBatchKind::Glyphs => (
                        &self.glyph,
                        Some(&text),
                        bytemuck::cast_slice(&dl.glyphs[range]),
                    ),
                    DrawBatchKind::ColorGlyphs => (
                        &self.color_glyph,
                        Some(&color),
                        bytemuck::cast_slice(&dl.color_glyphs[range]),
                    ),
                    DrawBatchKind::Icons => (
                        &self.icon,
                        Some(&self.icon_texture),
                        bytemuck::cast_slice(&dl.icons[range]),
                    ),
                    DrawBatchKind::PreviewImage => continue,
                };
                let ptr = NonNull::new(bytes.as_ptr() as *mut std::ffi::c_void).expect("bytes");
                let buf = unsafe {
                    self.device.newBufferWithBytes_length_options(
                        ptr,
                        bytes.len(),
                        MTLResourceOptions::StorageModeShared,
                    )
                }
                .expect("instance buffer");
                enc.setRenderPipelineState(pipeline);
                unsafe {
                    if let Some(tex) = tex {
                        enc.setFragmentTexture_atIndex(
                            Some(tex),
                            shaders::MSL_ATLAS_TEXTURE as usize,
                        );
                    }
                    enc.setVertexBuffer_offset_atIndex(
                        Some(&buf),
                        0,
                        shaders::MSL_INSTANCE_BUFFER as usize,
                    );
                    enc.drawPrimitives_vertexStart_vertexCount_instanceCount(
                        MTLPrimitiveType::Triangle,
                        0,
                        6,
                        op.len,
                    );
                }
            }
            enc.endEncoding();
            cmd.commit();
            cmd.waitUntilCompleted();

            let mut px = vec![0u8; w * h * 4];
            unsafe {
                target.getBytes_bytesPerRow_fromRegion_mipmapLevel(
                    NonNull::new(px.as_mut_ptr().cast()).expect("readback"),
                    w * 4,
                    region(0, 0, w, h),
                    0,
                );
            }
            for p in px.chunks_exact_mut(4) {
                p.swap(0, 2);
                p[3] = 255;
            }
            (w as u32, h as u32, px)
        }
    }
}

#[cfg(test)]
mod glass_panel_tests {
    use super::*;

    fn quad(dl: &mut DrawList, x: f32) {
        dl.rect(Rect::new(x, 0.0, 10.0, 10.0), Rgba::TRANSPARENT, None);
    }

    fn quads<'a>(ops: impl Iterator<Item = &'a DrawOp>) -> Vec<usize> {
        ops.flat_map(|op| op.start..op.start + op.len).collect()
    }

    #[test]
    fn a_panel_splits_the_window_its_fallback_surface_and_its_content() {
        let mut dl = DrawList::new();
        quad(&mut dl, 0.0);
        dl.begin_panel(Rect::new(5.0, 5.0, 50.0, 40.0), 9.0, Rgba::TRANSPARENT);
        quad(&mut dl, 1.0);
        dl.begin_panel_content();
        quad(&mut dl, 2.0);
        quad(&mut dl, 3.0);
        dl.end_panel();
        quad(&mut dl, 4.0);

        assert_eq!(quads(dl.base_ops()), [0, 4]);
        assert_eq!(quads(dl.panel_ops(0).iter()), [2, 3]);
        assert_eq!(quads(dl.ops.iter()), [0, 1, 2, 3, 4]);
    }

    #[test]
    fn the_next_panel_closes_the_one_before() {
        let mut dl = DrawList::new();
        for x in [1.0, 2.0] {
            dl.begin_panel(Rect::new(x, 0.0, 50.0, 40.0), 9.0, Rgba::TRANSPARENT);
            dl.begin_panel_content();
            quad(&mut dl, x);
        }
        assert!(quads(dl.base_ops()).is_empty());
        assert_eq!(quads(dl.panel_ops(0).iter()), [0]);
        assert_eq!(quads(dl.panel_ops(1).iter()), [1]);

        dl.clear();
        quad(&mut dl, 0.0);
        assert!(dl.panels.is_empty());
        assert_eq!(quads(dl.base_ops()), [0]);
    }

    #[cfg(all(target_os = "macos", not(feature = "wgpu-backend")))]
    #[test]
    fn a_panel_that_only_changes_its_glass_is_not_redundant() {
        let list = |radius: f32| {
            let mut dl = DrawList::new();
            dl.begin_panel(Rect::new(0.0, 0.0, 50.0, 40.0), radius, Rgba::TRANSPARENT);
            dl.begin_panel_content();
            quad(&mut dl, 1.0);
            dl
        };
        assert!(list(9.0).same_as(&list(9.0)));
        assert!(!list(9.0).same_as(&list(12.0)));
    }
}
