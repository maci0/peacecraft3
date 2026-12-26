//! Executed 3D terrain fog for the scene camera.
//! Script overrides win over authored map settings; absent overrides read as
//! `None` and clear any script-applied distance fog from the scene camera.
//! Fog-of-war masking stays in the ground/vision consumers; this pass drives
//! distance fog only.
use crate::{campaign_camera::CampaignSceneCamera, map_script_session::MapScriptSession};
use bevy::{
    pbr::{DistanceFog, FogFalloff},
    prelude::*,
};
use pcx_play::{map_startup_host::MapStartupHost, playercolor_host::TerrainFog};
use std::sync::Weak;

#[derive(Resource, Default)]
pub struct FogPublication {
    session: Option<Weak<()>>,
    pub style: Option<i32>,
    pub applied: bool,
    pub last_error: Option<String>,
}

pub(crate) fn install(app: &mut App) {
    app.init_resource::<FogPublication>().add_systems(
        Update,
        project
            .after(crate::campaign_presentation::CampaignPresentationSet)
            .after(crate::campaign_camera::CampaignCameraSet),
    );
}

fn distance_fog_for(fog: TerrainFog) -> Result<DistanceFog, String> {
    if !(fog.z_start.is_finite()
        && fog.z_end.is_finite()
        && fog.z_end > fog.z_start
        && fog.density.is_finite()
        && fog.density >= 0.0
        && fog.color.iter().all(|c| c.is_finite()))
    {
        return Err("executed terrain fog is non-finite".into());
    }
    // Campaign scene cameras composite in numeric sRGB working channels
    // (`CompositingSpace::Srgb`), so keep the authored RGB channels numeric
    // rather than sRGB-decoding them via `Color::srgb`.
    let color = Color::linear_rgba(
        fog.color[0].clamp(0.0, 1.0),
        fog.color[1].clamp(0.0, 1.0),
        fog.color[2].clamp(0.0, 1.0),
        1.0,
    );
    // Style follows the selected script value: 0 is linear, 1 is
    // exponential with the authored density; other styles refuse loudly.
    let falloff = match fog.style {
        0 => FogFalloff::Linear {
            start: fog.z_start,
            end: fog.z_end,
        },
        1 => FogFalloff::Exponential {
            density: fog.density,
        },
        style => {
            return Err(format!("unsupported terrain fog style {style}"));
        }
    };
    Ok(DistanceFog {
        color,
        falloff,
        directional_light_color: Color::NONE,
        directional_light_exponent: 0.0,
    })
}

fn apply_to_scene_cameras(
    commands: &mut Commands,
    cameras: &mut Query<(Entity, Option<&mut DistanceFog>), With<CampaignSceneCamera>>,
    wanted: Option<&DistanceFog>,
) -> bool {
    let mut applied = false;
    for (entity, distance) in cameras.iter_mut() {
        match (wanted, distance) {
            (Some(wanted), Some(mut distance)) => {
                // `DistanceFog` has no `PartialEq`, so compare its public fields:
                // assigning an equal value still marks the component changed and
                // re-extracts the view fog uniform every frame.
                let unchanged = distance.color == wanted.color
                    && distance.directional_light_color == wanted.directional_light_color
                    && distance.directional_light_exponent == wanted.directional_light_exponent
                    && fog_falloff_eq(&distance.falloff, &wanted.falloff);
                if !unchanged {
                    *distance = wanted.clone();
                }
                applied = true;
            }
            (Some(wanted), None) => {
                commands.entity(entity).insert(wanted.clone());
                applied = true;
            }
            (None, Some(_)) => {
                commands.entity(entity).remove::<DistanceFog>();
            }
            (None, None) => {}
        }
    }
    applied
}

fn project(
    mut commands: Commands,
    session: Option<ResMut<MapScriptSession<MapStartupHost>>>,
    mut state: ResMut<FogPublication>,
    mut cameras: Query<(Entity, Option<&mut DistanceFog>), With<CampaignSceneCamera>>,
) {
    let Some(mut session) = session else {
        apply_to_scene_cameras(&mut commands, &mut cameras, None);
        state.session = None;
        state.style = None;
        state.applied = false;
        state.last_error = None;
        return;
    };
    let witness = session.session_witness();
    let same = state
        .session
        .as_ref()
        .zip(witness.as_ref())
        .is_some_and(|(a, b)| Weak::ptr_eq(a, b));
    if !same {
        apply_to_scene_cameras(&mut commands, &mut cameras, None);
        state.session = witness;
        state.style = None;
        state.applied = false;
        state.last_error = None;
    }
    if state.session.is_none() {
        return;
    }
    let Some(host) = session.host() else {
        state.last_error = Some("fog publication has no host".into());
        return;
    };
    let fog = host.objects().terrain_fog_3d();
    state.style = fog.map(|f| f.style);
    let Some(fog) = fog else {
        apply_to_scene_cameras(&mut commands, &mut cameras, None);
        state.applied = false;
        state.last_error = None;
        return;
    };
    let wanted = match distance_fog_for(fog) {
        Ok(wanted) => wanted,
        Err(error) => {
            state.last_error = Some(error);
            return;
        }
    };
    state.applied = apply_to_scene_cameras(&mut commands, &mut cameras, Some(&wanted));
    state.last_error = None;
}

fn fog_falloff_eq(a: &FogFalloff, b: &FogFalloff) -> bool {
    match (a, b) {
        (FogFalloff::Linear { start: s1, end: e1 }, FogFalloff::Linear { start: s2, end: e2 }) => {
            s1 == s2 && e1 == e2
        }
        (FogFalloff::Exponential { density: d1 }, FogFalloff::Exponential { density: d2 }) => {
            d1 == d2
        }
        (
            FogFalloff::ExponentialSquared { density: d1 },
            FogFalloff::ExponentialSquared { density: d2 },
        ) => d1 == d2,
        (
            FogFalloff::Atmospheric {
                extinction: x1,
                inscattering: i1,
            },
            FogFalloff::Atmospheric {
                extinction: x2,
                inscattering: i2,
            },
        ) => x1 == x2 && i1 == i2,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::color::ColorToComponents;
    use bevy::ecs::system::RunSystemOnce;

    #[test]
    fn terrain_fog_preserves_numeric_channels_and_refuses_invalid_inputs() {
        let fog = distance_fog_for(TerrainFog {
            style: 0,
            z_start: 1000.0,
            z_end: 5000.0,
            density: 0.5,
            color: [0.25, 0.5, 0.75],
        })
        .unwrap();
        assert_eq!(fog.color.to_linear().to_f32_array(), [0.25, 0.5, 0.75, 1.0]);
        assert!(matches!(
            fog.falloff,
            FogFalloff::Linear {
                start: 1000.0,
                end: 5000.0
            }
        ));
        let exp = distance_fog_for(TerrainFog {
            style: 1,
            z_start: 100.0,
            z_end: 200.0,
            density: 0.002,
            color: [0.1, 0.2, 0.3],
        })
        .unwrap();
        assert!(matches!(exp.falloff, FogFalloff::Exponential { density } if density == 0.002));
        assert!(
            distance_fog_for(TerrainFog {
                style: 9,
                z_start: 100.0,
                z_end: 200.0,
                density: 0.1,
                color: [0.0; 3],
            })
            .is_err()
        );
        assert!(
            distance_fog_for(TerrainFog {
                style: 0,
                z_start: 200.0,
                z_end: 100.0,
                density: 0.1,
                color: [0.0; 3],
            })
            .is_err()
        );
    }

    #[test]
    fn scene_camera_receives_and_clears_distance_fog_without_touching_other_cameras() {
        let mut world = World::new();
        let scene = world.spawn((CampaignSceneCamera, Camera3d::default())).id();
        let other = world.spawn(Camera3d::default()).id();
        let wanted = distance_fog_for(TerrainFog {
            style: 0,
            z_start: 500.0,
            z_end: 2500.0,
            density: 0.0,
            color: [0.2, 0.4, 0.6],
        })
        .unwrap();

        let applied = world
            .run_system_once(
                move |mut commands: Commands,
                      mut cameras: Query<
                    (Entity, Option<&mut DistanceFog>),
                    With<CampaignSceneCamera>,
                >| {
                    apply_to_scene_cameras(&mut commands, &mut cameras, Some(&wanted))
                },
            )
            .unwrap();
        assert!(applied);
        let attached = world.get::<DistanceFog>(scene).expect("inserted fog");
        assert_eq!(
            attached.color.to_linear().to_f32_array(),
            [0.2, 0.4, 0.6, 1.0]
        );
        assert!(world.get::<DistanceFog>(other).is_none());

        let cleared = world
            .run_system_once(
                |mut commands: Commands,
                 mut cameras: Query<
                    (Entity, Option<&mut DistanceFog>),
                    With<CampaignSceneCamera>,
                >| { apply_to_scene_cameras(&mut commands, &mut cameras, None) },
            )
            .unwrap();
        assert!(!cleared);
        assert!(world.get::<DistanceFog>(scene).is_none());
        assert!(world.get::<DistanceFog>(other).is_none());
    }
}
