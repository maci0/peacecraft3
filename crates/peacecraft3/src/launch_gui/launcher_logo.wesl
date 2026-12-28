// The project logo with a band of light that crosses its gold every few seconds.
import bevy_render::globals::Globals;
import bevy_ui_render::ui_vertex_output::UiVertexOutput;

@group(0) @binding(1) var<uniform> globals: Globals;
@group(1) @binding(0) var logo: texture_2d<f32>;
@group(1) @binding(1) var logo_sampler: sampler;
// x: motion, y: entrance.
@group(1) @binding(2) var<uniform> settings: vec4<f32>;

const SWEEP_SECONDS: f32 = 7.0;

@fragment
fn fragment(in: UiVertexOutput) -> @location(0) vec4<f32> {
    let source = textureSample(logo, logo_sampler, in.uv);
    // The band crosses in the first third of each period and then rests off the logo.
    let sweep = fract(globals.time / SWEEP_SECONDS) * 4.5 - 0.3;
    let distance = (in.uv.x + in.uv.y * 0.12 - sweep) * 9.0;
    let sheen = exp(-distance * distance) * settings.x;
    return vec4<f32>(source.rgb * (1.0 + sheen * 1.8), source.a * settings.y);
}
