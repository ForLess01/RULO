use crate::glyphs::{FontFace, GlyphAtlas};
#[cfg(all(target_os = "macos", not(feature = "wgpu-backend")))]
use crate::glyphs::{ATLAS_SIZE, COLOR_ATLAS_SIZE};
use crate::icons::{IconAtlas, IconId};
#[cfg(all(target_os = "macos", not(feature = "wgpu-backend")))]
use crate::icons::ICON_ATLAS_SIZE;
#[cfg(all(target_os = "macos", not(feature = "wgpu-backend")))]
use crate::platform::attach_metal_layer;
use bytemuck::{Pod, Zeroable};
#[cfg(all(target_os = "macos", not(feature = "wgpu-backend")))]
use objc2::rc::{autoreleasepool, Retained};
#[cfg(all(target_os = "macos", not(feature = "wgpu-backend")))]
use objc2::runtime::ProtocolObject;
#[cfg(all(target_os = "macos", not(feature = "wgpu-backend")))]
use objc2_foundation::{NSSize, NSString};
#[cfg(all(target_os = "macos", not(feature = "wgpu-backend")))]
use objc2_metal::{
    MTLBlendFactor, MTLBlendOperation, MTLBuffer, MTLClearColor, MTLCommandBuffer,
    MTLCommandBufferStatus, MTLCommandEncoder, MTLCommandQueue, MTLCreateSystemDefaultDevice,
    MTLDevice, MTLLibrary, MTLLoadAction, MTLOrigin, MTLPixelFormat, MTLPrimitiveType, MTLRegion,
    MTLRenderCommandEncoder, MTLRenderPassDescriptor, MTLRenderPipelineDescriptor,
    MTLRenderPipelineState, MTLResourceOptions, MTLSize, MTLStoreAction, MTLTexture,
    MTLTextureDescriptor, MTLTextureUsage,
};
#[cfg(all(target_os = "macos", not(feature = "wgpu-backend")))]
use objc2_quartz_core::{CAMetalDrawable, CAMetalLayer};
use rulo_agents::AgentKind;
use rulo_core::{Rect, Rgba};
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

#[cfg(all(target_os = "macos", not(feature = "wgpu-backend")))]
const MSL_SHADER: &str = r#"
#include <metal_stdlib>
using namespace metal;

struct Viewport {
    float2 size;
};

struct QuadInstance {
    float4 rect;         // x, y, w, h (logical pts)
    float4 color;        // fill rgba (or ring track color when mode == 1)
    float4 border_color; // border rgba (or ring progress arc color when mode == 1)
    float4 clip_rect;    // x, y, w, h
    float2 params;       // x = corner radius, y = border/stroke width
    float2 ring_params;  // x = mode (0=rect, 1=circular progress ring), y = progress (0..1)
};

struct QuadOut {
    float4 position [[position]];
    float2 local_pos;
    float2 rect_size;
    float2 screen_pos;
    float4 color;
    float4 border_color;
    float4 clip_rect;
    float radius;
    float border_width;
    float mode;
    float progress;
};

vertex QuadOut quad_vertex(
    uint vid [[vertex_id]],
    uint iid [[instance_id]],
    constant Viewport &vp [[buffer(0)]],
    const device QuadInstance *instances [[buffer(1)]]
) {
    float2 corners[6] = {
        float2(0.0, 0.0), float2(1.0, 0.0), float2(0.0, 1.0),
        float2(1.0, 0.0), float2(1.0, 1.0), float2(0.0, 1.0)
    };
    QuadInstance inst = instances[iid];
    float2 uv = corners[vid];
    float2 pos = inst.rect.xy + uv * inst.rect.zw;
    float2 ndc = float2((pos.x / vp.size.x) * 2.0 - 1.0, 1.0 - (pos.y / vp.size.y) * 2.0);

    QuadOut out;
    out.position = float4(ndc, 0.0, 1.0);
    out.local_pos = uv * inst.rect.zw;
    out.rect_size = inst.rect.zw;
    out.screen_pos = pos;
    out.color = inst.color;
    out.border_color = inst.border_color;
    out.clip_rect = inst.clip_rect;
    out.radius = inst.params.x;
    out.border_width = inst.params.y;
    out.mode = inst.ring_params.x;
    out.progress = inst.ring_params.y;
    return out;
}

float sd_rounded_box(float2 p, float2 b, float r) {
    float2 q = abs(p) - b + r;
    return min(max(q.x, q.y), 0.0) + length(max(q, 0.0)) - r;
}

// Apple continuous-curvature squircle (superellipse n ≈ 4.6) with Euclidean distance estimate
float sd_squircle(float2 p, float2 b, float n) {
    float2 nb = max(b, float2(0.001));
    float2 q = abs(p) / nb;
    float qx = pow(max(q.x, 1e-5), n);
    float qy = pow(max(q.y, 1e-5), n);
    float sum = qx + qy;
    float v = pow(sum, 1.0 / n);
    float2 grad = float2(
        pow(max(q.x, 1e-5), n - 1.0) / nb.x,
        pow(max(q.y, 1e-5), n - 1.0) / nb.y
    ) * pow(max(sum, 1e-6), (1.0 / n) - 1.0);
    return (v - 1.0) / max(length(grad), 1e-4);
}

fragment float4 quad_fragment(QuadOut in [[stage_in]]) {
    if (in.clip_rect.z >= 0.0) {
        if (in.screen_pos.x < in.clip_rect.x ||
            in.screen_pos.y < in.clip_rect.y ||
            in.screen_pos.x > in.clip_rect.x + in.clip_rect.z ||
            in.screen_pos.y > in.clip_rect.y + in.clip_rect.w) {
            discard_fragment();
        }
    }

    float2 half_size = in.rect_size * 0.5;
    float2 p = in.local_pos - half_size;

    // Mode 6: Orbital arc segment with round caps.
    // radius = start angle (rad, clockwise from 12 o'clock), progress = sweep (rad), border_width = stroke.
    // The quad is a square centred on the arc circle: half_size = R + stroke/2 + 1.
    if (in.mode > 5.5) {
        float stroke = max(in.border_width, 0.5);
        float arc_r = half_size.x - stroke * 0.5 - 1.0;
        float a0 = in.radius;
        float sweep = clamp(in.progress, 0.0, 6.28318530718);
        float theta = atan2(p.x, -p.y);
        float delta = theta - a0;
        delta = delta - 6.28318530718 * floor(delta / 6.28318530718);
        float d;
        if (delta <= sweep) {
            d = abs(length(p) - arc_r) - stroke * 0.5;
        } else {
            float a1 = a0 + sweep;
            float2 e0 = arc_r * float2(sin(a0), -cos(a0));
            float2 e1 = arc_r * float2(sin(a1), -cos(a1));
            d = min(length(p - e0), length(p - e1)) - stroke * 0.5;
        }
        float arc_alpha = 1.0 - smoothstep(-0.6, 0.6, d);
        if (arc_alpha <= 0.001) {
            discard_fragment();
        }
        float4 col = in.color;
        col.a *= arc_alpha;
        return col;
    }

    // Mode 5: Top-rounded open-bottom Folder Tab (fuses cleanly into terminal container!)
    if (in.mode > 4.5) {
        float r_top = min(in.radius, min(half_size.x, half_size.y));
        float r_eff = (p.y < 0.0) ? r_top : 0.0;
        float2 q = abs(p) - half_size + r_eff;
        float d = min(max(q.x, q.y), 0.0) + length(max(q, 0.0)) - r_eff;

        float aa = 0.65;
        float outer_alpha = 1.0 - smoothstep(-aa, aa, d);
        if (outer_alpha <= 0.001) {
            discard_fragment();
        }

        float4 col = in.color;
        if (in.border_width > 0.0 && in.border_color.a > 0.001) {
            // Leave bottom edge open when progress > 0.5 so active tab fuses into terminal card
            bool open_bottom = in.progress > 0.5;
            float inner_d = d + in.border_width;
            if (open_bottom && p.y > half_size.y - in.border_width - 1.5 && abs(p.x) < half_size.x - in.border_width) {
                inner_d = -10.0;
            }
            float border_t = smoothstep(-aa, aa, inner_d);
            col = mix(in.color, in.border_color, border_t);
        }
        col.a *= outer_alpha;
        return col;
    }

    // Mode 2 & 3: Apple continuous-corner squircle (mode 3 adds smooth animated loading border)
    if (in.mode > 1.5) {
        float d = sd_squircle(p, half_size, 4.6);
        float aa = 0.65;
        float outer_alpha = 1.0 - smoothstep(-aa, aa, d);
        if (outer_alpha <= 0.001) {
            discard_fragment();
        }

        float stroke = max(in.border_width, 1.0);
        float inner_d = d + stroke;
        float border_t = smoothstep(-aa, aa, inner_d);

        if (in.mode > 2.5) {
            // Mode 3: Refined animated loading squircle (smooth comet sweep + subtle counter-glint + breathing tint)
            float angle = atan2(p.x, -p.y);
            if (angle < 0.0) {
                angle += 6.28318530718;
            }
            float frac = angle / 6.28318530718;
            float phase = fract(in.progress);

            // Primary comet behind the head in [0, 1) with smooth 48% tapering tail
            float behind = fract(phase - frac);
            float tail = pow(clamp(1.0 - behind / 0.48, 0.0, 1.0), 1.85);
            float head_cap = smoothstep(0.0, 0.018, behind);
            float head_spark = exp(-pow(behind / 0.035, 2.0)) * 0.45;
            float comet = clamp(tail * head_cap + head_spark, 0.0, 1.0);

            // Subtle counter-glint 180° opposite so the full perimeter feels balanced and fluid
            float opp_behind = fract(phase + 0.5 - frac);
            float opp_tail = pow(clamp(1.0 - opp_behind / 0.24, 0.0, 1.0), 2.2) * 0.22;
            float sweep = clamp(comet + opp_tail, 0.0, 1.0);

            float breath = 0.5 + 0.5 * sin(phase * 6.28318530718);

            // Subtle brand-tinted inner fill with gentle breathing glow
            float4 fill_col = in.color;
            fill_col.rgb = mix(fill_col.rgb, in.border_color.rgb, 0.05 + 0.055 * breath);
            fill_col.a = max(fill_col.a, 0.94);

            // Refined base squircle track + luminous comet highlight along perimeter
            float4 track_col = float4(in.border_color.rgb * 0.42, 0.34);
            float4 head_col = float4(mix(in.border_color.rgb, float3(1.0), 0.32 * comet), 0.98);
            float4 edge_col = mix(track_col, head_col, sweep);

            float4 col = mix(fill_col, edge_col, border_t);
            col.a *= outer_alpha;
            return col;
        }

        float4 col = in.color;
        if (in.border_width > 0.0 && in.border_color.a > 0.001) {
            col = mix(in.color, in.border_color, border_t);
        }
        col.a *= outer_alpha;
        return col;
    }

    // Mode 1: Circular progress ring (only outer stroke, clockwise from 12 o'clock)
    if (in.mode > 0.5) {
        float outer_r = min(half_size.x, half_size.y);
        float stroke = max(in.border_width, 1.0);
        float mid_r = outer_r - stroke * 0.5;
        float dist = abs(length(p) - mid_r) - stroke * 0.5;
        float aa = 0.6;
        float ring_alpha = 1.0 - smoothstep(-aa, aa, dist);
        if (ring_alpha <= 0.001) {
            discard_fragment();
        }

        // Angle clockwise starting from top (12 o'clock) in [0, 1)
        float angle = atan2(p.x, -p.y);
        if (angle < 0.0) {
            angle += 6.28318530718;
        }
        float frac = angle / 6.28318530718;
        float prog = clamp(in.progress, 0.0, 1.0);

        float4 col = in.color; // track color
        if (prog >= 0.999) {
            col = in.border_color;
        } else if (prog > 0.001) {
            // Smooth angular edge ~1px along circumference
            float edge = 0.012;
            float in_arc = 1.0 - smoothstep(prog - edge, prog + edge, frac);
            col = mix(in.color, in.border_color, in_arc);
        }
        col.a *= ring_alpha;
        return col;
    }

    float r = min(in.radius, min(half_size.x, half_size.y));
    float d = sd_rounded_box(p, half_size, r);

    float aa = 0.65;
    float outer_alpha = 1.0 - smoothstep(-aa, aa, d);
    if (outer_alpha <= 0.001) {
        discard_fragment();
    }

    float4 col = in.color;
    if (in.border_width > 0.0 && in.border_color.a > 0.001) {
        float inner_d = d + in.border_width;
        float border_t = smoothstep(-aa, aa, inner_d);
        col = mix(in.color, in.border_color, border_t);
    }
    col.a *= outer_alpha;
    return col;
}

struct GlyphInstance {
    float4 rect;
    float4 uv;
    float4 color;
    float4 clip_rect;
};

struct GlyphOut {
    float4 position [[position]];
    float2 uv;
    float2 screen_pos;
    float4 color;
    float4 clip_rect;
};

vertex GlyphOut glyph_vertex(
    uint vid [[vertex_id]],
    uint iid [[instance_id]],
    constant Viewport &vp [[buffer(0)]],
    const device GlyphInstance *instances [[buffer(1)]]
) {
    float2 corners[6] = {
        float2(0.0, 0.0), float2(1.0, 0.0), float2(0.0, 1.0),
        float2(1.0, 0.0), float2(1.0, 1.0), float2(0.0, 1.0)
    };
    GlyphInstance inst = instances[iid];
    float2 c = corners[vid];
    float2 pos = inst.rect.xy + c * inst.rect.zw;
    float2 ndc = float2((pos.x / vp.size.x) * 2.0 - 1.0, 1.0 - (pos.y / vp.size.y) * 2.0);

    GlyphOut out;
    out.position = float4(ndc, 0.0, 1.0);
    out.uv = inst.uv.xy + c * inst.uv.zw;
    out.screen_pos = pos;
    out.color = inst.color;
    out.clip_rect = inst.clip_rect;
    return out;
}

fragment float4 glyph_fragment(
    GlyphOut in [[stage_in]],
    texture2d<float> atlas [[texture(0)]]
) {
    if (in.clip_rect.z >= 0.0) {
        if (in.screen_pos.x < in.clip_rect.x ||
            in.screen_pos.y < in.clip_rect.y ||
            in.screen_pos.x > in.clip_rect.x + in.clip_rect.z ||
            in.screen_pos.y > in.clip_rect.y + in.clip_rect.w) {
            discard_fragment();
        }
    }
    constexpr sampler s(mag_filter::linear, min_filter::linear);
    float cov = atlas.sample(s, in.uv).r;
    if (cov <= 0.004) {
        discard_fragment();
    }
    return float4(in.color.rgb, in.color.a * cov);
}

// Colour glyphs (emoji): premultiplied RGBA sampled directly; only the foreground alpha applies.
fragment float4 color_glyph_fragment(
    GlyphOut in [[stage_in]],
    texture2d<float> color_atlas [[texture(0)]]
) {
    if (in.clip_rect.z >= 0.0) {
        if (in.screen_pos.x < in.clip_rect.x ||
            in.screen_pos.y < in.clip_rect.y ||
            in.screen_pos.x > in.clip_rect.x + in.clip_rect.z ||
            in.screen_pos.y > in.clip_rect.y + in.clip_rect.w) {
            discard_fragment();
        }
    }
    constexpr sampler s(mag_filter::linear, min_filter::linear);
    float4 tex = color_atlas.sample(s, in.uv);
    if (tex.a <= 0.004) {
        discard_fragment();
    }
    return tex * in.color.a;
}

// Premultiplied RGBA SVG Icon fragment shader
fragment float4 icon_fragment(
    GlyphOut in [[stage_in]],
    texture2d<float> icon_atlas [[texture(0)]]
) {
    if (in.clip_rect.z >= 0.0) {
        if (in.screen_pos.x < in.clip_rect.x ||
            in.screen_pos.y < in.clip_rect.y ||
            in.screen_pos.x > in.clip_rect.x + in.clip_rect.z ||
            in.screen_pos.y > in.clip_rect.y + in.clip_rect.w) {
            discard_fragment();
        }
    }
    constexpr sampler s(mag_filter::linear, min_filter::linear);
    float4 tex = icon_atlas.sample(s, in.uv);
    if (tex.a <= 0.004) {
        discard_fragment();
    }
    // Premultiplied tint & opacity
    return float4(tex.rgb * in.color.rgb * in.color.a, tex.a * in.color.a);
}
"#;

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
}

#[derive(Debug, Clone, Copy)]
pub struct DrawOp {
    pub kind: DrawBatchKind,
    pub start: usize,
    pub len: usize,
}

pub struct DrawList {
    pub quads: Vec<QuadInstance>,
    pub glyphs: Vec<GlyphInstance>,
    pub color_glyphs: Vec<GlyphInstance>,
    pub icons: Vec<GlyphInstance>,
    pub ops: Vec<DrawOp>,
}

impl DrawList {
    pub fn new() -> Self {
        Self {
            quads: Vec::with_capacity(512),
            glyphs: Vec::with_capacity(4096),
            color_glyphs: Vec::new(),
            icons: Vec::with_capacity(64),
            ops: Vec::with_capacity(24),
        }
    }

    /// Resets all draw buffers while preserving their allocated capacity for zero-alloc frames.
    pub fn clear(&mut self) {
        self.quads.clear();
        self.glyphs.clear();
        self.color_glyphs.clear();
        self.icons.clear();
        self.ops.clear();
    }

    #[inline]
    pub fn push_quad(&mut self, inst: QuadInstance) {
        let idx = self.quads.len();
        self.quads.push(inst);
        if let Some(last) = self.ops.last_mut() {
            if last.kind == DrawBatchKind::Quads && last.start + last.len == idx {
                last.len += 1;
                return;
            }
        }
        self.ops.push(DrawOp {
            kind: DrawBatchKind::Quads,
            start: idx,
            len: 1,
        });
    }

    #[inline]
    pub fn push_glyph(&mut self, inst: GlyphInstance) {
        let idx = self.glyphs.len();
        self.glyphs.push(inst);
        if let Some(last) = self.ops.last_mut() {
            if last.kind == DrawBatchKind::Glyphs && last.start + last.len == idx {
                last.len += 1;
                return;
            }
        }
        self.ops.push(DrawOp {
            kind: DrawBatchKind::Glyphs,
            start: idx,
            len: 1,
        });
    }

    #[inline]
    pub fn push_color_glyph(&mut self, inst: GlyphInstance) {
        let idx = self.color_glyphs.len();
        self.color_glyphs.push(inst);
        if let Some(last) = self.ops.last_mut() {
            if last.kind == DrawBatchKind::ColorGlyphs && last.start + last.len == idx {
                last.len += 1;
                return;
            }
        }
        self.ops.push(DrawOp {
            kind: DrawBatchKind::ColorGlyphs,
            start: idx,
            len: 1,
        });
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
        if let Some(last) = self.ops.last_mut() {
            if last.kind == DrawBatchKind::Icons && last.start + last.len == idx {
                last.len += 1;
                return;
            }
        }
        self.ops.push(DrawOp {
            kind: DrawBatchKind::Icons,
            start: idx,
            len: 1,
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
        let clip_arr = clip
            .map(|c| [c.x, c.y, c.w, c.h])
            .unwrap_or(NO_CLIP);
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
        let clip_arr = clip
            .map(|c| [c.x, c.y, c.w, c.h])
            .unwrap_or(NO_CLIP);
        self.push_quad(QuadInstance {
            rect: [r.x, r.y, r.w, r.h],
            color: fill.to_array(),
            border_color: border_color.to_array(),
            clip_rect: clip_arr,
            params: [radius, border_width],
            ring_params: [5.0, if open_bottom { 1.0 } else { 0.0 }],
        });
    }

    /// Renders an Apple continuous-corner squircle container.
    pub fn squircle(
        &mut self,
        r: Rect,
        fill: Rgba,
        border_color: Rgba,
        border_width: f32,
        clip: Option<Rect>,
    ) {
        let clip_arr = clip
            .map(|c| [c.x, c.y, c.w, c.h])
            .unwrap_or(NO_CLIP);
        self.push_quad(QuadInstance {
            rect: [r.x, r.y, r.w, r.h],
            color: fill.to_array(),
            border_color: border_color.to_array(),
            clip_rect: clip_arr,
            params: [0.0, border_width],
            ring_params: [2.0, 0.0],
        });
    }

    /// Renders an Apple continuous-corner squircle with a smooth animated loading border sweep.
    pub fn squircle_loading(
        &mut self,
        r: Rect,
        fill: Rgba,
        accent_color: Rgba,
        border_width: f32,
        phase: f32,
        clip: Option<Rect>,
    ) {
        let clip_arr = clip
            .map(|c| [c.x, c.y, c.w, c.h])
            .unwrap_or(NO_CLIP);
        self.push_quad(QuadInstance {
            rect: [r.x, r.y, r.w, r.h],
            color: fill.to_array(),
            border_color: accent_color.to_array(),
            clip_rect: clip_arr,
            params: [0.0, border_width],
            ring_params: [3.0, phase.rem_euclid(1.0)],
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
        let clip_arr = clip
            .map(|c| [c.x, c.y, c.w, c.h])
            .unwrap_or(NO_CLIP);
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
        let uv = icons.uv(id);
        let clip_arr = clip
            .map(|c| [c.x, c.y, c.w, c.h])
            .unwrap_or(NO_CLIP);
        let x = (cx - size * 0.5).round();
        let y = (cy - size * 0.5).round();
        self.push_icon(GlyphInstance {
            rect: [x, y, size, size],
            uv: [uv.u, uv.v, uv.w, uv.h],
            color: [1.0, 1.0, 1.0, alpha],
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
        let clip_arr = clip
            .map(|c| [c.x, c.y, c.w, c.h])
            .unwrap_or(NO_CLIP);
        let mut pen_x = x;

        for ch in text.chars() {
            let g = atlas.get_or_rasterize(face, ch);
            if g.width > 0.0 && g.height > 0.0 {
                let gx = ((pen_x + g.bearing_x) * scale).round() / scale;
                let gy = ((baseline - g.bearing_y) * scale).round() / scale;
                self.push_text_glyph(g.is_color, GlyphInstance {
                    rect: [gx, gy, g.width, g.height],
                    uv: [g.uv_x, g.uv_y, g.uv_w, g.uv_h],
                    color: color.to_array(),
                    clip_rect: clip_arr,
                });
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
        let clip_arr = clip
            .map(|c| [c.x, c.y, c.w, c.h])
            .unwrap_or(NO_CLIP);
        let gx = ((rect.x + (rect.w - g.width) * 0.5) * scale).round() / scale;
        let gy = ((rect.y + (rect.h - g.height) * 0.5) * scale).round() / scale;
        self.push_text_glyph(g.is_color, GlyphInstance {
            rect: [gx, gy, g.width, g.height],
            uv: [g.uv_x, g.uv_y, g.uv_w, g.uv_h],
            color: color.to_array(),
            clip_rect: clip_arr,
        });
    }

    /// Draws optically vertically-centered text with ellipsis truncation to fit `max_width`.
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
        if max_width <= 6.0 {
            return;
        }
        let full_w = atlas.measure_text(face, text);
        if full_w <= max_width {
            self.text_vcentered(atlas, x, center_y, text, face, color, clip);
            return;
        }
        let ellipsis_w = atlas.measure_text(face, "…");
        let budget = (max_width - ellipsis_w).max(0.0);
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
        self.text_vcentered(atlas, x, center_y, &acc, face, color, clip);
    }

    /// Fast terminal cell glyph drawing snapped to exact Retina sub-points.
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
        if ch == ' ' || ch == '\0' {
            return;
        }
        let g = atlas.get_or_rasterize(face, ch);
        if g.width <= 0.0 || g.height <= 0.0 {
            return;
        }
        let scale = atlas.scale;
        let baseline = cell_y + atlas.term_metrics.ascent + 1.0;
        let gx = ((cell_x + g.bearing_x) * scale).round() / scale;
        let gy = ((baseline - g.bearing_y) * scale).round() / scale;
        self.push_text_glyph(g.is_color, GlyphInstance {
            rect: [gx, gy, g.width, g.height],
            uv: [g.uv_x, g.uv_y, g.uv_w, g.uv_h],
            color: color.to_array(),
            clip_rect: [clip.x, clip.y, clip.w, clip.h],
        });
    }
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
    /// Reusable per-frame-in-flight GPU vertex ring buffers (eliminates per-frame MTLBuffer churn!)
    ring_buffers: [Option<Retained<ProtocolObject<dyn MTLBuffer>>>; 2],
    ring_caps: [usize; 2],
    /// Tracks the last committed command buffer for each ring slot so CPU writes never race with GPU reads.
    slot_cmd_bufs: [Option<Retained<ProtocolObject<dyn MTLCommandBuffer>>>; 2],
    frame_slot: usize,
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
        layer.setOpaque(true);
        // Double-buffer instead of default triple-buffer: saves ~18 MB of Retina IOSurface RAM!
        layer.setMaximumDrawableCount(2);
        layer.setContentsScale(scale as f64);
        layer.setDrawableSize(NSSize::new(inner.width as f64, inner.height as f64));
        attach_metal_layer(window, &layer)?;

        let source = NSString::from_str(MSL_SHADER);
        let library = device
            .newLibraryWithSource_options_error(&source, None)
            .map_err(|e| format!("failed to compile Metal shader library: {e:?}"))?;

        let quad_pipeline = build_pipeline(&device, &library, "quad_vertex", "quad_fragment", false)?;
        let glyph_pipeline = build_pipeline(&device, &library, "glyph_vertex", "glyph_fragment", false)?;
        let icon_pipeline = build_pipeline(&device, &library, "glyph_vertex", "icon_fragment", true)?;
        let color_glyph_pipeline =
            build_pipeline(&device, &library, "glyph_vertex", "color_glyph_fragment", true)?;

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
            ring_buffers: [None, None],
            ring_caps: [0, 0],
            slot_cmd_bufs: [None, None],
            frame_slot: 0,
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

    pub fn set_font(&mut self, font_family: &str, font_size: f32) {
        if self.font_family == font_family && (self.font_size - font_size).abs() < 0.05 {
            return;
        }
        self.font_family = font_family.to_string();
        self.font_size = font_size;
        self.atlas = GlyphAtlas::new(self.scale, &self.font_family, self.font_size);
    }

    pub fn resize(&mut self, phys_w: u32, phys_h: u32, scale: f32) {
        let scale = scale.max(1.0);
        if (scale - self.scale).abs() > 0.05 {
            self.scale = scale;
            self.atlas = GlyphAtlas::new(scale, &self.font_family, self.font_size);
        }
        let w = phys_w.max(1);
        let h = phys_h.max(1);
        self.logical_size = (w as f32 / self.scale, h as f32 / self.scale);
        self.layer.setContentsScale(self.scale as f64);
        self.layer
            .setDrawableSize(NSSize::new(w as f64, h as f64));
    }

    pub fn logical_size(&self) -> (f32, f32) {
        self.logical_size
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

    pub fn render(&mut self, draw_list: &DrawList, clear: Rgba) {
        autoreleasepool(|_| {
            self.render_inner(draw_list, clear);
        });
    }

    fn render_inner(&mut self, draw_list: &DrawList, clear: Rgba) {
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

        let Some(drawable) = self.layer.nextDrawable() else {
            return;
        };
        let Some(cmd_buf) = self.queue.commandBuffer() else {
            return;
        };

        let pass = MTLRenderPassDescriptor::new();
        let color_att = unsafe { pass.colorAttachments().objectAtIndexedSubscript(0) };
        let texture = drawable.texture();
        color_att.setTexture(Some(&texture));
        color_att.setLoadAction(MTLLoadAction::Clear);
        color_att.setStoreAction(MTLStoreAction::Store);
        color_att.setClearColor(MTLClearColor {
            red: clear.r as f64,
            green: clear.g as f64,
            blue: clear.b as f64,
            alpha: 1.0,
        });

        let Some(encoder) = cmd_buf.renderCommandEncoderWithDescriptor(&pass) else {
            return;
        };

        // Upload all Quads, Glyphs, and Icons in at most 3 contiguous memcpys into the ring buffer
        let align16 = |n: usize| (n + 15) & !15;
        let quads_bytes = std::mem::size_of_val(draw_list.quads.as_slice());
        let glyphs_bytes = std::mem::size_of_val(draw_list.glyphs.as_slice());
        let color_glyphs_bytes = std::mem::size_of_val(draw_list.color_glyphs.as_slice());
        let icons_bytes = std::mem::size_of_val(draw_list.icons.as_slice());

        let quads_off = 0usize;
        let glyphs_off = align16(quads_bytes);
        let color_glyphs_off = glyphs_off + align16(glyphs_bytes);
        let icons_off = color_glyphs_off + align16(color_glyphs_bytes);
        let ring_needed = icons_off + align16(icons_bytes);

        let slot = self.frame_slot & 1;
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
            let new_cap = ring_needed.max(256 * 1024).next_power_of_two();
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
                    0,
                );
            }

            let mut active_kind: Option<DrawBatchKind> = None;
            for op in &draw_list.ops {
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
                                encoder.setFragmentTexture_atIndex(Some(&self.atlas_texture), 0);
                            }
                        }
                        DrawBatchKind::ColorGlyphs => {
                            encoder.setRenderPipelineState(&self.color_glyph_pipeline);
                            unsafe {
                                encoder
                                    .setFragmentTexture_atIndex(Some(&self.color_atlas_texture), 0);
                            }
                        }
                        DrawBatchKind::Icons => {
                            encoder.setRenderPipelineState(&self.icon_pipeline);
                            unsafe {
                                encoder.setFragmentTexture_atIndex(Some(&self.icon_texture), 0);
                            }
                        }
                    }
                }
                let byte_offset = match op.kind {
                    DrawBatchKind::Quads => {
                        quads_off + op.start * std::mem::size_of::<QuadInstance>()
                    }
                    DrawBatchKind::Glyphs => {
                        glyphs_off + op.start * std::mem::size_of::<GlyphInstance>()
                    }
                    DrawBatchKind::ColorGlyphs => {
                        color_glyphs_off + op.start * std::mem::size_of::<GlyphInstance>()
                    }
                    DrawBatchKind::Icons => {
                        icons_off + op.start * std::mem::size_of::<GlyphInstance>()
                    }
                };
                unsafe {
                    encoder.setVertexBuffer_offset_atIndex(Some(buf), byte_offset, 1);
                    encoder.drawPrimitives_vertexStart_vertexCount_instanceCount(
                        MTLPrimitiveType::Triangle,
                        0,
                        6,
                        op.len,
                    );
                }
            }
        }

        encoder.endEncoding();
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
    }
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
