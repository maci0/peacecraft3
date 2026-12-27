//! Executed 3D terrain distance fog for the scene camera.
//!
//! Precedence matches `Warcraft III.exe` (1.29.2.9231):
//! 1. Script `SetTerrainFogEx` override (`0x4aa870`).
//! 2. Authored `war3map.w3i` fog block for `w3i` version >= 19 (`0x71ec02..0x71ec59`).
//! 3. `UI\MiscData.txt` `[TerrainZFog]` defaults (`0x71d220..0x71d2a7`).
//!
//! Style enum (`0x10dfca0` at `0x7de5aa`/`0x7de9dd`): `0` = Linear, `1` = Exp, `2` = Exp2.
use crate::{
    browser_configuration::SelectedMapSources, campaign_camera::CampaignSceneCamera,
    map_binding::receipt, map_ground::GroundSupply, map_requests::MapRequests,
    map_script_session::MapScriptSession,
};
use bevy::{
    camera::ClearColorConfig,
    pbr::{DistanceFog, FogFalloff},
    prelude::*,
};
use pcx_play::{map_startup_host::MapStartupHost, playercolor_host::TerrainFog};
use std::sync::{Arc, Weak};

const MISC_DATA: &str = "UI\\MiscData.txt";

#[derive(Resource, Default)]
pub struct FogPublication {
    session: Option<Weak<()>>,
    /// Cached base fog from `war3map.w3i` (>= v19) or `UI\MiscData.txt` `[TerrainZFog]`.
    authored: Option<Option<TerrainFog>>,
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

/// Unpack a `war3map.w3i` `float_triple_tail` D3DCOLOR ARGB word (`0xAA_RR_GG_BB`,
/// read raw by `0x45c2b0` at `0x71ec4e` and passed to `0x616ed0`).
fn fog_from_w3i(info: &pcx_map::MapInfo) -> Option<TerrainFog> {
    let style = info.fog_style?;
    let [z_start, z_end, density] = info.float_triple?;
    let argb = info.float_triple_tail?;
    let r = f32::from(((argb >> 16) & 0xff) as u8) / 255.0;
    let g = f32::from(((argb >> 8) & 0xff) as u8) / 255.0;
    let b = f32::from((argb & 0xff) as u8) / 255.0;
    Some(TerrainFog {
        style: style as i32,
        z_start,
        z_end,
        density,
        color: [r, g, b],
    })
}

/// Parse `UI\MiscData.txt` `[TerrainZFog]` (`Style`, `Start`, `End`, `Density`,
/// `Color=A,R,G,B`), matching `Warcraft III.exe` `0x71d220..0x71d2a7`.
fn fog_from_misc_data(bytes: &[u8]) -> Option<TerrainFog> {
    let text = std::str::from_utf8(bytes).ok()?;
    let mut in_section = false;
    let mut style = None;
    let mut z_start = None;
    let mut z_end = None;
    let mut density = None;
    let mut color = None;
    for raw_line in text.lines() {
        let line = raw_line.split("//").next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix('[')
            && let Some(section) = rest.strip_suffix(']')
        {
            in_section = section.trim().eq_ignore_ascii_case("terrainzfog");
            continue;
        }
        if !in_section {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();
        if key.eq_ignore_ascii_case("Style") {
            style = value.parse::<i32>().ok();
        } else if key.eq_ignore_ascii_case("Start") {
            z_start = value.parse::<f32>().ok();
        } else if key.eq_ignore_ascii_case("End") {
            z_end = value.parse::<f32>().ok();
        } else if key.eq_ignore_ascii_case("Density") {
            density = value.parse::<f32>().ok();
        } else if key.eq_ignore_ascii_case("Color") {
            let parts: Vec<u8> = value
                .split(',')
                .filter_map(|p| p.trim().parse::<u8>().ok())
                .collect();
            if let [_, r, g, b] = parts.as_slice() {
                color = Some([
                    f32::from(*r) / 255.0,
                    f32::from(*g) / 255.0,
                    f32::from(*b) / 255.0,
                ]);
            }
        }
    }
    Some(TerrainFog {
        style: style?,
        z_start: z_start?,
        z_end: z_end?,
        density: density?,
        color: color?,
    })
}

fn load_authored_fog(
    context: &Arc<pcx_play::map_admission::ParsedMapContext>,
    requests: &MapRequests,
    sources: &SelectedMapSources,
    supply: &GroundSupply,
) -> Option<Option<TerrainFog>> {
    let bindings = requests.bindings.as_ref()?;
    if !requests
        .admission
        .shared_context()
        .as_ref()
        .is_some_and(|c| Arc::ptr_eq(c, context))
        || !requests
            .published_receipts
            .as_ref()
            .is_some_and(|r| Arc::ptr_eq(r, &bindings.receipts))
    {
        return None;
    }
    let limit = supply.read_limit?;
    let reader = sources.for_receipts(&bindings.receipts)?;
    if let Ok(map_asset) = reader.resolve_bounded(bindings.receipts.map.path.as_str(), limit)
        && receipt(&map_asset) == bindings.receipts.map
        && let Ok(map) = pcx_map::Map::parse(&map_asset.bytes)
        && let Ok(info) = map.info()
        && let Some(w3i_fog) = fog_from_w3i(&info)
    {
        // Only apply valid authored fog intervals; zero/inverted linear ranges stay off.
        if distance_fog_for(w3i_fog).is_ok() {
            return Some(Some(w3i_fog));
        }
    }
    if let Ok(misc) = reader.resolve_bounded(MISC_DATA, limit)
        && let Some(default_fog) = fog_from_misc_data(&misc.bytes)
        && distance_fog_for(default_fog).is_ok()
    {
        return Some(Some(default_fog));
    }
    Some(None)
}

fn distance_fog_for(fog: TerrainFog) -> Result<DistanceFog, String> {
    if !(fog.z_start.is_finite()
        && fog.z_end.is_finite()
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
    // Native `0x10dfca0` table (`0x7de5aa`/`0x7de9dd`): 0 = Linear, 1 = Exp, 2 = Exp2.
    let falloff = match fog.style {
        0 => {
            if fog.z_end <= fog.z_start {
                return Err("linear terrain fog z_end must exceed z_start".into());
            }
            FogFalloff::Linear {
                start: fog.z_start,
                end: fog.z_end,
            }
        }
        1 => FogFalloff::Exponential {
            density: fog.density,
        },
        2 => FogFalloff::ExponentialSquared {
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

type SceneCameraFogQuery<'w, 's> = Query<
    'w,
    's,
    (
        Entity,
        Option<&'static mut DistanceFog>,
        Option<&'static mut Camera>,
    ),
    With<CampaignSceneCamera>,
>;

fn apply_to_scene_cameras(
    commands: &mut Commands,
    cameras: &mut SceneCameraFogQuery<'_, '_>,
    wanted: Option<&DistanceFog>,
) -> bool {
    let mut applied = false;
    for (entity, distance, camera) in cameras.iter_mut() {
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
        // Keep the camera clear matched to the active distance fog color when
        // no sky dome owns `ClearColorConfig::None`, eliminating black voids
        // beyond the map edge.
        if let Some(mut camera) = camera
            && !matches!(camera.clear_color, ClearColorConfig::None)
        {
            match wanted {
                Some(wanted) => {
                    let unchanged = matches!(
                        camera.clear_color,
                        ClearColorConfig::Custom(existing) if existing == wanted.color
                    );
                    if !unchanged {
                        camera.clear_color = ClearColorConfig::Custom(wanted.color);
                    }
                }
                None => {
                    if !matches!(camera.clear_color, ClearColorConfig::Default) {
                        camera.clear_color = ClearColorConfig::Default;
                    }
                }
            }
        }
    }
    applied
}

#[derive(bevy::ecs::system::SystemParam)]
struct FogSources<'w> {
    requests: Option<Res<'w, MapRequests>>,
    sources: Option<Res<'w, SelectedMapSources>>,
    supply: Option<Res<'w, GroundSupply>>,
}

fn project(
    mut commands: Commands,
    session: Option<ResMut<MapScriptSession<MapStartupHost>>>,
    fog_sources: FogSources<'_>,
    mut state: ResMut<FogPublication>,
    mut cameras: SceneCameraFogQuery<'_, '_>,
) {
    let Some(mut session) = session else {
        apply_to_scene_cameras(&mut commands, &mut cameras, None);
        state.session = None;
        state.authored = None;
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
        state.authored = None;
        state.style = None;
        state.applied = false;
        state.last_error = None;
    }
    if state.session.is_none() {
        return;
    }
    if state.authored.is_none()
        && let (Some(context), Some(requests), Some(sources), Some(supply)) = (
            session.context(),
            fog_sources.requests.as_deref(),
            fog_sources.sources.as_deref(),
            fog_sources.supply.as_deref(),
        )
    {
        state.authored = load_authored_fog(context, requests, sources, supply);
    }
    let Some(host) = session.host() else {
        state.last_error = Some("fog publication has no host".into());
        return;
    };
    let fog = host
        .objects()
        .terrain_fog_3d()
        .or_else(|| state.authored.flatten());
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
    fn terrain_fog_preserves_numeric_channels_and_supports_all_three_styles() {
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
            z_start: 0.0,
            z_end: 0.0,
            density: 0.002,
            color: [0.1, 0.2, 0.3],
        })
        .unwrap();
        assert!(matches!(exp.falloff, FogFalloff::Exponential { density } if density == 0.002));
        let exp2 = distance_fog_for(TerrainFog {
            style: 2,
            z_start: 0.0,
            z_end: 0.0,
            density: 0.004,
            color: [0.4, 0.5, 0.6],
        })
        .unwrap();
        assert!(
            matches!(exp2.falloff, FogFalloff::ExponentialSquared { density } if density == 0.004)
        );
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
    fn terrain_z_fog_defaults_parse_from_misc_data_argb() {
        let misc =
            b"[TerrainZFog]\nStyle=0\nStart=3000\nEnd=5000\nDensity=0.5\nColor=255,17,51,85\n";
        let fog = fog_from_misc_data(misc).unwrap();
        assert_eq!(fog.style, 0);
        assert_eq!((fog.z_start, fog.z_end, fog.density), (3000.0, 5000.0, 0.5));
        assert_eq!(fog.color, [17.0 / 255.0, 51.0 / 255.0, 85.0 / 255.0]);
    }

    #[test]
    fn scene_camera_receives_and_clears_distance_fog_without_touching_other_cameras() {
        let mut world = World::new();
        let scene = world
            .spawn((CampaignSceneCamera, Camera::default(), Camera3d::default()))
            .id();
        let sky_owned = world
            .spawn((
                CampaignSceneCamera,
                Camera {
                    clear_color: ClearColorConfig::None,
                    ..default()
                },
                Camera3d::default(),
            ))
            .id();
        let other = world.spawn((Camera::default(), Camera3d::default())).id();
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
                move |mut commands: Commands, mut cameras: SceneCameraFogQuery<'_, '_>| {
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
        assert!(matches!(
            world.get::<Camera>(scene).unwrap().clear_color,
            ClearColorConfig::Custom(c) if c.to_linear().to_f32_array() == [0.2, 0.4, 0.6, 1.0]
        ));
        assert!(matches!(
            world.get::<Camera>(sky_owned).unwrap().clear_color,
            ClearColorConfig::None
        ));
        assert!(world.get::<DistanceFog>(other).is_none());
        assert!(matches!(
            world.get::<Camera>(other).unwrap().clear_color,
            ClearColorConfig::Default
        ));

        let cleared = world
            .run_system_once(
                |mut commands: Commands, mut cameras: SceneCameraFogQuery<'_, '_>| {
                    apply_to_scene_cameras(&mut commands, &mut cameras, None)
                },
            )
            .unwrap();
        assert!(!cleared);
        assert!(world.get::<DistanceFog>(scene).is_none());
        assert!(matches!(
            world.get::<Camera>(scene).unwrap().clear_color,
            ClearColorConfig::Default
        ));
        assert!(matches!(
            world.get::<Camera>(sky_owned).unwrap().clear_color,
            ClearColorConfig::None
        ));
        assert!(world.get::<DistanceFog>(other).is_none());
    }
}
