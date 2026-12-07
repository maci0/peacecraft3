//! Selection circles under the local player's selected units.
//!
//! `UI\MiscData.txt` `[SelectionCircle]` (read by [`crate::campaign_input`])
//! supplies everything: the circle size is the unit's UnitUI `scale` times
//! `ScaleFactor`, the texture is the first band whose `Size##` holds that size
//! (the last band takes the rest), and the ARGB tint is `ColorFriend`,
//! `ColorNeutral` or `ColorEnemy` by the local player's relation to the owner.
//! Native image code establishes full-width size and a source-client Z offset.
//! Recreation choices: clipping onto admitted ground triangles and `.blp` suffix.
use std::{
    collections::BTreeMap,
    sync::{Arc, Weak},
};

use bevy::{camera::visibility::RenderLayers, ecs::system::SystemParam, prelude::*};
use pcx_play::{map_startup_host::MapStartupHost, playercolor_host::Relation};
use pcx_script::HandleId;
use peacecraft3::{
    browser_configuration::SelectedMapSources, campaign_camera::CampaignCameraSet,
    map_ground::GroundPublication, map_requests::MapRequests, map_script_session::MapScriptSession,
};

#[path = "campaign_selection_mesh.rs"]
pub(crate) mod projection;

const TEXTURE_SUFFIX: &str = ".blp";
/// Read and decode limit for one circle texture.
const MAX_TEXTURE_BYTES: usize = 4 << 20;
/// Pulls the coplanar circle in front of the terrain it lies on.
const DEPTH_BIAS: f32 = 64.0;

#[derive(Component)]
struct SelectionCircle(HandleId);

#[derive(Resource, Default)]
pub(crate) struct CampaignSelection {
    session: Option<Weak<()>>,
    meshes: BTreeMap<HandleId, (Transform, Handle<Mesh>)>,
    materials: BTreeMap<(String, [u8; 4]), Handle<StandardMaterial>>,
    pub last_error: Option<String>,
    last_counts: Option<(usize, usize, usize)>,
    placement: Option<Result<pcx_play::selection_circle::Parameters, String>>,
    /// Memoized `scale` reads for circles drawn every frame. Handles are
    /// never reused; cleared when the session changes in `draw`.
    scalars: crate::campaign_actors::ScalarCache,
}

pub(crate) fn install(app: &mut App) {
    app.init_resource::<CampaignSelection>()
        .add_systems(Update, draw.after(CampaignCameraSet));
}

/// Texture and ARGB tint for a circle of `size` seen with `relation`.
fn circle_look(
    circles: &pcx_objects::editor::selection::SelectionCircles,
    size: f32,
    relation: Relation,
) -> Option<(String, [u8; 4])> {
    let band = circles
        .bands
        .iter()
        .find(|band| band.max_size.is_none_or(|max| size < max))?;
    let colour = match relation {
        Relation::Friend => circles.friend,
        Relation::Neutral => circles.neutral,
        Relation::Enemy => circles.enemy,
    };
    Some((format!("{}{TEXTURE_SUFFIX}", band.texture), colour))
}

/// Dotted-band look for the live drag preselect. The profile authors a dotted
/// texture per band; the exe's `CPreselectUI` draw rule was not read, so using
/// it here is a recreation choice.
fn preselect_look(
    circles: &pcx_objects::editor::selection::SelectionCircles,
    size: f32,
    relation: Relation,
) -> Option<(String, [u8; 4])> {
    let band = circles
        .bands
        .iter()
        .find(|band| band.max_size.is_none_or(|max| size < max))?;
    let colour = match relation {
        Relation::Friend => circles.friend,
        Relation::Neutral => circles.neutral,
        Relation::Enemy => circles.enemy,
    };
    Some((format!("{}{TEXTURE_SUFFIX}", band.dotted), colour))
}

#[derive(SystemParam)]
struct Inputs<'w> {
    input: Res<'w, crate::campaign_input::CampaignInput>,
    drag: Option<Res<'w, crate::campaign_box_select::BoxSelect>>,
    requests: Res<'w, MapRequests>,
    sources: Res<'w, SelectedMapSources>,
    ground: Res<'w, GroundPublication>,
    launcher: Option<Res<'w, crate::launch_gui::Launcher>>,
}

#[derive(SystemParam)]
pub(crate) struct DrawAssets<'w> {
    pub(crate) meshes: ResMut<'w, Assets<Mesh>>,
    pub(crate) materials: ResMut<'w, Assets<StandardMaterial>>,
    pub(crate) images: ResMut<'w, Assets<Image>>,
}

type Drawn = (
    Entity,
    &'static SelectionCircle,
    &'static mut Transform,
    &'static mut Mesh3d,
    &'static mut MeshMaterial3d<StandardMaterial>,
);

fn draw(
    mut commands: Commands,
    mut session: ResMut<MapScriptSession<MapStartupHost>>,
    inputs: Inputs,
    mut state: ResMut<CampaignSelection>,
    mut assets: DrawAssets,
    mut drawn: Query<Drawn>,
) {
    let Inputs {
        input,
        drag,
        requests,
        sources,
        ground,
        launcher,
    } = inputs;
    let DrawAssets {
        meshes,
        materials,
        images,
    } = &mut assets;
    let witness = session.session_witness();
    if !match (&state.session, &witness) {
        (Some(old), Some(new)) => Weak::ptr_eq(old, new),
        (None, None) => true,
        _ => false,
    } {
        state.session = witness;
        state.materials.clear();
        for (_, mesh) in std::mem::take(&mut state.meshes).into_values() {
            meshes.remove(mesh.id());
        }
        state.last_error = None;
        state.last_counts = None;
        state.placement = None;
        state.scalars = Default::default();
        for (entity, ..) in &drawn {
            commands.entity(entity).despawn();
        }
        return;
    }
    let CampaignSelection {
        scalars,
        last_error,
        ..
    } = &mut *state;
    let mut wanted = wanted_circles(&mut session, &input, scalars, &ground, last_error);
    // Live drag preselect uses the authored dotted band (`CPreselectUI` exists in
    // the exe; its draw rule was not read, so the dotted band is a recreation
    // choice that reuses the profile's own preselect texture).
    wanted.extend(preselect_circles(
        &mut session,
        &input,
        scalars,
        drag.as_deref(),
        &ground,
        last_error,
    ));
    let z_offset = if wanted.is_empty() {
        None
    } else {
        let placement = state.placement.get_or_insert_with(|| {
            let install = launcher
                .as_deref()
                .and_then(crate::launch_gui::selected_install);
            crate::menu_lighting::with_client_image(install.as_deref(), |source, image| {
                pcx_play::selection_circle::Parameters::read(
                    image,
                    pcx_play::scripts::AssetIdentity {
                        source: source.into(),
                        edition: "selected campaign client".into(),
                        version: "reviewed Legacy 1.29.2.9231 selection image profile".into(),
                    },
                )
                .inspect(|parameters| {
                    tracing::debug!(source = %parameters.origin.source,
                        version = %parameters.origin.version, z_offset = parameters.z_offset,
                        "campaign selection native placement admitted");
                })
            })
        });
        match placement {
            Ok(parameters) => Some(parameters.z_offset),
            Err(error) => {
                let error = error.clone();
                state.last_error = Some(error);
                wanted.clear();
                None
            }
        }
    };
    let wanted_count = wanted.len();
    let selected_count = session
        .host()
        .map_or(0, |host| host.objects().selection().len());
    if selected_count > 0 {
        if input.circles.is_none() {
            state.last_error = Some(format!(
                "selected units have no SelectionCircle profile: {:?}",
                input.last_error
            ));
        } else if !ground
            .context
            .as_ref()
            .zip(session.context())
            .is_some_and(|(ground, active)| Arc::ptr_eq(ground, active))
        {
            state.last_error =
                Some("selection terrain does not belong to the active script session".into());
        }
    }
    let reader = session_reader(&requests, &sources, &session);
    let mut placed = BTreeMap::new();
    for (unit, transform, look) in wanted {
        let material = match state.materials.get(&look) {
            Some(material) => material.clone(),
            None => {
                let Some(reader) = reader.as_ref() else {
                    state.last_error = Some(
                        "selection circles have no resolver for the published map receipts".into(),
                    );
                    continue;
                };
                match load_material(reader, &look, images, materials, DEPTH_BIAS) {
                    Ok(material) => {
                        state.materials.insert(look.clone(), material.clone());
                        material
                    }
                    Err(error) => {
                        state.last_error = Some(error);
                        continue;
                    }
                }
            }
        };
        let mesh = match state.meshes.get(&unit) {
            Some((previous, mesh)) if *previous == transform => mesh.clone(),
            cached => {
                let Some(context) = ground.context.as_ref() else {
                    continue;
                };
                let projected = match projection::project(
                    &context.terrain,
                    &transform,
                    z_offset.expect("wanted circles have admitted placement"),
                ) {
                    Ok(projected) => projected,
                    Err(error) => {
                        state.last_error =
                            Some(format!("selection circle for unit {unit:?}: {error}"));
                        continue;
                    }
                };
                let handle = if let Some((_, handle)) = cached
                    && let Some(mut mesh) = meshes.get_mut(handle)
                {
                    *mesh = projected;
                    handle.clone()
                } else {
                    meshes.add(projected)
                };
                state.meshes.insert(unit, (transform, handle.clone()));
                handle
            }
        };
        placed.insert(unit, (transform, mesh, material));
    }
    state.meshes.retain(|unit, (_, mesh)| {
        if placed.contains_key(unit) {
            true
        } else {
            meshes.remove(mesh.id());
            false
        }
    });
    let counts = (selected_count, wanted_count, placed.len());
    if state.last_counts != Some(counts) {
        tracing::debug!(selected = counts.0, wanted = counts.1, placed = counts.2,
            error = ?state.last_error, "campaign selection circle projection");
        state.last_counts = Some(counts);
    }
    for (entity, circle, mut transform, mut mesh, mut material) in &mut drawn {
        match placed.remove(&circle.0) {
            Some((next, next_mesh, handle)) => {
                *transform = next;
                if mesh.0 != next_mesh {
                    mesh.0 = next_mesh;
                }
                material.0 = handle;
            }
            None => commands.entity(entity).despawn(),
        }
    }
    for (unit, (transform, mesh, material)) in placed {
        if let Some(context) = ground.context.as_ref() {
            let center = transform.translation;
            let half_size = transform.scale.x / 2.0;
            let footprint = [-1.0, 0.0, 1.0].map(|dx| {
                [-1.0, 0.0, 1.0].map(|dy| {
                    pcx_tera::world::sample_world_z(
                        &context.terrain,
                        center.x + dx * half_size,
                        -center.z + dy * half_size,
                    )
                })
            });
            tracing::debug!(?unit, ?center, diameter = transform.scale.x,
                ?footprint, ?z_offset, material = ?material.id(), "campaign selection circle spawn");
        }
        commands.spawn((
            SelectionCircle(unit),
            Mesh3d(mesh),
            MeshMaterial3d(material),
            transform,
            RenderLayers::layer(peacecraft3::campaign_camera::RENDER_LAYER),
        ));
    }
}

/// The resolver for the map receipts published to the active script session.
pub(crate) fn session_reader(
    requests: &MapRequests,
    sources: &SelectedMapSources,
    session: &MapScriptSession<MapStartupHost>,
) -> Option<Arc<pcx_assets::Resolver>> {
    requests
        .bindings
        .as_ref()
        .filter(|bindings| {
            requests
                .admission
                .shared_context()
                .as_ref()
                .zip(session.context())
                .is_some_and(|(admitted, active)| Arc::ptr_eq(admitted, active))
                && requests
                    .published_receipts
                    .as_ref()
                    .is_some_and(|published| Arc::ptr_eq(published, &bindings.receipts))
        })
        .and_then(|bindings| sources.for_receipts(&bindings.receipts))
}

type Wanted = Vec<(HandleId, Transform, (String, [u8; 4]))>;

fn wanted_circles(
    session: &mut MapScriptSession<MapStartupHost>,
    input: &crate::campaign_input::CampaignInput,
    scalars: &mut crate::campaign_actors::ScalarCache,
    ground: &GroundPublication,
    last_error: &mut Option<String>,
) -> Wanted {
    if !ground
        .context
        .as_ref()
        .zip(session.context())
        .is_some_and(|(ground, active)| Arc::ptr_eq(ground, active))
    {
        return Vec::new();
    }
    let (Some(circles), Some(context), Some(host)) = (
        input.circles.as_ref(),
        ground.context.as_ref(),
        session.host(),
    ) else {
        return Vec::new();
    };
    let objects = host.objects();
    // Frame-constant factor of every circle size; hoisted verbatim.
    let scale_factor = circles.scale_factor;
    let mut wanted = Vec::new();
    for &id in objects.selection() {
        let circle = (|| -> Result<_, String> {
            let unit = objects
                .executed_unit(id)
                .map_err(|error| error.to_string())?;
            if !unit.shown || unit.combat.as_ref().is_some_and(|c| c.dead) {
                return Ok(None);
            }
            let [x, y] = unit.position.ok_or("missing unit position")?;
            let z = pcx_tera::world::sample_world_z(&context.terrain, x, y)
                .ok_or("unit position outside admitted terrain")?;
            let scale = scalars.scalar(id, unit, "scale")?;
            let size = scale * scale_factor;
            let relation = objects
                .local_relation(id)
                .ok_or("missing local-player relationship")?;
            let look =
                circle_look(circles, size, relation).ok_or("missing selection texture band")?;
            let transform = Transform::from_xyz(x, z, -y).with_scale(Vec3::new(size, 1.0, size));
            if !transform.is_finite() {
                return Err("non-finite circle transform".into());
            }
            Ok(Some((id, transform, look)))
        })();
        match circle {
            Ok(Some(circle)) => wanted.push(circle),
            Ok(None) => {}
            Err(error) => *last_error = Some(format!("selection circle for unit {id:?}: {error}")),
        }
    }
    wanted
}

/// Dotted circles for the live box-drag preselect. Units already selected keep
/// their solid circle from [`wanted_circles`]; this adds only the rest.
fn preselect_circles(
    session: &mut MapScriptSession<MapStartupHost>,
    input: &crate::campaign_input::CampaignInput,
    scalars: &mut crate::campaign_actors::ScalarCache,
    drag: Option<&crate::campaign_box_select::BoxSelect>,
    ground: &GroundPublication,
    last_error: &mut Option<String>,
) -> Wanted {
    let Some(ids) = drag.map(|drag| drag.preselect()) else {
        return Vec::new();
    };
    if ids.is_empty() {
        return Vec::new();
    }
    if !ground
        .context
        .as_ref()
        .zip(session.context())
        .is_some_and(|(ground, active)| Arc::ptr_eq(ground, active))
    {
        return Vec::new();
    }
    let (Some(circles), Some(context), Some(host)) = (
        input.circles.as_ref(),
        ground.context.as_ref(),
        session.host(),
    ) else {
        return Vec::new();
    };
    let objects = host.objects();
    // Frame-constant factor of every circle size; hoisted verbatim.
    let scale_factor = circles.scale_factor;
    let selected: std::collections::BTreeSet<HandleId> =
        objects.selection().iter().copied().collect();
    let mut wanted = Vec::new();
    for &id in ids {
        if selected.contains(&id) {
            continue;
        }
        let circle = (|| -> Result<_, String> {
            let unit = objects
                .executed_unit(id)
                .map_err(|error| error.to_string())?;
            if !unit.shown || unit.combat.as_ref().is_some_and(|c| c.dead) {
                return Ok(None);
            }
            let [x, y] = unit.position.ok_or("missing unit position")?;
            let z = pcx_tera::world::sample_world_z(&context.terrain, x, y)
                .ok_or("unit position outside admitted terrain")?;
            let scale = scalars.scalar(id, unit, "scale")?;
            let size = scale * scale_factor;
            let relation = objects
                .local_relation(id)
                .ok_or("missing local-player relationship")?;
            let look =
                preselect_look(circles, size, relation).ok_or("missing selection texture band")?;
            let transform = Transform::from_xyz(x, z, -y).with_scale(Vec3::new(size, 1.0, size));
            if !transform.is_finite() {
                return Err("non-finite circle transform".into());
            }
            Ok(Some((id, transform, look)))
        })();
        match circle {
            Ok(Some(circle)) => wanted.push(circle),
            Ok(None) => {}
            Err(error) => *last_error = Some(format!("preselect circle for unit {id:?}: {error}")),
        }
    }
    wanted
}

pub(crate) fn load_material(
    reader: &pcx_assets::Resolver,
    (path, [a, r, g, b]): &(String, [u8; 4]),
    images: &mut Assets<Image>,
    materials: &mut Assets<StandardMaterial>,
    depth_bias: f32,
) -> Result<Handle<StandardMaterial>, String> {
    let raw = reader
        .resolve_bounded(path, MAX_TEXTURE_BYTES as u64)
        .map_err(|e| format!("{path}: {e}"))?;
    let texture = pcx_gfx::load_image_bounded(&raw.bytes, path, MAX_TEXTURE_BYTES)
        .map_err(|e| e.to_string())?;
    let alpha_range = texture
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .map(|rgba| rgba[3])
        .fold((u8::MAX, u8::MIN), |(min, max), alpha| {
            (min.min(alpha), max.max(alpha))
        });
    tracing::debug!(%path, argb = ?[a, r, g, b], width = texture.width,
        height = texture.height, ?alpha_range, "campaign selection circle material");
    let image = images.add(pcx_gfx::viewer::rgba_image(&texture));
    Ok(materials.add(StandardMaterial {
        base_color: Color::srgba_u8(*r, *g, *b, *a),
        base_color_texture: Some(image),
        unlit: true,
        alpha_mode: AlphaMode::Blend,
        depth_bias,
        cull_mode: None,
        ..default()
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use pcx_objects::editor::selection::{CircleBand, SelectionCircles};

    #[test]
    fn clearing_session_or_selection_retires_owned_meshes() {
        let witness = std::sync::Arc::new(());
        let mut state = CampaignSelection {
            session: Some(std::sync::Arc::downgrade(&witness)),
            last_error: Some("old source".into()),
            placement: Some(Err("old placement source".into())),
            ..default()
        };
        state
            .materials
            .insert(("old.blp".into(), [0; 4]), Handle::default());
        let mut app = App::new();
        app.insert_resource(state)
            .init_resource::<MapScriptSession<MapStartupHost>>()
            .init_resource::<crate::campaign_input::CampaignInput>()
            .init_resource::<MapRequests>()
            .init_resource::<SelectedMapSources>()
            .init_resource::<GroundPublication>()
            .init_resource::<Assets<Mesh>>()
            .init_resource::<Assets<StandardMaterial>>()
            .init_resource::<Assets<Image>>()
            .add_systems(Update, draw);
        let mesh = app
            .world_mut()
            .resource_mut::<Assets<Mesh>>()
            .add(Plane3d::default().mesh().size(1.0, 1.0));
        app.world_mut()
            .resource_mut::<CampaignSelection>()
            .meshes
            .insert(
                HandleId::new(std::num::NonZeroU64::new(1).unwrap()),
                (Transform::default(), mesh.clone()),
            );
        let circle = app
            .world_mut()
            .spawn((
                SelectionCircle(HandleId::new(std::num::NonZeroU64::new(1).unwrap())),
                Transform::default(),
                Mesh3d(mesh.clone()),
                MeshMaterial3d::<StandardMaterial>::default(),
            ))
            .id();
        app.update();
        assert!(app.world().get_entity(circle).is_err());
        assert!(app.world().resource::<Assets<Mesh>>().get(&mesh).is_none());
        let state = app.world().resource::<CampaignSelection>();
        assert!(state.session.is_none());
        assert!(state.placement.is_none());
        assert!(state.materials.is_empty());
        assert!(state.meshes.is_empty());
        assert!(state.last_error.is_none());

        // An empty selection without a session transition retires only its mesh.
        let mesh = app
            .world_mut()
            .resource_mut::<Assets<Mesh>>()
            .add(Plane3d::default().mesh().size(1.0, 1.0));
        let unit = HandleId::new(std::num::NonZeroU64::new(2).unwrap());
        let circle = app
            .world_mut()
            .spawn((
                SelectionCircle(unit),
                Transform::default(),
                Mesh3d(mesh.clone()),
                MeshMaterial3d::<StandardMaterial>::default(),
            ))
            .id();
        let mut state = app.world_mut().resource_mut::<CampaignSelection>();
        state
            .meshes
            .insert(unit, (Transform::default(), mesh.clone()));
        state
            .materials
            .insert(("current.blp".into(), [0; 4]), Handle::default());
        app.update();
        assert!(app.world().get_entity(circle).is_err());
        assert!(app.world().resource::<Assets<Mesh>>().get(&mesh).is_none());
        let state = app.world().resource::<CampaignSelection>();
        assert!(state.meshes.is_empty());
        assert_eq!(state.materials.len(), 1);
    }

    #[test]
    fn size_bands_and_relations_pick_texture_and_tint() {
        let band = |max_size, texture: &str| CircleBand {
            max_size,
            texture: texture.into(),
            dotted: String::new(),
        };
        let circles = SelectionCircles {
            scale_factor: 100.0,
            bands: vec![band(Some(100.0), "small"), band(None, "large")],
            friend: [1, 2, 3, 4],
            neutral: [5, 6, 7, 8],
            enemy: [9, 10, 11, 12],
        };
        assert_eq!(
            circle_look(&circles, 99.5, Relation::Friend),
            Some(("small.blp".into(), [1, 2, 3, 4]))
        );
        assert_eq!(
            circle_look(&circles, 100.0, Relation::Enemy),
            Some(("large.blp".into(), [9, 10, 11, 12]))
        );
        assert_eq!(
            circle_look(&circles, 10.0, Relation::Neutral).unwrap().1,
            [5, 6, 7, 8]
        );
    }
}
