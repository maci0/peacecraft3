//! Admitted-map water surface material.
//!
//! Renders numeric-channel water texels modulated by vertex depth-ramp colour
//! (`Water.slk` + `UI\MiscData.txt` `[Water]`) and base tint, with the same
//! world fog-of-war / black-mask / boundary overlay and camera distance fog as
//! [`crate::GroundMaterial`].
use bevy::mesh::MeshVertexBufferLayoutRef;
use bevy::pbr::{Material, MaterialPipeline, MaterialPipelineKey, MaterialPlugin};
use bevy::prelude::*;
use bevy::render::render_resource::{
    AsBindGroup, RenderPipelineDescriptor, ShaderType, SpecializedMeshPipelineError,
};
use bevy::shader::ShaderRef;

#[derive(Clone, Copy, Debug, ShaderType)]
struct WaterUniform {
    base_color: Vec4,
    fog_bounds: Vec4,
}

const _: () = assert!(std::mem::size_of::<WaterUniform>() == 2 * std::mem::size_of::<Vec4>());
const _: () = assert!(std::mem::align_of::<WaterUniform>() == std::mem::align_of::<Vec4>());
const _: () = assert!(std::mem::offset_of!(WaterUniform, fog_bounds) == 16);

#[derive(Asset, TypePath, AsBindGroup, Debug, Clone)]
pub struct WaterMaterial {
    #[texture(0)]
    #[sampler(1)]
    texture: Option<Handle<Image>>,
    #[uniform(2)]
    params: WaterUniform,
    #[texture(3)]
    #[sampler(4)]
    fog_texture: Option<Handle<Image>>,
}

impl WaterMaterial {
    #[must_use]
    pub fn new(texture: Option<Handle<Image>>) -> Self {
        Self {
            texture,
            params: WaterUniform {
                base_color: Vec4::ONE,
                fog_bounds: Vec4::ZERO,
            },
            fog_texture: None,
        }
    }

    #[must_use]
    pub fn texture(&self) -> Option<&Handle<Image>> {
        self.texture.as_ref()
    }

    pub fn set_texture(&mut self, texture: Handle<Image>) {
        self.texture = Some(texture);
    }

    #[must_use]
    pub fn base_color(&self) -> Color {
        let [r, g, b, a] = self.params.base_color.to_array();
        Color::linear_rgba(r, g, b, a)
    }

    pub fn set_base_color(&mut self, color: Color) {
        let c = color.to_linear();
        self.params.base_color = Vec4::new(c.red, c.green, c.blue, c.alpha);
    }

    /// World fog-of-war / black-mask / boundary overlay texture in premultiplied
    /// numeric RGBA8 (`rgb * a, a`), mapped over terrain world X/Y bounds.
    pub fn set_fog_of_war(
        &mut self,
        texture: Handle<Image>,
        bounds: Vec4,
    ) -> Result<(), &'static str> {
        if !bounds.is_finite() || bounds.z <= 0.0 || bounds.w <= 0.0 {
            return Err("invalid water fog-of-war bounds");
        }
        self.fog_texture = Some(texture);
        self.params.fog_bounds = bounds;
        Ok(())
    }

    /// Remove the world fog-of-war overlay pass.
    pub fn clear_fog_of_war(&mut self) {
        self.params.fog_bounds = Vec4::ZERO;
        self.fog_texture = None;
    }

    #[must_use]
    pub fn fog_bounds(&self) -> Vec4 {
        self.params.fog_bounds
    }
}

impl Material for WaterMaterial {
    fn vertex_shader() -> ShaderRef {
        "embedded://pcx_gfx/water.wesl".into()
    }

    fn fragment_shader() -> ShaderRef {
        "embedded://pcx_gfx/water.wesl".into()
    }

    fn alpha_mode(&self) -> AlphaMode {
        AlphaMode::Blend
    }

    fn enable_prepass() -> bool {
        false
    }

    fn enable_shadows() -> bool {
        false
    }

    fn enable_oit() -> bool {
        false
    }

    fn specialize(
        _pipeline: &MaterialPipeline,
        descriptor: &mut RenderPipelineDescriptor,
        layout: &MeshVertexBufferLayoutRef,
        _key: MaterialPipelineKey<Self>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        let buffer = layout.0.get_layout(&[
            Mesh::ATTRIBUTE_POSITION.at_shader_location(0),
            Mesh::ATTRIBUTE_UV_0.at_shader_location(1),
            Mesh::ATTRIBUTE_COLOR.at_shader_location(2),
        ])?;
        if descriptor.vertex.buffers.is_empty() {
            descriptor.vertex.buffers.push(buffer);
        } else {
            descriptor.vertex.buffers[0] = buffer;
        }
        descriptor.primitive.cull_mode = None;
        Ok(())
    }
}

pub struct WaterMaterialPlugin;

impl Plugin for WaterMaterialPlugin {
    fn build(&self, app: &mut App) {
        bevy::asset::embedded_asset!(app, "water.wesl");
        app.add_plugins(MaterialPlugin::<WaterMaterial>::default());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn water_fog_of_war_validates_bounds_and_clears() {
        let mut mat = WaterMaterial::new(None);
        assert_eq!(mat.fog_bounds(), Vec4::ZERO);
        assert!(
            mat.set_fog_of_war(Handle::default(), Vec4::new(0.0, 0.0, 0.0, 1.0))
                .is_err()
        );
        assert!(
            mat.set_fog_of_war(Handle::default(), Vec4::new(0.0, 0.0, f32::NAN, 1.0))
                .is_err()
        );
        let bounds = Vec4::new(-1024.0, -512.0, 2048.0, 1024.0);
        mat.set_fog_of_war(Handle::default(), bounds).unwrap();
        assert_eq!(mat.fog_bounds(), bounds);
        mat.clear_fog_of_war();
        assert_eq!(mat.fog_bounds(), Vec4::ZERO);
        assert!(mat.fog_texture.is_none());
    }
}
