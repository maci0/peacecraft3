// Every launcher surface, drawn in the material of the project logo's shield:
// bevelled gold, pitted dark stone, diamond studs and oak-green enamel.
import bevy_render::globals::Globals;
import bevy_ui_render::ui_vertex_output::UiVertexOutput;

@group(0) @binding(1) var<uniform> globals: Globals;
// x: surface kind, y: pixels in one rem, z: motion, w: disabled.
@group(1) @binding(0) var<uniform> surface: vec4<f32>;
// x: hover, y: selected, z: pressed, w: keyboard focus. Each eases between 0 and 1.
@group(1) @binding(1) var<uniform> state: vec4<f32>;

// Order of `Kind` in plate.rs.
const PLATE: i32 = 0;
const BAR: i32 = 1;
const GOLD: i32 = 2;
const STONE: i32 = 3;
const WELL: i32 = 4;
const TAB: i32 = 5;
const CHAIN: i32 = 6;

const LIGHT: vec2<f32> = vec2<f32>(-0.45, -0.89);
const FOCUS: vec3<f32> = vec3<f32>(1.0, 0.93, 0.72);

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

// `light` runs from -1, turned away, to 1, facing the light.
fn gold(light: f32, p: vec2<f32>) -> vec3<f32> {
    let grain = (fbm(p * 5.0) - 0.5) * 0.7;
    let l = clamp(light + grain, -1.0, 1.0);
    let shadowed = mix(vec3<f32>(0.040, 0.015, 0.003), vec3<f32>(0.50, 0.25, 0.034), smoothstep(-1.0, 0.1, l));
    return mix(shadowed, vec3<f32>(1.0, 0.78, 0.33), smoothstep(0.1, 1.0, l));
}

fn stone(p: vec2<f32>) -> vec3<f32> {
    let broad = fbm(p * 0.55);
    let pits = smoothstep(0.62, 0.8, noise(p * 6.5)) * 0.45;
    let grain = noise(p * 19.0);
    return vec3<f32>(0.0125, 0.0135, 0.0150) * (0.35 + broad * 1.1 + grain * 0.25 - pits);
}

struct Edge {
    // Distance inside a rectangle with cut corners; negative outside.
    depth: f32,
    // How far the nearest edge faces the light.
    lit: f32,
}

fn edge(p: vec2<f32>, size: vec2<f32>, cut: f32) -> Edge {
    let near = min(p, size - p);
    let side = select(vec2<f32>(1.0), vec2<f32>(-1.0), p < size * 0.5);
    let corner = (near.x + near.y - cut) * 0.7071;
    var out: Edge;
    if corner < min(near.x, near.y) {
        out.depth = corner;
        out.lit = dot(side * 0.7071, LIGHT);
    } else if near.x < near.y {
        out.depth = near.x;
        out.lit = side.x * LIGHT.x;
    } else {
        out.depth = near.y;
        out.lit = side.y * LIGHT.y;
    }
    return out;
}

// A moulding across `width`: up one side, a narrow crown, down the other.
fn moulding(depth: f32, lit: f32, width: f32) -> f32 {
    let t = depth / width;
    return mix(mix(lit, 0.45, smoothstep(0.36, 0.44, t)), -lit, smoothstep(0.56, 0.64, t));
}

// Colour and coverage of a four-sided stud.
fn stud(p: vec2<f32>, centre: vec2<f32>, radius: f32, pixel: f32) -> vec4<f32> {
    let d = p - centre;
    let reach = abs(d.x) + abs(d.y);
    let facet = dot(sign(d) * 0.7071, LIGHT);
    let rim = smoothstep(radius * 0.72, radius * 0.72 + pixel, reach);
    let colour = mix(gold(facet, p + 3.0), gold(-facet * 0.6 - 0.2, p) * 0.45, rim);
    return vec4<f32>(colour, clamp((radius - reach) / pixel, 0.0, 1.0));
}

fn plate(p: vec2<f32>, size: vec2<f32>, pixel: f32) -> vec4<f32> {
    let e = edge(p, size, 1.5);
    let outline = 0.1;
    let width = 0.62;
    let inner = e.depth - outline - width;
    var colour = stone(p) * mix(1.35, 0.8, p.y / size.y);
    // The frame throws a shadow onto the stone, deeper under its top edge.
    let sunk = min(inner, (p.y - outline - width) * 0.55);
    colour *= mix(0.25, 1.0, smoothstep(0.0, 1.1, sunk));
    let frame = gold(moulding(e.depth - outline, e.lit, width), p);
    colour = mix(frame, colour, smoothstep(0.0, pixel, inner));
    colour *= mix(0.1, 1.0, smoothstep(0.0, pixel, e.depth - outline));
    var alpha = clamp(e.depth / pixel + 0.5, 0.0, 1.0);
    let corner = select(size - 1.02, vec2<f32>(1.02), p < size * 0.5);
    let diamond = stud(p, corner, 1.0, pixel);
    colour = mix(colour, diamond.rgb, diamond.a);
    alpha = max(alpha, diamond.a);
    return vec4<f32>(colour, alpha);
}

fn bar(p: vec2<f32>, size: vec2<f32>, pixel: f32) -> vec4<f32> {
    let depth = size.y - p.y;
    let width = 0.42;
    var colour = stone(p) * mix(2.0, 0.9, p.y / size.y);
    colour = mix(gold(moulding(depth, LIGHT.y, width), p), colour, smoothstep(width, width + pixel, depth));
    return vec4<f32>(colour, 1.0);
}

fn golden(p: vec2<f32>, size: vec2<f32>, pixel: f32) -> vec4<f32> {
    let e = edge(p, size, 0.8);
    let outline = 0.12;
    let bevel = 0.42;
    let press = 1.0 - 2.0 * state.z;
    let depth = e.depth - outline;
    let dome = 0.42 - 0.62 * p.y / size.y;
    let hammered = (fbm(p * 1.3) - 0.5) * 0.45;
    var light = mix(e.lit * press, dome * press + hammered + 0.12, smoothstep(bevel, bevel + pixel, depth));
    light += state.x * 0.22;
    var colour = gold(light, p);
    // An engraved line follows the bevel.
    let groove = abs(depth - bevel - 0.24);
    colour *= mix(0.42, 1.0, smoothstep(0.03, 0.03 + pixel, groove));
    // While hovered, light runs across the metal.
    let sweep = fract(globals.time / 2.2) * (size.x + 14.0) - 7.0;
    let shine = (p.x + p.y * 0.5 - sweep) / 1.6;
    colour *= 1.0 + exp(-shine * shine) * state.x * surface.z * 1.1;
    colour = mix(colour, vec3<f32>(dot(colour, vec3<f32>(0.3, 0.6, 0.1))) * vec3<f32>(0.75, 0.68, 0.55), surface.w);
    let border = mix(vec3<f32>(0.004, 0.003, 0.002), FOCUS, state.w);
    colour = mix(border, colour, smoothstep(0.0, pixel, depth));
    return vec4<f32>(colour, clamp(e.depth / pixel + 0.5, 0.0, 1.0));
}

fn tablet(p: vec2<f32>, size: vec2<f32>, pixel: f32) -> vec4<f32> {
    let e = edge(p, size, 0.5);
    let outline = 0.05;
    let width = 0.2;
    let depth = e.depth - outline;
    let inner = depth - width;
    let centre = (p - size * 0.5) / size;
    let press = 1.0 - state.z * 0.35;
    var colour = stone(p + 40.0) * 2.1 * press;
    // Enamel pools darker at its rim, as on the leaves of the logo.
    let glaze = smoothstep(0.9, 0.0, length(centre) * 1.5);
    let enamel = mix(vec3<f32>(0.006, 0.040, 0.014), vec3<f32>(0.022, 0.125, 0.040), glaze)
        * (0.75 + fbm(p * 1.4) * 0.5);
    colour = mix(colour, enamel, state.y);
    colour *= mix(0.45, 1.0, smoothstep(0.0, 0.45, min(inner, p.y - outline - width)));
    let glow = exp(-max(inner, 0.0) * 2.2) * state.x * (1.0 - surface.w);
    colour += vec3<f32>(0.34, 0.15, 0.02) * glow * 0.55;
    let strength = mix(mix(0.34, 0.8, state.x), 1.0, state.y) * mix(1.0, 0.45, surface.w);
    let rim = mix(gold(moulding(depth, e.lit, width), p) * strength, FOCUS, state.w);
    colour = mix(rim, colour, smoothstep(0.0, pixel, inner));
    colour *= smoothstep(0.0, pixel, depth);
    return vec4<f32>(colour, clamp(e.depth / pixel + 0.5, 0.0, 1.0));
}

fn well(p: vec2<f32>, size: vec2<f32>, pixel: f32) -> vec4<f32> {
    let e = edge(p, size, 0.3);
    let inner = e.depth - 0.09;
    let rim = gold(-e.lit, p) * 0.3;
    let floor_colour = stone(p) * 0.55 * mix(0.3, 1.0, smoothstep(0.0, 0.7, min(inner, p.y * 0.6)));
    return vec4<f32>(mix(rim, floor_colour, smoothstep(0.0, pixel, inner)), clamp(e.depth / pixel + 0.5, 0.0, 1.0));
}

fn tab(p: vec2<f32>, size: vec2<f32>, pixel: f32) -> vec4<f32> {
    // The selected tab lights up from a stud set into the bar's moulding.
    let base = vec2<f32>(size.x * 0.5, size.y - 0.62);
    let from_base = (p - vec2<f32>(size.x * 0.5, size.y)) / vec2<f32>(size.x * 0.55, size.y);
    let glow = exp(-from_base.x * from_base.x * 5.0 - from_base.y * from_base.y * 2.6) * (0.42 * state.y + 0.25 * state.x);
    var out = vec4<f32>(vec3<f32>(0.9, 0.46, 0.08), glow);
    let marker = stud(p, base, 0.6, pixel);
    out = mix(out, vec4<f32>(marker.rgb, 1.0), marker.a * state.y);
    let e = edge(p, size, 0.4);
    let ring = (1.0 - smoothstep(0.12, 0.12 + pixel, e.depth)) * step(0.0, e.depth) * state.w;
    return mix(out, vec4<f32>(FOCUS, 1.0), ring);
}

fn chain(p: vec2<f32>, size: vec2<f32>, pixel: f32) -> vec4<f32> {
    // Links alternate between face-on rings and edge-on bars, counted up from the plate.
    let pitch = 1.9;
    let up = size.y - p.y;
    var best = vec4<f32>(0.0);
    for (var side = 0; side < 2; side++) {
        let shift = f32(side) * pitch * 0.5;
        let local = vec2<f32>(p.x - size.x * 0.5, fract((up + shift) / pitch) * pitch - pitch * 0.5);
        let half_width = select(0.0, 0.36, side == 0);
        let q = vec2<f32>(abs(local.x), max(abs(local.y) - 0.3, 0.0));
        let ring = abs(length(q) - half_width);
        let radius = select(0.19, 0.16, side == 0);
        let inside = clamp((radius - ring) / pixel, 0.0, 1.0);
        let round = (local.x - sign(local.x) * half_width) / radius;
        let colour = gold(-round * 0.6 - 0.15, p) * mix(1.0, 0.25, smoothstep(0.55, 1.0, ring / radius));
        best = mix(best, vec4<f32>(colour, 1.0), inside);
    }
    return best;
}

@fragment
fn fragment(in: UiVertexOutput) -> @location(0) vec4<f32> {
    // Work in rem, so the metal keeps its proportions at every display scale.
    let rem = max(surface.y, 1.0);
    let size = in.size / rem;
    let p = in.uv * size;
    let pixel = 1.0 / rem;
    switch i32(surface.x) {
        case PLATE: { return plate(p, size, pixel); }
        case BAR: { return bar(p, size, pixel); }
        case GOLD: { return golden(p, size, pixel); }
        case STONE: { return tablet(p, size, pixel); }
        case WELL: { return well(p, size, pixel); }
        case TAB: { return tab(p, size, pixel); }
        case CHAIN: { return chain(p, size, pixel); }
        default: { return vec4<f32>(0.0); }
    }
}
