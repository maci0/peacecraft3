//! Draw the session's canonical decorative instances and selected animation clips.
use super::{Actor, ActorQueries, ActorSource, DrawAssets, TeamPalette, UnitActors, Visual};
use bevy::prelude::*;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
/// Keyed by the row index in the admitted placed-doodad list. Creation numbers repeat
/// in shipped maps, so they cannot identify a row.
pub(super) struct Doodads {
    pub(super) actors: BTreeMap<usize, Actor>,
    failed: BTreeSet<usize>,
}

pub(super) fn transform(
    row: &pcx_play::campaign_placement::PlacedDoodad,
) -> Result<Transform, String> {
    let source = &row.source;
    pose(source.position, source.angle, source.scale)
}

pub(super) fn pose(position: [f32; 3], angle: f32, scale: [f32; 3]) -> Result<Transform, String> {
    let [x, y, z] = position;
    let pose = Transform::from_translation(Vec3::new(x, z, -y))
        .with_rotation(
            Quat::from_rotation_y(angle) * Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2),
        )
        .with_scale(Vec3::from_array(scale));
    if !pose.is_finite() || scale.iter().any(|s| *s <= 0.) {
        return Err("nonfinite or mirrored placed doodad pose".into());
    }
    Ok(pose)
}

/// Multiplicative object fog-of-war tint matching `Warcraft III.exe`
/// `0x736716` (object LUT starts from `0xFFFFFFFF` white and ramps to
/// `FoggedObject` / `BlackMaskedObject`).
#[derive(Clone, Copy)]
pub(super) struct ObjectFog<'a> {
    pub sampler: pcx_play::playercolor_host::VisionSampler<'a>,
    pub fog: bool,
    pub mask: bool,
    pub colors: peacecraft3::campaign_boundary::FogOfWarColors,
}

impl ObjectFog<'_> {
    pub(super) fn state(self, position: [f32; 2]) -> pcx_play::playercolor_host::VisionState {
        use pcx_play::playercolor_host::VisionState;
        self.sampler
            .presented(position, self.fog, self.mask)
            .unwrap_or(VisionState::Masked)
    }

    pub(super) fn tint(self, position: [f32; 2]) -> [f32; 3] {
        self.tint_for(self.state(position))
    }

    fn tint_for(self, state: pcx_play::playercolor_host::VisionState) -> [f32; 3] {
        use pcx_play::playercolor_host::VisionState;
        match state {
            VisionState::Visible => [1.0; 3],
            VisionState::Fogged => [
                f32::from(self.colors.fogged_object[0]) / 255.0,
                f32::from(self.colors.fogged_object[1]) / 255.0,
                f32::from(self.colors.fogged_object[2]) / 255.0,
            ],
            VisionState::Masked => [
                f32::from(self.colors.black_masked_object[0]) / 255.0,
                f32::from(self.colors.black_masked_object[1]) / 255.0,
                f32::from(self.colors.black_masked_object[2]) / 255.0,
            ],
        }
    }
}

/// Native `0x75721c..0x75725f`: doodads with `showInFog == 0` (e.g. `AObd` `Bird.mdx`)
/// hide when their static root is not visible instead of rendering tinted black.
fn hidden_in_fog(
    show_in_fog: Option<bool>,
    state: Option<pcx_play::playercolor_host::VisionState>,
) -> bool {
    show_in_fog == Some(false)
        && state.is_some_and(|state| state != pcx_play::playercolor_host::VisionState::Visible)
}

pub(super) struct Input<'a> {
    pub reader: &'a pcx_assets::Resolver,
    pub terrain: &'a pcx_map::Terrain,
    pub palette: &'a TeamPalette,
    pub parameters: &'a pcx_play::menu_lighting::Parameters,
    pub now: f64,
    pub sun: Option<&'a pcx_play::day_night::Sun>,
    /// Camera frustum; actors outside it skip pose and material updates.
    pub view: Option<&'a bevy::camera::primitives::Frustum>,
    /// Scene camera rotation in world space, used to orient billboarded joints.
    pub camera_rotation: Option<Quat>,
    /// Multiplicative fog-of-war tint for static world objects (doodads and destructables).
    pub object_fog: Option<ObjectFog<'a>>,
}

pub(super) fn project<'a>(
    commands: &mut Commands,
    state: &mut UnitActors,
    assets: &mut DrawAssets,
    queries: &mut ActorQueries,
    input: Input,
    rows: impl Iterator<Item = &'a pcx_play::campaign_placement::PlacedDoodad>,
) {
    for (index, row) in rows.enumerate() {
        let id = row.source.creation_number;
        if state.doodads.failed.contains(&index) {
            continue;
        }
        let appearance = match &row.appearance {
            Ok(value) => value,
            Err(error) => {
                state.last_error = Some(format!("doodad {id}: {error}"));
                state.doodads.failed.insert(index);
                continue;
            }
        };
        let visual = Visual::Doodad(row, appearance);
        if !state.doodads.actors.contains_key(&index) {
            match Actor::spawn(
                commands,
                assets,
                ActorSource {
                    reader: input.reader,
                    palette: input.palette,
                    visual,
                    terrain: input.terrain,
                    color: 0,
                    now: input.now,
                    channel_scale: input.parameters.channel_scale,
                    cutout: input.parameters.cutout_reference,
                    particle_parameters: Some(input.parameters),
                    available_images: (512usize << 20).saturating_sub(state.image_bytes),
                    available_vertices: 2_000_000usize.saturating_sub(state.vertices),
                },
            ) {
                Ok((actor, bytes, vertices)) => {
                    if let Some(gap) = &actor.particle_gap {
                        state.last_error = Some(format!("doodad {id}: {gap}"));
                    } else if let Some(gap) = &actor.ribbon_gap {
                        state.last_error = Some(format!("doodad {id}: {gap}"));
                    }
                    state.image_bytes += bytes;
                    state.vertices += vertices;
                    state.doodads.actors.insert(index, actor);
                }
                Err(error) => {
                    state.last_error = Some(format!("doodad {id}: {error}"));
                    state.doodads.failed.insert(index);
                    continue;
                }
            }
        }
        if let Some(actor) = state.doodads.actors.get_mut(&index) {
            let fog_state = input
                .object_fog
                .map(|fog| fog.state([row.source.position[0], row.source.position[1]]));
            let hide_for_fog = hidden_in_fog(row.show_in_fog, fog_state);
            if let Ok(mut visibility) = queries.visibility.get_mut(actor.root) {
                let wanted = if row.shown && !hide_for_fog {
                    Visibility::Inherited
                } else {
                    Visibility::Hidden
                };
                if *visibility != wanted {
                    *visibility = wanted;
                }
            }
            if hide_for_fog {
                continue;
            }
            let fog_tint = match (input.object_fog, fog_state) {
                (Some(fog), Some(state)) => fog.tint_for(state),
                _ => [1.0; 3],
            };
            if let Err(error) = actor.update(
                visual,
                input.now,
                assets,
                (&mut queries.visibility, &mut queries.transforms),
                input.terrain,
                super::UpdateContext {
                    light: input.sun.map(|sun| (sun, input.parameters)),
                    view: input.view,
                    camera_rotation: input.camera_rotation,
                    fog_tint,
                },
            ) {
                state.last_error = Some(format!("doodad {id}: {error}"));
            }
        }
    }
}

/// Runs after the projection's deferred particle entities have been published.
pub(super) fn advance_particles<'a>(
    state: &mut UnitActors,
    assets: &mut DrawAssets,
    queries: &mut ActorQueries,
    rows: impl Iterator<Item = &'a pcx_play::campaign_placement::PlacedDoodad>,
    now: f64,
    parameters: &pcx_play::menu_lighting::Parameters,
) {
    let Ok((_, camera, ..)) = queries.scene.single() else {
        return;
    };
    let camera_rotation = camera.rotation;
    for (index, row) in rows.enumerate() {
        let Some(actor) = state.doodads.actors.get_mut(&index) else {
            continue;
        };
        if actor.particles.is_none() {
            continue;
        }
        let id = row.source.creation_number;
        let Ok(appearance) = &row.appearance else {
            continue;
        };
        let local_camera =
            Transform::from_rotation(actor.world_transform.rotation.inverse() * camera_rotation);
        if let Err(error) = actor.advance_particles(
            &appearance.animation,
            now,
            &local_camera,
            assets,
            &mut queries.visibility,
            parameters,
        ) {
            state.last_error = Some(format!("doodad {id}: {error}"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn authored_three_axis_pose_is_applied_without_grounding_or_extra_default_scale() {
        let row = pcx_play::campaign_placement::PlacedDoodad {
            source: pcx_map::Doodad {
                type_id: *b"Zx91",
                variation: 2,
                position: [37., -91., 153.],
                angle: std::f32::consts::FRAC_PI_2,
                scale: [0.75, 1.25, 2.],
                flags: 2,
                life: 255,
                creation_number: 71,
            },
            shown: true,
            show_in_fog: None,
            selection: pcx_play::campaign_placement::RectangleSelection::Point,
            appearance: Err("model not needed by pose projection".into()),
        };
        let pose = transform(&row).unwrap();
        assert_eq!(pose.translation, Vec3::new(37., 153., 91.));
        assert_eq!(pose.scale, Vec3::new(0.75, 1.25, 2.));
        assert!((pose.rotation * Vec3::X + Vec3::Z).length() < 1e-5);
        assert!((pose.rotation * Vec3::Z - Vec3::Y).length() < 1e-5);
        let mut invalid = row;
        invalid.source.scale[1] = -1.;
        assert!(transform(&invalid).is_err());
    }

    #[test]
    fn show_in_fog_zero_hides_fogged_and_masked_doodads() {
        use pcx_play::playercolor_host::VisionState;
        assert!(!hidden_in_fog(Some(false), None));
        assert!(!hidden_in_fog(Some(false), Some(VisionState::Visible)));
        assert!(hidden_in_fog(Some(false), Some(VisionState::Fogged)));
        assert!(hidden_in_fog(Some(false), Some(VisionState::Masked)));
        assert!(!hidden_in_fog(Some(true), Some(VisionState::Fogged)));
        assert!(!hidden_in_fog(Some(true), Some(VisionState::Masked)));
        assert!(!hidden_in_fog(None, Some(VisionState::Masked)));
    }
}

#[cfg(all(test, not(target_arch = "wasm32"), feature = "test-fixtures"))]
#[path = "campaign_doodad_particle_tests.rs"]
mod particle_tests;
