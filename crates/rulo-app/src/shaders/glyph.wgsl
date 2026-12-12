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
