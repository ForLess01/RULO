//! Cross-platform `wgpu` GPU renderer (Vulkan on Linux, DirectX 12 on Windows 11, Metal when
//! opt-in via `--features wgpu-backend` on macOS).
//!
//! Renders the exact same platform-agnostic `DrawList` (all 6 SDF quad modes, R8Unorm glyph atlas,
//! and premultiplied RGBA8 SVG icon atlas) with pixel-accurate parity against `MetalRenderer`.

use crate::glyphs::{GlyphAtlas, ATLAS_SIZE, COLOR_ATLAS_SIZE};
use crate::icons::{IconAtlas, ICON_ATLAS_SIZE};
use crate::renderer::{DrawBatchKind, DrawList, GlyphInstance, QuadInstance, ViewportUniform};
use rulo_core::Rgba;
use std::sync::Arc;
use winit::window::Window;

pub const QUAD_WGSL_SHADER: &str = r#"
struct Viewport {
    size: vec2<f32>,
    _pad: vec2<f32>,
};

struct QuadInstance {
    rect: vec4<f32>,         // x, y, w, h (logical pts)
    color: vec4<f32>,        // fill rgba (or ring track color when mode == 1)
    border_color: vec4<f32>, // border rgba (or ring progress arc color when mode == 1)
    clip_rect: vec4<f32>,    // x, y, w, h
    params: vec2<f32>,       // x = corner radius, y = border/stroke width
    ring_params: vec2<f32>,  // x = mode, y = progress (0..1)
};

struct QuadOut {
    @builtin(position) position: vec4<f32>,
    @location(0) local_pos: vec2<f32>,
    @location(1) rect_size: vec2<f32>,
    @location(2) screen_pos: vec2<f32>,
    @location(3) color: vec4<f32>,
    @location(4) border_color: vec4<f32>,
    @location(5) clip_rect: vec4<f32>,
    @location(6) style_params: vec4<f32>, // radius, border_width, mode, progress
};

@group(0) @binding(0) var<uniform> vp: Viewport;
@group(0) @binding(1) var<storage, read> quad_instances: array<QuadInstance>;

@vertex
fn quad_vertex(
    @builtin(vertex_index) vid: u32,
    @builtin(instance_index) iid: u32,
) -> QuadOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(0.0, 1.0),
        vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0), vec2<f32>(0.0, 1.0),
    );
    let inst = quad_instances[iid];
    let uv = corners[vid];
    let pos = inst.rect.xy + uv * inst.rect.zw;
    let ndc = vec2<f32>(
        (pos.x / vp.size.x) * 2.0 - 1.0,
        1.0 - (pos.y / vp.size.y) * 2.0,
    );

    var out: QuadOut;
    out.position = vec4<f32>(ndc, 0.0, 1.0);
    out.local_pos = uv * inst.rect.zw;
    out.rect_size = inst.rect.zw;
    out.screen_pos = pos;
    out.color = inst.color;
    out.border_color = inst.border_color;
    out.clip_rect = inst.clip_rect;
    out.style_params = vec4<f32>(inst.params.x, inst.params.y, inst.ring_params.x, inst.ring_params.y);
    return out;
}

fn sd_rounded_box(p: vec2<f32>, b: vec2<f32>, r: f32) -> f32 {
    let q = abs(p) - b + vec2<f32>(r, r);
    return min(max(q.x, q.y), 0.0) + length(max(q, vec2<f32>(0.0, 0.0))) - r;
}

fn sd_squircle(p: vec2<f32>, b: vec2<f32>, n: f32) -> f32 {
    let nb = max(b, vec2<f32>(0.001, 0.001));
    let q = abs(p) / nb;
    let qx = pow(max(q.x, 1e-5), n);
    let qy = pow(max(q.y, 1e-5), n);
    let sum = qx + qy;
    let v = pow(sum, 1.0 / n);
    let grad = vec2<f32>(
        pow(max(q.x, 1e-5), n - 1.0) / nb.x,
        pow(max(q.y, 1e-5), n - 1.0) / nb.y,
    ) * pow(max(sum, 1e-6), (1.0 / n) - 1.0);
    return (v - 1.0) / max(length(grad), 1e-4);
}

@fragment
fn quad_fragment(in: QuadOut) -> @location(0) vec4<f32> {
    if (in.clip_rect.z >= 0.0) {
        if (in.screen_pos.x < in.clip_rect.x ||
            in.screen_pos.y < in.clip_rect.y ||
            in.screen_pos.x > in.clip_rect.x + in.clip_rect.z ||
            in.screen_pos.y > in.clip_rect.y + in.clip_rect.w) {
            discard;
        }
    }

    let radius = in.style_params.x;
    let border_width = in.style_params.y;
    let mode = in.style_params.z;
    let progress = in.style_params.w;

    let half_size = in.rect_size * 0.5;
    let p = in.local_pos - half_size;

    // Mode 6: Orbital arc segment with round caps (mirrors the MSL path).
    // radius = start angle (rad, clockwise from 12 o'clock), progress = sweep (rad), border_width = stroke.
    if (mode > 5.5) {
        let stroke = max(border_width, 0.5);
        let arc_r = half_size.x - stroke * 0.5 - 1.0;
        let a0 = radius;
        let sweep = clamp(progress, 0.0, 6.28318530718);
        let theta = atan2(p.x, -p.y);
        var delta = theta - a0;
        delta = delta - 6.28318530718 * floor(delta / 6.28318530718);
        var d: f32;
        if (delta <= sweep) {
            d = abs(length(p) - arc_r) - stroke * 0.5;
        } else {
            let a1 = a0 + sweep;
            let e0 = arc_r * vec2<f32>(sin(a0), -cos(a0));
            let e1 = arc_r * vec2<f32>(sin(a1), -cos(a1));
            d = min(length(p - e0), length(p - e1)) - stroke * 0.5;
        }
        let arc_alpha = 1.0 - smoothstep(-0.6, 0.6, d);
        if (arc_alpha <= 0.001) {
            discard;
        }
        var col = in.color;
        col.a = col.a * arc_alpha;
        return col;
    }

    // Mode 5: Top-rounded open-bottom Folder Tab
    if (mode > 4.5) {
        let r_top = min(radius, min(half_size.x, half_size.y));
        let r_eff = select(0.0, r_top, p.y < 0.0);
        let q = abs(p) - half_size + vec2<f32>(r_eff, r_eff);
        let d = min(max(q.x, q.y), 0.0) + length(max(q, vec2<f32>(0.0, 0.0))) - r_eff;

        let aa = 0.65;
        let outer_alpha = 1.0 - smoothstep(-aa, aa, d);
        if (outer_alpha <= 0.001) {
            discard;
        }

        var col = in.color;
        if (border_width > 0.0 && in.border_color.a > 0.001) {
            let open_bottom = progress > 0.5;
            var inner_d = d + border_width;
            if (open_bottom && p.y > half_size.y - border_width - 1.5 && abs(p.x) < half_size.x - border_width) {
                inner_d = -10.0;
            }
            let border_t = smoothstep(-aa, aa, inner_d);
            col = mix(in.color, in.border_color, border_t);
        }
        col.a = col.a * outer_alpha;
        return col;
    }

    // Mode 2 & 3: Apple continuous-corner squircle (mode 3 adds animated loading border)
    if (mode > 1.5) {
        let d = sd_squircle(p, half_size, 4.6);
        let aa = 0.65;
        let outer_alpha = 1.0 - smoothstep(-aa, aa, d);
        if (outer_alpha <= 0.001) {
            discard;
        }

        let stroke = max(border_width, 1.0);
        let inner_d = d + stroke;
        let border_t = smoothstep(-aa, aa, inner_d);

        if (mode > 2.5) {
            var angle = atan2(p.x, -p.y);
            if (angle < 0.0) {
                angle = angle + 6.28318530718;
            }
            let frac_a = angle / 6.28318530718;
            let phase = fract(progress);

            let behind = fract(phase - frac_a);
            let tail = pow(clamp(1.0 - behind / 0.48, 0.0, 1.0), 1.85);
            let head_cap = smoothstep(0.0, 0.018, behind);
            let head_spark = exp(-pow(behind / 0.035, 2.0)) * 0.45;
            let comet = clamp(tail * head_cap + head_spark, 0.0, 1.0);

            let opp_behind = fract(phase + 0.5 - frac_a);
            let opp_tail = pow(clamp(1.0 - opp_behind / 0.24, 0.0, 1.0), 2.2) * 0.22;
            let sweep = clamp(comet + opp_tail, 0.0, 1.0);

            let breath = 0.5 + 0.5 * sin(phase * 6.28318530718);

            var fill_col = in.color;
            let fill_rgb = mix(fill_col.rgb, in.border_color.rgb, 0.05 + 0.055 * breath);
            fill_col = vec4<f32>(fill_rgb, max(fill_col.a, 0.94));

            let track_col = vec4<f32>(in.border_color.rgb * 0.42, 0.34);
            let head_col = vec4<f32>(mix(in.border_color.rgb, vec3<f32>(1.0, 1.0, 1.0), 0.32 * comet), 0.98);
            let edge_col = mix(track_col, head_col, sweep);

            var col = mix(fill_col, edge_col, border_t);
            col.a = col.a * outer_alpha;
            return col;
        }

        var col = in.color;
        if (border_width > 0.0 && in.border_color.a > 0.001) {
            col = mix(in.color, in.border_color, border_t);
        }
        col.a = col.a * outer_alpha;
        return col;
    }

    // Mode 1: Circular progress ring (clockwise from 12 o'clock)
    if (mode > 0.5) {
        let outer_r = min(half_size.x, half_size.y);
        let stroke = max(border_width, 1.0);
        let mid_r = outer_r - stroke * 0.5;
        let dist = abs(length(p) - mid_r) - stroke * 0.5;
        let aa = 0.6;
        let ring_alpha = 1.0 - smoothstep(-aa, aa, dist);
        if (ring_alpha <= 0.001) {
            discard;
        }

        var angle = atan2(p.x, -p.y);
        if (angle < 0.0) {
            angle = angle + 6.28318530718;
        }
        let frac_a = angle / 6.28318530718;
        let prog = clamp(progress, 0.0, 1.0);

        var col = in.color;
        if (prog >= 0.999) {
            col = in.border_color;
        } else if (prog > 0.001) {
            let edge = 0.012;
            let in_arc = 1.0 - smoothstep(prog - edge, prog + edge, frac_a);
            col = mix(in.color, in.border_color, in_arc);
        }
        col.a = col.a * ring_alpha;
        return col;
    }

    // Mode 0: Standard rounded rectangle
    let r = min(radius, min(half_size.x, half_size.y));
    let d = sd_rounded_box(p, half_size, r);

    let aa = 0.65;
    let outer_alpha = 1.0 - smoothstep(-aa, aa, d);
    if (outer_alpha <= 0.001) {
        discard;
    }

    var col = in.color;
    if (border_width > 0.0 && in.border_color.a > 0.001) {
        let inner_d = d + border_width;
        let border_t = smoothstep(-aa, aa, inner_d);
        col = mix(in.color, in.border_color, border_t);
    }
    col.a = col.a * outer_alpha;
    return col;
}
"#;

pub const GLYPH_WGSL_SHADER: &str = r#"
struct Viewport {
    size: vec2<f32>,
    _pad: vec2<f32>,
};

struct GlyphInstance {
    rect: vec4<f32>,
    uv: vec4<f32>,
    color: vec4<f32>,
    clip_rect: vec4<f32>,
};

struct GlyphOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) screen_pos: vec2<f32>,
    @location(2) color: vec4<f32>,
    @location(3) clip_rect: vec4<f32>,
};

@group(0) @binding(0) var<uniform> vp: Viewport;
@group(0) @binding(1) var<storage, read> glyph_instances: array<GlyphInstance>;
@group(1) @binding(0) var atlas_tex: texture_2d<f32>;
@group(1) @binding(1) var atlas_sampler: sampler;

@vertex
fn glyph_vertex(
    @builtin(vertex_index) vid: u32,
    @builtin(instance_index) iid: u32,
) -> GlyphOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(0.0, 1.0),
        vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0), vec2<f32>(0.0, 1.0),
    );
    let inst = glyph_instances[iid];
    let c = corners[vid];
    let pos = inst.rect.xy + c * inst.rect.zw;
    let ndc = vec2<f32>(
        (pos.x / vp.size.x) * 2.0 - 1.0,
        1.0 - (pos.y / vp.size.y) * 2.0,
    );

    var out: GlyphOut;
    out.position = vec4<f32>(ndc, 0.0, 1.0);
    out.uv = inst.uv.xy + c * inst.uv.zw;
    out.screen_pos = pos;
    out.color = inst.color;
    out.clip_rect = inst.clip_rect;
    return out;
}

@fragment
fn glyph_fragment(in: GlyphOut) -> @location(0) vec4<f32> {
    if (in.clip_rect.z >= 0.0) {
        if (in.screen_pos.x < in.clip_rect.x ||
            in.screen_pos.y < in.clip_rect.y ||
            in.screen_pos.x > in.clip_rect.x + in.clip_rect.z ||
            in.screen_pos.y > in.clip_rect.y + in.clip_rect.w) {
            discard;
        }
    }
    let cov = textureSample(atlas_tex, atlas_sampler, in.uv).r;
    if (cov <= 0.004) {
        discard;
    }
    return vec4<f32>(in.color.rgb, in.color.a * cov);
}

// Colour glyphs (emoji): premultiplied RGBA sampled directly; only the foreground alpha applies.
@fragment
fn color_glyph_fragment(in: GlyphOut) -> @location(0) vec4<f32> {
    if (in.clip_rect.z >= 0.0) {
        if (in.screen_pos.x < in.clip_rect.x ||
            in.screen_pos.y < in.clip_rect.y ||
            in.screen_pos.x > in.clip_rect.x + in.clip_rect.z ||
            in.screen_pos.y > in.clip_rect.y + in.clip_rect.w) {
            discard;
        }
    }
    let tex = textureSample(atlas_tex, atlas_sampler, in.uv);
    if (tex.a <= 0.004) {
        discard;
    }
    return tex * in.color.a;
}

@fragment
fn icon_fragment(in: GlyphOut) -> @location(0) vec4<f32> {
    if (in.clip_rect.z >= 0.0) {
        if (in.screen_pos.x < in.clip_rect.x ||
            in.screen_pos.y < in.clip_rect.y ||
            in.screen_pos.x > in.clip_rect.x + in.clip_rect.z ||
            in.screen_pos.y > in.clip_rect.y + in.clip_rect.w) {
            discard;
        }
    }
    let tex = textureSample(atlas_tex, atlas_sampler, in.uv);
    if (tex.a <= 0.004) {
        discard;
    }
    return vec4<f32>(tex.rgb * in.color.rgb * in.color.a, tex.a * in.color.a);
}
"#;

pub struct WgpuRenderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    surface: wgpu::Surface<'static>,
    surface_config: wgpu::SurfaceConfiguration,
    quad_pipeline: wgpu::RenderPipeline,
    glyph_pipeline: wgpu::RenderPipeline,
    icon_pipeline: wgpu::RenderPipeline,
    color_glyph_pipeline: wgpu::RenderPipeline,
    quad_bind_group_layout: wgpu::BindGroupLayout,
    glyph_bind_group_layout: wgpu::BindGroupLayout,
    viewport_buf: wgpu::Buffer,
    quad_buf: wgpu::Buffer,
    quad_cap: usize,
    quad_bind_group: wgpu::BindGroup,
    glyph_buf: wgpu::Buffer,
    glyph_cap: usize,
    glyph_bind_group: wgpu::BindGroup,
    icon_buf: wgpu::Buffer,
    icon_cap: usize,
    icon_bind_group: wgpu::BindGroup,
    color_buf: wgpu::Buffer,
    color_cap: usize,
    color_bind_group: wgpu::BindGroup,
    atlas_texture: wgpu::Texture,
    atlas_tex_bind_group: wgpu::BindGroup,
    color_atlas_texture: wgpu::Texture,
    color_tex_bind_group: wgpu::BindGroup,
    icon_tex_bind_group: wgpu::BindGroup,
    pub atlas: GlyphAtlas,
    pub icons: IconAtlas,
    font_family: String,
    font_size: f32,
    logical_size: (f32, f32),
    scale: f32,
    /// Used to request a rebuild frame after a glyph-atlas overflow reset.
    window: Arc<Window>,
}

impl WgpuRenderer {
    pub fn new(window: Arc<Window>, font_family: &str, font_size: f32) -> Result<Self, String> {
        let window_handle = Arc::clone(&window);
        let scale = (window.scale_factor() as f32).max(1.0);
        let inner = window.inner_size();
        let phys_w = inner.width.max(1);
        let phys_h = inner.height.max(1);
        let logical_w = (phys_w as f32 / scale).max(1.0);
        let logical_h = (phys_h as f32 / scale).max(1.0);

        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let surface = instance
            .create_surface(window)
            .map_err(|e| format!("failed to create wgpu surface: {e}"))?;

        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
            apply_limit_buckets: false,
        }))
        .map_err(|e| format!("no compatible GPU adapter found: {e}"))?;

        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("rulo-wgpu-device"),
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::downlevel_defaults().using_resolution(adapter.limits()),
            ..Default::default()
        }))
        .map_err(|e| format!("failed to request wgpu device: {e}"))?;

        let caps = surface.get_capabilities(&adapter);
        // Prefer non-sRGB BGRA8/RGBA8 to match MetalRenderer's linear-passthrough sRGB UI palette.
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|f| matches!(f, wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Rgba8Unorm))
            .or_else(|| {
                caps.formats
                    .iter()
                    .copied()
                    .find(|f| !matches!(f, wgpu::TextureFormat::Bgra8UnormSrgb | wgpu::TextureFormat::Rgba8UnormSrgb))
            })
            .or_else(|| caps.formats.first().copied())
            .ok_or_else(|| "surface reported no supported formats".to_string())?;

        let present_mode = if caps.present_modes.contains(&wgpu::PresentMode::Fifo) {
            wgpu::PresentMode::Fifo
        } else {
            caps.present_modes[0]
        };

        let mut surface_config = surface
            .get_default_config(&adapter, phys_w, phys_h)
            .ok_or_else(|| "surface is not compatible with GPU adapter".to_string())?;
        surface_config.format = format;
        surface_config.present_mode = present_mode;
        surface_config.desired_maximum_frame_latency = 2;
        surface_config.view_formats = vec![];
        surface.configure(&device, &surface_config);

        let quad_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("rulo-wgsl-quad"),
            source: wgpu::ShaderSource::Wgsl(QUAD_WGSL_SHADER.into()),
        });
        let glyph_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("rulo-wgsl-glyph"),
            source: wgpu::ShaderSource::Wgsl(GLYPH_WGSL_SHADER.into()),
        });

        let instance_bgl = |label: &'static str| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some(label),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::VERTEX,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::VERTEX,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Storage { read_only: true },
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                ],
            })
        };

        let quad_bind_group_layout = instance_bgl("quad-bgl");
        let glyph_bind_group_layout = instance_bgl("glyph-bgl");
        let tex_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("atlas-tex-bgl"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                        count: None,
                    },
                ],
            });

        let quad_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("quad-pipeline-layout"),
            bind_group_layouts: &[Some(&quad_bind_group_layout)],
            immediate_size: 0,
        });
        let glyph_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("glyph-pipeline-layout"),
            bind_group_layouts: &[Some(&glyph_bind_group_layout), Some(&tex_bind_group_layout)],
            immediate_size: 0,
        });

        let quad_pipeline = build_wgpu_pipeline(
            &device,
            &quad_layout,
            &quad_shader,
            "quad_vertex",
            "quad_fragment",
            format,
            false,
        );
        let glyph_pipeline = build_wgpu_pipeline(
            &device,
            &glyph_layout,
            &glyph_shader,
            "glyph_vertex",
            "glyph_fragment",
            format,
            false,
        );
        let icon_pipeline = build_wgpu_pipeline(
            &device,
            &glyph_layout,
            &glyph_shader,
            "glyph_vertex",
            "icon_fragment",
            format,
            true,
        );

        let color_glyph_pipeline = build_wgpu_pipeline(
            &device,
            &glyph_layout,
            &glyph_shader,
            "glyph_vertex",
            "color_glyph_fragment",
            format,
            true,
        );

        let viewport_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("viewport-uniform"),
            size: std::mem::size_of::<ViewportUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let initial_cap = 64 * 1024;
        let make_storage = |label: &'static str, size: usize| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: size as u64,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };

        let quad_buf = make_storage("quad-instances", initial_cap);
        let glyph_buf = make_storage("glyph-instances", initial_cap);
        let icon_buf = make_storage("icon-instances", initial_cap);
        let color_buf = make_storage("color-glyph-instances", initial_cap);

        let quad_bind_group =
            make_instance_bg(&device, &quad_bind_group_layout, &viewport_buf, &quad_buf);
        let glyph_bind_group =
            make_instance_bg(&device, &glyph_bind_group_layout, &viewport_buf, &glyph_buf);
        let icon_bind_group =
            make_instance_bg(&device, &glyph_bind_group_layout, &viewport_buf, &icon_buf);

        let color_bind_group =
            make_instance_bg(&device, &glyph_bind_group_layout, &viewport_buf, &color_buf);

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("atlas-linear-sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        let atlas_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("glyph-atlas-r8"),
            size: wgpu::Extent3d {
                width: ATLAS_SIZE as u32,
                height: ATLAS_SIZE as u32,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let atlas_view = atlas_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let atlas_tex_bind_group =
            make_tex_bg(&device, &tex_bind_group_layout, &atlas_view, &sampler);

        let color_atlas_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("color-glyph-atlas-rgba8"),
            size: wgpu::Extent3d {
                width: COLOR_ATLAS_SIZE as u32,
                height: COLOR_ATLAS_SIZE as u32,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let color_atlas_view =
            color_atlas_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let color_tex_bind_group =
            make_tex_bg(&device, &tex_bind_group_layout, &color_atlas_view, &sampler);

        let mut icons = IconAtlas::build();
        let icon_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("icon-atlas-rgba8"),
            size: wgpu::Extent3d {
                width: ICON_ATLAS_SIZE as u32,
                height: ICON_ATLAS_SIZE as u32,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &icon_texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            icons.pixels(),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some((ICON_ATLAS_SIZE * 4) as u32),
                rows_per_image: Some(ICON_ATLAS_SIZE as u32),
            },
            wgpu::Extent3d {
                width: ICON_ATLAS_SIZE as u32,
                height: ICON_ATLAS_SIZE as u32,
                depth_or_array_layers: 1,
            },
        );
        icons.release_cpu_pixels();
        let icon_view = icon_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let icon_tex_bind_group =
            make_tex_bg(&device, &tex_bind_group_layout, &icon_view, &sampler);

        let atlas = GlyphAtlas::new(scale, font_family, font_size);

        Ok(Self {
            device,
            queue,
            surface,
            surface_config,
            quad_pipeline,
            glyph_pipeline,
            icon_pipeline,
            color_glyph_pipeline,
            quad_bind_group_layout,
            glyph_bind_group_layout,
            viewport_buf,
            quad_buf,
            quad_cap: initial_cap,
            quad_bind_group,
            glyph_buf,
            glyph_cap: initial_cap,
            glyph_bind_group,
            icon_buf,
            icon_cap: initial_cap,
            icon_bind_group,
            color_buf,
            color_cap: initial_cap,
            color_bind_group,
            atlas_texture,
            atlas_tex_bind_group,
            color_atlas_texture,
            color_tex_bind_group,
            icon_tex_bind_group,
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
        self.surface_config.width = w;
        self.surface_config.height = h;
        self.surface.configure(&self.device, &self.surface_config);
    }

    pub fn logical_size(&self) -> (f32, f32) {
        self.logical_size
    }

    pub fn sample_gpu_metrics(&mut self, _elapsed_secs: f64) -> (f32, u64) {
        // Approximate active VRAM footprint (glyph atlas + icon atlas + instance buffers).
        let vram = (ATLAS_SIZE * ATLAS_SIZE
            + COLOR_ATLAS_SIZE * COLOR_ATLAS_SIZE * 4
            + ICON_ATLAS_SIZE * ICON_ATLAS_SIZE * 4
            + self.quad_cap
            + self.glyph_cap
            + self.color_cap
            + self.icon_cap) as u64;
        (0.0, vram)
    }

    pub fn render(&mut self, draw_list: &DrawList, clear: Rgba) {
        if self.atlas.take_needs_clear() {
            let chunk_rows = 64usize;
            let zeros = vec![0u8; ATLAS_SIZE * chunk_rows];
            let mut y = 0usize;
            while y < ATLAS_SIZE {
                let h = chunk_rows.min(ATLAS_SIZE - y);
                self.queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &self.atlas_texture,
                        mip_level: 0,
                        origin: wgpu::Origin3d {
                            x: 0,
                            y: y as u32,
                            z: 0,
                        },
                        aspect: wgpu::TextureAspect::All,
                    },
                    &zeros[..ATLAS_SIZE * h],
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(ATLAS_SIZE as u32),
                        rows_per_image: Some(h as u32),
                    },
                    wgpu::Extent3d {
                        width: ATLAS_SIZE as u32,
                        height: h as u32,
                        depth_or_array_layers: 1,
                    },
                );
                y += h;
            }
        }

        for up in self.atlas.drain_pending_uploads() {
            self.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.atlas_texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: up.x as u32,
                        y: up.y as u32,
                        z: 0,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                &up.pixels,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(up.w as u32),
                    rows_per_image: Some(up.h as u32),
                },
                wgpu::Extent3d {
                    width: up.w as u32,
                    height: up.h as u32,
                    depth_or_array_layers: 1,
                },
            );
        }

        if self.atlas.take_needs_clear_color() {
            let chunk_rows = 64usize;
            let zeros = vec![0u8; COLOR_ATLAS_SIZE * 4 * chunk_rows];
            let mut y = 0usize;
            while y < COLOR_ATLAS_SIZE {
                let h = chunk_rows.min(COLOR_ATLAS_SIZE - y);
                self.queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &self.color_atlas_texture,
                        mip_level: 0,
                        origin: wgpu::Origin3d {
                            x: 0,
                            y: y as u32,
                            z: 0,
                        },
                        aspect: wgpu::TextureAspect::All,
                    },
                    &zeros[..COLOR_ATLAS_SIZE * 4 * h],
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some((COLOR_ATLAS_SIZE * 4) as u32),
                        rows_per_image: Some(h as u32),
                    },
                    wgpu::Extent3d {
                        width: COLOR_ATLAS_SIZE as u32,
                        height: h as u32,
                        depth_or_array_layers: 1,
                    },
                );
                y += h;
            }
        }
        for up in self.atlas.drain_pending_color_uploads() {
            self.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.color_atlas_texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: up.x as u32,
                        y: up.y as u32,
                        z: 0,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                &up.pixels,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some((up.w * 4) as u32),
                    rows_per_image: Some(up.h as u32),
                },
                wgpu::Extent3d {
                    width: up.w as u32,
                    height: up.h as u32,
                    depth_or_array_layers: 1,
                },
            );
        }

        let mut suboptimal = false;
        let frame = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(tex) => tex,
            wgpu::CurrentSurfaceTexture::Suboptimal(tex) => {
                // Draw into this frame and present it first; reconfigure afterwards.
                suboptimal = true;
                tex
            }
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                self.surface.configure(&self.device, &self.surface_config);
                return;
            }
            wgpu::CurrentSurfaceTexture::Timeout
            | wgpu::CurrentSurfaceTexture::Occluded
            | wgpu::CurrentSurfaceTexture::Validation => return,
        };

        let vp = ViewportUniform {
            size: [self.logical_size.0, self.logical_size.1],
            _pad: [0.0, 0.0],
        };
        self.queue
            .write_buffer(&self.viewport_buf, 0, bytemuck::bytes_of(&vp));

        let quads_bytes: &[u8] = bytemuck::cast_slice(&draw_list.quads);
        if !quads_bytes.is_empty() {
            if quads_bytes.len() > self.quad_cap {
                self.quad_cap = quads_bytes.len().next_power_of_two().max(64 * 1024);
                self.quad_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("quad-instances"),
                    size: self.quad_cap as u64,
                    usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                self.quad_bind_group = make_instance_bg(
                    &self.device,
                    &self.quad_bind_group_layout,
                    &self.viewport_buf,
                    &self.quad_buf,
                );
            }
            self.queue.write_buffer(&self.quad_buf, 0, quads_bytes);
        }

        let glyphs_bytes: &[u8] = bytemuck::cast_slice(&draw_list.glyphs);
        if !glyphs_bytes.is_empty() {
            if glyphs_bytes.len() > self.glyph_cap {
                self.glyph_cap = glyphs_bytes.len().next_power_of_two().max(64 * 1024);
                self.glyph_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("glyph-instances"),
                    size: self.glyph_cap as u64,
                    usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                self.glyph_bind_group = make_instance_bg(
                    &self.device,
                    &self.glyph_bind_group_layout,
                    &self.viewport_buf,
                    &self.glyph_buf,
                );
            }
            self.queue.write_buffer(&self.glyph_buf, 0, glyphs_bytes);
        }

        let color_bytes: &[u8] = bytemuck::cast_slice(&draw_list.color_glyphs);
        if !color_bytes.is_empty() {
            if color_bytes.len() > self.color_cap {
                self.color_cap = color_bytes.len().next_power_of_two().max(64 * 1024);
                self.color_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("color-glyph-instances"),
                    size: self.color_cap as u64,
                    usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                self.color_bind_group = make_instance_bg(
                    &self.device,
                    &self.glyph_bind_group_layout,
                    &self.viewport_buf,
                    &self.color_buf,
                );
            }
            self.queue.write_buffer(&self.color_buf, 0, color_bytes);
        }

        let icons_bytes: &[u8] = bytemuck::cast_slice(&draw_list.icons);
        if !icons_bytes.is_empty() {
            if icons_bytes.len() > self.icon_cap {
                self.icon_cap = icons_bytes.len().next_power_of_two().max(64 * 1024);
                self.icon_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("icon-instances"),
                    size: self.icon_cap as u64,
                    usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                self.icon_bind_group = make_instance_bg(
                    &self.device,
                    &self.glyph_bind_group_layout,
                    &self.viewport_buf,
                    &self.icon_buf,
                );
            }
            self.queue.write_buffer(&self.icon_buf, 0, icons_bytes);
        }

        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("rulo-frame-encoder"),
            });

        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("rulo-main-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: clear.r as f64,
                            g: clear.g as f64,
                            b: clear.b as f64,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });

            let mut active_kind: Option<DrawBatchKind> = None;
            for op in &draw_list.ops {
                if op.len == 0 {
                    continue;
                }
                if active_kind != Some(op.kind) {
                    active_kind = Some(op.kind);
                    match op.kind {
                        DrawBatchKind::Quads => {
                            pass.set_pipeline(&self.quad_pipeline);
                            pass.set_bind_group(0, &self.quad_bind_group, &[]);
                        }
                        DrawBatchKind::Glyphs => {
                            pass.set_pipeline(&self.glyph_pipeline);
                            pass.set_bind_group(0, &self.glyph_bind_group, &[]);
                            pass.set_bind_group(1, &self.atlas_tex_bind_group, &[]);
                        }
                        DrawBatchKind::ColorGlyphs => {
                            pass.set_pipeline(&self.color_glyph_pipeline);
                            pass.set_bind_group(0, &self.color_bind_group, &[]);
                            pass.set_bind_group(1, &self.color_tex_bind_group, &[]);
                        }
                        DrawBatchKind::Icons => {
                            pass.set_pipeline(&self.icon_pipeline);
                            pass.set_bind_group(0, &self.icon_bind_group, &[]);
                            pass.set_bind_group(1, &self.icon_tex_bind_group, &[]);
                        }
                    }
                }
                let start = op.start as u32;
                let end = (op.start + op.len) as u32;
                pass.draw(0..6, start..end);
            }
        }

        self.queue.submit(Some(encoder.finish()));
        self.queue.present(frame);
        if suboptimal {
            self.surface.configure(&self.device, &self.surface_config);
        }
        // A glyph atlas filled up during this frame: it was drawn without the overflowing glyphs
        // and the atlases were reset; rebuild the frame with everything re-rasterized.
        if self.atlas.finish_frame() {
            self.window.request_redraw();
        }
    }
}

fn make_instance_bg(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    viewport_buf: &wgpu::Buffer,
    instance_buf: &wgpu::Buffer,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("instance-bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: viewport_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: instance_buf.as_entire_binding(),
            },
        ],
    })
}

fn make_tex_bg(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    view: &wgpu::TextureView,
    sampler: &wgpu::Sampler,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("atlas-tex-bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    })
}

fn build_wgpu_pipeline(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    vert_entry: &str,
    frag_entry: &str,
    format: wgpu::TextureFormat,
    premultiplied: bool,
) -> wgpu::RenderPipeline {
    let blend = wgpu::BlendState {
        color: wgpu::BlendComponent {
            src_factor: if premultiplied {
                wgpu::BlendFactor::One
            } else {
                wgpu::BlendFactor::SrcAlpha
            },
            dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
            operation: wgpu::BlendOperation::Add,
        },
        alpha: wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
            operation: wgpu::BlendOperation::Add,
        },
    };

    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(frag_entry),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some(vert_entry),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[],
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(frag_entry),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(blend),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wgsl_shader_compiles_cleanly_on_gpu_or_validates_syntax() {
        // Ensure struct layouts match WGSL alignment requirements exactly.
        assert_eq!(std::mem::size_of::<ViewportUniform>(), 16);
        assert_eq!(std::mem::size_of::<QuadInstance>(), 80);
        assert_eq!(std::mem::size_of::<GlyphInstance>(), 64);

        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        if let Ok(adapter) = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            compatible_surface: None,
            force_fallback_adapter: false,
            apply_limit_buckets: false,
        })) {
            if let Ok((device, _queue)) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                label: Some("wgsl-test-device"),
                ..Default::default()
            })) {
                let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
                let quad_mod = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some("rulo-wgsl-quad-test"),
                    source: wgpu::ShaderSource::Wgsl(QUAD_WGSL_SHADER.into()),
                });
                let glyph_mod = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some("rulo-wgsl-glyph-test"),
                    source: wgpu::ShaderSource::Wgsl(GLYPH_WGSL_SHADER.into()),
                });
                let q_info = pollster::block_on(quad_mod.get_compilation_info());
                for m in &q_info.messages {
                    assert!(
                        m.message_type != wgpu::CompilationMessageType::Error,
                        "QUAD WGSL error: {}",
                        m.message
                    );
                }
                let g_info = pollster::block_on(glyph_mod.get_compilation_info());
                for m in &g_info.messages {
                    assert!(
                        m.message_type != wgpu::CompilationMessageType::Error,
                        "GLYPH WGSL error: {}",
                        m.message
                    );
                }
                let err = pollster::block_on(scope.pop());
                assert!(err.is_none(), "wgpu validation error: {err:?}");
            }
        }
    }
}
