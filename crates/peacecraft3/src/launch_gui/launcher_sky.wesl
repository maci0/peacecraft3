// The launcher backdrop: project landscape artwork with procedural light and weather.
import bevy_render::globals::Globals;
import bevy_ui_render::ui_vertex_output::UiVertexOutput;

@group(0) @binding(1) var<uniform> globals: Globals;
@group(1) @binding(0) var landscape: texture_2d<f32>;
@group(1) @binding(1) var landscape_sampler: sampler;
// x: 0 ember sunset to 1 frozen night, y: scroll shade, z: entrance, w: motion.
@group(1) @binding(2) var<uniform> settings: vec4<f32>;
// xy: where the pointer is, from -1 to 1 across the window. It eases after the pointer.
@group(1) @binding(3) var<uniform> look: vec4<f32>;

// Positions in launcher-landscape.png, as fractions of its size.
const SUN: vec2<f32> = vec2<f32>(0.70, 0.262);
const HORIZON: f32 = 0.29;
// A hill crest, where the keep stands, and the keep's height.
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

// Three parallax layers of one soft particle per occupied cell. `fall` is -1 up, 1 down.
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

// Coverage of one tower: `top` is its height, `roof` the pitch of its spire or
// 0 for battlements. `lit` rises on the side that faces the sun.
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

// Coverage and sunlight of the keep; y points up from the crest it stands on.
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

fn window(q: vec2<f32>, at: vec2<f32>) -> f32 {
    let d = abs(q - at) / vec2<f32>(0.013, 0.026);
    return exp(-dot(d, d));
}

@fragment
fn fragment(in: UiVertexOutput) -> @location(0) vec4<f32> {
    let t = globals.time * settings.w;
    let frost = smoothstep(0.0, 1.0, settings.x);
    let aspect = in.size.x / max(in.size.y, 1.0);

    // Cover the window without stretching, on a slow camera drift that never leaves the art.
    let art = vec2<f32>(textureDimensions(landscape));
    let zoom = 1.07 + 0.03 * sin(t * 0.06);
    let cover = max(in.size.x / art.x, in.size.y / art.y) * zoom;
    let visible = in.size / (art * cover);
    let focus = vec2<f32>(0.70 + 0.16 * sin(t * 0.043), 0.34 + 0.14 * sin(t * 0.031)) + look.xy * 0.13;
    let p = (1.0 - visible) * focus + in.uv * visible;

    var colour = textureSample(landscape, landscape_sampler, p).rgb;
    let luminance = dot(colour, vec3<f32>(0.2126, 0.7152, 0.0722));

    // Only the bright river below the horizon glitters; dark land stays still.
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

    // A keep on the far hill, dark against the sky, with a beacon on its tallest tower.
    let shape = vec2<f32>(art.x / art.y, -1.0);
    let site = (p - KEEP) * shape / KEEP_HEIGHT;
    let texel = 1.4 / (art.y * cover * KEEP_HEIGHT);
    let sunlit = mix(vec3<f32>(0.34, 0.11, 0.025), vec3<f32>(0.07, 0.13, 0.24), frost);
    if abs(site.x) < 0.8 && site.y > -0.3 && site.y < 1.1 {
        let castle = keep(site, texel);
        let wall = mix(vec3<f32>(0.020, 0.013, 0.011), vec3<f32>(0.010, 0.017, 0.031), frost);
        // Its foot sinks into the haze and trees of the crest.
        let foot = smoothstep(-0.10, 0.06, site.y);
        colour = mix(colour, wall + sunlit * castle.y * 0.45, castle.x * foot);
        let rooms = window(site, vec2<f32>(-0.12, 0.34)) + window(site, vec2<f32>(0.01, 0.34))
            + window(site, vec2<f32>(-0.055, 0.42)) * 0.8 + window(site, vec2<f32>(-0.46, 0.31))
            + window(site, vec2<f32>(0.21, 0.62)) + window(site, vec2<f32>(0.52, 0.23)) * 0.8;
        colour += vec3<f32>(1.0, 0.50, 0.14) * rooms * (0.8 + 0.2 * noise(vec2<f32>(t * 1.3, floor(site.x * 9.0))));
    }
    let fire = (site - vec2<f32>(0.21, 0.93)) * vec2<f32>(1.0, 0.8);
    let burning = 0.75 + 0.25 * noise(vec2<f32>(t * 5.0, 4.0));
    let beacon = mix(vec3<f32>(1.0, 0.44, 0.10), vec3<f32>(0.30, 0.68, 1.0), frost);
    let blaze = length(fire);
    colour += beacon * burning * (1.6 * exp(-blaze * 26.0) + 0.16 * exp(-blaze * 3.6));

    // Sun bloom and shafts. Noise over the direction vector has no angular seam.
    let ray = (p - SUN) * vec2<f32>(art.x / art.y, 1.0);
    let reach = length(ray);
    let direction = ray / max(reach, 0.0001);
    let shafts = noise(direction * 3.0 + t * 0.05) * noise(direction * 6.5 - t * 0.08)
        * smoothstep(0.02, 0.3, reach);
    let pulse = 0.9 + 0.1 * sin(t * 0.5);
    let sunlight = mix(vec3<f32>(1.0, 0.42, 0.10), vec3<f32>(0.42, 0.72, 1.0), frost);
    colour += sunlight * pulse * (0.30 * exp(-reach * 9.0) + 0.75 * shafts * exp(-reach * 3.2));

    // Mist drifts through the valleys.
    let valley = smoothstep(HORIZON, 0.38, p.y) * (1.0 - smoothstep(0.42, 0.62, p.y));
    if valley > 0.0 {
        let mist = fbm(vec2<f32>(p.x * 5.0 - t * 0.045, p.y * 16.0 + t * 0.02));
        let mist_colour = mix(vec3<f32>(0.30, 0.13, 0.05), vec3<f32>(0.10, 0.19, 0.30), frost);
        colour += mist_colour * valley * smoothstep(0.35, 0.85, mist) * 0.7;
    }

    // Snow and embers are nearer than the hills, so they shift further.
    let screen = vec2<f32>(in.uv.x * aspect, in.uv.y) + look.xy * 0.03;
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
        let embers = particles(screen + 3.7, t, -1.0, 0.07, 0.32) * smoothstep(-0.1, 0.8, in.uv.y);
        colour += vec3<f32>(1.0, 0.36, 0.06) * embers * (1.0 - frost) * 1.3;
    }

    // Settle the side and foot of the picture behind the plate.
    colour *= mix(0.7, 1.0, smoothstep(0.0, 0.5, in.uv.x));
    colour *= mix(1.0, 0.55, smoothstep(0.55, 1.0, in.uv.y));
    colour *= 1.0 - 0.7 * settings.y;
    colour *= smoothstep(0.0, 1.0, settings.z);
    // One display step of grain hides banding in the dark sky.
    colour += (hash(in.position.xy) - 0.5) / 512.0;
    return vec4<f32>(max(colour, vec3<f32>(0.0)), 1.0);
}
