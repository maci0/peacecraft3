// The launcher backdrop: project landscape artwork with procedural light and weather.
import bevy_render::globals::Globals;
import bevy_ui_render::ui_vertex_output::UiVertexOutput;

@group(0) @binding(1) var<uniform> globals: Globals;
@group(1) @binding(0) var landscape: texture_2d<f32>;
@group(1) @binding(1) var landscape_sampler: sampler;
// x: 0 ember sunset to 1 frozen night, y: scroll shade, z: entrance, w: motion.
@group(1) @binding(2) var<uniform> settings: vec4<f32>;

// Positions in launcher-landscape.png, as fractions of its size.
const SUN: vec2<f32> = vec2<f32>(0.70, 0.262);
const HORIZON: f32 = 0.29;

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
    for (var i = 0; i < 3; i++) {
        let depth = f32(i);
        var q = uv * (7.0 + depth * 5.0);
        q.y -= fall * t * (0.5 + depth * 0.12);
        q.x += sin(t * 0.35 + q.y * 0.6 + depth * 2.0) * 0.35 + depth * 31.7;
        let cell = floor(q);
        let seed = hash(cell + depth * 57.0);
        if seed < occupancy {
            let offset = vec2<f32>(hash(cell + 11.0), hash(cell + 23.0)) - 0.5;
            let d = length(fract(q) - 0.5 - offset * 0.7);
            let twinkle = 0.65 + 0.35 * sin(t * (1.0 + seed * 9.0) + seed * 90.0);
            light += smoothstep(radius, 0.0, d) * twinkle * (1.0 - depth * 0.22);
        }
    }
    return light;
}

fn aurora(p: vec2<f32>, t: f32, seed: f32) -> vec3<f32> {
    let edge = 0.15 + 0.045 * sin(p.x * 5.0 + t * 0.11 + seed)
        + 0.09 * (fbm(vec2<f32>(p.x * 3.0 + t * 0.05, seed)) - 0.5);
    let height = edge - p.y;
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
    let focus = vec2<f32>(0.66 + 0.2 * sin(t * 0.043), 0.42 + 0.2 * sin(t * 0.031));
    let p = (1.0 - visible) * focus + in.uv * visible;

    var colour = textureSample(landscape, landscape_sampler, p).rgb;
    let luminance = dot(colour, vec3<f32>(0.2126, 0.7152, 0.0722));

    // Only the bright river below the horizon glitters; dark land stays still.
    let water = smoothstep(0.36, 0.44, p.y) * smoothstep(0.03, 0.22, luminance);
    let ripple = noise(vec2<f32>(p.x * 90.0 + t * 0.5, p.y * 420.0 - t * 1.6));
    colour *= 1.0 + water * (ripple - 0.4) * 1.1;

    let cold = mix(
        colour * vec3<f32>(0.42, 0.72, 1.25),
        luminance * vec3<f32>(0.50, 0.86, 1.50),
        0.8,
    );
    colour = mix(colour, cold, frost);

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
    let valley = smoothstep(HORIZON, 0.38, p.y) * smoothstep(0.62, 0.42, p.y);
    let mist = fbm(vec2<f32>(p.x * 5.0 - t * 0.045, p.y * 16.0 + t * 0.02));
    let mist_colour = mix(vec3<f32>(0.30, 0.13, 0.05), vec3<f32>(0.10, 0.19, 0.30), frost);
    colour += mist_colour * valley * smoothstep(0.35, 0.85, mist) * 0.7;

    let screen = vec2<f32>(in.uv.x * aspect, in.uv.y);
    if frost > 0.0 {
        let sky = smoothstep(0.24, 0.16, p.y);
        colour += (aurora(p, t, 1.0) + aurora(p + vec2<f32>(0.3, 0.05), t * 1.2, 9.0) * 0.7)
            * sky * frost * 0.75;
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
