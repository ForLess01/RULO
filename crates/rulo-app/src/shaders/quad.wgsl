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

// The smaller of two distances, melted together where they are within `k`.
fn smooth_min(a: f32, b: f32, k: f32) -> f32 {
    let h = max(k - abs(a - b), 0.0) / k;
    return min(a, b) - h * h * k * 0.25;
}

fn cell_noise(cell: vec2<f32>) -> f32 {
    return fract(sin(dot(cell, vec2<f32>(12.9898, 78.233))) * 43758.5453);
}

// Inward unit normal of a rounded rectangle, C1-continuous across straight edges and corners.
fn rounded_box_inward_normal(p: vec2<f32>, half_size: vec2<f32>, r: f32) -> vec2<f32> {
    let q = abs(p) - half_size + vec2<f32>(r, r);
    let s = vec2<f32>(select(-1.0, 1.0, p.x >= 0.0), select(-1.0, 1.0, p.y >= 0.0));
    var n_out: vec2<f32>;
    if (q.x > 0.0 && q.y > 0.0) {
        n_out = normalize(q) * s;
    } else if (q.x > q.y) {
        n_out = vec2<f32>(s.x, 0.0);
    } else {
        n_out = vec2<f32>(0.0, s.y);
    }
    return -n_out;
}

// A deformed liquid droplet in perimeter-depth coordinates with smooth C-infinity teardrop
// tapering and quadrupole Rayleigh surface-tension oscillation.
fn liquid_drop(
    u: f32,
    wall_d: f32,
    total: f32,
    place: f32,
    hang: f32,
    size: f32,
    stretch_u: f32,
    stretch_d: f32,
    dir: f32,
    wobble: f32,
) -> f32 {
    let along = (fract(u - place + 0.5) - 0.5) * total;
    let dd = wall_d - hang;
    let su = max(stretch_u, 0.8);
    let sd = max(stretch_d, 0.8);
    // Smooth hydrodynamic teardrop asymmetry: slightly fuller leading nose, tapered wake.
    let along_n = along / (size * su + 0.001);
    let smooth_dir = (along_n * dir) / sqrt(1.0 + along_n * along_n);
    let taper = 1.0 + 0.12 * smooth_dir;
    let v = vec2<f32>(along / su, dd / (sd * taper));
    let dist = length(v);
    let ang = atan2(v.y, v.x);
    // Fundamental l=2 Rayleigh quadrupole surface-tension oscillation.
    let cap_osc = 0.045 * size * sin(2.0 * ang + wobble);
    return (dist - (size + cap_osc)) * min(su, sd);
}

// Signed distance field of the liquid border: a living wetting film with traveling capillary
// swells plus six interacting droplets that surge, coalesce, pull hourglass necks, and pinch off.
fn liquid_field(u: f32, wall_d: f32, total: f32, phase: f32, scale: f32, stroke: f32) -> f32 {
    let tau = 6.28318530718;
    let a = tau * u;
    let q = tau * phase;

    // Continuous wetting boundary film with traveling gravity-capillary wave packets.
    let base_film = max(stroke * 0.72, 1.35 * scale);
    let swell_cw = pow(0.5 + 0.5 * sin(2.0 * a - q), 3.0) * 2.2 * scale;
    let swell_ccw = pow(0.5 + 0.5 * sin(3.0 * a + 2.0 * q + 1.3), 3.0) * 1.6 * scale;
    let ripple = (
        0.75 * sin(5.0 * a - 2.0 * q)
        + 0.45 * sin(9.0 * a + 3.0 * q + 0.9)
        + 0.25 * sin(13.0 * a - 4.0 * q + 2.1)
    ) * scale;
    let film_h = base_film + swell_cw + swell_ccw + max(ripple, -base_film * 0.40);
    let film = wall_d - film_h;

    // 1. Primary gliding liquid surge (CW): stretches along the film as it accelerates, swells
    // inward as it slows, and merges dramatically with the counter-flow wave.
    let p1 = phase + 0.045 * sin(q) + 0.015 * sin(2.0 * q + 0.5);
    let v1 = 1.0 + 0.28 * cos(q) + 0.19 * cos(2.0 * q + 0.5);
    let s1 = 0.5 + 0.5 * sin(2.0 * q - 0.4);
    let hang1 = (2.6 + 7.2 * s1 * s1) * scale;
    let d1 = liquid_drop(
        u, wall_d, total, p1, hang1,
        (6.0 + 1.4 * s1) * scale,
        1.55 + 0.45 * clamp(v1, 0.4, 1.5),
        0.95 + 0.20 * s1,
        1.0,
        2.0 * q,
    );

    // 2. Counter-flowing heavy wave body (CCW): collides & coalesces with drop 1 twice per loop.
    let p2 = 0.58 - phase + 0.038 * sin(2.0 * q + 1.4);
    let v2 = 1.0 - 0.48 * cos(2.0 * q + 1.4);
    let s2 = 0.5 + 0.5 * sin(3.0 * q + 1.6);
    let hang2 = (2.4 + 6.8 * s2 * s2) * scale;
    let d2 = liquid_drop(
        u, wall_d, total, p2, hang2,
        (5.6 + 1.3 * (1.0 - s2)) * scale,
        1.48 + 0.42 * clamp(v2, 0.4, 1.5),
        0.96 + 0.18 * s2,
        -1.0,
        -2.0 * q + 1.1,
    );

    // 3. Plateau-Rayleigh pinching pendant (CW): dwells along the film, stretches an hourglass
    // capillary neck inward, pinches off cleanly into a plump floating liquid orb, and recoils.
    let p3 = phase + 0.46 + 0.024 * sin(q + 2.0);
    let lift3_raw = 0.5 - 0.5 * cos(2.0 * q + 0.35);
    let lift3 = lift3_raw * lift3_raw * (3.0 - 2.0 * lift3_raw);
    let free3 = smoothstep(0.58, 0.94, lift3);
    let neck3 = sin(3.14159265 * lift3) * (1.0 - free3);
    let hang3 = (2.8 + 14.5 * lift3) * scale;
    let d3 = liquid_drop(
        u, wall_d, total, p3, hang3,
        (5.4 - 0.75 * free3) * scale,
        mix(1.75, 1.06, lift3),
        1.0 + 0.32 * neck3 - 0.04 * free3,
        1.0,
        4.0 * q + 0.7,
    );

    // 4. Opposite pinching pendant (CCW, out of phase with drop 3) so a fresh neck/bead forms
    // on the other side of the pane while drop 3 is re-absorbed into the film.
    let p4 = 0.84 - phase + 0.022 * sin(q + 0.9);
    let lift4_raw = 0.5 + 0.5 * cos(2.0 * q + 0.35);
    let lift4 = lift4_raw * lift4_raw * (3.0 - 2.0 * lift4_raw);
    let free4 = smoothstep(0.58, 0.94, lift4);
    let neck4 = sin(3.14159265 * lift4) * (1.0 - free4);
    let hang4 = (2.6 + 13.8 * lift4) * scale;
    let d4 = liquid_drop(
        u, wall_d, total, p4, hang4,
        (4.8 - 0.65 * free4) * scale,
        mix(1.68, 1.05, lift4),
        1.0 + 0.30 * neck4 - 0.04 * free4,
        -1.0,
        -4.0 * q + 2.1,
    );

    // 5. Fast surfing bead (CW, 2x): glides along the wetting film, overtakes waves, and merges.
    let p5 = 2.0 * phase + 0.17 + 0.022 * sin(3.0 * q + 0.4);
    let b5 = 0.5 + 0.5 * sin(3.0 * q + 0.8);
    let hang5 = (2.2 + 7.4 * b5 * b5) * scale;
    let d5 = liquid_drop(
        u, wall_d, total, p5, hang5,
        (4.2 + 0.7 * b5) * scale,
        1.85 - 0.42 * b5,
        0.94 + 0.18 * b5,
        1.0,
        5.0 * q + 1.8,
    );

    // 6. Satellite pearl trailing drop 3's pinch-off wake (free micro-droplet).
    let p6 = phase + 0.405 + 0.016 * sin(2.0 * q + 0.9);
    let sat6 = pow(max(0.5 - 0.5 * cos(2.0 * q - 0.45), 0.0), 1.6);
    let hang6 = (2.6 + 13.0 * sat6) * scale;
    let d6 = liquid_drop(
        u, wall_d, total, p6, hang6,
        (3.1 + 0.45 * (1.0 - sat6)) * scale,
        mix(1.45, 1.03, sat6),
        1.0 + 0.16 * sin(3.14159265 * sat6),
        1.0,
        -4.0 * q + 0.4,
    );

    // Two-stage metaball fusion: generous drop-to-drop coalescence, tuned film meniscus for real
    // hourglass capillary bridges that pinch cleanly as pendants pull away.
    let k_merge = 9.5 * scale;
    let k_film = 7.4 * scale;
    var drops = smooth_min(d1, d2, k_merge);
    drops = smooth_min(drops, d3, k_merge);
    drops = smooth_min(drops, d4, k_merge);
    drops = smooth_min(drops, d5, k_merge * 0.85);
    drops = smooth_min(drops, d6, k_merge * 0.70);

    return smooth_min(film, drops, k_film);
}

fn outline_light(in: QuadOut, p: vec2<f32>, half_size: vec2<f32>, mode: i32) -> vec4<f32> {
    let tau = 6.28318530718;
    let stroke = in.style_params.y;
    let phase = in.style_params.w;
    // Small outlines, like the previews in the settings, get a thinner light.
    let scale = clamp(min(half_size.x, half_size.y) / 90.0, 0.4, 1.0);
    var reach = stroke + 7.0;
    if (mode == 8) {
        reach = 30.0 * scale;
    } else if (mode == 9) {
        reach = 24.0 * scale;
    } else if (mode == 10) {
        reach = 29.0 * scale;
    } else if (mode == 11) {
        reach = 20.0 * scale;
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
    if (mode == 8 || mode == 10) {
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
        // Liquid: a rippling wetting film with coalescing, pinching droplets and 3D liquid-glass optics.
        // Separate corner meniscus radius from `bend`: `u` needs `bend >= reach` so `outline_distance`
        // stays valid across the full depth, while `r_meniscus` gives crisp capillary corner wetting.
        let r_meniscus = clamp(max(r, 10.0 * scale), 0.0, min(half_size.x, half_size.y));
        let wall_d = -sd_rounded_box(p, half_size, r_meniscus);
        let f = liquid_field(u, wall_d, total, phase, scale, stroke);
        let glow_reach = 4.0 * scale;
        if (f > glow_reach) {
            discard;
        }
        let body = 1.0 - smoothstep(-0.65, 0.55, f);
        let outer_glow = edge * exp(-max(f, 0.0) / (1.8 * scale)) * 0.18 * (1.0 - body);

        // 3D fluid surface normal from finite-difference SDF gradient in physical pixel units.
        let eps = 0.65;
        let fx = (liquid_field(u + eps / total, wall_d, total, phase, scale, stroke) - f) / eps;
        let fy = (liquid_field(u, wall_d + eps, total, phase, scale, stroke) - f) / eps;
        let n_in = rounded_box_inward_normal(p, half_size, bend);
        let t_cw = vec2<f32>(n_in.y, -n_in.x);
        let grad_xy = fx * t_cw + fy * n_in;

        // Convex spherical-cap dome profile from Laplace surface curvature.
        let thick = clamp(-f / (5.5 * scale), 0.0, 1.0);
        let dome = sqrt(max(0.0001, 1.0 - (1.0 - thick) * (1.0 - thick)));
        let edge_slope = smoothstep(5.0 * scale, 0.0, -f);
        let normal = normalize(vec3<f32>(grad_xy * (1.65 * edge_slope + 0.25), 0.62 + 0.88 * dome));

        // Top-left studio key light + opposite refracted internal caustic light.
        let key_dir = normalize(vec3<f32>(-0.48, -0.68, 0.55));
        let half_vec = normalize(key_dir + vec3<f32>(0.0, 0.0, 1.0));
        let caustic_dir = normalize(vec3<f32>(0.48, 0.68, 0.44));

        let fresnel = pow(clamp(1.0 - normal.z, 0.0, 1.0), 1.75);
        let spec_sharp = pow(max(dot(normal, half_vec), 0.0), 44.0);
        let spec_broad = pow(max(dot(normal, half_vec), 0.0), 10.0);
        let caustic = pow(max(dot(normal, caustic_dir), 0.0), 2.5) * (0.30 + 0.70 * fresnel);

        // Subtle chromatic dispersion along the fluid while staying faithful to the agent accent.
        let q = tau * phase;
        let hue_shift = 0.22 * sin(tau * u - q) + 0.10 * cos(2.0 * tau * u + q) - 0.10;
        let base_rgb = turn_hue(in.color.rgb, hue_shift);
        let caustic_rgb = turn_hue(in.color.rgb, hue_shift + 0.36);
        let rim_rgb = mix(base_rgb, vec3<f32>(1.0, 1.0, 1.0), 0.28);
        let highlight_rgb = mix(base_rgb, vec3<f32>(1.0, 1.0, 1.0), 0.90);

        var rgb = mix(base_rgb, rim_rgb, fresnel * 0.72);
        rgb = mix(rgb, caustic_rgb, caustic * 0.52);
        rgb = mix(rgb, highlight_rgb, clamp(spec_broad * 0.26 + spec_sharp * 0.94, 0.0, 0.98));
        rgb = clamp(rgb, vec3<f32>(0.0, 0.0, 0.0), vec3<f32>(1.0, 1.0, 1.0));

        // Translucent liquid lens core, luminous Fresnel meniscus rim, crisp wet specular glint.
        let body_alpha = mix(0.24 + 0.16 * dome, 0.95, clamp(fresnel * 0.88 + caustic * 0.32, 0.0, 1.0));
        let final_alpha = clamp(body_alpha + spec_sharp * 0.52 + spec_broad * 0.12, 0.0, 1.0);
        let a_total = max(edge * body * final_alpha, outer_glow) * in.color.a;
        col = vec4<f32>(mix(base_rgb, rgb, body), a_total);
    } else if (mode == 11) {
        // Pulse: two lights leave the middle of the top and burst where they meet.
        let from_top = (fract(u - straight.x / total + 0.5) - 0.5) * total;
        let v = abs(from_top) * 2.0 / total;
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
