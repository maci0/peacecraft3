// Single-pass settled launcher composite: combines cached static UI layers
// (below/above logo), animated logo gold sheen, and animated sky backdrop
// with opaque-foreground early-out in one fullscreen triangle draw.
// Frame-constant quantities are precomputed on the CPU into `CompositeFrame`.

struct CompositeFrame {
    // x: t (elapsed * motion), y: frost, z: has_above (0 or 1), w: has_logo (0 or 1)
    flags: vec4<f32>,
    // xy: p_origin = (1 - visible) * focus, zw: visible
    uv_xform: vec4<f32>,
    // x: aspect, y: art_aspect, z: texel, w: post_scale
    metrics: vec4<f32>,
    // xy: screen_offset (look.xy * 0.03), z: logo_sweep, w: logo_sheen_scale
    anim: vec4<f32>,
    // xyz: sunlit * 0.45, w: logo_alpha
    sunlit_alpha: vec4<f32>,
    // xyz: wall, w: 0
    wall: vec4<f32>,
    // xyz: beacon * burning, w: 0
    beacon_burning: vec4<f32>,
    // xyz: sunlight * pulse, w: 0
    sunlight_pulse: vec4<f32>,
    // xyz: mist_colour * 0.7, w: 0
    mist_colour: vec4<f32>,
    // xy: logo min physical px, zw: 1.0 / logo size physical px
    logo_rect: vec4<f32>,
    // xy: clip min physical px, zw: clip max physical px
    logo_clip: vec4<f32>,
}

@group(0) @binding(0) var<uniform> frame: CompositeFrame;
@group(0) @binding(1) var landscape: texture_2d<f32>;
@group(0) @binding(2) var linear_sampler: sampler;
@group(0) @binding(3) var below_tex: texture_2d<f32>;
@group(0) @binding(4) var above_tex: texture_2d<f32>;
@group(0) @binding(5) var logo_tex: texture_2d<f32>;

struct VsOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn vertex(@builtin(vertex_index) idx: u32) -> VsOut {
    let x = f32((idx & 1u) << 2u) - 1.0;
    let y = 1.0 - f32((idx & 2u) << 1u);
    var out: VsOut;
    out.position = vec4<f32>(x, y, 0.0, 1.0);
    out.uv = vec2<f32>((x + 1.0) * 0.5, (1.0 - y) * 0.5);
    return out;
}

const SUN: vec2<f32> = vec2<f32>(0.70, 0.262);
const HORIZON: f32 = 0.29;
const KEEP: vec2<f32> = vec2<f32>(0.853, 0.303);
const KEEP_HEIGHT: f32 = 0.094;

fn hash(p: vec2<f32>) -> f32 {
    var q = fract(p * vec2<f32>(0.1031, 0.1030));
    q += dot(q, q.yx + 33.33);
    return fract((q.x + q.y) * q.x);
}

fn noise(p: vec2<f32>) -> f32 {
    let cell = floor(p);
    let f = fract(p);
    let s = f * f * (3.0 - 2.0 * f);
    return mix(
        mix(hash(cell), hash(cell + vec2<f32>(1.0, 0.0)), s.x),
        mix(hash(cell + vec2<f32>(0.0, 1.0)), hash(cell + vec2<f32>(1.0, 1.0)), s.x),
        s.y,
    );
}

fn fbm(p: vec2<f32>) -> f32 {
    return noise(p) * 0.55 + noise(p * 2.1 + 7.3) * 0.3 + noise(p * 4.3 + 19.1) * 0.15;
}

fn particles(uv: vec2<f32>, t: f32, fall: f32, radius: f32, occupancy: f32) -> f32 {
    var light = 0.0;
    let r2 = radius * radius;
    for (var i = 0; i < 3; i++) {
        let depth = f32(i);
        var q = uv * (7.0 + depth * 5.0);
        q.y -= fall * t * (0.5 + depth * 0.12);
        q.x += sin(t * 0.35 + q.y * 0.6 + depth * 2.0) * 0.35 + depth * 31.7;
        let cell = floor(q);
        let seed = hash(cell + depth * 57.0);
        if seed < occupancy {
            let offset = vec2<f32>(hash(cell + 11.0), hash(cell + 23.0)) - 0.5;
            let diff = fract(q) - 0.5 - offset * 0.7;
            let d2 = dot(diff, diff);
            if d2 < r2 {
                let d = sqrt(d2);
                let twinkle = 0.65 + 0.35 * sin(t * (1.0 + seed * 9.0) + seed * 90.0);
                light += (1.0 - smoothstep(0.0, radius, d)) * twinkle * (1.0 - depth * 0.22);
            }
        }
    }
    return light;
}

fn aurora(p: vec2<f32>, t: f32, seed: f32) -> vec3<f32> {
    let edge = 0.15 + 0.045 * sin(p.x * 5.0 + t * 0.11 + seed)
        + 0.09 * (fbm(vec2<f32>(p.x * 3.0 + t * 0.05, seed)) - 0.5);
    let height = edge - p.y;
    if height <= -0.014 {
        return vec3<f32>(0.0);
    }
    let curtain = smoothstep(-0.014, 0.012, height) * exp(-max(height, 0.0) * 13.0);
    let folds = 0.35 + 0.65 * noise(vec2<f32>(p.x * 42.0 + t * 0.3, seed + t * 0.12));
    let sweep = smoothstep(0.25, 0.7, noise(vec2<f32>(p.x * 2.6 - t * 0.06, seed + 4.0)));
    let colour = mix(
        vec3<f32>(0.06, 0.72, 0.46),
        vec3<f32>(0.34, 0.16, 0.78),
        smoothstep(0.0, 0.13, height),
    );
    return colour * curtain * folds * sweep;
}

fn tower(q: vec2<f32>, x: f32, half_width: f32, top: f32, roof: f32, pixel: f32) -> vec2<f32> {
    let dx = q.x - x;
    let merlon = 0.028 * step(0.5, fract((dx + half_width) / half_width * 2.5));
    let spire = max(half_width * 1.25 - abs(dx), 0.0) * roof;
    let height = top + select(merlon, spire, roof > 0.0);
    let wide = half_width * select(1.0, 1.25, q.y > top - 0.05);
    let cover = min(wide - abs(dx), height - q.y);
    let lit = (1.0 - smoothstep(-wide, -wide * 0.5, dx)) * smoothstep(0.1, 0.6, q.y);
    return vec2<f32>(clamp(cover / pixel + 0.5, 0.0, 1.0), lit);
}

fn keep(q: vec2<f32>, pixel: f32) -> vec2<f32> {
    var out = tower(q, 0.06, 0.47, 0.20, 0.0, pixel) * vec2<f32>(1.0, 0.0);
    let parts = array<vec4<f32>, 5>(
        vec4<f32>(-0.05, 0.19, 0.50, 0.0),
        vec4<f32>(-0.46, 0.085, 0.40, 2.3),
        vec4<f32>(0.52, 0.075, 0.33, 2.3),
        vec4<f32>(-0.17, 0.055, 0.66, 2.6),
        vec4<f32>(0.21, 0.07, 0.86, 0.0),
    );
    for (var i = 0; i < 5; i++) {
        let part = parts[i];
        let next = tower(q, part.x, part.y, part.z, part.w, pixel);
        out = mix(out, vec2<f32>(max(out.x, next.x), next.y), next.x);
    }
    return out;
}

fn window_glow(q: vec2<f32>, at: vec2<f32>) -> f32 {
    let d = abs(q - at) / vec2<f32>(0.013, 0.026);
    return exp(-dot(d, d));
}

fn compute_sky(uv: vec2<f32>, frag_pos: vec2<f32>) -> vec3<f32> {
    let t = frame.flags.x;
    let frost = frame.flags.y;
    let p = frame.uv_xform.xy + uv * frame.uv_xform.zw;

    var colour = textureSampleLevel(landscape, linear_sampler, p, 0.0).rgb;
    let luminance = dot(colour, vec3<f32>(0.2126, 0.7152, 0.0722));

    let water = smoothstep(0.36, 0.44, p.y) * smoothstep(0.03, 0.22, luminance);
    if water > 0.0 {
        let ripple = noise(vec2<f32>(p.x * 90.0 + t * 0.5, p.y * 420.0 - t * 1.6));
        colour *= 1.0 + water * (ripple - 0.4) * 1.1;
    }

    let cold = mix(
        colour * vec3<f32>(0.42, 0.72, 1.25),
        luminance * vec3<f32>(0.50, 0.86, 1.50),
        0.8,
    );
    colour = mix(colour, cold, frost);

    let shape = vec2<f32>(frame.metrics.y, -1.0);
    let site = (p - KEEP) * shape / KEEP_HEIGHT;
    if abs(site.x) < 0.8 && site.y > -0.3 && site.y < 1.1 {
        let castle = keep(site, frame.metrics.z);
        let foot = smoothstep(-0.10, 0.06, site.y);
        colour = mix(colour, frame.wall.xyz + frame.sunlit_alpha.xyz * castle.y, castle.x * foot);
        let rooms = window_glow(site, vec2<f32>(-0.12, 0.34)) + window_glow(site, vec2<f32>(0.01, 0.34))
            + window_glow(site, vec2<f32>(-0.055, 0.42)) * 0.8 + window_glow(site, vec2<f32>(-0.46, 0.31))
            + window_glow(site, vec2<f32>(0.21, 0.62)) + window_glow(site, vec2<f32>(0.52, 0.23)) * 0.8;
        colour += vec3<f32>(1.0, 0.50, 0.14) * rooms * (0.8 + 0.2 * noise(vec2<f32>(t * 1.3, floor(site.x * 9.0))));
    }
    let fire = (site - vec2<f32>(0.21, 0.93)) * vec2<f32>(1.0, 0.8);
    let blaze = length(fire);
    if blaze < 3.0 {
        colour += frame.beacon_burning.xyz * (1.6 * exp(-blaze * 26.0) + 0.16 * exp(-blaze * 3.6));
    }

    let ray = (p - SUN) * vec2<f32>(frame.metrics.y, 1.0);
    let reach = length(ray);
    let direction = ray / max(reach, 0.0001);
    let shafts = noise(direction * 3.0 + t * 0.05) * noise(direction * 6.5 - t * 0.08)
        * smoothstep(0.02, 0.3, reach);
    colour += frame.sunlight_pulse.xyz * (0.30 * exp(-reach * 9.0) + 0.75 * shafts * exp(-reach * 3.2));

    let valley = smoothstep(HORIZON, 0.38, p.y) * (1.0 - smoothstep(0.42, 0.62, p.y));
    if valley > 0.0 {
        let mist = fbm(vec2<f32>(p.x * 5.0 - t * 0.045, p.y * 16.0 + t * 0.02));
        colour += frame.mist_colour.xyz * valley * smoothstep(0.35, 0.85, mist);
    }

    let screen = vec2<f32>(uv.x * frame.metrics.x, uv.y) + frame.anim.xy;
    if frost > 0.0 {
        let sky = 1.0 - smoothstep(0.16, 0.24, p.y);
        if sky > 0.0 {
            colour += (aurora(p, t, 1.0) + aurora(p + vec2<f32>(0.3, 0.05), t * 1.2, 9.0) * 0.7)
                * sky * frost * 0.75;
        }
        colour += vec3<f32>(0.62, 0.80, 1.0)
            * particles(screen, t, 1.0, 0.06, 0.6) * frost * 0.55;
    }
    if frost < 1.0 {
        let embers = particles(screen + 3.7, t, -1.0, 0.07, 0.32) * smoothstep(-0.1, 0.8, uv.y);
        colour += vec3<f32>(1.0, 0.36, 0.06) * embers * (1.0 - frost) * 1.3;
    }

    colour *= mix(0.7, 1.0, smoothstep(0.0, 0.5, uv.x));
    colour *= mix(1.0, 0.55, smoothstep(0.55, 1.0, uv.y));
    colour *= frame.metrics.w;
    colour += (hash(frag_pos) - 0.5) / 512.0;
    return max(colour, vec3<f32>(0.0));
}

@fragment
fn fragment(in: VsOut) -> @location(0) vec4<f32> {
    var above = vec4<f32>(0.0);
    if frame.flags.z > 0.5 {
        above = textureSampleLevel(above_tex, linear_sampler, in.uv, 0.0);
        if above.a >= 0.999 {
            return vec4<f32>(above.rgb, 1.0);
        }
    }

    var fg = textureSampleLevel(below_tex, linear_sampler, in.uv, 0.0);

    if frame.flags.w > 0.5 {
        let pos = in.position.xy;
        let luv = (pos - frame.logo_rect.xy) * frame.logo_rect.zw;
        if luv.x >= 0.0 && luv.x <= 1.0 && luv.y >= 0.0 && luv.y <= 1.0
            && pos.x >= frame.logo_clip.x && pos.y >= frame.logo_clip.y
            && pos.x <= frame.logo_clip.z && pos.y <= frame.logo_clip.w
        {
            let src = textureSampleLevel(logo_tex, linear_sampler, luv, 0.0);
            let dist = (luv.x + luv.y * 0.12 - frame.anim.z) * 9.0;
            let sheen = exp(-dist * dist) * frame.anim.w;
            let la = src.a * frame.sunlit_alpha.w;
            let lrgb = src.rgb * (1.0 + sheen * 1.8);
            fg = vec4<f32>(lrgb * la + fg.rgb * (1.0 - la), la + fg.a * (1.0 - la));
        }
    }

    if frame.flags.z > 0.5 {
        fg = vec4<f32>(above.rgb + fg.rgb * (1.0 - above.a), above.a + fg.a * (1.0 - above.a));
    }

    if fg.a >= 0.999 {
        return vec4<f32>(fg.rgb, 1.0);
    }

    let sky = compute_sky(in.uv, in.position.xy);
    return vec4<f32>(fg.rgb + sky * (1.0 - fg.a), 1.0);
}
