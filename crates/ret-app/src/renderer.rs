use crate::glyphs::{FontFace, GlyphAtlas, ATLAS_SIZE};
use crate::icons::{IconAtlas, IconId, ICON_ATLAS_SIZE};
use crate::platform::attach_metal_layer;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_foundation::{NSSize, NSString};
use objc2_metal::{
    MTLBlendFactor, MTLBlendOperation, MTLClearColor, MTLCommandBuffer, MTLCommandEncoder,
    MTLCommandQueue, MTLCreateSystemDefaultDevice, MTLDevice, MTLLibrary, MTLLoadAction, MTLOrigin,
    MTLPixelFormat, MTLPrimitiveType, MTLRegion, MTLRenderCommandEncoder,
    MTLRenderPassDescriptor, MTLRenderPipelineDescriptor, MTLRenderPipelineState,
    MTLResourceOptions, MTLSize, MTLStoreAction, MTLTexture, MTLTextureDescriptor, MTLTextureUsage,
};
use objc2_quartz_core::{CAMetalDrawable, CAMetalLayer};
use ret_agents::AgentKind;
use ret_core::{Rect, Rgba};
use std::ptr::NonNull;
use winit::window::Window;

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

fragment float4 quad_fragment(QuadOut in [[stage_in]]) {
    if (in.clip_rect.z > 0.0) {
        if (in.screen_pos.x < in.clip_rect.x ||
            in.screen_pos.y < in.clip_rect.y ||
            in.screen_pos.x > in.clip_rect.x + in.clip_rect.z ||
            in.screen_pos.y > in.clip_rect.y + in.clip_rect.w) {
            discard_fragment();
        }
    }

    float2 half_size = in.rect_size * 0.5;
    float2 p = in.local_pos - half_size;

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
    if (in.clip_rect.z > 0.0) {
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

// Premultiplied RGBA SVG Icon fragment shader
fragment float4 icon_fragment(
    GlyphOut in [[stage_in]],
    texture2d<float> icon_atlas [[texture(0)]]
) {
    if (in.clip_rect.z > 0.0) {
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
#[derive(Debug, Clone, Copy)]
pub struct ViewportUniform {
    pub size: [f32; 2],
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct QuadInstance {
    pub rect: [f32; 4],
    pub color: [f32; 4],
    pub border_color: [f32; 4],
    pub clip_rect: [f32; 4],
    pub params: [f32; 2],
    pub ring_params: [f32; 2],
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct GlyphInstance {
    pub rect: [f32; 4],
    pub uv: [f32; 4],
    pub color: [f32; 4],
    pub clip_rect: [f32; 4],
}

pub enum DrawBatch {
    Quads(Vec<QuadInstance>),
    Glyphs(Vec<GlyphInstance>),
    Icons(Vec<GlyphInstance>),
}

pub struct DrawList {
    pub batches: Vec<DrawBatch>,
}

impl DrawList {
    pub fn new() -> Self {
        Self {
            batches: Vec::with_capacity(12),
        }
    }

    pub fn push_quad(&mut self, inst: QuadInstance) {
        if let Some(DrawBatch::Quads(v)) = self.batches.last_mut() {
            v.push(inst);
        } else {
            self.batches.push(DrawBatch::Quads(vec![inst]));
        }
    }

    pub fn push_glyph(&mut self, inst: GlyphInstance) {
        if let Some(DrawBatch::Glyphs(v)) = self.batches.last_mut() {
            v.push(inst);
        } else {
            self.batches.push(DrawBatch::Glyphs(vec![inst]));
        }
    }

    pub fn push_icon(&mut self, inst: GlyphInstance) {
        if let Some(DrawBatch::Icons(v)) = self.batches.last_mut() {
            v.push(inst);
        } else {
            self.batches.push(DrawBatch::Icons(vec![inst]));
        }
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
            .unwrap_or([0.0, 0.0, 0.0, 0.0]);
        self.push_quad(QuadInstance {
            rect: [r.x, r.y, r.w, r.h],
            color: fill.to_array(),
            border_color: border_color.to_array(),
            clip_rect: clip_arr,
            params: [radius, border_width],
            ring_params: [0.0, 0.0],
        });
    }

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
            .unwrap_or([0.0, 0.0, 0.0, 0.0]);
        self.push_quad(QuadInstance {
            rect: [cx - radius, cy - radius, radius * 2.0, radius * 2.0],
            color: track_color.to_array(),
            border_color: arc_color.to_array(),
            clip_rect: clip_arr,
            params: [0.0, stroke_width],
            ring_params: [1.0, progress.clamp(0.0, 1.0)],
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
            .unwrap_or([0.0, 0.0, 0.0, 0.0]);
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

    pub fn text(
        &mut self,
        atlas: &mut GlyphAtlas,
        x: f32,
        y: f32,
        text: &str,
        face: FontFace,
        color: Rgba,
        clip: Option<Rect>,
    ) {
        let ascent = atlas.ascent(face);
        let baseline = y + ascent;
        let scale = atlas.scale;
        let clip_arr = clip
            .map(|c| [c.x, c.y, c.w, c.h])
            .unwrap_or([0.0, 0.0, 0.0, 0.0]);
        let mut pen_x = x;

        for ch in text.chars() {
            let g = atlas.get_or_rasterize(face, ch);
            if g.width > 0.0 && g.height > 0.0 {
                let gx = ((pen_x + g.bearing_x) * scale).round() / scale;
                let gy = ((baseline - g.bearing_y) * scale).round() / scale;
                self.push_glyph(GlyphInstance {
                    rect: [gx, gy, g.width, g.height],
                    uv: [g.uv_x, g.uv_y, g.uv_w, g.uv_h],
                    color: color.to_array(),
                    clip_rect: clip_arr,
                });
            }
            pen_x += g.advance;
        }
    }

    pub fn text_truncated(
        &mut self,
        atlas: &mut GlyphAtlas,
        x: f32,
        y: f32,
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
            self.text(atlas, x, y, text, face, color, clip);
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
        self.text(atlas, x, y, &acc, face, color, clip);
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
        self.push_glyph(GlyphInstance {
            rect: [gx, gy, g.width, g.height],
            uv: [g.uv_x, g.uv_y, g.uv_w, g.uv_h],
            color: color.to_array(),
            clip_rect: [clip.x, clip.y, clip.w, clip.h],
        });
    }
}

pub struct MetalRenderer {
    device: Retained<ProtocolObject<dyn MTLDevice>>,
    queue: Retained<ProtocolObject<dyn MTLCommandQueue>>,
    layer: Retained<CAMetalLayer>,
    quad_pipeline: Retained<ProtocolObject<dyn MTLRenderPipelineState>>,
    glyph_pipeline: Retained<ProtocolObject<dyn MTLRenderPipelineState>>,
    icon_pipeline: Retained<ProtocolObject<dyn MTLRenderPipelineState>>,
    atlas_texture: Retained<ProtocolObject<dyn MTLTexture>>,
    icon_texture: Retained<ProtocolObject<dyn MTLTexture>>,
    pub atlas: GlyphAtlas,
    pub icons: IconAtlas,
    font_family: String,
    font_size: f32,
    logical_size: (f32, f32),
    scale: f32,
}

impl MetalRenderer {
    pub fn new(window: &Window, font_family: &str, font_size: f32) -> Result<Self, String> {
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

        // Text glyph atlas (R8Unorm)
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

        // Full-color RGBA8 SVG Icon atlas
        let icons = IconAtlas::build();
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

        let atlas = GlyphAtlas::new(scale, font_family, font_size);

        Ok(Self {
            device,
            queue,
            layer,
            quad_pipeline,
            glyph_pipeline,
            icon_pipeline,
            atlas_texture,
            icon_texture,
            atlas,
            icons,
            font_family: font_family.to_string(),
            font_size,
            logical_size: (logical_w, logical_h),
            scale,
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

    pub fn render(&mut self, draw_list: &DrawList, clear: Rgba) {
        if self.atlas.dirty {
            let region = MTLRegion {
                origin: MTLOrigin { x: 0, y: 0, z: 0 },
                size: MTLSize {
                    width: ATLAS_SIZE,
                    height: ATLAS_SIZE,
                    depth: 1,
                },
            };
            unsafe {
                let ptr = NonNull::new(self.atlas.pixels().as_ptr() as *mut std::ffi::c_void)
                    .expect("atlas pixel buffer non-null");
                self.atlas_texture
                    .replaceRegion_mipmapLevel_withBytes_bytesPerRow(
                        region,
                        0,
                        ptr,
                        ATLAS_SIZE,
                    );
            }
            self.atlas.dirty = false;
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

        let vp = ViewportUniform {
            size: [self.logical_size.0, self.logical_size.1],
        };
        let vp_ptr = NonNull::from(&vp).cast::<std::ffi::c_void>();

        for batch in &draw_list.batches {
            match batch {
                DrawBatch::Quads(quads) if !quads.is_empty() => {
                    let byte_len = std::mem::size_of_val(quads.as_slice());
                    let Some(buf) = (unsafe {
                        self.device.newBufferWithBytes_length_options(
                            NonNull::new(quads.as_ptr() as *mut std::ffi::c_void).unwrap(),
                            byte_len,
                            MTLResourceOptions::StorageModeShared,
                        )
                    }) else {
                        continue;
                    };
                    encoder.setRenderPipelineState(&self.quad_pipeline);
                    unsafe {
                        encoder.setVertexBytes_length_atIndex(
                            vp_ptr,
                            std::mem::size_of::<ViewportUniform>(),
                            0,
                        );
                        encoder.setVertexBuffer_offset_atIndex(Some(&buf), 0, 1);
                        encoder.drawPrimitives_vertexStart_vertexCount_instanceCount(
                            MTLPrimitiveType::Triangle,
                            0,
                            6,
                            quads.len(),
                        );
                    }
                }
                DrawBatch::Glyphs(glyphs) if !glyphs.is_empty() => {
                    let byte_len = std::mem::size_of_val(glyphs.as_slice());
                    let Some(buf) = (unsafe {
                        self.device.newBufferWithBytes_length_options(
                            NonNull::new(glyphs.as_ptr() as *mut std::ffi::c_void).unwrap(),
                            byte_len,
                            MTLResourceOptions::StorageModeShared,
                        )
                    }) else {
                        continue;
                    };
                    encoder.setRenderPipelineState(&self.glyph_pipeline);
                    unsafe {
                        encoder.setVertexBytes_length_atIndex(
                            vp_ptr,
                            std::mem::size_of::<ViewportUniform>(),
                            0,
                        );
                        encoder.setVertexBuffer_offset_atIndex(Some(&buf), 0, 1);
                        encoder.setFragmentTexture_atIndex(Some(&self.atlas_texture), 0);
                        encoder.drawPrimitives_vertexStart_vertexCount_instanceCount(
                            MTLPrimitiveType::Triangle,
                            0,
                            6,
                            glyphs.len(),
                        );
                    }
                }
                DrawBatch::Icons(icons) if !icons.is_empty() => {
                    let byte_len = std::mem::size_of_val(icons.as_slice());
                    let Some(buf) = (unsafe {
                        self.device.newBufferWithBytes_length_options(
                            NonNull::new(icons.as_ptr() as *mut std::ffi::c_void).unwrap(),
                            byte_len,
                            MTLResourceOptions::StorageModeShared,
                        )
                    }) else {
                        continue;
                    };
                    encoder.setRenderPipelineState(&self.icon_pipeline);
                    unsafe {
                        encoder.setVertexBytes_length_atIndex(
                            vp_ptr,
                            std::mem::size_of::<ViewportUniform>(),
                            0,
                        );
                        encoder.setVertexBuffer_offset_atIndex(Some(&buf), 0, 1);
                        encoder.setFragmentTexture_atIndex(Some(&self.icon_texture), 0);
                        encoder.drawPrimitives_vertexStart_vertexCount_instanceCount(
                            MTLPrimitiveType::Triangle,
                            0,
                            6,
                            icons.len(),
                        );
                    }
                }
                _ => {}
            }
        }

        encoder.endEncoding();
        let drawable_obj = ProtocolObject::from_ref(&*drawable);
        cmd_buf.presentDrawable(drawable_obj);
        cmd_buf.commit();
    }
}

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
