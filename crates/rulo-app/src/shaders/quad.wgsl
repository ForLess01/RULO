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

// Distance travelled clockwise along a rounded rectangle's outline, from the start of the top
// edge, for a point near that outline. `s` is the half length of the straight edges.
fn outline_distance(p: vec2<f32>, s: vec2<f32>, r: f32) -> f32 {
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

    // Mode 7: light running clockwise along a rounded outline over a faint track; the inside is
    // left untouched. radius = corner radius, border_width = stroke, progress = phase (0..1).
    if (mode > 6.5) {
        let glow_w = 7.0;
        // The inside of a pane is most of the quad: leave before any of the outline math.
        let inset = half_size - abs(p);
        if (min(inset.x, inset.y) > max(radius, border_width + glow_w)) {
            discard;
        }
        let r = clamp(radius, border_width + 0.5, min(half_size.x, half_size.y));
        let d = sd_rounded_box(p, half_size, r);
        if (d > 0.65 || d < -(border_width + glow_w)) {
            discard;
        }
        let straight = half_size - vec2<f32>(r, r);
        let total = 4.0 * (straight.x + straight.y) + 6.28318530718 * r;
        // Long soft tail and a soft front, so the light glides at a low redraw rate.
        let behind = fract(progress - outline_distance(p, straight, r) / total);
        let tail = pow(clamp(1.0 - behind / 0.36, 0.0, 1.0), 2.0);
        let front = 1.0 - smoothstep(0.0, 0.07, 1.0 - behind);
        let light = max(tail, front);

        let edge = 1.0 - smoothstep(-0.65, 0.65, d);
        let line = edge * smoothstep(-0.65, 0.65, d + border_width);
        let halo = edge * pow(clamp(1.0 + (d + border_width) / glow_w, 0.0, 1.0), 2.0) * 0.20;
        var col = in.color;
        col.a = max(line * mix(in.border_color.a, in.color.a, light), halo * light * in.color.a);
        if (col.a <= 0.002) {
            discard;
        }
        return col;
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
