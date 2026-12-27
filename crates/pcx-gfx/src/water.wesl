import bevy_pbr::render::mesh_functions;
import bevy_pbr::render::view_transformations::{position_world_to_clip, position_world_to_view};

struct WaterUniform {
    base_color: vec4<f32>,
    fog_bounds: vec4<f32>,
}

@group(constants::MATERIAL_BIND_GROUP) @binding(0) var water_texture: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(1) var water_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(2) var<uniform> water: WaterUniform;
@group(constants::MATERIAL_BIND_GROUP) @binding(3) var fog_texture: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(4) var fog_sampler: sampler;

struct VertexIn {
    @builtin(instance_index) instance_index: u32,
    @location(0) position: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
}

struct VertexOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) world_xy: vec2<f32>,
    @location(3) view_depth: f32,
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
    out.uv = vertex.uv;
    out.color = vertex.color;
    return out;
}

@fragment
fn fragment(in: VertexOut) -> @location(0) vec4<f32> {
    let tex = textureSample(water_texture, water_sampler, in.uv);
    var color = tex * in.color * water.base_color;
    if water.fog_bounds.z > 0.0 && water.fog_bounds.w > 0.0 {
        let fuv = (in.world_xy - water.fog_bounds.xy) / water.fog_bounds.zw;
        let fog = textureSample(fog_texture, fog_sampler, fuv);
        // Same premultiplied fog-of-war ramp as ground.wesl: compositing
        // translucent water over fogged ground preserves the exact affine blend
        // (w*a + t*(1-a)) * (1-fa) + fr.
        color = vec4<f32>(color.rgb * (1.0 - fog.a) + fog.rgb, color.a);
    }
    var out_color = color;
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
    return vec4<f32>(out_color.rgb, color.a);
}
