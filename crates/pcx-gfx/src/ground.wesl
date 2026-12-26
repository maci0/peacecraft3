import bevy_pbr::render::mesh_functions;
import bevy_pbr::render::view_transformations::{position_world_to_clip, position_world_to_view};

struct GroundUniform {
    layer_base: array<vec4<u32>, 4>,
    boundary_color: vec4<f32>,
    boundary_bounds: vec4<f32>,
    shadow_color: vec4<f32>,
    shadow_bounds: vec4<f32>,
    light_direction: vec4<f32>,
    light_diffuse: vec4<f32>,
    light_ambient: vec4<f32>,
    fog_bounds: vec4<f32>,
}

@group(constants::MATERIAL_BIND_GROUP) @binding(0) var ground_texture: texture_2d_array<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(1) var ground_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(2) var<uniform> ground: GroundUniform;
@group(constants::MATERIAL_BIND_GROUP) @binding(3) var boundary_texture: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(4) var boundary_sampler: sampler;

@group(constants::MATERIAL_BIND_GROUP) @binding(5) var shadow_texture: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(6) var shadow_sampler: sampler;

@group(constants::MATERIAL_BIND_GROUP) @binding(7) var fog_texture: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(8) var fog_sampler: sampler;

struct VertexIn {
    @builtin(instance_index) instance_index: u32,
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(7) selectors: vec4<u32>,
}

struct VertexOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) @interpolate(flat) selectors: vec4<u32>,
    @location(2) world_xy: vec2<f32>,
    @location(3) light: vec3<f32>,
    @location(4) view_depth: f32,
}

@vertex
fn vertex(vertex: VertexIn) -> VertexOut {
    var out: VertexOut;
    let world_from_local = mesh_functions::get_world_from_local(vertex.instance_index);
    let world_position = mesh_functions::mesh_position_local_to_world(
        world_from_local,
        vec4<f32>(vertex.position, 1.0),
    );
    out.position = position_world_to_clip(world_position.xyz);
    out.world_xy = vec2<f32>(world_position.x, -world_position.z);
    out.view_depth = abs(position_world_to_view(world_position.xyz).z);
    out.light = vec3<f32>(1.0);
    if ground.light_direction.w != 0.0 {
        let normal = mesh_functions::mesh_normal_local_to_world(vertex.normal, vertex.instance_index);
        out.light = clamp(ground.light_ambient.rgb + ground.light_diffuse.rgb * max(0.0, dot(normal, ground.light_direction.xyz)), vec3<f32>(0.0), vec3<f32>(1.0));
    }
    out.uv = vertex.uv;
    out.selectors = vertex.selectors;
    return out;
}

fn layer_lane(packed: vec4<u32>, lane: u32) -> u32 {
    switch lane {
        case 0u: { return packed.x; }
        case 1u: { return packed.y; }
        case 2u: { return packed.z; }
        default: { return packed.w; }
    }
}

fn layer_base_at(slot: u32) -> u32 {
    return layer_lane(ground.layer_base[slot / 4u], slot % 4u);
}

fn sample_selector(packed: u32, uv: vec2<f32>) -> vec4<f32> {
    let slot = packed & 31u;
    let empty = slot == 17u;
    // Empty slot: no fetch. Selectors are flat per-primitive, so this branch is
    // uniform per thread; the fallback layer is only for the discarded result.
    if empty {
        return vec4<f32>(0.0);
    }
    let layer = layer_base_at(slot) + (packed >> 5u);
    return textureSample(ground_texture, ground_sampler, uv, layer);
}

@fragment
fn fragment(in: VertexOut) -> @location(0) vec4<f32> {
    let uv = vec2<f32>(in.uv.x, 1.0 - in.uv.y);
    let layer0 = sample_selector(in.selectors.x, uv);
    let layer1 = sample_selector(in.selectors.y, uv);
    let layer2 = sample_selector(in.selectors.z, uv);
    let layer3 = sample_selector(in.selectors.w, uv);
    // Bottom-to-top SRCALPHA/INVSRCALPHA compositing matches multi-pass terrain
    // blending: empty slots yield alpha 0 (no-op) and transparent texels never
    // leak hidden RGB or double-multiply alpha across 3- and 4-layer tiles.
    var rgb = layer0.rgb;
    rgb = mix(rgb, layer1.rgb, layer1.a);
    rgb = mix(rgb, layer2.rgb, layer2.a);
    rgb = mix(rgb, layer3.rgb, layer3.a);
    var color = vec4<f32>(rgb * in.light, 1.0);
    if ground.shadow_color.a > 0.0 {
        let uv = (in.world_xy - ground.shadow_bounds.xy) / ground.shadow_bounds.zw;
        let coverage = textureSample(shadow_texture, shadow_sampler, uv).r;
        color = vec4<f32>(mix(color.rgb, ground.shadow_color.rgb, coverage * ground.shadow_color.a), 1.0);
    }
    if ground.boundary_color.a > 0.0 {
        let uv = (in.world_xy - ground.boundary_bounds.xy) / ground.boundary_bounds.zw;
        let coverage = textureSample(boundary_texture, boundary_sampler, uv).r;
        color = vec4<f32>(mix(color.rgb, ground.boundary_color.rgb, coverage * ground.boundary_color.a), 1.0);
    }
    if ground.fog_bounds.z > 0.0 && ground.fog_bounds.w > 0.0 {
        let uv = (in.world_xy - ground.fog_bounds.xy) / ground.fog_bounds.zw;
        let fog = textureSample(fog_texture, fog_sampler, uv);
        color = vec4<f32>(color.rgb * (1.0 - fog.a) + fog.rgb, 1.0);
    }
    var out_color = vec4<f32>(color.rgb, 1.0);
@if(DISTANCE_FOG) {
    let fog_params = bevy_pbr::render::mesh_view_bindings::fog;
    if fog_params.mode == bevy_pbr::render::mesh_view_types::FOG_MODE_LINEAR {
        out_color = bevy_pbr::render::fog::linear_fog(
            fog_params,
            out_color,
            in.view_depth,
            vec3<f32>(0.0),
        );
    } else if fog_params.mode == bevy_pbr::render::mesh_view_types::FOG_MODE_EXPONENTIAL {
        out_color = bevy_pbr::render::fog::exponential_fog(
            fog_params,
            out_color,
            in.view_depth,
            vec3<f32>(0.0),
        );
    } else if fog_params.mode == bevy_pbr::render::mesh_view_types::FOG_MODE_EXPONENTIAL_SQUARED {
        out_color = bevy_pbr::render::fog::exponential_squared_fog(
            fog_params,
            out_color,
            in.view_depth,
            vec3<f32>(0.0),
        );
    }
}
    return vec4<f32>(out_color.rgb, 1.0);
}
