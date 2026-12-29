//! Cross-platform `wgpu` GPU renderer (Vulkan on Linux, DirectX 12 on Windows 11, Metal when
//! opt-in via `--features wgpu-backend` on macOS).
//!
//! Renders the exact same platform-agnostic `DrawList` (all 6 SDF quad modes, R8Unorm glyph atlas,
//! and premultiplied RGBA8 SVG icon atlas) with pixel-accurate parity against `MetalRenderer`.

use crate::glyphs::{ATLAS_SIZE, COLOR_ATLAS_SIZE, GlyphAtlas};
use crate::icons::{ICON_ATLAS_SIZE, IconAtlas};
use crate::renderer::{DrawBatchKind, DrawList, ViewportUniform};
use rulo_core::Rgba;
use std::sync::Arc;
use winit::window::Window;

use crate::shaders::QUAD_WGSL as QUAD_WGSL_SHADER;

use crate::shaders::GLYPH_WGSL as GLYPH_WGSL_SHADER;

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
    tex_bind_group_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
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
    preview_buf: wgpu::Buffer,
    preview_cap: usize,
    preview_bind_group: wgpu::BindGroup,
    atlas_texture: wgpu::Texture,
    atlas_tex_bind_group: wgpu::BindGroup,
    color_atlas_texture: wgpu::Texture,
    color_tex_bind_group: wgpu::BindGroup,
    icon_tex_bind_group: wgpu::BindGroup,
    preview_tex_bind_group: Option<wgpu::BindGroup>,
    preview_texture_key: u64,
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
            power_preference: wgpu::PowerPreference::LowPower,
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
            .find(|f| {
                matches!(
                    f,
                    wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Rgba8Unorm
                )
            })
            .or_else(|| {
                caps.formats.iter().copied().find(|f| {
                    !matches!(
                        f,
                        wgpu::TextureFormat::Bgra8UnormSrgb | wgpu::TextureFormat::Rgba8UnormSrgb
                    )
                })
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
        let preview_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("preview-image-instances"),
            size: 1024,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let preview_bind_group = make_instance_bg(
            &device,
            &glyph_bind_group_layout,
            &viewport_buf,
            &preview_buf,
        );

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
            tex_bind_group_layout,
            sampler,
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
            preview_buf,
            preview_cap: 1024,
            preview_bind_group,
            atlas_texture,
            atlas_tex_bind_group,
            color_atlas_texture,
            color_tex_bind_group,
            icon_tex_bind_group,
            preview_tex_bind_group: None,
            preview_texture_key: 0,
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
        let scale_changed = (scale - self.scale).abs() > 0.05;
        if scale_changed {
            self.scale = scale;
            self.atlas = GlyphAtlas::new(scale, &self.font_family, self.font_size);
        }
        if phys_w == 0 || phys_h == 0 {
            return;
        }
        let size_changed =
            phys_w != self.surface_config.width || phys_h != self.surface_config.height;
        self.logical_size = (phys_w as f32 / self.scale, phys_h as f32 / self.scale);
        if size_changed || scale_changed {
            self.surface_config.width = phys_w;
            self.surface_config.height = phys_h;
            self.surface.configure(&self.device, &self.surface_config);
        }
    }

    pub fn set_high_refresh(&mut self, high_refresh: bool) {
        let latency = if high_refresh { 3 } else { 2 };
        if self.surface_config.desired_maximum_frame_latency != latency {
            self.surface_config.desired_maximum_frame_latency = latency;
            self.surface.configure(&self.device, &self.surface_config);
        }
    }

    pub fn logical_size(&self) -> (f32, f32) {
        self.logical_size
    }

    pub fn set_preview_image(&mut self, key: u64, width: u32, height: u32, pixels: &[u8]) {
        if key == 0 || width == 0 || height == 0 {
            self.clear_preview_image();
            return;
        }
        if self.preview_texture_key == key && self.preview_tex_bind_group.is_some() {
            return;
        }
        let expected = (width as usize)
            .saturating_mul(height as usize)
            .saturating_mul(4);
        if pixels.len() < expected {
            return;
        }
        let tex = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("preview-image-rgba8"),
            size: wgpu::Extent3d {
                width,
                height,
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
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &pixels[..expected],
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 4),
                rows_per_image: Some(height),
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
        self.preview_tex_bind_group = Some(make_tex_bg(
            &self.device,
            &self.tex_bind_group_layout,
            &view,
            &self.sampler,
        ));
        self.preview_texture_key = key;
    }

    pub fn clear_preview_image(&mut self) {
        self.preview_tex_bind_group = None;
        self.preview_texture_key = 0;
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

    /// No-op: this backend presents every frame, since X11/Wayland/Windows may discard the
    /// surface contents without notice.
    pub fn invalidate(&mut self) {}

    /// Returns whether a frame went to the screen.
    pub fn render(&mut self, draw_list: &DrawList, clear: Rgba) -> bool {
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
                self.window.request_redraw();
                return false;
            }
            wgpu::CurrentSurfaceTexture::Timeout => {
                self.window.request_redraw();
                return false;
            }
            wgpu::CurrentSurfaceTexture::Occluded | wgpu::CurrentSurfaceTexture::Validation => {
                return false;
            }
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

        let preview_bytes: &[u8] = bytemuck::cast_slice(&draw_list.preview_images);
        if !preview_bytes.is_empty() {
            if preview_bytes.len() > self.preview_cap {
                self.preview_cap = preview_bytes.len().next_power_of_two().max(1024);
                self.preview_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("preview-image-instances"),
                    size: self.preview_cap as u64,
                    usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                self.preview_bind_group = make_instance_bg(
                    &self.device,
                    &self.glyph_bind_group_layout,
                    &self.viewport_buf,
                    &self.preview_buf,
                );
            }
            self.queue.write_buffer(&self.preview_buf, 0, preview_bytes);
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
                        DrawBatchKind::PreviewImage => {
                            let Some(ref bg) = self.preview_tex_bind_group else {
                                active_kind = None;
                                continue;
                            };
                            pass.set_pipeline(&self.color_glyph_pipeline);
                            pass.set_bind_group(0, &self.preview_bind_group, &[]);
                            pass.set_bind_group(1, bg, &[]);
                        }
                    }
                }
                if op.kind == DrawBatchKind::PreviewImage && self.preview_tex_bind_group.is_none() {
                    continue;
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
        true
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
    use crate::renderer::{GlyphInstance, QuadInstance};

    #[test]
    fn wgsl_shader_compiles_cleanly_on_gpu_or_validates_syntax() {
        // Ensure struct layouts match WGSL alignment requirements exactly.
        assert_eq!(std::mem::size_of::<ViewportUniform>(), 16);
        assert_eq!(std::mem::size_of::<QuadInstance>(), 80);
        assert_eq!(std::mem::size_of::<GlyphInstance>(), 64);

        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        if let Ok(adapter) =
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::LowPower,
                compatible_surface: None,
                force_fallback_adapter: false,
                apply_limit_buckets: false,
            }))
        {
            if let Ok((device, _queue)) =
                pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                    label: Some("wgsl-test-device"),
                    ..Default::default()
                }))
            {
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
