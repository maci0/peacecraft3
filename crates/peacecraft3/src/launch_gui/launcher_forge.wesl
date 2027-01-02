// Every launcher surface, drawn in the material of the project logo's shield:
// bevelled gold, pitted dark stone, diamond studs and oak-green enamel.
import bevy_ui_render::ui_vertex_output::UiVertexOutput;

// x: surface kind, y: pixels in one rem, z: motion, w: disabled.
@group(1) @binding(0) var<uniform> surface: vec4<f32>;
// x: hover, y: selected, z: pressed, w: keyboard focus. Each eases between 0 and 1.
// GOLD and FROST have no selected state; y is their mood, 0 ember to 1 frozen.
@group(1) @binding(1) var<uniform> state: vec4<f32>;

// Order of `Kind` in plate.rs.
const PLATE: i32 = 0;
const BAR: i32 = 1;
const GOLD: i32 = 2;
const POINT: i32 = 3;
const STONE: i32 = 4;
const WELL: i32 = 5;
const TAB: i32 = 6;
const CHAIN: i32 = 7;
const RULE: i32 = 8;
const FROST: i32 = 9;
const MOTION: i32 = 10;
const ROW: i32 = 11;

// The shield's lower outline: how far the point drops, and the cut shoulders above it.
const DROP: f32 = 2.4;
const SHOULDER: f32 = 1.4;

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
    let grain = (noise(p * 5.0) - 0.5) * 0.12;
    let l = clamp(light + grain, -1.0, 1.0);
    let shadowed = mix(vec3<f32>(0.040, 0.015, 0.003), vec3<f32>(0.50, 0.25, 0.034), smoothstep(-1.0, 0.1, l));
    return mix(shadowed, vec3<f32>(1.0, 0.78, 0.33), smoothstep(0.1, 1.0, l));
}

fn stone(p: vec2<f32>) -> vec3<f32> {
    let broad = fbm(p * 0.55);
    let pits = smoothstep(0.62, 0.8, noise(p * 6.5)) * 0.22;
    let grain = noise(p * 19.0);
    return vec3<f32>(0.0125, 0.0135, 0.0150) * (0.48 + broad * 0.88 + grain * 0.16 - pits);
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

// The upper part of the shield. Its lower edge is the seam with the point below.
fn plate(p: vec2<f32>, size: vec2<f32>, pixel: f32) -> vec4<f32> {
    let open = vec2<f32>(size.x, size.y + 9.0);
    let e = edge(p, open, 1.5);
    let outline = 0.1;
    let width = 0.62;
    let inner = e.depth - outline - width;
    var colour = stone(p) * mix(1.35, 0.8, p.y / size.y);
    // The frame throws a shadow onto the stone, deeper under its top edge.
    let sunk = min(inner, (p.y - outline - width) * 0.55);
    colour *= mix(0.25, 1.0, smoothstep(0.0, 1.1, sunk));
    // A fine gold wire follows the frame on the stone. Clip the corners more
    // deeply here, leaving a triangular socket behind each diamond.
    let wire = abs(min(edge(p, open, 2.65).depth, size.y - p.y + 0.42) - 1.06);
    colour = mix(colour, vec3<f32>(0.26, 0.13, 0.032), 1.0 - smoothstep(0.018, 0.018 + pixel, wire));
    if inner < pixel {
        let frame = gold(moulding(e.depth - outline, e.lit, width), p);
        colour = mix(frame, colour, smoothstep(0.0, pixel, inner));
        colour *= mix(0.1, 1.0, smoothstep(0.0, pixel, e.depth - outline));
    }
    var alpha = clamp(e.depth / pixel + 0.5, 0.0, 1.0);
    let side = min(p.x, size.x - p.x);
    let mirrored = vec2<f32>(side, p.y);
    let lower = p.y > size.y * 0.5;
    if side < 2.1 || abs(side - 4.75) < 0.8 {
        // Diamonds hold the corners and the seam; bolts carry the chains.
        let corner = stud(p, vec2<f32>(select(size.x - 1.02, 1.02, p.x < size.x * 0.5), select(1.02, size.y, lower)), 1.0, pixel);
        colour = mix(colour, corner.rgb, corner.a);
        let bolt = stud(mirrored, vec2<f32>(4.75, 0.42), 0.72, pixel);
        colour = mix(colour, bolt.rgb, bolt.a);
        alpha = max(alpha, max(corner.a, bolt.a));
    }
    return vec4<f32>(colour, alpha);
}

// The lower outline of the shield at `x`, for a part that ends at size.y.
fn lower_edge(x: f32, size: vec2<f32>) -> f32 {
    let near = min(x, size.x - x);
    return size.y - DROP + min(near * DROP / (size.x * 0.5), near - SHOULDER);
}

// Straight sides, cut shoulders and a shallow point; the top edge is the seam.
fn point_edge(p: vec2<f32>, size: vec2<f32>) -> Edge {
    let near = min(p.x, size.x - p.x);
    let side = select(1.0, -1.0, p.x < size.x * 0.5);
    let slope = DROP / (size.x * 0.5);
    let long = 1.0 / sqrt(1.0 + slope * slope);
    let slant = (size.y - DROP + slope * near - p.y) * long;
    let shoulder = (near - SHOULDER + size.y - DROP - p.y) * 0.7071;
    var out: Edge;
    out.depth = near;
    out.lit = side * LIGHT.x;
    if shoulder < out.depth {
        out.depth = shoulder;
        out.lit = dot(vec2<f32>(side, 1.0) * 0.7071, LIGHT);
    }
    if slant < out.depth {
        out.depth = slant;
        out.lit = dot(vec2<f32>(side * slope, 1.0) * long, LIGHT);
    }
    return out;
}

fn bar(p: vec2<f32>, size: vec2<f32>, pixel: f32) -> vec4<f32> {
    let depth = size.y - p.y;
    let width = 0.42;
    var colour = stone(p) * mix(2.0, 0.9, p.y / size.y);
    colour = mix(gold(moulding(depth, LIGHT.y, width), p), colour, smoothstep(width, width + pixel, depth));
    return vec4<f32>(colour, 1.0);
}

// One half of the sprig pressed into the brass. Each leaf is the intersection
// of two arcs, split along its vein into a light and a dark enamel facet.
fn sprig(p: vec2<f32>, brass: vec3<f32>, pixel: f32) -> vec3<f32> {
    let q = vec2<f32>(p.x, abs(p.y));
    let index = clamp(floor((q.x - 0.4) / 1.35), 0.0, 2.0);
    let leaf = q - vec2<f32>(1.1 + index * 1.35, 0.72);
    let along = dot(leaf, vec2<f32>(0.6, 0.8));
    let across = dot(leaf, vec2<f32>(-0.8, 0.6));
    let arc = length(vec2<f32>(along, abs(across) + 0.93)) - 1.23;
    let stem = max(abs(q.x - 2.38) - 2.38, q.y - 0.055);
    let point = abs(q.x - 4.82) * 0.36 + q.y - 0.31;
    let groove = min(min(arc, stem), point);
    let shade = mix(vec3<f32>(0.028, 0.052, 0.016), vec3<f32>(0.124, 0.224, 0.062), step(0.0, across));
    let inlay = mix(shade, vec3<f32>(0.11, 0.044, 0.006), smoothstep(-0.07, 0.0, groove));
    return mix(inlay, brass, smoothstep(0.0, pixel, groove));
}

// The point of the shield. `control` is 1 for the Play control and 0 for trim.
fn golden(p: vec2<f32>, size: vec2<f32>, pixel: f32, control: f32) -> vec4<f32> {
    let outer = point_edge(p, size);
    let outline = 0.12;
    let bevel = 0.46;
    let press = 1.0 - 2.0 * state.z;
    var e = outer;
    if p.y < e.depth {
        e.depth = p.y;
        e.lit = -LIGHT.y;
    }
    let depth = e.depth - outline;
    let dome = 0.42 - 0.62 * p.y / size.y;
    // Brushed along the shield, over broad uneven hammering.
    let hammered = (noise(p * 0.7) - 0.5) * 0.16 + (noise(p * vec2<f32>(0.9, 11.0)) - 0.5) * 0.12;
    let face = max(0.08, dome * press + hammered + 0.21);
    var light = mix(e.lit * press, face, smoothstep(bevel, bevel + pixel, depth));
    light += state.x * (1.0 - state.z) * 0.16;
    var colour = gold(light, p);
    // An engraved line follows the bevel.
    let groove = abs(depth - bevel - 0.26);
    colour *= mix(0.42, 1.0, smoothstep(0.03, 0.03 + pixel, groove));
    let side = min(p.x, size.x - p.x);
    let middle = (size.y - DROP * 0.8) * 0.5;
    // Leave the centre free for lettering, dropping the ornament on small screens.
    if control > 0.0 && size.x >= 30.0 && side < 9.0 && abs(p.y - middle) < 1.8 {
        let local = vec2<f32>(side - 3.0, p.y - middle);
        colour = sprig(local, colour, pixel);
        let pin = stud(local, vec2<f32>(0.0), 0.72, pixel);
        colour = mix(colour, pin.rgb, pin.a);
    }
    if surface.z * control > 0.0 {
        // One glint travels inward from both sprigs as the pointer enters.
        let shine = (side - mix(-3.0, size.x * 0.5 + 3.0, state.x)) / 1.35;
        colour *= 1.0 + exp(-shine * shine) * (1.0 - state.z) * 0.65;
    }
    // The seam heats up under the pointer, or fills with cold light.
    let seam = mix(vec3<f32>(1.0, 0.30, 0.03), vec3<f32>(0.16, 0.52, 1.0), state.y);
    colour += seam * state.x * control * (exp(-max(p.y, 0.0) * 1.5) * 0.75 + exp(-max(p.y, 0.0) * 9.0));
    colour = mix(colour, vec3<f32>(dot(colour, vec3<f32>(0.3, 0.6, 0.1))) * vec3<f32>(0.62, 0.58, 0.50), surface.w);
    let border = mix(vec3<f32>(0.004, 0.003, 0.002), FOCUS, state.w);
    colour = mix(border, colour, smoothstep(0.0, pixel, depth));
    var alpha = clamp(outer.depth / pixel + 0.5, 0.0, 1.0);
    // The lower halves of the diamonds on the seam, and one that ends the point.
    let corner = stud(vec2<f32>(side, p.y), vec2<f32>(1.02, 0.0), 1.0, pixel);
    colour = mix(colour, corner.rgb, corner.a);
    let tip = stud(p, vec2<f32>(size.x * 0.5, size.y - 1.02), 0.78, pixel);
    colour = mix(colour, tip.rgb, tip.a);
    alpha = max(alpha, max(corner.a, tip.a));
    return vec4<f32>(colour, alpha);
}

fn tablet(p: vec2<f32>, size: vec2<f32>, pixel: f32) -> vec4<f32> {
    let e = edge(p, size, 0.5);
    let outline = 0.05;
    let width = 0.2;
    let depth = e.depth - outline;
    let inner = depth - width;
    let centre = (p - size * 0.5) / size;
    var colour = stone(p + 40.0) * 1.85;
    // Enamel pools darker at its rim, as on the leaves of the logo.
    if state.y > 0.0 {
        let glaze = 1.0 - smoothstep(0.0, 0.9, length(centre) * 1.5);
        let enamel = mix(vec3<f32>(0.006, 0.040, 0.014), vec3<f32>(0.022, 0.115, 0.040), glaze)
            * (0.85 + noise(p * 1.4) * 0.3);
        colour = mix(colour, enamel, state.y);
    }
    colour *= mix(0.45, 1.0, smoothstep(0.0, 0.45, min(inner, p.y - outline - width)));
    let glow = exp(-max(inner, 0.0) * 3.0) * state.x * (1.0 - surface.w);
    colour += vec3<f32>(0.13, 0.055, 0.01) * glow;
    colour *= 1.0 - 0.42 * state.z;
    let strength = mix(mix(0.34, 0.8, state.x), 1.0, state.y) * mix(1.0, 0.45, surface.w);
    let raised = e.lit * (1.0 - 2.0 * state.z);
    let rim = mix(gold(moulding(depth, raised, width), p) * strength, FOCUS, state.w);
    colour = mix(rim, colour, smoothstep(0.0, pixel, inner));
    // A gold tooth in the lower bevel marks selection even without colour.
    let tooth = abs(p.x - size.x * 0.5) * 0.5 + size.y - p.y;
    colour = mix(colour, vec3<f32>(1.0, 0.72, 0.26), state.y * (1.0 - smoothstep(0.50, 0.50 + pixel, tooth)));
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
    // An enamel pennant ends in the same diamond as the plate corners.
    let base = vec2<f32>(size.x * 0.5, size.y - 0.62);
    let x = abs(p.x - base.x) / base.x;
    let inset = min(base.x - abs(p.x - base.x) - 0.14, base.y - p.y - 0.52 * x);
    let enamel = mix(vec3<f32>(0.008, 0.042, 0.021), vec3<f32>(0.03, 0.13, 0.055), p.y / size.y);
    let trim = mix(gold(0.35, p), enamel, smoothstep(0.07, 0.07 + pixel, inset));
    let face_colour = mix(vec3<f32>(0.20, 0.105, 0.023), trim, state.y);
    let opacity = max(state.y, state.x * 0.36);
    var out = vec4<f32>(face_colour * (1.0 - 0.5 * state.z), opacity * smoothstep(0.0, pixel, inset));
    let marker = stud(p, base, 0.6, pixel);
    out = mix(out, vec4<f32>(marker.rgb, 1.0), marker.a * state.y);
    let e = edge(p, size, 0.4);
    let ring = (1.0 - smoothstep(0.12, 0.12 + pixel, e.depth)) * step(0.0, e.depth) * state.w;
    return mix(out, vec4<f32>(FOCUS, 1.0), ring);
}

// A captive brass diamond in a cut channel. Position and enamel both report
// the motion setting, independently of hover and keyboard focus.
fn motion_switch(p: vec2<f32>, size: vec2<f32>, pixel: f32) -> vec4<f32> {
    let q = p - vec2<f32>(1.95, size.y * 0.5 - 0.25);
    let recess = edge(q + vec2<f32>(1.52, 0.68), vec2<f32>(3.04, 1.36), 0.58);
    let rim = gold(-recess.lit * 0.7 + state.x * 0.35, p);
    let enamel = mix(vec3<f32>(0.008, 0.007, 0.006), vec3<f32>(0.018, 0.16, 0.052), surface.z);
    let channel = enamel * smoothstep(0.10, 0.48, recess.depth);
    var colour = mix(rim, channel, smoothstep(0.10, 0.10 + pixel, recess.depth));
    let pivot = vec2<f32>(mix(-0.83, 0.83, surface.z), 0.0);
    let knob = stud(q, pivot, 0.78 - state.z * 0.09, pixel);
    colour = mix(colour, knob.rgb * (1.0 + 0.5 * state.x), knob.a);
    let alpha = max(knob.a, smoothstep(0.0, pixel, recess.depth));
    let ring = 1.0 - smoothstep(0.045, 0.045 + pixel, abs(recess.depth + 0.23));
    return mix(vec4<f32>(colour, alpha), vec4<f32>(FOCUS, 1.0), state.w * ring);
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

// One line of a list: bare until the pointer or the keyboard reaches it.
fn row(p: vec2<f32>, size: vec2<f32>, pixel: f32) -> vec4<f32> {
    let across = p.x / size.x;
    let wash = max(state.x, state.w) * (1.0 - across * 0.85) * (1.0 - surface.w);
    var out = vec4<f32>(vec3<f32>(0.020, 0.105, 0.038) * (1.0 - 0.5 * state.z), wash * 0.95);
    let line = (1.0 - smoothstep(0.03, 0.03 + pixel, size.y - p.y)) * 0.55 * (1.0 - across * 0.7);
    out = vec4<f32>(mix(out.rgb, vec3<f32>(0.42, 0.21, 0.045), line), max(out.a, line));
    let marker = stud(p, vec2<f32>(0.72, size.y * 0.5), mix(0.2, 0.4, state.x), pixel);
    out = mix(out, vec4<f32>(marker.rgb * mix(0.55, 1.0, state.x), 1.0), marker.a);
    let e = edge(p, size, 0.4);
    let ring = (1.0 - smoothstep(0.12, 0.12 + pixel, e.depth)) * step(0.0, e.depth) * state.w;
    return mix(out, vec4<f32>(FOCUS, 1.0), ring);
}

// A gold line that ends in a diamond, or the thumb of the scrollbar when upright.
fn rule(p: vec2<f32>, size: vec2<f32>, pixel: f32) -> vec4<f32> {
    if size.y > size.x {
        let e = edge(p, size, size.x * 0.5);
        return vec4<f32>(gold(moulding(e.depth, e.lit, size.x * 0.5), p), clamp(e.depth / pixel + 0.5, 0.0, 1.0));
    }
    let line = abs(p.y - size.y * 0.5) - 0.045;
    let bar = vec4<f32>(gold(0.0, p), (1.0 - smoothstep(0.0, pixel, line)) * smoothstep(0.0, size.x * 0.3, p.x));
    let end = stud(p, vec2<f32>(size.x - 0.42, size.y * 0.5), 0.38, pixel);
    return mix(bar, vec4<f32>(end.rgb, 1.0), end.a);
}

// Snow on the top edge, rime creeping in from the outline and icicles under the
// point. All of it grows with the mood, so choosing an edition freezes or thaws it.
fn frost(p: vec2<f32>, size: vec2<f32>, pixel: f32) -> vec4<f32> {
    let growth = state.y;
    if growth <= 0.0 {
        return vec4<f32>(0.0);
    }
    // The margins of FROST_REM in plate.rs, from the top left of the shield.
    let q = p - vec2<f32>(0.5, 1.0);
    let s = size - vec2<f32>(1.0, 4.5);
    var out = vec4<f32>(0.0);

    let depth = min(edge(q, vec2<f32>(s.x, s.y + 9.0), 1.5).depth, lower_edge(q.x, s) - q.y);
    if depth > 0.0 && depth < 3.2 {
        let patches = noise(q * 0.42 + 3.0);
        let feather = noise(vec2<f32>(dot(q, vec2<f32>(0.8, 0.6)) * 7.0, dot(q, vec2<f32>(-0.6, 0.8)) * 1.7));
        let corner = exp(-length(vec2<f32>(min(q.x, s.x - q.x), q.y)) * 0.5);
        let reach = growth * (0.12 + 1.5 * patches * patches + 1.5 * corner);
        let rime = (1.0 - smoothstep(reach * 0.3, reach, depth + feather * 0.45)) * smoothstep(0.25, 0.6, reach);
        let colour = mix(vec3<f32>(0.13, 0.27, 0.44), vec3<f32>(0.66, 0.84, 1.0), rime * (0.35 + 0.65 * feather));
        out = vec4<f32>(colour, rime * 0.86);
    }

    let near = min(q.x, s.x - q.x);
    if q.y < 0.7 && near > 1.0 {
        let ends = smoothstep(1.0, 2.6, near);
        let height = growth * ends * (0.16 + 0.62 * noise(vec2<f32>(q.x * 0.5, 2.0)) + 0.1 * noise(vec2<f32>(q.x * 2.4, 9.0)));
        let lip = growth * ends * (0.12 + 0.42 * noise(vec2<f32>(q.x * 1.5, 31.0)));
        let cover = min(q.y + height, lip - q.y);
        let shade = clamp((q.y + height) / max(height + lip, 0.05), 0.0, 1.0);
        let snow = mix(vec3<f32>(0.86, 0.94, 1.0), vec3<f32>(0.24, 0.40, 0.62), shade * shade);
        out = mix(out, vec4<f32>(snow, 1.0), clamp(cover / pixel + 0.5, 0.0, 1.0));
    }

    if q.y > s.y - DROP - SHOULDER - 0.6 {
        for (var layer = 0; layer < 2; layer++) {
            let pitch = select(1.45, 0.82, layer == 0);
            let cell = floor(q.x / pitch);
            let size_seed = hash(vec2<f32>(cell + 3.0, f32(layer) * 17.0 + 5.0));
            let place_seed = hash(vec2<f32>(cell + 41.0, f32(layer) * 29.0 + 11.0));
            let centre = (cell + 0.5 + (place_seed - 0.5) * 0.4) * pitch;
            if centre < 1.2 || centre > s.x - 1.2 {
                continue;
            }
            let longest = select(3.3, 1.3, layer == 0);
            let grown = clamp(growth * 1.6 - place_seed * 0.6, 0.0, 1.0);
            let length = (0.3 + longest * size_seed * size_seed) * grown;
            let root = lower_edge(centre, s) - 0.35;
            let along = (q.y - root) / max(length, 0.01);
            if along < 0.0 || along > 1.0 {
                continue;
            }
            let ripple = 1.0 + 0.13 * sin(q.y * 8.0 + size_seed * 40.0);
            let half_width = (0.09 + 0.15 * size_seed) * pow(1.0 - along, 0.7) * ripple * (0.4 + 0.6 * grown);
            let offset = (q.x - centre) / max(half_width, 0.001);
            let cover = clamp((half_width - abs(q.x - centre)) / pixel + 0.5, 0.0, 1.0);
            let gleam = exp(-(offset + 0.35) * (offset + 0.35) * 7.0);
            let ice = mix(vec3<f32>(0.10, 0.25, 0.44), vec3<f32>(0.74, 0.91, 1.0), gleam * 0.85 + along * 0.15);
            out = mix(out, vec4<f32>(ice, 1.0), cover * mix(0.95, 0.72, along));
        }
    }
    return out;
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
        case GOLD: { return golden(p, size, pixel, 1.0); }
        case POINT: { return golden(p, size, pixel, 0.0); }
        case STONE: { return tablet(p, size, pixel); }
        case WELL: { return well(p, size, pixel); }
        case TAB: { return tab(p, size, pixel); }
        case MOTION: { return motion_switch(p, size, pixel); }
        case CHAIN: { return chain(p, size, pixel); }
        case ROW: { return row(p, size, pixel); }
        case RULE: { return rule(p, size, pixel); }
        case FROST: { return frost(p, size, pixel); }
        default: { return vec4<f32>(0.0); }
    }
}
