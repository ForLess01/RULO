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

// Distance travelled clockwise along a rounded rectangle's outline, from the start of the top
// edge, for a point near that outline. `s` is the half length of the straight edges.
fn outline_distance(p: vec2<f32>, s: vec2<f32>, r: f32) -> f32 {
    // With square corners the entire stroke is inside the straight edges.
    // Project it onto the closest side to keep the light moving on all four.
    if (r == 0.0) {
        let edge = s - abs(p);
        if (edge.y < edge.x) {
            return select(3.0*s.x + 2.0*s.y - p.x, p.x + s.x, p.y < 0.0);
        }
        return select(4.0*s.x + 3.0*s.y - p.y, 2.0*s.x + p.y + s.y, p.x > 0.0);
    }
    let arc = 1.57079632679 * r;
    if (p.x > s.x && p.y < -s.y) {
        return 2.0 * s.x + r * atan2(p.x - s.x, -(p.y + s.y));
    }
    if (p.x > s.x && p.y > s.y) {
        return 2.0 * (s.x + s.y) + arc + r * atan2(p.y - s.y, p.x - s.x);
    }
    if (p.x < -s.x && p.y > s.y) {
        return 4.0 * s.x + 2.0 * (s.y + arc) + r * atan2(-(p.x + s.x), p.y - s.y);
    }
    if (p.x < -s.x && p.y < -s.y) {
        return 4.0 * (s.x + s.y) + 3.0 * arc + r * atan2(-(p.y + s.y), -(p.x + s.x));
    }
    if (p.y < -s.y) {
        return p.x + s.x;
    }
    if (p.x > s.x) {
        return 2.0 * s.x + arc + p.y + s.y;
    }
    if (p.y > s.y) {
        return 2.0 * (s.x + s.y + arc) + s.x - p.x;
    }
    return 4.0 * s.x + 2.0 * s.y + 3.0 * arc + s.y - p.y;
}

// Turns the hue of a colour by `a` radians.
fn turn_hue(c: vec3<f32>, a: f32) -> vec3<f32> {
    let k = vec3<f32>(0.57735, 0.57735, 0.57735);
    let turned = c * cos(a) + cross(k, c) * sin(a) + k * dot(k, c) * (1.0 - cos(a));
    return clamp(turned, vec3<f32>(0.0, 0.0, 0.0), vec3<f32>(1.0, 1.0, 1.0));
}

fn cell_noise(cell: vec2<f32>) -> f32 {
    return fract(sin(dot(cell, vec2<f32>(12.9898, 78.233))) * 43758.5453);
}

// Procedural 3D gradient noise (inspired by Apple Intelligence / AuroraGlow wave carving).
fn hash33(p: vec3<f32>) -> vec3<f32> {
    let q = vec3<f32>(
        dot(p, vec3<f32>(127.1, 311.7, 74.7)),
        dot(p, vec3<f32>(269.5, 183.3, 246.1)),
        dot(p, vec3<f32>(113.5, 271.9, 124.6)),
    );
    return vec3<f32>(-1.0, -1.0, -1.0) + 2.0 * fract(sin(q) * 43758.5453123);
}

fn grad_noise3d(p: vec3<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (vec3<f32>(3.0, 3.0, 3.0) - 2.0 * f);

    let n000 = dot(hash33(i + vec3<f32>(0.0, 0.0, 0.0)), f - vec3<f32>(0.0, 0.0, 0.0));
    let n100 = dot(hash33(i + vec3<f32>(1.0, 0.0, 0.0)), f - vec3<f32>(1.0, 0.0, 0.0));
    let n010 = dot(hash33(i + vec3<f32>(0.0, 1.0, 0.0)), f - vec3<f32>(0.0, 1.0, 0.0));
    let n110 = dot(hash33(i + vec3<f32>(1.0, 1.0, 0.0)), f - vec3<f32>(1.0, 1.0, 0.0));
    let n001 = dot(hash33(i + vec3<f32>(0.0, 0.0, 1.0)), f - vec3<f32>(0.0, 0.0, 1.0));
    let n101 = dot(hash33(i + vec3<f32>(1.0, 0.0, 1.0)), f - vec3<f32>(1.0, 0.0, 1.0));
    let n011 = dot(hash33(i + vec3<f32>(0.0, 1.0, 1.0)), f - vec3<f32>(0.0, 1.0, 1.0));
    let n111 = dot(hash33(i + vec3<f32>(1.0, 1.0, 1.0)), f - vec3<f32>(1.0, 1.0, 1.0));

    let nx00 = mix(n000, n100, u.x);
    let nx10 = mix(n010, n110, u.x);
    let nx01 = mix(n001, n101, u.x);
    let nx11 = mix(n011, n111, u.x);
    return mix(mix(nx00, nx10, u.y), mix(nx01, nx11, u.y), u.z);
}

fn fbm3d(p: vec3<f32>) -> f32 {
    return 0.62 * grad_noise3d(p) + 0.34 * grad_noise3d(p * 2.1 + vec3<f32>(7.3, 13.1, 4.7));
}

// Iterative curl-interference water caustics (adapted from paper-design/shaders water.ts).
// Uses integer harmonics of `q = tau * phase` so the caustic web loops seamlessly at phase 1.0.
fn water_caustic(uv_in: vec2<f32>, q: f32) -> f32 {
    var uv = uv_in;
    var n = vec2<f32>(0.1, 0.1);
    var acc = vec2<f32>(0.0, 0.0);
    var sc = 1.45;
    let c = cos(0.5);
    let s = sin(0.5);
    for (var j: i32 = 0; j < 5; j = j + 1) {
        uv = vec2<f32>(c * uv.x - s * uv.y, s * uv.x + c * uv.y);
        n = vec2<f32>(c * n.x - s * n.y, s * n.x + c * n.y);
        let fj = f32(j);
        let dir = select(-1.0, 1.0, (j & 1) == 0);
        let speed = (1.0 + floor(fj * 0.5)) * dir;
        let wq = uv * sc + vec2<f32>(fj * 1.7, fj * 2.3) + n + vec2<f32>(speed * q, -speed * q);
        n = n + sin(wq);
        acc = acc + cos(wq) / sc;
        sc = sc * 1.18;
    }
    let raw = clamp((acc.x + acc.y + 1.15) * 0.36, 0.0, 1.6);
    return raw * raw;
}

// Multi-band metallic chrome reflection curve (adapted from paper-design/shaders liquid-metal.ts).
fn chrome_band(stripe_p: f32, blur: f32, bump: f32, tint: f32) -> f32 {
    let c1 = 0.98;
    let c2 = 0.09;
    let b = max(blur, 0.015);
    let w0 = 0.14 * (1.0 - 0.35 * bump);
    let w1 = 0.16 * (1.0 + 0.35 * bump);
    let w2 = max(1.0 - w0 - w1, 0.2);

    var ch = mix(c2, c1, smoothstep(0.0, 2.0 * b, stripe_p));
    ch = mix(ch, c2, smoothstep(w0, w0 + 2.0 * b, stripe_p));

    let b1 = w0 + 0.40 * (1.0 - bump) * w1;
    ch = mix(ch, c1, smoothstep(b1, b1 + 2.0 * b, stripe_p));

    let b2 = w0 + 0.55 * (1.0 - bump) * w1;
    ch = mix(ch, c2, smoothstep(b2, b2 + 2.0 * b, stripe_p));

    let b3 = w0 + w1;
    ch = mix(ch, c1, smoothstep(b3, b3 + 2.0 * b, stripe_p));

    let grad_t = clamp((stripe_p - b3) / w2, 0.0, 1.0);
    let grad = mix(c1, c2, smoothstep(0.0, 1.0, grad_t));
    ch = mix(ch, grad, smoothstep(b3, b3 + 0.6 * b, stripe_p));

    // Metallic tint via gentle color-burn + lift so agent hue shines through molten chrome.
    let burned = 1.0 - min(1.0, (1.0 - ch) / max(tint, 0.12));
    return clamp(mix(ch, burned, 0.58) * (0.42 + 0.68 * tint), 0.0, 1.0);
}

// Iterative neural filament web (adapted from paper-design/shaders neuro-noise.ts).
// Uses integer harmonics of `q = tau * phase` so it loops seamlessly at phase 1.0.
fn neuro_web(uv_in: vec2<f32>, q: f32) -> f32 {
    var uv = uv_in;
    var acc = vec2<f32>(0.0, 0.0);
    var res = vec2<f32>(0.0, 0.0);
    var sc = 7.0;
    let c = cos(1.0);
    let s = sin(1.0);
    for (var j: i32 = 0; j < 11; j = j + 1) {
        uv = vec2<f32>(c * uv.x - s * uv.y, s * uv.x + c * uv.y);
        acc = vec2<f32>(c * acc.x - s * acc.y, s * acc.x + c * acc.y);
        let fj = f32(j);
        let dir = select(-1.0, 1.0, (j & 1) == 0);
        let layer = uv * sc + vec2<f32>(fj * 1.3, fj * 1.7) + acc + vec2<f32>(dir * q, -dir * q);
        acc = acc + sin(layer);
        res = res + (vec2<f32>(0.5, 0.5) + 0.5 * cos(layer)) / sc;
        sc = sc * 1.22;
    }
    return res.x + res.y;
}

// Ordered 4x4 Bayer dithering threshold in [0, 1) for retro-modern dithered waves.
fn bayer4(cell: vec2<f32>) -> f32 {
    let x = i32(cell.x) & 3;
    let y = i32(cell.y) & 3;
    let b0 = ((x & 1) << 1) | ((x ^ y) & 1);
    let b1 = (((x >> 1) & 1) << 1) | (((x >> 1) ^ (y >> 1)) & 1);
    return (f32((b0 << 2) | b1) + 0.5) / 16.0;
}

// Full-pane and spatial working animations (modes 13..16, 20, 22..26), rendered behind text.
fn full_pane_anim(in: QuadOut, p: vec2<f32>, half_size: vec2<f32>, mode: i32) -> vec4<f32> {
    let tau = 6.28318530718;
    let stroke = in.style_params.y;
    let phase = in.style_params.w;
    let q = tau * phase;
    let intensity = clamp(in.border_color.x, 0.3, 1.6);
    let pos_idx = i32(in.border_color.y + 0.5);
    let user_scale = clamp(in.border_color.z, 0.5, 1.6);
    let scale = clamp(min(half_size.x, half_size.y) / 90.0, 0.4, 1.0);
    let r = clamp(in.style_params.x, 0.0, min(half_size.x, half_size.y));
    let d = sd_rounded_box(p, half_size, r);
    if (d > 0.65) {
        discard;
    }
    let edge = 1.0 - smoothstep(-0.65, 0.65, d);
    let rim = edge * smoothstep(-0.65, 0.65, d + stroke);
    let unit = max(min(half_size.x, half_size.y), 32.0);
    let uv = p / unit;
    let uv_s = uv / user_scale;
    // Small preview cards in Settings get higher contrast so full-pane patterns read clearly;
    // full terminal panes stay calm and text-safe behind terminal glyphs.
    let preview_boost = mix(1.90, 1.0, smoothstep(0.42, 0.85, scale));
    let orbit1 = vec2<f32>(cos(q), sin(q));
    let orbit2 = vec2<f32>(cos(2.0 * q + 1.1), sin(2.0 * q + 1.1));

    var rgb = in.color.rgb;
    var a_field = 0.0;
    var rim_alpha = 0.42;

    if (mode == 13) {
        // Silk: flowing softly lit fabric folds across the full pane (inspired by React Bits Silk).
        let ca = cos(0.42);
        let sa = sin(0.42);
        let rot = vec2<f32>(ca * uv_s.x - sa * uv_s.y, sa * uv_s.x + ca * uv_s.y) * 1.45;
        let tex = vec2<f32>(rot.x, rot.y + 0.16 * sin(3.8 * rot.x - q));
        let warp = cos(2.2 * tex.x + 3.4 * tex.y + q) + 0.45 * sin(2.6 * tex.y - q);
        let fold = 0.5 + 0.5 * sin(3.4 * (tex.x + tex.y + 0.72 * warp) + 0.55 * sin(7.5 * (tex.x + tex.y) - 2.0 * q));
        let sheen = pow(clamp(fold, 0.0, 1.0), 2.4);
        let highlight = pow(clamp(fold, 0.0, 1.0), 6.0);
        let hue = 0.28 * sin(rot.x * 1.6 - q) + 0.16 * (fold - 0.5);
        let base_rgb = turn_hue(in.color.rgb, hue);
        rgb = mix(base_rgb, mix(base_rgb, vec3<f32>(1.0, 1.0, 1.0), 0.52), highlight * 0.85);
        a_field = (0.04 + 0.15 * sheen + 0.06 * highlight) * preview_boost;
        rim_alpha = 0.36 + 0.42 * sheen;
    } else if (mode == 14) {
        // Neuro: crisp luminous neural filament web (adapted from paper-design/shaders neuro-noise.ts).
        let raw = neuro_web(uv_s * 0.62, q);
        let sq = raw * raw * 1.85;
        let veins = clamp(pow(max(sq, 0.0), 3.4), 0.0, 1.45);
        let nodes = smoothstep(0.55, 1.25, veins);
        let pulse = 0.80 + 0.20 * sin(q - length(uv) * 2.4);
        let hue = 0.34 * sin(length(uv) * 2.2 - q) - 0.14;
        let base_rgb = turn_hue(in.color.rgb, hue);
        let node_rgb = mix(turn_hue(in.color.rgb, hue + 0.38), vec3<f32>(1.0, 1.0, 1.0), 0.68);
        rgb = mix(base_rgb, node_rgb, nodes * 0.90);
        a_field = clamp(veins * 0.14 * pulse * mix(2.4, 1.0, smoothstep(0.42, 0.85, scale)), 0.0, 0.62);
        rim_alpha = 0.34 + 0.48 * clamp(veins, 0.0, 1.0);
    } else if (mode == 15) {
        // Rays: volumetric light shafts and drifting motes (anchorable to any corner or center).
        var origin = vec2<f32>(-half_size.x * 0.72, -half_size.y * 1.25);
        if (pos_idx == 1) {
            origin = vec2<f32>(half_size.x * 0.72, -half_size.y * 1.25);
        } else if (pos_idx == 2) {
            origin = vec2<f32>(-half_size.x * 0.72, half_size.y * 1.25);
        } else if (pos_idx == 3) {
            origin = vec2<f32>(half_size.x * 0.72, half_size.y * 1.25);
        } else if (pos_idx == 4) {
            origin = vec2<f32>(0.0, 0.0);
        }
        let rel = p - origin;
        let ang = atan2(rel.y, rel.x);
        let span = max(length(half_size * 2.0), 1.0) * user_scale;
        let dist_n = length(rel) / span;
        let sway = 0.45 * sin(q + 1.8 * ang) + 0.25 * cos(2.0 * q - 3.0 * ang);
        let shaft1 = 0.5 + 0.5 * sin(11.0 * ang + q + sway);
        let shaft2 = 0.5 + 0.5 * sin(19.0 * ang - 2.0 * q - 0.6 * sway);
        let beam = pow(clamp(shaft1 * 0.65 + shaft2 * 0.35, 0.0, 1.0), 2.0);
        let min_r = select(0.18, 0.04, pos_idx == 4);
        let falloff = exp(-1.55 * dist_n) * smoothstep(0.0, min_r, dist_n);
        let source_glow = exp(-3.4 * dist_n) * 0.28;

        let mote_uv = uv * 5.5 + vec2<f32>(-phase * 2.0, -phase * 2.0);
        let cell = floor(mote_uv);
        let cf = fract(mote_uv);
        let h = cell_noise(cell);
        var mote = 0.0;
        if (h > 0.62) {
            let ctr = vec2<f32>(0.25 + 0.5 * cell_noise(cell + vec2<f32>(1.7, 3.1)), 0.25 + 0.5 * cell_noise(cell + vec2<f32>(5.3, 2.9)));
            let tw = 0.45 + 0.55 * sin(2.0 * q + h * tau * 3.0);
            mote = (1.0 - smoothstep(0.03, 0.11, length(cf - ctr))) * tw * beam * falloff * 1.4;
        }

        let hue = 0.26 * sin(ang * 3.0 - q) - 0.08;
        let base_rgb = turn_hue(in.color.rgb, hue);
        let bright_rgb = mix(base_rgb, vec3<f32>(1.0, 1.0, 1.0), 0.62);
        rgb = mix(base_rgb, bright_rgb, clamp(beam * 0.42 + source_glow + mote * 0.9, 0.0, 0.92));
        a_field = clamp((beam * falloff * 0.30 + source_glow * 0.55 + mote * 0.35) * preview_boost, 0.0, 0.58);
        rim_alpha = 0.30 + 0.50 * clamp(beam * falloff + source_glow, 0.0, 1.0);
    } else if (mode == 16) {
        // Contour: animated topographic elevation isolines (inspired by React Bits Topography).
        let warp = vec2<f32>(
            grad_noise3d(vec3<f32>(uv_s * 1.15 + orbit1 * 0.55, 0.55 * orbit1.y)),
            grad_noise3d(vec3<f32>(uv_s * 1.15 + vec2<f32>(5.2, 1.3) - orbit1 * 0.55, 0.55 * orbit1.x)),
        );
        let p_rel = uv_s * 1.65 + warp * 0.45;
        let relief = fbm3d(vec3<f32>(p_rel + orbit1 * 0.45, 0.65 * orbit1.y))
            + 0.22 * grad_noise3d(vec3<f32>(p_rel * 2.3 + vec2<f32>(9.1, 4.3), 0.45 * orbit2.x));
        let levels = 8.5;
        let v = relief * levels;
        let band = abs(fract(v + 0.5) - 0.5);
        let major_band = abs(fract(v * 0.25 + 0.5) - 0.5);
        let line_w = mix(0.11, 0.055, smoothstep(0.4, 1.0, scale));
        let minor_line = 1.0 - smoothstep(line_w * 0.35, line_w, band);
        let major_line = 1.0 - smoothstep(line_w * 0.20, line_w * 0.55, major_band);
        let elev_wave = pow(0.5 + 0.5 * sin(relief * 6.0 - q), 3.0);
        let line_val = clamp(minor_line * 0.58 + major_line * 0.62, 0.0, 1.0);

        let hue = 0.30 * relief + 0.20 * sin(q);
        let base_rgb = turn_hue(in.color.rgb, hue);
        let hi_rgb = mix(base_rgb, vec3<f32>(1.0, 1.0, 1.0), 0.55);
        rgb = mix(base_rgb, hi_rgb, clamp(major_line * 0.45 + elev_wave * 0.45, 0.0, 0.85));
        a_field = clamp(
            (line_val * (0.16 + 0.14 * elev_wave) + 0.025 * (0.5 + 0.5 * relief)) * preview_boost,
            0.0,
            0.55,
        );
        rim_alpha = 0.34 + 0.38 * elev_wave;
    } else if (mode == 20) {
        // Horizon: multi-layer atmospheric twilight glow + 3D mist + traveling specular horizon bar.
        // Supports Bottom (0), Top (1), Left (2), Right (3), and Center band (4).
        let nx = p.x / max(half_size.x, 1.0);
        let ny = p.y / max(half_size.y, 1.0);
        var edge_t = clamp((1.0 - ny) * 0.5, 0.0, 1.0);
        var along = nx;
        if (pos_idx == 1) {
            edge_t = clamp((1.0 + ny) * 0.5, 0.0, 1.0);
            along = nx;
        } else if (pos_idx == 2) {
            edge_t = clamp((1.0 + nx) * 0.5, 0.0, 1.0);
            along = ny;
        } else if (pos_idx == 3) {
            edge_t = clamp((1.0 - nx) * 0.5, 0.0, 1.0);
            along = ny;
        } else if (pos_idx == 4) {
            edge_t = abs(ny);
            along = nx;
        }
        // Scale controls how deep the twilight atmosphere reaches into the pane.
        let t_scaled = edge_t / user_scale;
        let mist = fbm3d(vec3<f32>(along * 2.2 + orbit1.x * 0.75, t_scaled * 3.0 + orbit1.y * 0.55, 0.65 * orbit1.y));
        let wave = 0.50 + 0.24 * sin(3.0 * along - q + 0.9 * mist)
            + 0.16 * sin(5.6 * along + 2.0 * q + 1.1)
            + 0.10 * sin(9.0 * along - 3.0 * q);
        let dome = exp(-along * along * 0.72);
        // Layer 1: Deep atmospheric twilight plume with drifting 3D FBM mist.
        let plume = exp(-t_scaled * (4.0 - 1.5 * wave)) * (0.36 + 0.64 * dome) * (0.82 + 0.28 * mist);
        // Layer 2: Rising crepuscular shimmer curtains near the horizon line.
        let curtain = exp(-t_scaled * 11.5) * pow(clamp(wave, 0.0, 1.0), 2.0) * (0.45 + 0.55 * dome);
        // Layer 3: Crisp luminous horizon line + traveling specular glint.
        let glint_pos = 0.52 * sin(q);
        let glint = exp(-pow((along - glint_pos) / 0.34, 2.0));
        let line_k = select(54.0, 32.0, pos_idx == 4);
        let bar = exp(-t_scaled * line_k) * (0.50 + 0.32 * wave + 0.35 * glint);

        // Spectral twilight palette: warm/luminous horizon core -> agent accent -> cool twilight mist.
        let hue = 0.32 * along * 0.55 + 0.24 * mist - 0.30 * clamp(t_scaled * 1.4, 0.0, 1.0);
        let twilight_rgb = turn_hue(in.color.rgb, hue);
        let core_rgb = mix(turn_hue(in.color.rgb, hue + 0.22), vec3<f32>(1.0, 1.0, 1.0), 0.72);
        rgb = mix(twilight_rgb, core_rgb, clamp(bar * 0.85 + curtain * 0.45 + glint * bar * 0.45, 0.0, 0.95));

        let boost = mix(1.42, 1.0, smoothstep(0.42, 0.85, scale));
        a_field = clamp((plume * 0.28 + curtain * 0.34 + bar * 0.82) * boost, 0.0, 0.96);
        rim_alpha = select(smoothstep(0.24, 0.0, t_scaled) * (0.45 + 0.50 * (wave * 0.6 + glint * 0.4)), 0.0, pos_idx == 4);
    } else if (mode == 22) {
        // Orb: floating breathing iridescent AI energy orb (anchorable to any corner or center).
        var base_c = vec2<f32>(0.56, 0.44);
        if (pos_idx == 1) {
            base_c = vec2<f32>(0.56, -0.44);
        } else if (pos_idx == 2) {
            base_c = vec2<f32>(-0.56, 0.44);
        } else if (pos_idx == 3) {
            base_c = vec2<f32>(-0.56, -0.44);
        } else if (pos_idx == 4) {
            base_c = vec2<f32>(0.0, 0.0);
        }
        let center = vec2<f32>(
            half_size.x * (base_c.x + 0.045 * cos(q)),
            half_size.y * (base_c.y + 0.065 * sin(2.0 * q)),
        );
        let orb_r = clamp(min(half_size.x, half_size.y) * 0.44, 14.0, 130.0) * user_scale;
        let rel = (p - center) / orb_r;
        let r_len = length(rel);
        let ang = atan2(rel.y, rel.x);
        let n = fbm3d(vec3<f32>(rel * 2.1 + orbit1 * 0.65, 0.65 * orbit1.y));
        let breath = 0.94 + 0.07 * sin(q);
        let ring_r = 0.64 * breath + 0.09 * n;
        let ring = exp(-pow((r_len - ring_r) / 0.14, 2.0));
        let caustic_arc = exp(-pow((r_len - ring_r * 0.88) / 0.07, 2.0)) * pow(0.5 + 0.5 * sin(ang - q + 1.2), 3.0);
        let core = exp(-r_len * r_len * 2.8) * (0.48 + 0.24 * n);
        let aura = exp(-r_len * r_len * 0.72) * 0.34;
        let swirl = 0.5 + 0.5 * sin(3.0 * ang - q + 2.8 * n);
        let hue = 0.58 * sin(ang - q) + 0.25 * n;
        let base_rgb = turn_hue(in.color.rgb, hue);
        let bright_rgb = mix(turn_hue(in.color.rgb, hue + 0.45), vec3<f32>(1.0, 1.0, 1.0), 0.72);
        rgb = mix(base_rgb, bright_rgb, clamp(ring * (0.45 + 0.45 * swirl) + caustic_arc * 0.85 + core * 0.35, 0.0, 0.95));
        let energy = ring * (0.34 + 0.26 * swirl) + caustic_arc * 0.28 + core * 0.24 + aura * 0.22;
        a_field = clamp(energy * mix(1.85, 0.92, smoothstep(0.42, 0.85, scale)), 0.0, 0.86);
        rim_alpha = 0.0;
    } else if (mode == 23) {
        // Mesh: 4 orbiting luminous color anchors (adapted from paper-design/shaders mesh-gradient.ts).
        var muv = (p / max(half_size, vec2<f32>(1.0, 1.0))) * 0.5 + vec2<f32>(0.5, 0.5);
        let rad = smoothstep(0.0, 1.0, length(muv - vec2<f32>(0.5, 0.5)));
        let ctr = 1.0 - rad;
        muv.x = muv.x + 0.14 * user_scale * ctr * sin(q + 1.8 * muv.y) * cos(q + 2.4 * muv.y);
        muv.y = muv.y + 0.14 * user_scale * ctr * cos(q + 2.0 * muv.x);

        let a0 = vec2<f32>(0.28 + 0.22 * cos(q), 0.30 + 0.20 * sin(q));
        let a1 = vec2<f32>(0.72 + 0.20 * sin(q + 1.2), 0.32 + 0.22 * cos(2.0 * q));
        let a2 = vec2<f32>(0.32 + 0.24 * sin(2.0 * q + 2.1), 0.72 + 0.18 * cos(q + 0.6));
        let a3 = vec2<f32>(0.70 + 0.20 * cos(q + 2.8), 0.68 + 0.22 * sin(q + 1.7));

        let c0 = turn_hue(in.color.rgb, -0.55);
        let c1 = in.color.rgb;
        let c2 = turn_hue(in.color.rgb, 0.55);
        let c3 = mix(turn_hue(in.color.rgb, 1.05), vec3<f32>(1.0, 1.0, 1.0), 0.22);

        let w0 = 1.0 / (pow(length(muv - a0), 2.6) + 0.04);
        let w1 = 1.0 / (pow(length(muv - a1), 2.6) + 0.04);
        let w2 = 1.0 / (pow(length(muv - a2), 2.6) + 0.04);
        let w3 = 1.0 / (pow(length(muv - a3), 2.6) + 0.04);
        let wsum = w0 + w1 + w2 + w3;
        rgb = (c0 * w0 + c1 * w1 + c2 * w2 + c3 * w3) / wsum;
        let peak = clamp(max(max(w0, w1), max(w2, w3)) / wsum, 0.0, 1.0);
        a_field = clamp((0.06 + 0.14 * peak) * preview_boost, 0.0, 0.44);
        rim_alpha = 0.36 + 0.34 * peak;
    } else if (mode == 24) {
        // Threads: 7 silky harmonic wave ribbons (anchorable to Bottom, Top, Left, Right, or Center).
        let nx_raw = p.x / max(half_size.x, 1.0);
        let ny_raw = p.y / max(half_size.y, 1.0);
        let vertical = (pos_idx == 2 || pos_idx == 3);
        let nx = select(nx_raw, ny_raw, vertical);
        let ny = select(ny_raw, nx_raw, vertical);
        var center_y = 0.32;
        if (pos_idx == 1) {
            center_y = -0.32;
        } else if (pos_idx == 2) {
            center_y = -0.36;
        } else if (pos_idx == 3) {
            center_y = 0.36;
        } else if (pos_idx == 4) {
            center_y = 0.0;
        }
        let env = smoothstep(1.05, 0.15, abs(nx));
        var accum = 0.0;
        var tint_sum = vec3<f32>(0.0, 0.0, 0.0);
        let thickness = mix(0.065, 0.026, smoothstep(0.4, 1.0, scale)) * user_scale;
        for (var i: i32 = 0; i < 7; i = i + 1) {
            let fi = f32(i);
            let frac = fi / 6.0;
            let base_y = center_y + (frac - 0.5) * 0.42 * user_scale;
            let wave = (0.22 * sin(2.4 * nx - q + fi * 0.65)
                + 0.11 * sin(4.8 * nx + 2.0 * q - fi * 0.9)
                + 0.06 * cos(7.5 * nx - 2.0 * q + fi * 1.4)) * env * user_scale;
            let dist = abs(ny - (base_y + wave));
            let core = exp(-pow(dist / thickness, 2.0));
            let halo = exp(-pow(dist / (thickness * 3.8), 2.0)) * 0.25;
            let strand = (core + halo) * (0.45 + 0.55 * (1.0 - abs(frac - 0.5) * 1.6));
            let scol = turn_hue(in.color.rgb, (frac - 0.5) * 0.9 + 0.2 * sin(q));
            tint_sum = tint_sum + mix(scol, vec3<f32>(1.0, 1.0, 1.0), core * 0.45) * strand;
            accum = accum + strand;
        }
        rgb = select(in.color.rgb, tint_sum / max(accum, 0.001), accum > 0.001);
        a_field = clamp(accum * 0.18 * preview_boost, 0.0, 0.68);
        rim_alpha = 0.28 + 0.25 * clamp(accum, 0.0, 1.0);
    } else if (mode == 25) {
        // Scanner: laser scan beam over micro-grid (Down, Up, Right, Left, or Dual center-out).
        let ny = (p.y + half_size.y) / max(half_size.y * 2.0, 1.0);
        let nx = (p.x + half_size.x) / max(half_size.x * 2.0, 1.0);
        var coord = ny;
        if (pos_idx == 1) {
            coord = 1.0 - ny;
        } else if (pos_idx == 2) {
            coord = nx;
        } else if (pos_idx == 3) {
            coord = 1.0 - nx;
        } else if (pos_idx == 4) {
            coord = abs(ny - 0.5) * 2.0;
        }
        let behind = fract(phase - coord);
        let beam_w = 0.022 * user_scale;
        let head = exp(-pow(min(behind, 1.0 - behind) / beam_w, 2.0));
        let wake = exp(-behind * (6.5 / user_scale)) * smoothstep(0.0, 0.02, behind) * (1.0 - smoothstep(0.45, 0.65, behind));
        let pitch = max(18.0 * scale * user_scale, 8.0);
        let g = abs(fract(in.local_pos / pitch) - vec2<f32>(0.5, 0.5));
        let grid_line = max(
            1.0 - smoothstep(0.44, 0.49, g.x),
            1.0 - smoothstep(0.44, 0.49, g.y),
        );
        let node = (1.0 - smoothstep(0.40, 0.48, g.x)) * (1.0 - smoothstep(0.40, 0.48, g.y));
        let lit_grid = (grid_line * 0.22 + node * 0.55) * (0.14 + 0.86 * max(head, wake));

        let base_rgb = turn_hue(in.color.rgb, 0.24 * sin(q) - 0.08);
        let beam_rgb = mix(base_rgb, vec3<f32>(1.0, 1.0, 1.0), 0.72);
        rgb = mix(base_rgb, beam_rgb, clamp(head * 0.85 + node * wake * 0.5, 0.0, 0.92));
        a_field = clamp((head * 0.42 + wake * 0.14 + lit_grid * 0.26) * preview_boost, 0.0, 0.78);
        rim_alpha = 0.30 + 0.55 * head;
    } else {
        // Ripple: expanding concentric interference rings across the pane (React Bits MagicRings).
        let c0 = vec2<f32>(-0.38, -0.20);
        let c1 = vec2<f32>(0.42, 0.24);
        let c2 = vec2<f32>(0.05, -0.32);

        let d0 = length(uv_s - c0);
        let d1 = length(uv_s - c1);
        let d2 = length(uv_s - c2);

        let ring0 = pow(0.5 + 0.5 * cos(d0 * 14.0 - q * 2.0), 7.0) * exp(-d0 * 0.95);
        let ring1 = pow(0.5 + 0.5 * cos(d1 * 12.0 - q * 2.0 + 2.1), 7.0) * exp(-d1 * 0.95);
        let ring2 = pow(0.5 + 0.5 * cos(d2 * 16.0 - q * 2.0 + 4.2), 7.0) * exp(-d2 * 1.15);
        let rings = ring0 + ring1 + ring2 * 0.8;
        let cross_hi = smoothstep(0.75, 1.6, rings);

        let hue = 0.36 * (d0 - d1) + 0.18 * sin(q);
        let base_rgb = turn_hue(in.color.rgb, hue);
        let hi_rgb = mix(turn_hue(in.color.rgb, hue + 0.35), vec3<f32>(1.0, 1.0, 1.0), 0.65);
        rgb = mix(base_rgb, hi_rgb, clamp(cross_hi * 0.85, 0.0, 0.90));
        a_field = clamp(rings * 0.22 * preview_boost, 0.0, 0.68);
        rim_alpha = 0.30 + 0.40 * clamp(rings, 0.0, 1.0);
    }

    let final_a = clamp(max(edge * a_field, rim * rim_alpha) * intensity, 0.0, 1.0) * in.color.a;
    if (final_a <= 0.002) {
        discard;
    }
    return vec4<f32>(clamp(rgb, vec3<f32>(0.0, 0.0, 0.0), vec3<f32>(1.0, 1.0, 1.0)), final_a);
}

fn outline_light(in: QuadOut, p: vec2<f32>, half_size: vec2<f32>, mode: i32) -> vec4<f32> {
    if ((mode >= 13 && mode <= 16) || mode == 20 || mode >= 22) {
        return full_pane_anim(in, p, half_size, mode);
    }
    let tau = 6.28318530718;
    let stroke = in.style_params.y;
    let phase = in.style_params.w;
    let intensity = clamp(in.border_color.x, 0.3, 1.6);
    let pos_idx = i32(in.border_color.y + 0.5);
    let user_scale = clamp(in.border_color.z, 0.5, 1.6);
    // Small outlines, like the previews in the settings, get a thinner light.
    let base_scale = clamp(min(half_size.x, half_size.y) / 90.0, 0.4, 1.0);
    let scale = base_scale * user_scale;
    var reach = (stroke + 7.0) * user_scale;
    if (mode == 8 || mode == 10 || mode == 12) {
        reach = 30.0 * scale;
    } else if (mode == 9 || mode == 18 || mode == 21) {
        reach = 26.0 * scale;
    } else if (mode == 11 || mode == 17) {
        reach = 22.0 * scale;
    } else if (mode == 19) {
        reach = 14.0 * scale;
    }
    // The inside of a pane is most of the quad: leave before any of the outline math.
    let inset = half_size - abs(p);
    if (min(inset.x, inset.y) > max(in.style_params.x, reach)) {
        discard;
    }
    let r = clamp(in.style_params.x, 0.0, min(half_size.x, half_size.y));
    let d = sd_rounded_box(p, half_size, r);
    if (d > 0.65 || d < -reach) {
        discard;
    }
    let depth = -d;
    // The deep lights go around the corners in a curve, even square ones: they would break there.
    var bend = r;
    if (mode == 8 || mode == 10 || mode == 12 || mode == 17 || mode == 18 || mode == 21) {
        bend = clamp(max(r, reach), 0.0, min(half_size.x, half_size.y));
    }
    let straight = half_size - vec2<f32>(bend, bend);
    let total = 4.0 * (straight.x + straight.y) + tau * bend;
    let u = outline_distance(p, straight, bend) / total;
    let edge = 1.0 - smoothstep(-0.65, 0.65, d);
    let line = edge * smoothstep(-0.65, 0.65, d + stroke);
    let fade = edge * (1.0 - smoothstep(reach * 0.6, reach, depth));
    var col = in.color;

    if (mode == 8) {
        // Aurora: curtains of light that sway along the outline and change their hue.
        let a = tau * u;
        let q = tau * phase;
        let sway = 0.5 + 0.25 * sin(2.0 * a - q) + 0.15 * sin(3.0 * a + 2.0 * q)
            + 0.10 * sin(7.0 * a - 3.0 * q);
        let height = (5.0 + 19.0 * sway) * scale;
        let veil = fade * exp(-2.2 * depth / height) * (0.10 + 0.62 * sway * sway);
        let hue = 0.65 * sin(a + q) + 0.25 * sin(3.0 * a - 2.0 * q) - 0.40;
        col = vec4<f32>(turn_hue(in.color.rgb, hue), 1.0);
        col.a = max(line * (0.30 + 0.70 * sway), veil) * in.color.a;
    } else if (mode == 9) {
        // Pixels: two waves cross a grid of dots, which light up and come apart behind them.
        let pitch = max(7.0 * scale, 3.5);
        let step = in.rect_size / max(round(in.rect_size / pitch), vec2<f32>(1.0, 1.0));
        let cell = floor(in.local_pos / step);
        let centre = (cell + vec2<f32>(0.5, 0.5)) * step;
        let from_edge = half_size - abs(centre - half_size);
        let row = floor(min(from_edge.x, from_edge.y) / pitch);
        if (row > 2.5) {
            discard;
        }
        let place = outline_distance(centre - half_size, straight, r) / total;
        let behind = fract(2.0 * (phase - place)) * 0.5;
        let light = pow(clamp(1.0 - behind / 0.40, 0.0, 1.0), 1.6)
            * smoothstep(0.0, 0.015, 0.5 - behind);
        let noise = cell_noise(cell);
        let lit = smoothstep(noise - 0.10, noise + 0.10, light * (1.15 - 0.30 * row));
        let twinkle = 0.78 + 0.22 * sin(tau * (5.0 * phase + noise));
        let size = pitch * (0.17 + 0.16 * light);
        let dot = sd_rounded_box(
            in.local_pos - centre, vec2<f32>(size, size), size * 0.45
        );
        let glow = max(lit * (0.30 + 0.70 * light) * twinkle, select(0.0, 0.16, row < 0.5));
        col = vec4<f32>(turn_hue(in.color.rgb, -0.7 * (1.0 - light)), 1.0);
        col.a = edge * (1.0 - smoothstep(-0.5, 0.5, dot)) * glow * in.color.a;
    } else if (mode == 10) {
        // Liquid Wave + Water Caustics: 3D noise-warped fluid wave carving inward from a clean
        // frame floor, layered with shimmering curl-caustic filaments and chromatic meniscus light.
        let a = tau * u;
        let q = tau * phase;

        // Aspect-preserving fluid coordinates with circular 3D time orbit for seamless looping.
        let unit = max(min(half_size.x, half_size.y), 32.0);
        let uv_fluid = p / unit;
        let orbit1 = vec2<f32>(cos(q), sin(q));
        let orbit2 = vec2<f32>(cos(2.0 * q + 1.2), sin(2.0 * q + 1.2));

        let n1 = fbm3d(vec3<f32>(uv_fluid * 2.1 + orbit1 * 0.85, 0.75 * orbit1.y));
        let n2 = grad_noise3d(vec3<f32>(
            uv_fluid * 4.2 + vec2<f32>(11.7, 5.3) - orbit2 * 0.55,
            0.65 * orbit1.x,
        ));

        // Organic traveling tide envelope so fluid surges and ebbs smoothly around the frame.
        let tide = clamp(
            0.46
                + 0.34 * sin(2.0 * a - q + 1.15 * n1)
                + 0.20 * sin(3.0 * a + 2.0 * q + 0.8),
            0.12,
            1.0,
        );
        let wave_val = max(n1 * 0.68 + n2 * 0.32 + 0.28, 0.0) * (0.45 + 0.75 * tide);

        // Smooth inner corner distance removes the 45-degree miter crease on square panes while
        // keeping the crisp outer frame border (`d`) flush with the pane edge.
        let r_wave = clamp(max(r, 12.0 * scale), 0.0, min(half_size.x, half_size.y));
        let d_smooth = sd_rounded_box(p, half_size, r_wave);
        let depth_smooth = max(-d_smooth, 0.0);

        // Warped SDF with a clean-ring floor (AuroraGlow technique): lapping liquid waves carve
        // organically inward while the crisp outer border never breaks or starves at corners.
        let wave_h = (2.0 + wave_val * 14.5) * scale;
        let waterline = depth_smooth - (stroke * 0.8 + wave_h);
        let in_wave = 1.0 - smoothstep(-1.4 * scale, 2.0 * scale, waterline);
        let crest = exp(-abs(waterline) / (1.8 * scale))
            * smoothstep(0.0, 2.4 * scale, depth_smooth)
            * (0.45 + 0.55 * tide);

        let d_warped = d_smooth + wave_h;
        let abs_d = min(abs(d), abs(d_warped));
        let core_ring = smoothstep(stroke + 0.8, max(stroke - 0.8, 0.0), abs(d));
        let soft_bloom = smoothstep(reach * 0.92, 0.0, abs_d) * (0.16 + 0.16 * tide);

        // Shimmering water caustics (paper-design/shaders water.ts curl-wave interference).
        let caust_uv = uv_fluid * 4.5 + vec2<f32>(n1, -n2) * 0.55;
        let caust_a = water_caustic(caust_uv, q);
        let caust_b = water_caustic(caust_uv * 1.45 + vec2<f32>(3.1, -2.4), -q);
        let caustics = clamp(caust_a * 0.62 + caust_b * 0.38, 0.0, 1.35);

        // Luminous aquatic palette with chromatic dispersion across the wave and caustic crests.
        let hue_flow = 0.34 * sin(a - q) + 0.20 * n1 - 0.12;
        let base_rgb = turn_hue(in.color.rgb, hue_flow);
        let refracted_rgb = turn_hue(in.color.rgb, hue_flow + 0.40);
        let caustic_rgb = mix(refracted_rgb, vec3<f32>(1.0, 1.0, 1.0), 0.60);
        let crest_rgb = mix(base_rgb, vec3<f32>(1.0, 1.0, 1.0), 0.44);

        let caustic_mask = (in_wave * 0.90 + soft_bloom * 0.50) * fade;
        let caustic_light = clamp(caustics * caustic_mask * 0.78, 0.0, 1.0);

        var rgb = mix(base_rgb, refracted_rgb, clamp(0.32 + 0.55 * n2, 0.0, 1.0));
        rgb = mix(rgb, crest_rgb, clamp(crest * 0.58, 0.0, 0.78));
        rgb = mix(rgb, caustic_rgb, clamp(caustic_light * 0.88, 0.0, 0.94));
        rgb = clamp(rgb, vec3<f32>(0.0, 0.0, 0.0), vec3<f32>(1.0, 1.0, 1.0));

        // Translucent fluid body with crisp outer frame, glowing waterline crest & dancing caustics.
        let preview_boost = mix(1.22, 1.0, smoothstep(0.4, 0.85, scale));
        let wave_alpha = clamp(
            (core_ring * (0.34 + 0.56 * tide * (0.55 + 0.45 * caustics))
                + in_wave * (0.14 + 0.32 * caustics) * (0.50 + 0.50 * tide)
                + crest * 0.44
                + soft_bloom * 0.55)
                * preview_boost,
            0.0,
            1.0,
        );
        col = vec4<f32>(rgb, edge * fade * wave_alpha * in.color.a);
    } else if (mode == 12) {
        // Mercury: hybrid of Liquid Metal chrome (paper-design/shaders liquid-metal.ts) and
        // Liquid Wave + Water Caustics (AuroraGlow.metal + water.ts). Organic 3D-warped fluid
        // waves filled with molten specular chrome bands, RGB dispersion, and caustic glints.
        let a = tau * u;
        let q = tau * phase;

        let unit = max(min(half_size.x, half_size.y), 32.0);
        let uv_fluid = p / unit;
        let orbit1 = vec2<f32>(cos(q), sin(q));
        let orbit2 = vec2<f32>(cos(2.0 * q + 1.2), sin(2.0 * q + 1.2));

        let n1 = fbm3d(vec3<f32>(uv_fluid * 2.2 + orbit1 * 0.85, 0.75 * orbit1.y));
        let n2 = grad_noise3d(vec3<f32>(
            uv_fluid * 4.4 + vec2<f32>(11.7, 5.3) - orbit2 * 0.55,
            0.65 * orbit1.x,
        ));

        let tide = clamp(
            0.48
                + 0.32 * sin(2.0 * a - q + 1.1 * n1)
                + 0.20 * sin(3.0 * a + 2.0 * q + 0.6),
            0.16,
            1.0,
        );
        let wave_val = max(n1 * 0.66 + n2 * 0.34 + 0.30, 0.0) * (0.45 + 0.75 * tide);

        let r_wave = clamp(max(r, 12.0 * scale), 0.0, min(half_size.x, half_size.y));
        let d_smooth = sd_rounded_box(p, half_size, r_wave);
        let depth_smooth = max(-d_smooth, 0.0);

        let wave_h = (2.2 + wave_val * 13.5) * scale;
        let waterline = depth_smooth - (stroke * 0.85 + wave_h);
        let in_wave = 1.0 - smoothstep(-1.1 * scale, 1.5 * scale, waterline);
        let crest = exp(-abs(waterline) / (1.6 * scale))
            * smoothstep(0.0, 2.2 * scale, depth_smooth)
            * (0.50 + 0.50 * tide);

        let d_warped = d_smooth + wave_h;
        let abs_d = min(abs(d), abs(d_warped));
        let core_ring = smoothstep(stroke + 0.85, max(stroke - 0.75, 0.0), abs(d));
        let soft_bloom = smoothstep(reach * 0.85, 0.0, abs_d) * (0.14 + 0.14 * tide);

        // Water caustics glinting on the molten mercury surface.
        let caust_uv = uv_fluid * 4.6 + vec2<f32>(n1, -n2) * 0.52;
        let caustics = clamp(water_caustic(caust_uv, q) * 0.75, 0.0, 1.25);

        // Liquid-metal reflection field bent along the fluid contour and warped by 3D FBM noise.
        let contour_t = clamp(depth_smooth / max(wave_h, 2.0), 0.0, 1.0);
        let bump = clamp(1.0 - contour_t * 0.75, 0.15, 1.0);
        let diag = (uv_fluid.x - uv_fluid.y) * 0.65;
        let dir = 2.6 * (diag + 0.55 * n1 + 0.28 * n2 - 0.42 * contour_t) + 0.35 * sin(a - q) - phase * 2.0;

        // Chromatic RGB dispersion strongest along curved molten edges (liquid-metal.ts style).
        let disp = (0.042 + 0.055 * (1.0 - bump) + 0.032 * crest) * (0.65 + 0.35 * tide);
        let blur = 0.055 + 0.045 * (1.0 - in_wave);
        let tint = mix(vec3<f32>(0.88, 0.90, 0.95), in.color.rgb, 0.68);
        let cr = chrome_band(fract(dir + disp), blur, bump, tint.r);
        let cg = chrome_band(fract(dir), blur, bump, tint.g);
        let cb = chrome_band(fract(dir - disp * 1.15), blur, bump, tint.b);
        let metal_rgb = vec3<f32>(cr, cg, cb);

        // Layer crisp iridescent caustic specular glints and bright silver-tinted crest edge.
        let caustic_hi = mix(in.color.rgb, vec3<f32>(1.0, 1.0, 1.0), 0.76);
        let crest_hi = mix(in.color.rgb, vec3<f32>(0.96, 0.98, 1.0), 0.68);
        var rgb = mix(metal_rgb, crest_hi, clamp(crest * 0.68, 0.0, 0.85));
        rgb = mix(rgb, caustic_hi, clamp(caustics * in_wave * 0.48, 0.0, 0.75));
        rgb = clamp(rgb, vec3<f32>(0.0, 0.0, 0.0), vec3<f32>(1.0, 1.0, 1.0));

        let preview_boost = mix(1.22, 1.0, smoothstep(0.4, 0.85, scale));
        let wave_alpha = clamp(
            (core_ring * (0.48 + 0.48 * tide)
                + in_wave * (0.34 + 0.46 * max(cg, caustics * 0.65)) * (0.55 + 0.45 * tide)
                + crest * 0.56
                + soft_bloom * 0.48)
                * preview_boost,
            0.0,
            1.0,
        );
        col = vec4<f32>(rgb, edge * fade * wave_alpha * in.color.a);
    } else if (mode == 17) {
        // Prism: twin smooth chromatic spectral beams splitting into RGB ribbons around the border.
        let dr1 = fract(u - (phase - 0.014) + 0.5) - 0.5;
        let dg1 = fract(u - phase + 0.5) - 0.5;
        let db1 = fract(u - (phase + 0.014) + 0.5) - 0.5;
        let dr2 = fract(u - (phase + 0.5 - 0.014) + 0.5) - 0.5;
        let dg2 = fract(u - (phase + 0.5) + 0.5) - 0.5;
        let db2 = fract(u - (phase + 0.5 + 0.014) + 0.5) - 0.5;

        let w_tail = 0.095;
        let beam_r = max(exp(-pow(dr1 / w_tail, 2.0)), exp(-pow(dr2 / w_tail, 2.0)));
        let beam_g = max(exp(-pow(dg1 / w_tail, 2.0)), exp(-pow(dg2 / w_tail, 2.0)));
        let beam_b = max(exp(-pow(db1 / w_tail, 2.0)), exp(-pow(db2 / w_tail, 2.0)));

        let spectral = vec3<f32>(beam_r, beam_g, beam_b);
        let energy = max(beam_r, max(beam_g, beam_b));
        let glow_h = (4.0 + 14.0 * energy) * scale;
        let halo = fade * exp(-2.2 * depth / glow_h) * energy * 0.58;
        let prism_rgb = mix(spectral, in.color.rgb, 0.22);
        let rgb = clamp(mix(in.color.rgb * 0.65, prism_rgb, 0.90), vec3<f32>(0.0), vec3<f32>(1.0));
        col = vec4<f32>(rgb, max(line * (0.20 + 0.80 * energy), halo) * in.color.a);
    } else if (mode == 18) {
        // Electric: high-voltage plasma arcs crackling smoothly along the border.
        let q = tau * phase;
        let a = tau * u;
        let orbit = vec2<f32>(cos(q), sin(q));
        let da1 = fract(u - phase + 0.5) - 0.5;
        let da2 = fract(u - (0.5 - phase) + 0.5) - 0.5;
        let arc_env = max(exp(-pow(da1 / 0.14, 2.0)), exp(-pow(da2 / 0.13, 2.0)));
        let n1 = fbm3d(vec3<f32>(cos(a) * 4.5 + orbit.x * 1.4, sin(a) * 4.5 + orbit.y * 1.4, 2.2 * sin(2.0 * q)));
        let n2 = grad_noise3d(vec3<f32>(cos(a) * 11.0 - orbit.y * 2.0, sin(a) * 11.0 + orbit.x * 2.0, 2.5 * cos(3.0 * q)));
        let jitter = (n1 * 0.65 + n2 * 0.45);
        let bolt_y = (2.8 + abs(jitter) * 10.5 * arc_env) * scale;
        let dist_bolt = abs(depth - bolt_y);
        let filament = exp(-dist_bolt / (1.05 * scale)) * (0.28 + 0.72 * arc_env);
        let corona = fade * exp(-dist_bolt / (6.8 * scale)) * (0.14 + 0.48 * arc_env);
        let core_rgb = mix(in.color.rgb, vec3<f32>(1.0, 1.0, 1.0), clamp(filament * 0.92, 0.0, 0.95));
        col = vec4<f32>(core_rgb, clamp(max(line * (0.20 + 0.55 * arc_env), max(filament, corona)), 0.0, 1.0) * in.color.a);
    } else if (mode == 19) {
        // Brackets: sleek glowing HUD corner brackets only (no full border clutter).
        let q = tau * phase;
        let arm = clamp(min(half_size.x, half_size.y) * 0.34, 14.0, 46.0);
        let cdist = half_size - abs(p);
        let near_corner = max(cdist.x, cdist.y);
        let on_arm = 1.0 - smoothstep(arm - 1.5, arm + 0.5, near_corner);
        let thick = max(stroke * 1.35, 2.0);
        let bracket = edge * smoothstep(-0.65, 0.65, d + thick) * on_arm;
        let inner_arm = 1.0 - smoothstep(arm * 0.46 - 1.0, arm * 0.46 + 0.5, near_corner);
        let inner_bar = edge * exp(-pow((depth - 5.5 * scale) / (0.85 * scale), 2.0)) * inner_arm * 0.55;
        let cid = select(0.0, 1.0, p.x > 0.0) + select(0.0, 2.0, p.y > 0.0);
        let scan_pos = (0.5 + 0.5 * sin(q + cid * 1.5707963)) * arm;
        let scan_glint = exp(-pow((near_corner - scan_pos) / (arm * 0.22), 2.0)) * on_arm;
        let breath = 0.68 + 0.32 * sin(q * 2.0 + cid * 0.78);
        let glow = fade * exp(-depth / (7.0 * scale)) * on_arm * (0.18 + 0.26 * scan_glint) * breath;
        let rgb = mix(in.color.rgb, vec3<f32>(1.0, 1.0, 1.0), clamp(scan_glint * 0.65, 0.0, 0.80));
        col = vec4<f32>(rgb, clamp(max(bracket * (0.65 + 0.35 * scan_glint) * breath, max(inner_bar * breath, glow)), 0.0, 1.0) * in.color.a);
    } else if (mode == 21) {
        // Dither: ordered 4x4 Bayer retro-dithered fluid waves along the border (Paper dithering.ts).
        let q = tau * phase;
        let a = tau * u;
        let px = max(3.0 * scale, 2.0);
        let block = floor(in.local_pos / px);
        let wave = 0.52 + 0.24 * sin(2.0 * a - q) + 0.16 * sin(4.0 * a + 2.0 * q + 1.0)
            + 0.08 * sin(7.0 * a - 3.0 * q);
        let reach_w = (7.0 + 18.0 * wave) * scale;
        let intensity = clamp(1.0 - depth / reach_w, 0.0, 1.0);
        let thresh = bayer4(block);
        let lit = step(thresh, intensity * (0.88 + 0.12 * wave));
        let hue = 0.45 * sin(a - q) - 0.18;
        let rgb = mix(turn_hue(in.color.rgb, hue), vec3<f32>(1.0, 1.0, 1.0), smoothstep(0.72, 1.0, intensity) * 0.32);
        col = vec4<f32>(rgb, edge * max(line * 0.55, lit * (0.38 + 0.54 * intensity)) * in.color.a);
    } else if (mode == 11) {
        // Pulse: two lights leave the anchor edge (Top/Bottom/Left/Right) and burst opposite.
        let top_mid = straight.x / total;
        var origin_u = top_mid;
        if (pos_idx == 0) {
            origin_u = top_mid + 0.5;
        } else if (pos_idx == 2) {
            origin_u = top_mid + 0.75;
        } else if (pos_idx == 3) {
            origin_u = top_mid + 0.25;
        }
        let from_origin = (fract(u - origin_u + 0.5) - 0.5) * total;
        let v = abs(from_origin) * 2.0 / total;
        let run = clamp(phase / 0.70, 0.0, 1.0);
        let head = 1.06 * run * run * (3.0 - 2.0 * run);
        let behind = head - v;
        let burst_age = clamp((phase - 0.58) / 0.42, 0.0, 1.0);
        let burst_w = (30.0 + 260.0 * burst_age) * scale;
        let off = (1.0 - v) * total * 0.5 / burst_w;
        let burst = exp(-off * off) * sin(3.14159265 * burst_age);
        let gone = 1.0 - smoothstep(0.66, 1.0, phase);
        let trail = smoothstep(-0.025, 0.0, behind) * exp(-4.5 * max(behind, 0.0)) * gone;
        let light = max(trail, burst);
        let height = (4.0 + 13.0 * burst) * scale;
        let halo = fade * exp(-2.0 * depth / height) * light * 0.55;
        col = vec4<f32>(turn_hue(in.color.rgb, -0.7 * burst), 1.0);
        col.a = max(line * (0.16 + 0.84 * light), halo) * in.color.a;
    } else {
        // Comet: one light with a long soft tail and a soft front, so that it glides at a low
        // redraw rate.
        let behind = fract(phase - u);
        let tail = pow(clamp(1.0 - behind / 0.36, 0.0, 1.0), 2.0);
        let front = 1.0 - smoothstep(0.0, 0.07, 1.0 - behind);
        let light = max(tail, front);
        let halo = edge * pow(clamp(1.0 + (d + stroke) / 7.0, 0.0, 1.0), 2.0) * 0.20;
        col.a = max(line * mix(in.border_color.a, in.color.a, light), halo * light * in.color.a);
    }
    col.a = clamp(col.a * intensity, 0.0, 1.0);
    if (col.a <= 0.002) {
        discard;
    }
    return col;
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

    // Modes 7 to 11: light along a rounded outline; the inside is left untouched. radius = corner
    // radius, border_width = stroke, progress = phase (0..1), and each one loops at 1.
    if (mode > 6.5) {
        return outline_light(in, p, half_size, i32(mode + 0.5));
    }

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
