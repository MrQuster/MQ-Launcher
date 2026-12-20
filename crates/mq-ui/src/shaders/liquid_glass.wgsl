// Real refracting Liquid Glass WGSL shader pipeline for egui 0.31 + wgpu 24.
// Faithful port of the WebGL2 liquid-glass renderer:
//   - vs_fullscreen + fs_bg_gen: 10 procedural backdrops + CustomImage (kind 12, cover fit)
//   - fs_downsample: 4-tap bilinear tent mipmap downsample
//   - fs_bg_present_gamma / fs_bg_present_linear: premultiplied backdrop present with dim + alpha
//   - vs_glass + fs_glass_gamma / fs_glass_linear:
//       elem_kind 0 = panel_glass (outward convex refraction, smooth soft-min normal field)
//       elem_kind 1 = lens_glass (inward magnifier reading scene_at: bg + panels + fills)
//       elem_kind 2 = thick_glass (per-pixel 3D ray-traced slab with Snell IOR, TIR, tilt, ripple)
//       elem_kind 3 = transparent_panel_glass (frosted compositor glass when no stage backdrop)

// -----------------------------------------------------------------------------
// Shared math helpers (DX12 / Vulkan / Metal safe)
// -----------------------------------------------------------------------------

fn safe_pow(base: f32, exp_v: f32) -> f32 {
    let b = max(base, 0.0);
    if b <= 1e-6 {
        return 0.0;
    }
    return pow(b, exp_v);
}

fn glsl_mod(x: f32, y: f32) -> f32 {
    return x - y * floor(x / y);
}

fn safe_atan2(y: f32, x: f32) -> f32 {
    let guard = abs(x) < 1e-6 && abs(y) < 1e-6;
    return atan2(y, select(x, 1e-6, guard));
}

fn hash2(p: vec2<f32>) -> f32 {
    return fract(sin(dot(p, vec2<f32>(127.1, 311.7))) * 43758.5453);
}

fn linear_from_gamma_rgb(srgb: vec3<f32>) -> vec3<f32> {
    let clamped = clamp(srgb, vec3<f32>(0.0), vec3<f32>(1.0));
    let cutoff = clamped < vec3<f32>(0.04045);
    let lower = clamped / vec3<f32>(12.92);
    let higher_base = max((clamped + vec3<f32>(0.055)) / vec3<f32>(1.055), vec3<f32>(1e-6));
    let higher = pow(higher_base, vec3<f32>(2.4));
    return select(higher, lower, cutoff);
}

// -----------------------------------------------------------------------------
// Fullscreen backdrop generation, mip downsample, and present passes
// -----------------------------------------------------------------------------

struct BgUniforms {
    // .xy = target resolution (px), .z = time (sec), .w = dpr
    res_time_dpr: vec4<f32>,
    // .xy = custom image size (px), .z = backdrop kind (0..9, 12), .w = window_alpha
    img_kind: vec4<f32>,
    // .xyz = dim RGB (sRGB 0..1), .w = dim alpha (0..1)
    dim_rgb_alpha: vec4<f32>,
    // .xy = source texel size for tent downsample, .zw = reserved
    src_texel_extra: vec4<f32>,
};

@group(0) @binding(0) var<uniform> bg_u: BgUniforms;
@group(0) @binding(1) var tex_src: texture_2d<f32>;
@group(0) @binding(2) var src_sampler: sampler;

struct FullscreenOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_fullscreen(@builtin(vertex_index) vi: u32) -> FullscreenOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(1.0, 1.0),
        vec2<f32>(0.0, 1.0),
    );
    let uv = corners[min(vi, 5u)];
    let ndc = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    var out: FullscreenOut;
    out.pos = vec4<f32>(ndc, 0.0, 1.0);
    out.uv = uv;
    return out;
}

// Procedural patterns ported from WebGL2 BG_FS (evaluated in Y-up fc_gl coordinates).

fn silk(p: vec2<f32>, dark: vec3<f32>, mid: vec3<f32>, lime: vec3<f32>, hi: vec3<f32>, t_in: f32) -> vec3<f32> {
    let t = t_in * 0.12;
    var q = p;
    q += 0.42 * vec2<f32>(sin(p.y * 1.1 + t), sin(p.x * 0.9 - t * 0.8));
    q += 0.18 * vec2<f32>(sin(q.y * 2.3 - t * 1.3), sin(q.x * 2.1 + t));
    let ph = 26.0 * (q.x * 0.5 + q.y * 0.87)
        + 3.2 * sin(length(q - vec2<f32>(-1.3, -1.1)) * 2.4 - t * 2.0)
        + 1.2 * sin(q.x * 3.1 + t);
    let h = sin(ph);
    let s = cos(ph);
    var c = mix(dark, mid, smoothstep(-1.0, 0.9, h));
    c += lime * safe_pow(max(s, 0.0), 2.0) * 0.38 + hi * safe_pow(max(s, 0.0), 14.0) * 0.30;
    c *= 0.80 + 0.20 * sin(ph * 0.37 + q.y * 2.0);
    let glow = 1.0 - smoothstep(-0.4, 1.8, length(p - vec2<f32>(0.35, -0.30)));
    c *= 0.62 + 0.55 * glow;
    c *= (1.0 - smoothstep(0.25, 1.4, p.y)) * 0.45 + 0.55;
    return c;
}

fn bokeh(p: vec2<f32>, t: f32) -> vec3<f32> {
    var c = vec3<f32>(0.02, 0.015, 0.012);
    for (var i: i32 = 0; i < 22; i = i + 1) {
        let fi = f32(i);
        var o2 = vec2<f32>(
            hash2(vec2<f32>(fi, 1.0)) * 3.2 - 1.6,
            hash2(vec2<f32>(fi, 7.0)) * 2.4 - 1.2,
        );
        o2 += 0.08 * vec2<f32>(sin(t * 0.30 + fi), cos(t * 0.25 + fi * 1.7));
        let r = 0.08 + 0.17 * hash2(vec2<f32>(fi, 3.0));
        let col = mix(vec3<f32>(1.0, 0.38, 0.10), vec3<f32>(1.0, 0.78, 0.55), hash2(vec2<f32>(fi, 9.0)));
        c += col * (1.0 - smoothstep(r * 0.80, r, length(p - o2))) * (0.25 + 0.50 * hash2(vec2<f32>(fi, 5.0)));
    }
    return c;
}

fn grid_pat(q: vec2<f32>, t: f32) -> vec3<f32> {
    let g = (q + vec2<f32>(t * 14.0, t * 5.0)) / 56.0;
    let id = floor(g);
    let base = select(vec3<f32>(0.06), vec3<f32>(0.92, 0.91, 0.87), glsl_mod(id.x + id.y, 2.0) > 0.5);
    return mix(base, vec3<f32>(1.0, 0.36, 0.10), step(0.86, hash2(id)));
}

fn stripes(q: vec2<f32>, dark: vec3<f32>, base: vec3<f32>, hi: vec3<f32>, res: vec2<f32>, dpr: f32, t: f32) -> vec3<f32> {
    let s = (q.x * 0.70 + q.y + t * 12.0) / 52.0;
    let v = sin(s * 6.2832);
    let d = cos(s * 6.2832);
    var c = mix(dark, base, smoothstep(-0.70, 0.90, v));
    c += hi * safe_pow(max(d, 0.0), 10.0) * 0.70;
    let p = q / res * dpr - vec2<f32>(0.5);
    return c * (1.0 - dot(p, p) * 1.1);
}

fn city(q: vec2<f32>, res: vec2<f32>, dpr: f32, t: f32) -> vec3<f32> {
    let h_log = max(res.y / dpr, 1.0);
    var c = mix(vec3<f32>(0.05, 0.07, 0.16), vec3<f32>(0.01, 0.015, 0.04), clamp(q.y / h_log, 0.0, 1.0));
    let col = floor(q.x / 64.0);
    let top = h_log * (0.18 + 0.42 * hash2(vec2<f32>(col, 2.0)));
    if q.y < top {
        c = vec3<f32>(0.02, 0.025, 0.05);
        let cell = floor(q / vec2<f32>(9.0, 13.0));
        let f = fract(q / vec2<f32>(9.0, 13.0));
        let lit = step(0.66, hash2(cell + vec2<f32>(col * 13.1)));
        let win = step(0.20, f.x) * step(f.x, 0.80) * step(0.25, f.y) * step(f.y, 0.75);
        let wc = select(vec3<f32>(0.55, 0.80, 1.0), vec3<f32>(1.0, 0.78, 0.42), hash2(cell * 1.7) > 0.30);
        c += wc * lit * win * 0.90;
    }
    let road = 1.0 - smoothstep(0.0, 70.0, q.y);
    let lane_idx = floor(q.y / 9.0);
    let streak = smoothstep(0.85, 1.0, sin(q.x * 0.05 - t * 3.0 + lane_idx * 2.0));
    let car_col = select(vec3<f32>(1.0, 0.95, 0.85), vec3<f32>(1.0, 0.15, 0.10), glsl_mod(lane_idx, 2.0) > 0.5);
    c += car_col * road * streak * 0.90;
    return c;
}

fn pool(q: vec2<f32>, res: vec2<f32>, dpr: f32, t_in: f32) -> vec3<f32> {
    let t = t_in * 0.80;
    var c = vec3<f32>(0.04, 0.58, 0.70);
    let f = abs(fract(q / 44.0) - vec2<f32>(0.5));
    c = mix(c, vec3<f32>(0.02, 0.38, 0.50), smoothstep(0.46, 0.50, max(f.x, f.y)) * 0.80);
    let w = q / 70.0 + 0.50 * vec2<f32>(sin(q.y / 60.0 + t), cos(q.x / 75.0 + t * 1.2));
    let k = abs(sin(w.x * 2.4 + sin(w.y * 1.7 + t)) + sin(w.y * 2.7 + sin(w.x * 1.3 - t)));
    c += vec3<f32>(0.75, 1.0, 1.0) * safe_pow(1.0 - min(k, 1.0), 5.0) * 0.75;
    let w_log = max(res.x / dpr, 1.0);
    c = mix(c, vec3<f32>(0.03, 0.12, 0.45), (1.0 - smoothstep(10.0, 14.0, abs(q.x - w_log * 0.62))) * 0.90);
    return c;
}

fn map_tiles(q: vec2<f32>, res: vec2<f32>, dpr: f32, t: f32) -> vec3<f32> {
    let p = q + vec2<f32>(t * 6.0, t * 3.0);
    let rot = mat2x2<f32>(vec2<f32>(0.966, -0.259), vec2<f32>(0.259, 0.966));
    let r = rot * p;
    let cell = floor(r / 86.0);
    let f = fract(r / 86.0);
    let h = hash2(cell);
    var c = vec3<f32>(0.94, 0.92, 0.87);
    if h > 0.84 {
        c = vec3<f32>(0.70, 0.86, 0.60);
    } else if h > 0.76 {
        c = vec3<f32>(0.89, 0.86, 0.80);
    }
    let minor = min(f.x, f.y);
    c = mix(c, vec3<f32>(0.995), step(minor, 0.075));
    let big = abs(fract(r / 344.0) - vec2<f32>(0.5));
    c = mix(c, vec3<f32>(1.0, 0.86, 0.52), step(0.485, max(big.x, big.y)));
    let river = abs(p.y - (res.y / dpr) * 0.30 - 70.0 * sin(p.x * 0.007));
    let bridge = step(minor, 0.075) * step(0.50, glsl_mod(cell.x, 2.0));
    c = mix(c, vec3<f32>(0.62, 0.80, 0.96), (1.0 - smoothstep(37.0, 40.0, river)) * (1.0 - bridge));
    return c;
}

fn sunset(q: vec2<f32>, res: vec2<f32>, dpr: f32, t: f32) -> vec3<f32> {
    let h_log = max(res.y / dpr, 1.0);
    let w_log = max(res.x / dpr, 1.0);
    let y = q.y / h_log;
    let hz = 0.40;
    if y > hz {
        var c = mix(vec3<f32>(1.0, 0.55, 0.24), vec3<f32>(0.10, 0.09, 0.20), smoothstep(hz, 1.0, y));
        c += vec3<f32>(1.0, 0.78, 0.50) * exp(-(y - hz) * 14.0) * 0.55;
        let ds = length(q - vec2<f32>(w_log * 0.50, h_log * (hz + 0.10)));
        return c + vec3<f32>(1.0, 0.88, 0.62) * (1.0 - smoothstep(38.0, 44.0, ds)) + vec3<f32>(1.0, 0.60, 0.30) * exp(-ds / 90.0) * 0.45;
    }
    let sea = mix(vec3<f32>(0.04, 0.07, 0.13), vec3<f32>(0.38, 0.20, 0.16), smoothstep(0.0, hz, y));
    let wave = sin(q.y * 0.90 + sin(q.x * 0.02 + t) * 3.0 + t * 2.0);
    let lane = exp(-abs(q.x - w_log * 0.50) / max(40.0 + (hz * h_log - q.y) * 0.90, 1.0));
    return sea + vec3<f32>(1.0, 0.70, 0.40) * smoothstep(0.80, 1.0, wave) * lane * 1.3;
}

@fragment
fn fs_bg_gen(@builtin(position) frag_coord: vec4<f32>) -> @location(0) vec4<f32> {
    let res = max(bg_u.res_time_dpr.xy, vec2<f32>(1.0));
    let t = bg_u.res_time_dpr.z;
    let dpr = max(bg_u.res_time_dpr.w, 0.5);
    let kind = u32(max(round(bg_u.img_kind.z), 0.0));

    // Kind 12: user custom image (aspect-fill cover fit, native Y-down image coords).
    if kind == 12u {
        let img_size = bg_u.img_kind.xy;
        if img_size.x < 1.0 || img_size.y < 1.0 {
            return vec4<f32>(0.04, 0.04, 0.04, 1.0);
        }
        let s = max(res.x / img_size.x, res.y / img_size.y);
        let uv = (frag_coord.xy - 0.5 * res) / (img_size * s) + vec2<f32>(0.5);
        let col = textureSampleLevel(
            tex_src,
            src_sampler,
            clamp(uv, vec2<f32>(0.0), vec2<f32>(1.0)),
            0.0,
        ).rgb;
        return vec4<f32>(clamp(col, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
    }

    // Flip Y so WebGL2 Y-up procedural patterns render upright in wgpu Y-down.
    let fc_gl = vec2<f32>(frag_coord.x, res.y - frag_coord.y);
    let q = fc_gl / dpr;
    let p = (fc_gl - 0.5 * res) / res.y * 2.0;

    var c = vec3<f32>(0.039, 0.043, 0.039);
    switch kind {
        case 0u: {
            // Silk (emerald satin)
            c = silk(p, vec3<f32>(0.02, 0.15, 0.04), vec3<f32>(0.15, 0.66, 0.21), vec3<f32>(0.42, 1.0, 0.36), vec3<f32>(0.85, 1.0, 0.80), t);
        }
        case 1u: {
            // Gold silk
            c = silk(p * 0.80 + vec2<f32>(0.30), vec3<f32>(0.22, 0.08, 0.0), vec3<f32>(0.86, 0.46, 0.06), vec3<f32>(1.0, 0.74, 0.28), vec3<f32>(1.0, 0.95, 0.78), t) * 1.15;
        }
        case 2u: {
            // Bokeh
            c = bokeh(p, t);
        }
        case 3u: {
            // Ember stripes
            c = stripes(q, vec3<f32>(0.13, 0.02, 0.0), vec3<f32>(0.95, 0.30, 0.06), vec3<f32>(1.0, 0.70, 0.45), res, dpr, t);
        }
        case 4u: {
            // Blue stripes
            c = stripes(q, vec3<f32>(0.01, 0.03, 0.20), vec3<f32>(0.08, 0.32, 1.0), vec3<f32>(0.60, 0.80, 1.0), res, dpr, t);
        }
        case 5u: {
            // Pool caustics
            c = pool(q, res, dpr, t);
        }
        case 6u: {
            // City at night
            c = city(q, res, dpr, t);
        }
        case 7u: {
            // Light street map
            c = map_tiles(q, res, dpr, t);
        }
        case 8u: {
            // Sunset over sea
            c = sunset(q, res, dpr, t);
        }
        case 9u: {
            // Architectural checkerboard grid
            c = grid_pat(q, t);
        }
        default: {
            c = vec3<f32>(0.039, 0.043, 0.039);
        }
    }
    return vec4<f32>(clamp(c, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
}

@fragment
fn fs_downsample(in: FullscreenOut) -> @location(0) vec4<f32> {
    let ts = bg_u.src_texel_extra.xy;
    let c0 = textureSampleLevel(tex_src, src_sampler, in.uv + vec2<f32>(-0.5, -0.5) * ts, 0.0).rgb;
    let c1 = textureSampleLevel(tex_src, src_sampler, in.uv + vec2<f32>( 0.5, -0.5) * ts, 0.0).rgb;
    let c2 = textureSampleLevel(tex_src, src_sampler, in.uv + vec2<f32>(-0.5,  0.5) * ts, 0.0).rgb;
    let c3 = textureSampleLevel(tex_src, src_sampler, in.uv + vec2<f32>( 0.5,  0.5) * ts, 0.0).rgb;
    return vec4<f32>((c0 + c1 + c2 + c3) * 0.25, 1.0);
}

@fragment
fn fs_bg_present_gamma(in: FullscreenOut) -> @location(0) vec4<f32> {
    let base = textureSampleLevel(tex_src, src_sampler, in.uv, 0.0).rgb;
    let dim_a = clamp(bg_u.dim_rgb_alpha.w, 0.0, 1.0);
    let rgb = clamp(mix(base, bg_u.dim_rgb_alpha.xyz, dim_a), vec3<f32>(0.0), vec3<f32>(1.0));
    let win_a = clamp(bg_u.img_kind.w, 0.0, 1.0);
    return vec4<f32>(rgb * win_a, win_a);
}

@fragment
fn fs_bg_present_linear(in: FullscreenOut) -> @location(0) vec4<f32> {
    let base = textureSampleLevel(tex_src, src_sampler, in.uv, 0.0).rgb;
    let dim_a = clamp(bg_u.dim_rgb_alpha.w, 0.0, 1.0);
    let rgb = clamp(mix(base, bg_u.dim_rgb_alpha.xyz, dim_a), vec3<f32>(0.0), vec3<f32>(1.0));
    let win_a = clamp(bg_u.img_kind.w, 0.0, 1.0);
    let lin = linear_from_gamma_rgb(rgb);
    return vec4<f32>(lin * win_a, win_a);
}

// -----------------------------------------------------------------------------
// Glass element compositing pass (Panel, Lens, Thick 3D slab, TransparentPanel)
// -----------------------------------------------------------------------------

// 96 bytes (6 x vec4<f32>)
struct GlassElementUniforms {
    // .xy = center (px), .zw = half-size (px)
    rect_center_half: vec4<f32>,
    // .x = refract_px (or thick depth_px), .y = bezel_px, .z = frost_lod (panel) or mag (lens/thick), .w = radius_px
    params: vec4<f32>,
    // .rgb = sRGB tint (0..1), .a = tint alpha (0..1)
    tint: vec4<f32>,
    // .xy = tilt (rx, ry rad), .zw = tap local offset from center (px, Y-down)
    thick_tilt_tap: vec4<f32>,
    // .x = tap_age (sec), .y = tap_strength (0..1), .z = hover_t (0..1), .w = opacity (0.01..1)
    state: vec4<f32>,
    // .x = elem_kind (0=Panel, 1=Lens, 2=Thick, 3=TransparentPanel)
    // .y = shadow_enabled (0.0 or 1.0)
    // .z = flags (bit 0 = adaptive_contrast, bit 1 = split_compare_enabled)
    // .w = spec_scale (default 1.0)
    elem_meta: vec4<f32>,
};

// 48 bytes (3 x vec4<f32>)
struct ScenePanel {
    rect_center_half: vec4<f32>,
    params: vec4<f32>,
    tint: vec4<f32>,
};

// 32 bytes (2 x vec4<f32>)
struct SceneFill {
    rect_center_half: vec4<f32>,
    color: vec4<f32>,
};

// 2368 bytes = 64B header + 32 * 48B panels + 24 * 32B fills
struct SceneData {
    // .xy = screen size (px), .z = dpr, .w = time (sec)
    screen_dpr_time: vec4<f32>,
    // (refract_scale, dispersion, specular, frost_add)
    g1: vec4<f32>,
    // (bezel_scale, blur_lod_split, tint_scale, shadow_strength)
    g2: vec4<f32>,
    // .x = split_x (px), .y = panel_count, .z = fill_count, .w = backdrop_is_bright (0/1)
    counts_split: vec4<f32>,
    panels: array<ScenePanel, 32>,
    fills: array<SceneFill, 24>,
};

@group(0) @binding(0) var<uniform> u: GlassElementUniforms;
@group(0) @binding(1) var<uniform> scene: SceneData;
@group(0) @binding(2) var tex_bg: texture_2d<f32>;
@group(0) @binding(3) var bg_sampler: sampler;

@vertex
fn vs_glass(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(1.0, 1.0),
        vec2<f32>(0.0, 1.0),
    );
    let c = u.rect_center_half.xy;
    let h = u.rect_center_half.zw;
    let dpr = max(scene.screen_dpr_time.z, 0.5);
    let elem_kind = u.elem_meta.x;
    var pad = 4.0 * dpr;
    if elem_kind > 1.5 && elem_kind < 2.5 {
        // Thick 3D tilted slab + jelly wobble + tilted shadow
        pad = max(h.x, h.y) * 0.45 + 48.0 * dpr;
    } else if u.elem_meta.y > 0.5 {
        if elem_kind > 0.5 && elem_kind < 1.5 {
            pad = 22.0 * dpr;
        } else {
            pad = 48.0 * dpr;
        }
    }
    let half_ext = h + vec2<f32>(pad);
    let px = (c - half_ext) + corners[min(vi, 5u)] * (half_ext * 2.0);
    let scr = max(scene.screen_dpr_time.xy, vec2<f32>(1.0));
    let ndc = vec2<f32>(
        px.x / scr.x * 2.0 - 1.0,
        1.0 - px.y / scr.y * 2.0,
    );
    return vec4<f32>(ndc, 0.0, 1.0);
}

fn sd_rr(p: vec2<f32>, r: vec4<f32>, rad: f32) -> f32 {
    let q = abs(p - r.xy) - r.zw + vec2<f32>(rad);
    return length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - rad;
}

fn grad_rr(p: vec2<f32>, r: vec4<f32>, rad: f32) -> vec2<f32> {
    let e = vec2<f32>(0.5, 0.0);
    let g = vec2<f32>(
        sd_rr(p + e.xy, r, rad) - sd_rr(p - e.xy, r, rad),
        sd_rr(p + e.yx, r, rad) - sd_rr(p - e.yx, r, rad),
    );
    let len = length(g);
    return select(vec2<f32>(0.0, -1.0), g / max(len, 1e-5), len > 1e-5);
}

fn bg_lod(px: vec2<f32>, lod: f32) -> vec3<f32> {
    let scr = max(scene.screen_dpr_time.xy, vec2<f32>(1.0));
    let max_lod = f32(max(textureNumLevels(tex_bg), 1u) - 1u);
    return textureSampleLevel(tex_bg, bg_sampler, px / scr, clamp(lod, 0.0, max_lod)).rgb;
}

fn blur_bg(px: vec2<f32>, lod: f32) -> vec3<f32> {
    let max_lod = f32(max(textureNumLevels(tex_bg), 1u) - 1u);
    let c_lod = clamp(lod, 0.0, max_lod);
    let rad = exp2(c_lod) * 0.90;
    var s = vec3<f32>(0.0);
    for (var i: i32 = 0; i < 12; i = i + 1) {
        let fi = f32(i);
        let a = fi * 2.39996;
        let r = sqrt(max((fi + 0.5) / 12.0, 0.0)) * rad;
        s += bg_lod(px + vec2<f32>(cos(a), sin(a)) * r, c_lod);
    }
    return s / 12.0;
}

struct FieldSample {
    d: f32,
    n: vec2<f32>,
};

// Soft-min rounded-rect field eliminates normal jumps on corner diagonals.
// Pills and circles (rad > min(hw, hh) - 1) keep exact SDF.
fn smooth_field(px: vec2<f32>, r: vec4<f32>, rad: f32) -> FieldSample {
    let q = px - r.xy;
    if rad > min(r.z, r.w) - 1.0 {
        return FieldSample(max(-sd_rr(px, r, rad), 0.0), grad_rr(px, r, rad));
    }
    let k_soft = max(0.42 * rad, 1.0);
    let e = max(r.zw - abs(q), vec2<f32>(0.0));
    let m = min(e.x, e.y);
    let w = exp(-(e - vec2<f32>(m)) / k_soft);
    let nv = vec2<f32>(
        select(-w.x, w.x, q.x >= 0.0),
        select(-w.y, w.y, q.y >= 0.0),
    );
    let nlen = length(nv);
    let n = select(vec2<f32>(0.0, -1.0), nv / max(nlen, 1e-5), nlen > 1e-5);
    let d = max(m - k_soft * log(max(w.x + w.y, 1e-6)), 0.0);
    return FieldSample(d, n);
}

fn bend_at(k: f32) -> f32 {
    return mix(k * k, 1.0 - sqrt(max(1.0 - k * k, 0.0)), 0.55);
}

// Soft specular rim: strongest top-left in wgpu Y-down, weaker bottom-right, no hard 1px border.
fn rim_light(n: vec2<f32>, d: f32, k: f32, dpr: f32, spec_scale: f32) -> vec3<f32> {
    let f = dot(n, normalize(vec2<f32>(-0.62, -0.78)));
    let edge = exp(-d / (2.2 * dpr));
    let hl = edge * (0.08 + 0.85 * max(f, 0.0) + 0.40 * max(-f, 0.0));
    let glow = safe_pow(k, 3.0) * (0.16 * max(f, 0.0) + 0.06 * max(-f, 0.0));
    return vec3<f32>(hl + glow) * scene.g1.z * spec_scale;
}

// CSS backdrop-filter side of Split Compare (px.x < split_x).
fn css_blur(c_in: vec3<f32>, t: vec4<f32>, d: f32, px: vec2<f32>, r: vec4<f32>, dpr: f32) -> vec3<f32> {
    var c = mix(c_in, vec3<f32>(1.0), 0.13);
    c = mix(c, t.rgb, clamp(t.a * 0.70, 0.0, 1.0));
    // Brighter near top (r.y - px.y > 0 in Y-down).
    c += vec3<f32>(0.05 * clamp((r.y - px.y) / max(r.w, 1.0), -1.0, 1.0));
    return c + vec3<f32>((1.0 - smoothstep(0.0, 1.2 * dpr, d)) * 0.24);
}

fn panel_glass_data(
    r: vec4<f32>,
    p: vec4<f32>,
    t: vec4<f32>,
    px: vec2<f32>,
    split_x: f32,
    adaptive_contrast: f32,
    spec_scale: f32,
) -> vec3<f32> {
    let dpr = max(scene.screen_dpr_time.z, 0.5);
    let d = max(-sd_rr(px, r, p.w), 0.0);
    if px.x < split_x {
        return css_blur(blur_bg(px, scene.g2.y), t, d, px, r, dpr);
    }
    let fs = smooth_field(px, r, p.w);
    let bez = max(min(p.y * scene.g2.x, min(r.z, r.w)), 1.0);
    let k = 1.0 - clamp(fs.d / bez, 0.0, 1.0);
    let b = bend_at(k);
    // Outward normal refraction: rim pulls surrounding backdrop inward around the panel edge.
    let o1 = fs.n * p.x * scene.g1.x * b;
    let ds = scene.g1.y * b;
    let lod = max(p.z + scene.g1.w, 0.0);
    var c: vec3<f32>;
    if lod > 0.30 {
        c = vec3<f32>(
            blur_bg(px + o1 * (1.0 + ds), lod).r,
            blur_bg(px + o1, lod).g,
            blur_bg(px + o1 * (1.0 - ds), lod).b,
        );
    } else {
        c = vec3<f32>(
            bg_lod(px + o1 * (1.0 + ds), 0.0).r,
            bg_lod(px + o1, 0.0).g,
            bg_lod(px + o1 * (1.0 - ds), 0.0).b,
        );
        // On bright/high-contrast backdrops (Grid, Map, Pool, Gold), softly frost the interior
        // while keeping the curved bevel crisp so refraction stays sharp and text stays legible.
        if adaptive_contrast > 0.5 {
            let soft = vec3<f32>(
                blur_bg(px + o1 * (1.0 + ds), 1.1).r,
                blur_bg(px + o1, 1.1).g,
                blur_bg(px + o1 * (1.0 - ds), 1.1).b,
            );
            c = mix(c, soft, clamp(0.58 * (1.0 - b * 0.85), 0.0, 0.62));
        }
    }
    // Volume rim darkening (stronger along bottom edge where n.y > 0 in Y-down).
    c *= 1.0 - 0.20 * b - 0.10 * b * max(fs.n.y, 0.0);
    if adaptive_contrast > 0.5 {
        let luma = dot(c, vec3<f32>(0.299, 0.587, 0.114));
        let extra_dark = clamp((luma - 0.20) * 0.78, 0.24, 0.62);
        c = mix(c, vec3<f32>(0.04, 0.05, 0.07), extra_dark);
    }
    c = mix(c, t.rgb, clamp(t.a * scene.g2.z, 0.0, 1.0));
    return clamp(c + rim_light(grad_rr(px, r, p.w), d, k, dpr, spec_scale), vec3<f32>(0.0), vec3<f32>(1.0));
}

fn panel_shadow(px: vec2<f32>, dpr: f32) -> f32 {
    let np = min(u32(max(scene.counts_split.y, 0.0)), 32u);
    var s = 0.0;
    for (var i: u32 = 0u; i < 32u; i = i + 1u) {
        if i >= np {
            break;
        }
        let sd = sd_rr(
            px - vec2<f32>(0.0, 12.0 * dpr),
            scene.panels[i].rect_center_half,
            scene.panels[i].params.w,
        );
        s = max(s, 1.0 - smoothstep(-10.0 * dpr, 34.0 * dpr, sd));
    }
    return s * scene.g2.w;
}

// Backdrop + panel shadows + topmost panel + flat pill fills: what lenses and thick slabs look through.
fn scene_at(px: vec2<f32>, split_x: f32) -> vec3<f32> {
    let dpr = max(scene.screen_dpr_time.z, 0.5);
    var c = bg_lod(px, 0.0) * (1.0 - panel_shadow(px, dpr));
    let np = min(u32(max(scene.counts_split.y, 0.0)), 32u);
    var top: i32 = -1;
    var tsd: f32 = 1e9;
    for (var i: u32 = 0u; i < 32u; i = i + 1u) {
        if i >= np {
            break;
        }
        let sd = sd_rr(px, scene.panels[i].rect_center_half, scene.panels[i].params.w);
        if sd < 1.0 {
            top = i32(i);
            tsd = sd;
        }
    }
    if top >= 0 {
        let p_top = scene.panels[u32(top)];
        let pg = panel_glass_data(
            p_top.rect_center_half,
            p_top.params,
            p_top.tint,
            px,
            split_x,
            scene.counts_split.w,
            1.0,
        );
        c = mix(c, pg, clamp(0.5 - tsd, 0.0, 1.0));
    }
    let nf = min(u32(max(scene.counts_split.z, 0.0)), 24u);
    for (var i: u32 = 0u; i < 24u; i = i + 1u) {
        if i >= nf {
            break;
        }
        let fr = scene.fills[i].rect_center_half;
        let fc = scene.fills[i].color;
        let sd = sd_rr(px, fr, min(fr.z, fr.w));
        c = mix(c, fc.rgb, clamp(0.5 - sd, 0.0, 1.0) * fc.a);
    }
    return c;
}

fn lens_glass(px: vec2<f32>, split_x: f32, spec_scale: f32) -> vec3<f32> {
    let r = u.rect_center_half;
    let p = u.params;
    let t = u.tint;
    let dpr = max(scene.screen_dpr_time.z, 0.5);
    let d = max(-sd_rr(px, r, p.w), 0.0);
    if px.x < split_x {
        var s = vec3<f32>(0.0);
        let rad = 9.0 * dpr;
        for (var j: i32 = 0; j < 8; j = j + 1) {
            let fj = f32(j);
            let a = fj * 2.39996;
            let rr = sqrt(max((fj + 0.5) / 8.0, 0.0)) * rad;
            s += scene_at(px + vec2<f32>(cos(a), sin(a)) * rr, split_x);
        }
        return css_blur(s / 8.0, t, d, px, r, dpr);
    }
    let fs = smooth_field(px, r, p.w);
    let hmin = min(r.z, r.w);
    let bez = max(min(p.y * scene.g2.x, hmin), 1.0);
    let k = 1.0 - clamp(fs.d / bez, 0.0, 1.0);
    let b = bend_at(k);
    // Inward magnifier: capped at 55% of half short side so lenses never pull past their centre.
    let sp = r.xy + (px - r.xy) / max(p.z, 0.25);
    let o1 = -fs.n * min(p.x * scene.g1.x, hmin * 0.55) * b;
    let ds = scene.g1.y * b;
    var c = vec3<f32>(
        scene_at(sp + o1 * (1.0 + ds), split_x).r,
        scene_at(sp + o1, split_x).g,
        scene_at(sp + o1 * (1.0 - ds), split_x).b,
    );
    c *= 1.0 - 0.22 * b;
    c = c * 1.04 + vec3<f32>(0.02);
    if scene.counts_split.w > 0.5 {
        let luma = dot(c, vec3<f32>(0.299, 0.587, 0.114));
        let extra_dark = clamp((luma - 0.20) * 0.72, 0.22, 0.58);
        c = mix(c, vec3<f32>(0.04, 0.05, 0.07), extra_dark);
    }
    c = mix(c, t.rgb, clamp(t.a * scene.g2.z, 0.0, 1.0));
    let spec_pos = px - r.xy - vec2<f32>(-0.38, -0.42) * r.zw;
    let spec = safe_pow(max(1.0 - length(spec_pos / max(r.zw * 0.28, vec2<f32>(1.0))), 0.0), 2.0) * 0.45;
    return clamp(c + rim_light(grad_rr(px, r, p.w), d, k, dpr, spec_scale) + vec3<f32>(spec * scene.g1.z * spec_scale), vec3<f32>(0.0), vec3<f32>(1.0));
}

// Thick 3D glass slab helpers (evaluated in Y-up local slab coordinates, converted to/from Y-down).

fn tilt_m(a: vec2<f32>) -> mat3x3<f32> {
    let cx = cos(a.x);
    let sx = sin(a.x);
    let cy = cos(a.y);
    let sy = sin(a.y);
    let ry = mat3x3<f32>(
        vec3<f32>(cy, 0.0, -sy),
        vec3<f32>(0.0, 1.0, 0.0),
        vec3<f32>(sy, 0.0, cy),
    );
    let rx = mat3x3<f32>(
        vec3<f32>(1.0, 0.0, 0.0),
        vec3<f32>(0.0, cx, sx),
        vec3<f32>(0.0, -sx, cx),
    );
    return ry * rx;
}

fn wobble(p_yup: vec2<f32>, r_zw: vec2<f32>, tap_age: f32, tap_strength: f32) -> f32 {
    if tap_strength <= 0.0 {
        return 0.0;
    }
    let th = safe_atan2(p_yup.y, p_yup.x);
    return tap_strength * exp(-tap_age * 1.6) * min(r_zw.x, r_zw.y) * 0.09
        * (sin(3.0 * th + tap_age * 11.0) + 0.60 * sin(5.0 * th - tap_age * 8.0 + 1.3));
}

struct ThickHit {
    sd: f32,
    p_yup: vec2<f32>,
    m: mat3x3<f32>,
    d_ray: vec3<f32>,
};

fn thick_hit(px: vec2<f32>, r: vec4<f32>, rad: f32, tilt_xy: vec2<f32>, tap_age: f32, tap_strength: f32) -> ThickHit {
    let depth_eye = 5.0 * max(max(r.z, r.w), 1.0);
    let m = tilt_m(tilt_xy);
    let mt = transpose(m);
    let o = mt * vec3<f32>(0.0, 0.0, depth_eye);
    let rel_yup = vec2<f32>(px.x - r.x, -(px.y - r.y));
    let d_ray = mt * normalize(vec3<f32>(rel_yup, -depth_eye));
    let dz = select(d_ray.z, -1e-4, abs(d_ray.z) < 1e-4);
    let p_yup = o.xy + d_ray.xy * (-o.z / dz);
    let sd = sd_rr(p_yup, vec4<f32>(0.0, 0.0, r.zw), rad) - wobble(p_yup, r.zw, tap_age, tap_strength);
    return ThickHit(sd, p_yup, m, d_ray);
}

fn env_at(rw: vec3<f32>, px: vec2<f32>, dpr: f32) -> vec3<f32> {
    let env_px = px + vec2<f32>(rw.x, -rw.y) * 60.0 * dpr;
    var c = bg_lod(env_px, scene.g2.y + 1.0) * 0.80;
    c += vec3<f32>(1.0) * safe_pow(max(dot(rw, normalize(vec3<f32>(-0.50, 0.62, 0.60))), 0.0), 24.0) * 1.1;
    c += vec3<f32>(0.90) * safe_pow(max(dot(rw, normalize(vec3<f32>(0.55, -0.50, 0.67))), 0.0), 40.0) * 0.50;
    return c;
}

struct ThickSample {
    val: f32,
    tir: f32,
};

fn thick_trace_channel(
    ch_offset: f32,
    d_ray: vec3<f32>,
    n3: vec3<f32>,
    base: vec2<f32>,
    depth: f32,
    gap: f32,
    m: mat3x3<f32>,
    center_px: vec2<f32>,
    split_x: f32,
    channel_idx: i32,
) -> ThickSample {
    let ior = 1.5 + ch_offset * scene.g1.y * 0.12;
    let r1 = refract(d_ray, n3, 1.0 / ior);
    let pe = vec3<f32>(base + r1.xy * depth / max(-r1.z, 0.05), -depth);
    var r2 = refract(r1, vec3<f32>(0.0, 0.0, 1.0), ior);
    var tir = 0.0;
    if dot(r2, r2) < 0.01 {
        r2 = normalize(vec3<f32>(r1.xy * 0.30, -1.0));
        tir = 1.0 / 3.0;
    }
    let pw = m * pe;
    let rw = m * r2;
    let s_yup = pw.xy + rw.xy * ((-depth - gap - pw.z) / min(rw.z, -0.05));
    let s_px = center_px + vec2<f32>(s_yup.x, -s_yup.y);
    let rgb = scene_at(s_px, split_x);
    var val = rgb.g;
    if channel_idx == 0 {
        val = rgb.r;
    } else if channel_idx == 2 {
        val = rgb.b;
    }
    return ThickSample(val, tir);
}

fn thick_glass(px: vec2<f32>, hit: ThickHit, split_x: f32) -> vec3<f32> {
    let r = u.rect_center_half;
    let p = u.params;
    let t = u.tint;
    let tap_age = u.state.x;
    let tap_strength = u.state.y;
    let dpr = max(scene.screen_dpr_time.z, 0.5);
    let hmin = max(min(r.z, r.w), 1.0);
    if px.x < split_x {
        return css_blur(blur_bg(px, scene.g2.y), t, max(-hit.sd, 0.0), px, r, dpr);
    }
    let fs = smooth_field(hit.p_yup, vec4<f32>(0.0, 0.0, r.zw), p.w);
    let fd = max(fs.d + wobble(hit.p_yup, r.zw, tap_age, tap_strength), 0.0);
    let bez = max(min(p.y * scene.g2.x, hmin), 1.0);
    let k = 1.0 - clamp(fd / bez, 0.0, 1.0);
    var g = fs.n * 0.85 * k / sqrt(max(1.0 - k * k, 0.015));
    if tap_strength > 0.0 {
        let tap_yup = vec2<f32>(u.thick_tilt_tap.z, -u.thick_tilt_tap.w);
        let v = hit.p_yup - tap_yup;
        let rv = length(v) + 1e-3;
        let w = (rv - tap_age * hmin * 1.1) / max(hmin * 1.05, 1.0);
        g += (v / rv) * tap_strength * exp(-tap_age) * 0.75 * cos(w * 4.5) * exp(-w * w);
    }
    let n3 = normalize(vec3<f32>(g, 1.0));
    let u_ease = 1.0 - clamp(fd / hmin, 0.0, 1.0);
    let base = hit.p_yup * mix(1.0 / max(p.z, 0.25), 1.0, u_ease * u_ease);
    let depth = p.x * scene.g1.x / 1.8;
    let gap = depth * 0.50;

    let sr = thick_trace_channel(-1.0, hit.d_ray, n3, base, depth, gap, hit.m, r.xy, split_x, 0);
    let sg = thick_trace_channel( 0.0, hit.d_ray, n3, base, depth, gap, hit.m, r.xy, split_x, 1);
    let sb = thick_trace_channel( 1.0, hit.d_ray, n3, base, depth, gap, hit.m, r.xy, split_x, 2);
    var c = vec3<f32>(sr.val, sg.val, sb.val);
    let tir = sr.tir + sg.tir + sb.tir;

    c *= 1.0 - 0.18 * k - 0.25 * tir;
    c = mix(c, t.rgb, clamp(t.a * scene.g2.z, 0.0, 1.0));
    let fresnel = 0.04 + 0.96 * safe_pow(1.0 - clamp(dot(-hit.d_ray, n3), 0.0, 1.0), 5.0);
    let refl = clamp(max(fresnel, safe_pow(k, 3.0) * 0.45) * scene.g1.z, 0.0, 1.0);
    c = mix(c, env_at(hit.m * reflect(hit.d_ray, n3), px, dpr), refl);
    let iri = vec3<f32>(0.50) + vec3<f32>(0.50) * cos(
        6.2832 * (vec3<f32>(safe_atan2(fs.n.y, fs.n.x) / 6.2832 * 1.5) + vec3<f32>(0.0, 0.33, 0.67)),
    );
    return clamp(c + iri * exp(-fd / (1.6 * dpr)) * scene.g1.y * 2.0, vec3<f32>(0.0), vec3<f32>(1.0));
}

// Clean frosted compositor glass for Transparent backdrop or Solid mode (no stale tex_bg sampling).
fn transparent_panel_glass(px: vec2<f32>, d: f32, dpr: f32, spec_scale: f32) -> vec4<f32> {
    let r = u.rect_center_half;
    let p = u.params;
    let t = u.tint;
    let hover_t = clamp(u.state.z, 0.0, 1.0);
    let fs = smooth_field(px, r, p.w);
    let bez = max(min(p.y * scene.g2.x, min(r.z, r.w)), 1.0);
    let k = 1.0 - clamp(fs.d / bez, 0.0, 1.0);
    let b = bend_at(k);
    let ny = clamp((px.y - (r.y - r.w)) / max(r.w * 2.0, 1.0), 0.0, 1.0);
    let top_sheen = safe_pow(1.0 - ny, 1.8) * (0.065 + 0.03 * hover_t);
    let disp_axis = clamp(dot(fs.n, vec2<f32>(0.7071, -0.7071)), -1.0, 1.0);
    let chroma = vec3<f32>(
        max(disp_axis, 0.0) * 0.50 + max(-disp_axis, 0.0) * 0.10,
        0.22 * abs(disp_axis),
        max(-disp_axis, 0.0) * 0.60 + max(disp_axis, 0.0) * 0.16,
    ) * scene.g1.y * b * 1.4;
    let rim = rim_light(grad_rr(px, r, p.w), d, k, dpr, spec_scale);
    let base_rgb = t.rgb * (1.0 - 0.16 * b - 0.08 * b * max(fs.n.y, 0.0))
        + vec3<f32>(0.85, 0.90, 1.0) * top_sheen
        + chroma;
    let rim_energy = clamp((rim.r + rim.g + rim.b) / 3.0, 0.0, 0.95);
    let body_a = clamp(t.a + 0.04 * hover_t, 0.08, 0.90);
    let out_a = clamp(body_a + b * 0.10 + rim_energy * 0.42, 0.0, 0.95);
    let final_rgb = clamp(base_rgb + rim * 0.85, vec3<f32>(0.0), vec3<f32>(1.0));
    return vec4<f32>(final_rgb, out_a);
}

struct GlassEval {
    rgb_gamma: vec3<f32>,
    glass_a: f32,
    out_a: f32,
};

fn evaluate_glass_element(px: vec2<f32>) -> GlassEval {
    let r = u.rect_center_half;
    let p = u.params;
    let opacity = clamp(u.state.w, 0.0, 1.0);
    let elem_kind = u.elem_meta.x;
    let shadow_on = u.elem_meta.y > 0.5;
    let flags = u32(max(round(u.elem_meta.z), 0.0));
    let adaptive_contrast = select(0.0, 1.0, (flags & 1u) != 0u);
    let split_enabled = (flags & 2u) != 0u;
    let split_x = select(-1e6, scene.counts_split.x, split_enabled);
    let spec_scale = u.elem_meta.w;
    let dpr = max(scene.screen_dpr_time.z, 0.5);

    if elem_kind > 1.5 && elem_kind < 2.5 {
        // Thick 3D glass slab
        let tilt = u.thick_tilt_tap.xy;
        let tap_age = u.state.x;
        let tap_strength = u.state.y;
        let hit = thick_hit(px, r, p.w, tilt, tap_age, tap_strength);
        var shadow_a = 0.0;
        if shadow_on {
            let sh = thick_hit(px - vec2<f32>(0.0, 12.0 * dpr), r, p.w, tilt, tap_age, tap_strength);
            shadow_a = (1.0 - smoothstep(-6.0 * dpr, 24.0 * dpr, sh.sd)) * scene.g2.w * opacity;
        }
        let cov = clamp(0.5 - hit.sd, 0.0, 1.0) * opacity;
        let out_a = cov + shadow_a * (1.0 - cov);
        if cov <= 0.001 {
            return GlassEval(vec3<f32>(0.0), 0.0, out_a);
        }
        let rgb = thick_glass(px, hit, split_x);
        return GlassEval(rgb, cov, out_a);
    }

    let sd = sd_rr(px, r, p.w);
    let cov = clamp(0.5 - sd, 0.0, 1.0) * opacity;
    var shadow_a = 0.0;
    if shadow_on {
        if elem_kind > 0.5 && elem_kind < 1.5 {
            let sd_sh = sd_rr(px - vec2<f32>(0.0, 5.0 * dpr), r, p.w);
            shadow_a = (1.0 - smoothstep(-4.0 * dpr, 14.0 * dpr, sd_sh)) * scene.g2.w * 0.80 * opacity;
        } else {
            let sd_sh = sd_rr(px - vec2<f32>(0.0, 12.0 * dpr), r, p.w);
            shadow_a = (1.0 - smoothstep(-10.0 * dpr, 34.0 * dpr, sd_sh)) * scene.g2.w * opacity;
        }
    }

    if elem_kind > 2.5 {
        // Transparent compositor glass panel
        if cov <= 0.001 {
            return GlassEval(vec3<f32>(0.0), 0.0, shadow_a);
        }
        let d = max(-sd, 0.0);
        let tp = transparent_panel_glass(px, d, dpr, spec_scale);
        let glass_a = cov * tp.a;
        let out_a = glass_a + shadow_a * (1.0 - glass_a);
        return GlassEval(tp.rgb, glass_a, out_a);
    }

    let out_a = cov + shadow_a * (1.0 - cov);
    if cov <= 0.001 {
        return GlassEval(vec3<f32>(0.0), 0.0, out_a);
    }

    var rgb: vec3<f32>;
    if elem_kind > 0.5 && elem_kind < 1.5 {
        rgb = lens_glass(px, split_x, spec_scale);
    } else {
        rgb = panel_glass_data(r, p, u.tint, px, split_x, adaptive_contrast, spec_scale);
    }
    return GlassEval(rgb, cov, out_a);
}

@fragment
fn fs_glass_gamma(@builtin(position) frag_coord: vec4<f32>) -> @location(0) vec4<f32> {
    let ev = evaluate_glass_element(frag_coord.xy);
    if ev.out_a <= 0.001 {
        discard;
    }
    return vec4<f32>(ev.rgb_gamma * ev.glass_a, ev.out_a);
}

@fragment
fn fs_glass_linear(@builtin(position) frag_coord: vec4<f32>) -> @location(0) vec4<f32> {
    let ev = evaluate_glass_element(frag_coord.xy);
    if ev.out_a <= 0.001 {
        discard;
    }
    let lin = linear_from_gamma_rgb(ev.rgb_gamma);
    return vec4<f32>(lin * ev.glass_a, ev.out_a);
}
