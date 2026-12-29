//! A receipt-bound portrait scene using the shared MDX renderer and authored CAMS.
use crate::{
    campaign_actors::{self, TeamPalette},
    mainmenu_scene as model_scene,
    menu_material::MenuMaterial,
};
use bevy::{
    camera::{RenderTarget, visibility::RenderLayers},
    core_pipeline::tonemapping::{DebandDither, Tonemapping},
    ecs::system::SystemParam,
    prelude::*,
    render::render_resource::TextureFormat,
};
use pcx_play::{map_startup_host::MapStartupHost, unit_panel_layout::Portrait};
use peacecraft3::{
    browser_configuration::SelectedMapSources,
    campaign_camera::CampaignCamera,
    campaign_presentation::{CampaignInterface, CampaignPresentationSet},
    map_binding::{AssetReceipt, receipt},
    map_requests::MapRequests,
    map_script_session::MapScriptSession,
};
use std::{
    collections::BTreeSet,
    sync::{Arc, Weak},
};

// Application composition and allocation limits, unrelated to authored model values.
const LAYER: usize = 9;
const IMAGE_BYTES: usize = 64 << 20;
const VERTICES: usize = 100_000;
const TARGET_PIXELS: u32 = 1 << 20;
const TARGET_EDGE: f32 = 2048.;
#[derive(Resource, Default)]
pub(crate) struct CampaignPortrait {
    witness: Option<Weak<()>>,
    parameters: Option<pcx_play::menu_lighting::Parameters>,
    palette: Option<TeamPalette>,
    scene: Option<Scene>,
    failed: Option<Key>,
    shown: bool,
    pub last_error: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct Key {
    unit: pcx_script::HandleId,
    model: String,
    color: i32,
    transmission: bool,
}
#[derive(Component)]
struct PortraitImage;
#[derive(Component)]
struct PortraitMask;
struct Plan {
    animation: pcx_play::unit_model::Animation,
    source: Arc<pcx_play::unit_model::Model>,
    runtime: pcx_gfx::mdx_runtime::RuntimePlan,
    model: pcx_gfx::LoadedModel,
    textures: Vec<pcx_gfx::LoadedTexture>,
    layers: Vec<(usize, usize)>,
    interval: [u32; 2],
    opacity: pcx_gfx::mdx_opacity::OpacityPlan,
    selection: pcx_gfx::mdx_texture_selection::TextureSelectionPlan,
    uv: pcx_gfx::mdx_uv_translation::UvTranslationPlan,
    camera: pcx_mdl::Camera,
    camera_plan: pcx_gfx::mdx_camera::CameraPlan,
    lighting: crate::menu_lighting::Lighting,
    tint: [f32; 3],
    receipts: Vec<AssetReceipt>,
    /// Authored idle variants: sequence indices whose first token is `portrait`
    /// without a `talk` second token, in source order, with the weights of their
    /// SEQS rarities. The `portrait` token itself is already used for the fallback
    /// selection; no new authored name is introduced here.
    idle: Vec<usize>,
    idle_weights: Vec<f32>,
    /// Authored speech variant: `portrait talk` preferred, then `talk`, in
    /// source order. `None` keeps the idle clip while a voice plays.
    talk: Option<usize>,
}
struct Scene {
    key: Key,
    parent: Entity,
    root: Entity,
    mask: Entity,
    image_node: Entity,
    camera_entity: Entity,
    target: Handle<Image>,
    overlay: Handle<crate::menu_composition::RenderedImage>,
    size: UVec2,
    elapsed: std::time::Duration,
    geosets: model_scene::Geosets,
    compiled_rig: pcx_gfx::CompiledRig,
    skin_scratch: pcx_gfx::SkinScratch,
    billboard: pcx_gfx::mdx_billboard::CameraPosePlan,
    colours: Vec<[f32; 4]>,
    normal_groups: Vec<Option<Mat3>>,
    hidden: Vec<bool>,
    posed: bool,
    plan: Plan,
    /// Position inside `plan.idle` and how many idle loops completed.
    /// The draw is a deterministic splitmix of the unit id and cycle over the
    /// authored rarity weights: a recreation choice, not native RNG parity.
    idle_pos: usize,
    idle_cycle: u64,
    idle_started: std::time::Duration,
    speaking: bool,
}
#[derive(SystemParam)]
struct DrawAssets<'w> {
    overlays: ResMut<'w, Assets<crate::menu_composition::RenderedImage>>,
    meshes: ResMut<'w, Assets<Mesh>>,
    materials: ResMut<'w, Assets<MenuMaterial>>,
    images: ResMut<'w, Assets<Image>>,
}
#[derive(SystemParam)]
struct Inputs<'w> {
    sources: Res<'w, SelectedMapSources>,
    requests: Res<'w, MapRequests>,
    camera: Res<'w, CampaignCamera>,
    panel: Res<'w, crate::campaign_unit_panel::UnitPanel>,
    messages: Option<Res<'w, crate::campaign_messages::CampaignMessages>>,
    launcher: Option<Res<'w, crate::launch_gui::Launcher>>,
}
#[derive(SystemParam)]
struct Queries<'w, 's> {
    visibility: Query<'w, 's, &'static mut Visibility>,
    transforms: Query<'w, 's, &'static mut Transform>,
    cameras: Query<'w, 's, &'static mut Camera>,
    sounds: Query<'w, 's, &'static crate::campaign_audio::GameSound>,
}
fn portrait_tokens(name: &str) -> Vec<String> {
    name.split(|c: char| c.is_ascii_whitespace() || c == '-')
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_lowercase())
        .collect()
}
fn is_portrait_idle(name: &str) -> bool {
    let tokens = portrait_tokens(name);
    tokens.first().is_some_and(|t| t == "portrait") && tokens.get(1).is_none_or(|t| t != "talk")
}
fn is_portrait_talk(name: &str) -> bool {
    let tokens = portrait_tokens(name);
    is_portrait_talk_full(&tokens) || tokens.first().is_some_and(|t| t == "talk")
}
/// Authored `portrait talk` (first token `portrait`, second `talk`): the
/// preferred speech variant per the wiring plan, falling back to bare `talk`.
/// `PortraitAnims.slk` (`UI\SoundInfo\PortraitAnims.slk`) is the specified
/// label table joining ack rows to portrait variants; variant selection across
/// several talk clips stays with that table once its anim-index semantics are
/// qualified, so no label is hard-coded here.
fn is_portrait_talk_full(tokens: &[String]) -> bool {
    tokens.first().is_some_and(|t| t == "portrait") && tokens.get(1).is_some_and(|t| t == "talk")
}
fn splitmix64(mut x: u64) -> u64 {
    // Deterministic application draw over authored rarity weights.
    // This is a recreation choice; native idle draw timing/order is unqualified.
    x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut z = x;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}
fn weighted_idle(weights: &[f32], unit: pcx_script::HandleId, cycle: u64) -> Result<usize, String> {
    if weights.is_empty() {
        return Err("portrait: model has no authored portrait idle".into());
    }
    for w in weights {
        if !w.is_finite() || *w < 0. {
            return Err("portrait: invalid SEQS rarity weight".into());
        }
    }
    let total: f32 = weights.iter().sum();
    if !total.is_finite() {
        return Err("portrait: invalid SEQS rarity weight".into());
    }
    // Zero total keeps the explicit-rarity convention: the final candidate wins.
    if total <= 0. {
        return Ok(weights.len() - 1);
    }
    let raw = unit.token();
    let draw = ((splitmix64(raw.wrapping_add(cycle.wrapping_mul(0x9e37_79b9_7f4a_7c15))) >> 11)
        as f64)
        / ((1u64 << 53) as f64);
    let mut remaining = (draw as f32) * total;
    for (i, w) in weights.iter().enumerate() {
        if *w > remaining {
            return Ok(i);
        }
        remaining -= w;
    }
    Ok(weights.len() - 1)
}
fn idle_duration_secs(source: &pcx_play::unit_model::Model, index: usize) -> Result<f64, String> {
    let sequence = source
        .sequences
        .get(index)
        .ok_or("portrait: idle sequence missing")?;
    let span = f64::from(sequence.duration()) / 1000.;
    if !span.is_finite() || span < 0. {
        return Err("portrait: invalid idle duration".into());
    }
    Ok(span)
}
pub(crate) fn install(app: &mut App) {
    app.init_resource::<CampaignPortrait>()
        .init_resource::<Assets<Mesh>>()
        .init_resource::<Assets<MenuMaterial>>()
        .init_resource::<Assets<Image>>()
        .init_resource::<Assets<crate::menu_composition::RenderedImage>>()
        .add_systems(
            Update,
            project
                .after(crate::campaign_unit_panel::UnitPanelSet)
                .after(crate::campaign_messages::CampaignMessagesSet)
                .before(CampaignPresentationSet),
        )
        .add_systems(PostUpdate, resize.after(bevy::ui::UiSystems::PostLayout));
}
// Nine Bevy system params (commands, state, time, models, images, audio,
// HUD, presentation, target) exceed the default arity lint; grouping them
// would churn every system call site for no behavior change.
fn transmission_has_portrait(rawcode: i32) -> bool {
    rawcode != 0
}

#[allow(clippy::too_many_arguments)]
fn project(
    mut commands: Commands,
    mut state: ResMut<CampaignPortrait>,
    time: Res<Time>,
    inputs: Inputs,
    mut session: ResMut<MapScriptSession<MapStartupHost>>,
    mut assets: DrawAssets,
    mut queries: Queries,
    audio: Res<crate::campaign_audio::CampaignAudio>,
) {
    let witness = session.session_witness();
    let same = match (&state.witness, &witness) {
        (Some(a), Some(b)) => Weak::ptr_eq(a, b),
        (None, None) => true,
        _ => false,
    };
    if !same {
        if let Some(scene) = state.scene.take() {
            retire(&mut commands, scene, &mut assets);
        }
        *state = CampaignPortrait {
            witness,
            ..default()
        };
    }
    if state.scene.as_ref().is_some_and(|scene| {
        !queries.visibility.contains(scene.mask)
            || !queries.visibility.contains(scene.image_node)
            || !queries.transforms.contains(scene.root)
    }) && let Some(scene) = state.scene.take()
    {
        retire(&mut commands, scene, &mut assets);
    }
    state.shown = inputs.camera.active();
    if !state.shown {
        if let Some(scene) = &state.scene {
            hide_scene(&mut commands, scene, &mut queries.cameras);
        }
        return;
    }
    let Some((rules, viewport, panel_parent)) = inputs.panel.portrait_binding() else {
        return;
    };
    let Some(bindings) = inputs.requests.bindings.as_ref().filter(|b| {
        inputs
            .requests
            .published_receipts
            .as_ref()
            .is_some_and(|r| Arc::ptr_eq(r, &b.receipts))
            && inputs
                .requests
                .admission
                .shared_context()
                .as_ref()
                .zip(session.context())
                .is_some_and(|(a, b)| Arc::ptr_eq(a, b))
    }) else {
        return;
    };
    let Some(reader) = inputs.sources.for_receipts(&bindings.receipts) else {
        return;
    };
    let Some(edition) = session.context().map(|c| c.sources.map.edition.clone()) else {
        return;
    };
    let Some(host) = session.host() else {
        return;
    };
    let objects = host.objects();
    let transmission = inputs
        .messages
        .as_deref()
        .and_then(|m| m.transmission_portrait_slot())
        .and_then(|slot| objects.cinematic_scene().map(|scene| (slot, scene.clone())));
    if transmission.is_none()
        && objects
            .presentation()
            .is_some_and(|p| p.interface_visible == Some(false))
    {
        state.shown = false;
        if let Some(scene) = &state.scene {
            hide_scene(&mut commands, scene, &mut queries.cameras);
        }
        return;
    }
    let desired = if let Some((slot, scene)) = transmission {
        (|| {
            // `Blizzard.j` `TransmissionFromUnitWithNameBJ` passes `portrait = 0`
            // when `whichUnit == null` (narrator lines), meaning no portrait model.
            if !transmission_has_portrait(scene.portrait) {
                return Ok(None);
            }
            let (model, definition) = objects
                .unit_type_portrait_info(scene.portrait)?
                .ok_or_else(|| "portrait: unit model unavailable".to_string())?;
            let color = objects
                .inner()
                .player_color(scene.color)
                .map_err(|e| e.to_string())?;
            let now = objects.timer_game_time().unwrap_or(0.0);
            let talking = scene.active_at(now).unwrap_or(false);
            Ok::<_, String>(Some((
                Key {
                    unit: scene.color,
                    model,
                    color,
                    transmission: true,
                },
                definition,
                None,
                slot,
                talking,
            )))
        })()
    } else {
        (|| {
            // Multi-unit switching: the portrait follows `active_unit`, the first
            // unit of the active subgroup (`selection_subgroup_host`), so Tab and
            // group-button subgroup changes arrive here as a new unit id and retire
            // the scene through the Key change below. This matches the decoded
            // rule that the portrait follows the active subgroup's representative
            // (docs/re-notes/input-selection-rules.md).
            let Some(id) = objects.active_unit()? else {
                return Ok(None);
            };
            let unit = objects.executed_unit(id).map_err(|e| e.to_string())?;
            // Hero-revival refresh: a dead or hidden representative retires its
            // scene and clears `failed`, so the same-handle `ReviveHero` identity
            // re-prepares a fresh scene on the next frame without reselection.
            if !unit.shown || unit.combat.as_ref().is_some_and(|c| c.dead) {
                return Ok(None);
            }
            let animation = unit
                .animation
                .as_ref()
                .ok_or("portrait: unit model unavailable")?;
            Ok::<_, String>(Some((
                Key {
                    unit: id,
                    model: animation.model.member.clone(),
                    color: campaign_actors::team_color(objects, unit)?,
                    transmission: false,
                },
                unit.definition.clone(),
                Some(animation.model.clone()),
                panel_parent,
                false,
            )))
        })()
    };
    let (key, definition, fallback_model, parent, transmission_talking) = match desired {
        Ok(Some(desired)) => desired,
        Ok(None) => {
            if let Some(scene) = state.scene.take() {
                retire(&mut commands, scene, &mut assets);
            }
            state.failed = None;
            state.last_error = None;
            return;
        }
        Err(error) => {
            state.last_error = Some(error);
            if let Some(scene) = state.scene.take() {
                retire(&mut commands, scene, &mut assets);
            }
            return;
        }
    };
    if state
        .scene
        .as_ref()
        .is_some_and(|s| s.key != key || s.parent != parent)
    {
        let scene = state.scene.take().unwrap();
        retire(&mut commands, scene, &mut assets);
    }
    if state.scene.is_none() && state.failed.as_ref() != Some(&key) {
        let prepared = (|| {
            if state.parameters.is_none() {
                let install = inputs
                    .launcher
                    .as_deref()
                    .and_then(crate::launch_gui::selected_install);
                let parameters = crate::menu_lighting::parameters(install.as_deref())?;
                if parameters.image_sha256 != rules.image_sha256 {
                    return Err("portrait: source image differs from layout".into());
                }
                state.parameters = Some(parameters);
            }
            if state.palette.is_none() {
                let asset = reader
                    .resolve_bounded(r"UI\war3skins.txt", 1 << 20)
                    .map_err(|e| e.to_string())?;
                state.palette = Some(TeamPalette::read(&asset.bytes)?);
            }
            let plan = prepare(
                &reader,
                &key.model,
                &definition,
                fallback_model.as_ref(),
                &edition,
                &rules.portrait,
                key.color,
                state.palette.as_ref().unwrap(),
                state.parameters.as_ref().unwrap(),
                objects.animation_rarity_rules()?,
            )?;
            let mask = if key.transmission {
                None
            } else {
                let rect = rules.portrait.rect(viewport[0] / viewport[1])?;
                Some(frame(rect, viewport))
            };
            spawn(
                &mut commands,
                &mut assets,
                plan,
                key.clone(),
                parent,
                mask,
                state.parameters.as_ref().unwrap().cutout_reference,
            )
        })();
        match prepared {
            Ok(scene) => {
                state.scene = Some(scene);
                state.failed = None;
                state.last_error = None;
            }
            Err(error) => {
                state.failed = Some(key.clone());
                state.last_error = Some(error);
            }
        }
    }
    let Some(mut scene) = state.scene.take() else {
        return;
    };
    commands
        .entity(scene.mask)
        .try_insert(Visibility::Inherited);
    commands
        .entity(scene.image_node)
        .try_insert(Visibility::Inherited);
    scene.elapsed += time.delta();
    // Speech holds Talk while its ack row stays live for this unit; otherwise
    // the rarity-weighted idle runs. The unit link is the ack's retained unit
    // id, not a name-prefix guess across same-type units. Timing is authored
    // data only: idle spans come from the model's SEQS durations and Talk
    // holds exactly while the `GameSound` row is live, with no invented
    // hold, delay or blend. Original-client speech/idle cadence parity is
    // unqualified and remains open.
    let speaking = transmission_talking
        || audio.speaking.as_ref().is_some_and(|(unit, row)| {
            *unit == scene.key.unit && queries.sounds.iter().any(|sound| &sound.name == row)
        });
    if let Err(error) = advance(
        &mut scene,
        &mut assets,
        &mut queries.visibility,
        &mut queries.transforms,
        speaking,
    ) {
        state.last_error = Some(error);
        state.failed = Some(key);
        retire(&mut commands, scene, &mut assets);
    } else {
        state.scene = Some(scene);
    }
}
// Nine independent inputs (resolver, member, definition, fallback, layout, team
// color, palette, lighting, variant weights) with three call sites; a carrier struct
// would only rename them.
#[allow(clippy::too_many_arguments)]
fn prepare(
    reader: &pcx_assets::Resolver,
    model_member: &str,
    definition: &pcx_sim::world::Definition,
    fallback: Option<&Arc<pcx_play::unit_model::Model>>,
    edition: &str,
    layout: &Portrait,
    color: i32,
    palette: &TeamPalette,
    parameters: &pcx_play::menu_lighting::Parameters,
    variants: &pcx_play::unit_animation_rarity::Rules,
) -> Result<Plan, String> {
    let preferred = layout.member(model_member)?;
    let mut receipts = Vec::new();
    let source = match reader.resolve_bounded(&preferred, 16 << 20) {
        Ok(asset) => {
            let origin = match fallback {
                Some(model) => model.origin.clone(),
                None => pcx_play::campaign_assets::identity(&asset, edition, 16 << 10)?.1,
            };
            receipts.push(receipt(&asset));
            Arc::new(pcx_play::unit_model::Model::read(
                origin,
                preferred,
                Arc::from(asset.bytes),
                16 << 20,
            )?)
        }
        Err(pcx_assets::Error::MissingAsset { .. }) => {
            if let Some(model) = fallback {
                model.clone()
            } else {
                let member = pcx_mdl::binary_model_path(model_member);
                let asset = reader
                    .resolve_bounded(&member, 16 << 20)
                    .map_err(|e| e.to_string())?;
                let (_, origin) = pcx_play::campaign_assets::identity(&asset, edition, 16 << 10)?;
                receipts.push(receipt(&asset));
                Arc::new(pcx_play::unit_model::Model::read(
                    origin,
                    member,
                    Arc::from(asset.bytes),
                    16 << 20,
                )?)
            }
        }
        Err(error) => return Err(error.to_string()),
    };
    let mdl = pcx_mdl::Mdlx::parse(&source.bytes).map_err(|e| e.to_string())?;
    // Authored idle/speech variants: idle keeps every `portrait` sequence
    // without a `talk` token; speech prefers `portrait talk`, then bare
    // `talk`, keeping source order inside each bucket. Sequence names and
    // SEQS rarities are shipped bytes; the weighted draw over them is
    // a deterministic recreation choice. XP/panel adjacency stays with the
    // shared `UnitPanel::portrait_binding` parent/viewport and
    // `Portrait::rect` widescreen branch; hero XP is read through
    // `hero_experience_range` by the panel, never duplicated here.
    let mut idle: Vec<usize> = Vec::new();
    let mut idle_weights: Vec<f32> = Vec::new();
    let mut portrait_talk: Vec<usize> = Vec::new();
    let mut bare_talk: Vec<usize> = Vec::new();
    for (index, sequence) in source.sequences.iter().enumerate() {
        let tokens = portrait_tokens(&sequence.name);
        if is_portrait_talk_full(&tokens) {
            portrait_talk.push(index);
        } else if is_portrait_talk(&sequence.name) {
            bare_talk.push(index);
        } else if is_portrait_idle(&sequence.name) {
            idle.push(index);
            idle_weights.push(variants.weight(sequence)?);
        }
    }
    if idle.is_empty() {
        return Err("portrait: model has no authored portrait idle".into());
    }
    let mut idle_anim = pcx_play::unit_model::Animation::new(source.clone(), 0.)?;
    // Cycle zero keeps source order here; `spawn` applies the weighted pick
    // once the scene key exists. Invalid weights refuse instead of inventing.
    idle_anim.select_index(idle[0], 0.)?;
    let sample = idle_anim
        .sample(0.)?
        .ok_or("portrait: model has no authored animation")?;
    let interval = sample.interval;
    let camera = mdl
        .cameras(&source.bytes)
        .map_err(|e| e.to_string())?
        .into_iter()
        .next()
        .ok_or("portrait: model has no authored camera")?;
    let mut model =
        pcx_gfx::load_model(&source.bytes, &source.member).map_err(|e| e.to_string())?;
    let mut runtime =
        pcx_gfx::mdx_runtime::RuntimePlan::parse(&source.bytes).map_err(|e| e.to_string())?;
    let (_, layers) = campaign_actors::expand_layers(&mut model, &mut runtime, VERTICES)?;
    let camera_plan =
        pcx_gfx::mdx_camera::CameraPlan::checked(&camera, interval, &runtime.global_sequences)
            .map_err(str::to_owned)?;
    pose(camera_plan.sample(interval[0], 0).map_err(str::to_owned)?)?;
    model_scene::MenuCameraProjection::checked(
        camera.field_of_view,
        [1., 1.],
        camera.near,
        camera.far,
    )
    .map_err(str::to_owned)?;
    let required: BTreeSet<_> = runtime
        .geosets
        .iter()
        .flat_map(|g| {
            let l = &runtime.materials[g.material_id].layers[0];
            std::iter::once(l.properties.texture_id).chain(
                l.texture_tracks
                    .iter()
                    .flat_map(|t| t.keys.iter().map(|(_, id)| *id)),
            )
        })
        .collect();
    let mut textures = Vec::new();
    let mut remaining = IMAGE_BYTES;
    for (id, texture) in runtime.textures.iter_mut().enumerate() {
        if !required.contains(&(id as u32)) {
            continue;
        }
        if texture.path.is_empty() {
            texture.path = palette.path(reader.paths(), texture.slot, color)?;
        }
        let asset = reader
            .resolve_bounded(&texture.path, 16 << 20)
            .map_err(|e| e.to_string())?;
        let decoded = pcx_gfx::load_mipmapped_image_bounded(&asset.bytes, &texture.path, remaining)
            .map_err(|e| e.to_string())?;
        remaining = remaining
            .checked_sub(decoded.rgba_bytes().ok_or("portrait: invalid mip chain")?)
            .ok_or("portrait: image budget")?;
        receipts.push(receipt(&asset));
        textures.push(decoded);
    }
    let opacity = pcx_gfx::mdx_opacity::OpacityPlan::checked(&runtime, interval)
        .map_err(|e| e.to_string())?;
    let selection = model_scene::texture_selection(&runtime, interval, &source.member)
        .map_err(|e| e.to_string())?;
    let uv = pcx_gfx::mdx_uv_translation::UvTranslationPlan::from_runtime(
        &runtime,
        interval,
        &source.member,
    )
    .map_err(|e| e.to_string())?;
    let lighting = crate::menu_lighting::Lighting::checked(
        &source.member,
        &mdl,
        &source.bytes,
        &runtime,
        interval,
        parameters.clone(),
    )?
    .with_directional(layout.light);
    let tint = [
        campaign_actors::scalar(definition, "red")?,
        campaign_actors::scalar(definition, "green")?,
        campaign_actors::scalar(definition, "blue")?,
    ]
    .map(|v| v * parameters.channel_scale);
    if tint.iter().any(|v| !(0.0..=1.0).contains(v)) {
        return Err("portrait: unsupported source tint".into());
    }
    Ok(Plan {
        animation: idle_anim,
        source,
        runtime,
        model,
        textures,
        layers,
        interval,
        opacity,
        selection,
        uv,
        camera,
        camera_plan,
        lighting,
        tint,
        receipts,
        idle,
        idle_weights,
        talk: portrait_talk.into_iter().chain(bare_talk).next(),
    })
}
fn pose(pose: pcx_gfx::mdx_camera::Pose) -> Result<Transform, String> {
    let mut transform =
        model_scene::source_camera_pose(pose.eye, pose.target).map_err(str::to_owned)?;
    transform.rotation *= Quat::from_rotation_z(pose.roll);
    Ok(transform)
}
/// Spawns the portrait scene and its console image, or nothing on refusal.
///
/// `mask` is the authored console frame; without one the image fills `parent`.
fn spawn(
    commands: &mut Commands,
    assets: &mut DrawAssets,
    mut plan: Plan,
    key: Key,
    parent: Entity,
    mask: Option<Node>,
    cutout: f32,
) -> Result<Scene, String> {
    // Everything that can refuse comes before the first entity.
    let projection = model_scene::MenuCameraProjection::checked(
        plan.camera.field_of_view,
        [1., 1.],
        plan.camera.near,
        plan.camera.far,
    )
    .map_err(str::to_owned)?;
    let camera_pose = pose(
        plan.camera_plan
            .sample(plan.interval[0], 0)
            .map_err(str::to_owned)?,
    )?;
    let billboard =
        pcx_gfx::mdx_billboard::CameraPosePlan::checked(&plan.runtime.joints, Quat::IDENTITY)
            .map_err(str::to_owned)?;
    // Deterministic rarity-weighted idle for cycle zero. Invalid weights refuse
    // in `prepare` planning via `weighted_idle`; source order is the fallback
    // only when the model carries a single idle variant.
    let idle_pos = weighted_idle(&plan.idle_weights, key.unit, 0).unwrap_or(0);
    if let Some(seq) = plan.idle.get(idle_pos) {
        plan.animation.select_index(*seq, 0.)?;
    }
    let mdl = pcx_mdl::Mdlx::parse(&plan.source.bytes).map_err(|e| e.to_string())?;
    let source = model_scene::GeosetSource {
        m: &mdl,
        bytes: &plan.source.bytes,
        source: &plan.source.member,
        model: &plan.model,
        textures: &plan.textures,
        runtime: &plan.runtime,
        selection: &plan.selection,
        uv_translation: &plan.uv,
        native_cutout_reference: Some(cutout),
        material_layers: Some(&plan.layers),
        culls_back_faces: true,
    };
    model_scene::preflight_geosets(&source, &plan.opacity, plan.interval[0])
        .map_err(|e| e.to_string())?;
    let root = commands
        .spawn((Transform::default(), Visibility::Inherited))
        .id();
    let geosets = model_scene::spawn_geosets(
        commands,
        model_scene::GeosetAssets {
            meshes: &mut assets.meshes,
            materials: &mut assets.materials,
            images: &mut assets.images,
        },
        source,
        &plan.opacity,
        plan.interval[0],
        &mut model_scene::SceneInfo::default(),
        (
            ChildOf(root),
            bevy::render::batching::NoAutomaticBatching,
            RenderLayers::layer(LAYER),
        ),
    )
    .map_err(|e| {
        commands.entity(root).despawn();
        e.to_string()
    })?;
    plan.lighting.bind(&geosets.bound, &assets.materials);
    plan.textures.clear();
    let target = assets.images.add(Image::new_target_texture(
        1,
        1,
        TextureFormat::Rgba8UnormSrgb,
        None,
    ));
    let camera_entity = commands
        .spawn((
            Camera3d::default(),
            crate::menu_composition::MenuColourCamera,
            Camera {
                order: -1,
                is_active: false,
                // Opaque black clear (alpha 1) preserves additive TeamGlow
                // (ReplaceableId=2, FilterMode=3) portrait backdrop quads inside
                // the solid console frame; clearing to Color::NONE leaves alpha 0
                // and drops the additive gradient during UI compositing.
                clear_color: ClearColorConfig::Custom(Color::BLACK),
                ..default()
            },
            RenderTarget::Image(target.clone().into()),
            Projection::custom(projection),
            camera_pose,
            Tonemapping::None,
            DebandDither::Disabled,
            RenderLayers::layer(LAYER),
            ChildOf(root),
        ))
        .id();
    let mask = match mask {
        None => commands
            .spawn((
                Node {
                    overflow: Overflow::clip(),
                    width: percent(100),
                    height: percent(100),
                    ..default()
                },
                PortraitMask,
                Pickable::IGNORE,
                ChildOf(parent),
            ))
            .id(),
        // Rectangular mask composition: the authored portrait rectangle clips the
        // stretched render target. The mask node owns the authored frame; the image
        // fills it so a later sourced mask-texture swap keeps the same layout.
        // No circular model/texture is admitted today (see the camera comment
        // above); this rectangular clip is the observed backing behaviour, not a
        // fitted screenshot default.
        Some(frame) => commands
            .spawn((
                Node {
                    overflow: Overflow::clip(),
                    ..frame
                },
                PortraitMask,
                CampaignInterface,
                Pickable::IGNORE,
                ZIndex(-1),
                ChildOf(parent),
            ))
            .id(),
    };
    let overlay = assets.overlays.add(crate::menu_composition::RenderedImage {
        image: target.clone(),
        factor: 1,
    });
    let mut image_entity = commands.spawn((
        Node {
            width: percent(100),
            height: percent(100),
            ..default()
        },
        MaterialNode(overlay.clone()),
        PortraitImage,
        Pickable::IGNORE,
        ChildOf(mask),
    ));
    if !key.transmission {
        image_entity.insert(CampaignInterface);
    }
    let image_node = image_entity.id();
    let compiled_rig = pcx_gfx::CompiledRig::new(
        &plan.model,
        plan.runtime.joints.joints(),
        plan.runtime.joints.pivots(),
    );
    Ok(Scene {
        key,
        parent,
        root,
        mask,
        image_node,
        camera_entity,
        target,
        overlay,
        size: UVec2::ONE,
        elapsed: std::time::Duration::ZERO,
        geosets,
        compiled_rig,
        skin_scratch: pcx_gfx::SkinScratch::default(),
        billboard,
        colours: Vec::new(),
        normal_groups: Vec::new(),
        hidden: Vec::new(),
        posed: false,
        idle_pos,
        idle_cycle: 0,
        idle_started: std::time::Duration::ZERO,
        speaking: false,
        plan,
    })
}
fn frame(rect: pcx_play::inventory_layout::Rect, viewport: [f32; 2]) -> Node {
    Node {
        position_type: PositionType::Absolute,
        left: percent(rect.x / viewport[0] * 100.),
        bottom: percent(rect.y / viewport[1] * 100.),
        width: percent(rect.width / viewport[0] * 100.),
        height: percent(rect.height / viewport[1] * 100.),
        ..default()
    }
}
fn advance(
    scene: &mut Scene,
    assets: &mut DrawAssets,
    visibility: &mut Query<&mut Visibility>,
    transforms: &mut Query<&mut Transform>,
    speaking: bool,
) -> Result<(), String> {
    // Speech takes the authored Talk variant while its ack row stays live;
    // silence returns to the current rarity-weighted idle. Selection changes
    // only on edges so the clip phase is preserved while held. There is no
    // authored crossfade or hold-over: the switch is immediate on the voice
    // edge, which is a recreation choice while original transition timing is
    // unmeasured.
    if speaking != scene.speaking {
        let now = scene.elapsed.as_secs_f64();
        if speaking {
            if let Some(talk) = scene.plan.talk {
                scene.plan.animation.select_index(talk, now)?;
            }
        } else if let Some(seq) = scene.plan.idle.get(scene.idle_pos) {
            scene.plan.animation.select_index(*seq, now)?;
            scene.idle_started = scene.elapsed;
        }
        scene.speaking = speaking;
    }
    if !scene.speaking {
        // Idle rarity: each completed authored idle loop re-draws over the
        // SEQS weights. Non-looping idles advance at their clamp bound so the
        // portrait never freezes on a finished clip.
        if let Some(seq) = scene.plan.idle.get(scene.idle_pos).copied() {
            let span = idle_duration_secs(&scene.plan.source, seq)?;
            let held = scene
                .elapsed
                .saturating_sub(scene.idle_started)
                .as_secs_f64();
            let done = if span <= 0. { true } else { held >= span };
            if done {
                let next_cycle = scene.idle_cycle.wrapping_add(1);
                let next_pos = weighted_idle(&scene.plan.idle_weights, scene.key.unit, next_cycle)?;
                let now = scene.elapsed.as_secs_f64();
                if let Some(next_seq) = scene.plan.idle.get(next_pos).copied() {
                    scene.plan.animation.select_index(next_seq, now)?;
                    scene.idle_pos = next_pos;
                    scene.idle_cycle = next_cycle;
                    scene.idle_started = scene.elapsed;
                }
            }
        }
    } else if let Some(talk) = scene.plan.talk {
        // Loop a non-looping Talk clip while the voice is still live.
        let span = idle_duration_secs(&scene.plan.source, talk)?;
        if span > 0. {
            let sample = scene
                .plan
                .animation
                .sample(scene.elapsed.as_secs_f64())?
                .ok_or("portrait: selected animation disappeared")?;
            let sequence = scene
                .plan
                .source
                .sequences
                .get(talk)
                .ok_or("portrait: talk sequence missing")?;
            if sequence.non_looping && sample.frame >= sequence.interval_end {
                scene
                    .plan
                    .animation
                    .select_index(talk, scene.elapsed.as_secs_f64())?;
            }
        }
    }
    let elapsed = model_scene::elapsed_millis(&scene.plan.source.member, scene.elapsed)
        .map_err(|e| e.to_string())?;
    let frame = scene
        .plan
        .animation
        .sample(scene.elapsed.as_secs_f64())?
        .ok_or("portrait: selected animation disappeared")?
        .frame;
    let transform = pose(
        scene
            .plan
            .camera_plan
            .sample(frame, elapsed)
            .map_err(str::to_owned)?,
    )?;
    if let Ok(mut current) = transforms.get_mut(scene.camera_entity)
        && *current != transform
    {
        *current = transform;
    }
    scene
        .billboard
        .set_camera(transform.rotation)
        .map_err(str::to_owned)?;
    scene.hidden.clear();
    for (geoset, entity, handle) in &scene.geosets.bound {
        let current = assets
            .materials
            .get(handle)
            .ok_or("portrait: geoset material ownership was lost")?;
        let alpha = scene
            .plan
            .opacity
            .sample(*geoset, frame, elapsed)
            .unwrap_or_else(|| current.base.base_color.alpha());
        let rgb = scene
            .plan
            .opacity
            .sample_material_colour(*geoset, frame, elapsed)
            .map_err(|e| e.to_string())?;
        let authored =
            model_scene::checked_geoset_colour(*geoset, rgb, alpha).map_err(|e| e.to_string())?;
        let c = authored.to_linear();
        let wanted = Color::linear_rgba(
            c.red * scene.plan.tint[0],
            c.green * scene.plan.tint[1],
            c.blue * scene.plan.tint[2],
            c.alpha,
        );
        let vis_wanted = if alpha <= 0.0 {
            Visibility::Hidden
        } else {
            Visibility::Inherited
        };
        scene.hidden.push(vis_wanted == Visibility::Hidden);
        if current.base.base_color != wanted
            && let Some(mut material) = assets.materials.get_mut(handle)
        {
            material.base.base_color = wanted;
        }
        if let Ok(mut vis) = visibility.get_mut(*entity)
            && *vis != vis_wanted
        {
            *vis = vis_wanted;
        }
    }
    let skippable: &[bool] = if scene.posed { &scene.hidden } else { &[] };
    model_scene::skin_geosets_compiled(
        model_scene::Rig {
            blend: None,
            interval: scene.plan.interval,
            model: &scene.plan.model,
            bones: scene.plan.runtime.joints.joints(),
            pivots: scene.plan.runtime.joints.pivots(),
            global_durations: &scene.plan.runtime.global_sequences,
            camera_pose: Some(&scene.billboard),
            look_at: None,
            hidden: skippable,
        },
        &scene.compiled_rig,
        &mut scene.skin_scratch,
        &scene.geosets.handles,
        frame,
        u32::try_from(elapsed).map_err(|_| "portrait: global clock overflow")?,
        &mut assets.meshes,
    )
    .map_err(|e| e.to_string())?;
    model_scene::apply_texture_selection(
        &scene.plan.selection,
        &mut scene.geosets.textures,
        frame,
        elapsed,
        &mut assets.materials,
    )
    .map_err(|e| e.to_string())?;
    model_scene::apply_uv_translation(
        &scene.plan.uv,
        &scene.geosets.textures,
        frame,
        elapsed,
        &mut assets.materials,
    )
    .map_err(|e| e.to_string())?;
    scene.posed = true;
    scene.plan.lighting.apply_compiled(
        &scene.plan.model,
        &scene.compiled_rig,
        &scene.skin_scratch.matrices,
        (&scene.geosets.handles, &scene.geosets.bound),
        (frame, elapsed),
        crate::menu_lighting::CompiledLightOut {
            meshes: &mut assets.meshes,
            materials: &mut assets.materials,
            colours: &mut scene.colours,
            normal_groups: &mut scene.normal_groups,
        },
    )
}
fn hide_scene(commands: &mut Commands, scene: &Scene, cameras: &mut Query<&mut Camera>) {
    commands.entity(scene.mask).try_insert(Visibility::Hidden);
    commands
        .entity(scene.image_node)
        .try_insert(Visibility::Hidden);
    if let Ok(mut camera) = cameras.get_mut(scene.camera_entity) {
        camera.is_active = false;
    }
}
fn retire(commands: &mut Commands, scene: Scene, assets: &mut DrawAssets) {
    // Full retirement for selection switches and hero-revival refresh: the
    // camera is an explicit child of the scene root, and despawning it here
    // keeps a retired portrait from leaving a stale camera behind even if a
    // future Bevy hierarchy policy stops cascading the root despawn.
    commands.entity(scene.camera_entity).try_despawn();
    commands.entity(scene.image_node).try_despawn();
    commands.entity(scene.mask).try_despawn();
    commands.entity(scene.root).try_despawn();
    for handle in scene.geosets.handles {
        assets.meshes.remove(handle.id());
    }
    for (_, _, handle) in scene.geosets.bound {
        assets.materials.remove(handle.id());
    }
    for handle in scene.geosets.textures.image_handles() {
        assets.images.remove(handle.id());
    }
    assets.images.remove(scene.target.id());
    assets.overlays.remove(scene.overlay.id());
}
fn resize(
    mut state: ResMut<CampaignPortrait>,
    panel: Res<crate::campaign_unit_panel::UnitPanel>,
    nodes: Query<&ComputedNode>,
    mut targets: ResMut<Assets<Image>>,
    mut overlays: ResMut<Assets<crate::menu_composition::RenderedImage>>,
    mut cameras: Query<(&mut Camera, &mut Projection)>,
    mut masks: Query<&mut Node, With<PortraitMask>>,
) {
    let shown = state.shown;
    let Some(scene) = state.scene.as_mut() else {
        return;
    };
    let Ok(node) = nodes.get(scene.mask) else {
        return;
    };
    let Ok((mut camera, mut projection)) = cameras.get_mut(scene.camera_entity) else {
        return;
    };
    camera.is_active = false;
    if !shown {
        return;
    }
    let size = match target_size(node.size()) {
        Ok(Some(size)) => size,
        Ok(None) => return,
        Err(error) => {
            state.last_error = Some(error.into());
            return;
        }
    };
    camera.is_active = true;
    let result = (|| {
        if !scene.key.transmission {
            let Some((rules, viewport, _)) = panel.portrait_binding() else {
                return Ok(());
            };
            let parent = nodes
                .get(scene.parent)
                .map_err(|_| "portrait: console parent removed")?
                .size();
            let aspect = parent.x / parent.y;
            if let Ok(mut frame) = masks.get_mut(scene.mask) {
                frame.set_if_neq(self::frame(rules.portrait.rect(aspect)?, viewport));
            }
        }
        if size != scene.size {
            *targets
                .get_mut(&scene.target)
                .ok_or("portrait: render target removed")? =
                Image::new_target_texture(size.x, size.y, TextureFormat::Rgba8UnormSrgb, None);
            // The material must bind the replacement GPU texture after a resize.
            overlays
                .get_mut(&scene.overlay)
                .ok_or("portrait: display material removed")?
                .image = scene.target.clone();
            *projection = Projection::custom(
                model_scene::MenuCameraProjection::checked(
                    scene.plan.camera.field_of_view,
                    [size.x as f32, size.y as f32],
                    scene.plan.camera.near,
                    scene.plan.camera.far,
                )
                .map_err(str::to_owned)?,
            );
            scene.size = size;
        }
        Ok::<_, String>(())
    })();
    if let Err(error) = result {
        camera.is_active = false;
        state.last_error = Some(error);
    } else {
        state.last_error = None;
    }
}

fn target_size(size: Vec2) -> Result<Option<UVec2>, &'static str> {
    if !size.is_finite() {
        return Err("portrait: nonfinite render target");
    }
    if size.min_element() <= 0. {
        return Ok(None);
    }
    if size.max_element() > TARGET_EDGE {
        return Err("portrait: render target dimension budget");
    }
    let size = size.ceil().as_uvec2();
    if size.x.checked_mul(size.y).is_none_or(|n| n > TARGET_PIXELS) {
        return Err("portrait: render target pixel budget");
    }
    Ok(Some(size))
}

impl CampaignPortrait {
    pub(crate) fn receipt_count(&self) -> usize {
        self.scene.as_ref().map_or(0, |s| s.plan.receipts.len())
    }
}

/// Asset-derived portrait state retained for a controlled original-capture
/// comparison. No invented geometry, timing or mask art: every field is read
/// from the admitted scene plan, sequences or render target.
#[cfg(test)]
#[derive(Clone, Debug)]
#[allow(
    dead_code,
    reason = "test-only helper; consumed by feature-gated tests"
)]
pub(crate) struct PortraitParityClip {
    pub name: String,
    pub rarity: f32,
    pub duration_ms: u32,
    pub non_looping: bool,
    pub interval: [u32; 2],
}

#[cfg(test)]
#[derive(Clone, Debug)]
#[allow(
    dead_code,
    reason = "test-only helper; consumed by feature-gated tests"
)]
pub(crate) struct PortraitParityScene {
    pub unit: pcx_script::HandleId,
    pub model: String,
    pub color: i32,
    pub source_member: String,
    pub parent: Entity,
    pub mask: Entity,
    pub image_node: Entity,
    pub camera_entity: Entity,
    pub camera_name: String,
    pub camera_eye: [f32; 3],
    pub camera_target: [f32; 3],
    pub camera_fov: f32,
    pub camera_near: f32,
    pub camera_far: f32,
    pub idle: Vec<PortraitParityClip>,
    pub talk: Option<PortraitParityClip>,
    pub idle_pos: usize,
    pub idle_cycle: u64,
    pub speaking: bool,
    pub elapsed_secs: f64,
    pub idle_started_secs: f64,
    pub target_size: [u32; 2],
    pub tint: [f32; 3],
    pub receipt_members: Vec<String>,
    pub last_error: Option<String>,
}

#[cfg(test)]
impl CampaignPortrait {
    #[allow(
        dead_code,
        reason = "test-only helper; consumed by feature-gated tests"
    )]
    pub(crate) fn parity_scene(&self) -> Option<PortraitParityScene> {
        let scene = self.scene.as_ref()?;
        fn clip(sequence: &pcx_mdl::Sequence) -> PortraitParityClip {
            PortraitParityClip {
                name: sequence.name.clone(),
                rarity: sequence.rarity(),
                duration_ms: sequence.duration(),
                non_looping: sequence.non_looping,
                interval: [sequence.interval_start, sequence.interval_end],
            }
        }
        let idle = scene
            .plan
            .idle
            .iter()
            .filter_map(|index| scene.plan.source.sequences.get(*index).map(clip))
            .collect::<Vec<_>>();
        let talk = scene
            .plan
            .talk
            .and_then(|index| scene.plan.source.sequences.get(index).map(clip));
        Some(PortraitParityScene {
            unit: scene.key.unit,
            model: scene.key.model.clone(),
            color: scene.key.color,
            source_member: scene.plan.source.member.clone(),
            parent: scene.parent,
            mask: scene.mask,
            image_node: scene.image_node,
            camera_entity: scene.camera_entity,
            camera_name: scene.plan.camera.name.clone(),
            camera_eye: scene.plan.camera.eye,
            camera_target: scene.plan.camera.target,
            camera_fov: scene.plan.camera.field_of_view,
            camera_near: scene.plan.camera.near,
            camera_far: scene.plan.camera.far,
            idle,
            talk,
            idle_pos: scene.idle_pos,
            idle_cycle: scene.idle_cycle,
            speaking: scene.speaking,
            elapsed_secs: scene.elapsed.as_secs_f64(),
            idle_started_secs: scene.idle_started.as_secs_f64(),
            target_size: [scene.size.x, scene.size.y],
            tint: scene.plan.tint,
            receipt_members: scene
                .plan
                .receipts
                .iter()
                .map(|receipt| format!("{}", receipt.path))
                .collect(),
            last_error: self.last_error.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn portrait_frame_preserves_source_coordinates() {
        let node = frame(
            pcx_play::inventory_layout::Rect {
                x: 0.2,
                y: 0.04,
                width: 0.12,
                height: 0.1,
            },
            [1., 2.],
        );
        assert_eq!(node.left, percent(20));
        assert_eq!(node.bottom, percent(2));
        assert_eq!(node.width, percent(12));
        assert_eq!(node.height, percent(5));
        assert_eq!(node.position_type, PositionType::Absolute);
    }
    #[test]
    fn render_targets_are_bounded_before_float_conversion_or_allocation() {
        assert_eq!(target_size(Vec2::ZERO).unwrap(), None);
        assert_eq!(
            target_size(Vec2::new(200.1, 300.2)).unwrap(),
            Some(UVec2::new(201, 301))
        );
        for size in [
            Vec2::splat(f32::NAN),
            Vec2::splat(f32::INFINITY),
            Vec2::splat(2048.),
            Vec2::new(1., 4096.),
        ] {
            assert!(target_size(size).is_err());
        }
    }
    #[test]
    fn authored_camera_pose_keeps_z_up_and_roll_without_fitting_model_bounds() {
        let p = pcx_gfx::mdx_camera::Pose {
            eye: [7., 4., 12.],
            target: [1., 2., 6.],
            roll: 0.3,
        };
        let t = pose(p).unwrap();
        assert_eq!(t.translation, Vec3::from(p.eye));
        let forward = (Vec3::from(p.target) - t.translation).normalize();
        assert!((t.forward().dot(forward) - 1.).abs() < 1e-5);
        assert!(pose(pcx_gfx::mdx_camera::Pose { target: p.eye, ..p }).is_err());
    }
    #[cfg(all(feature = "test-fixtures", not(target_arch = "wasm32")))]
    #[test]
    #[ignore = "requires selected PCX_NATIVE_CHAPTER_* inputs"]
    fn selected_chapter_portrait_loads_source_camera_animates_and_releases_its_assets() {
        use bevy::ecs::system::RunSystemOnce;
        #[derive(Resource)]
        struct Fixture(Option<Scene>);
        let mut app = crate::native_campaign::tests::started_app();
        app.init_resource::<Assets<Mesh>>()
            .init_resource::<Assets<Image>>()
            .init_resource::<Assets<crate::menu_composition::RenderedImage>>()
            .init_resource::<Assets<MenuMaterial>>();
        let reader = {
            let requests = app.world().resource::<MapRequests>();
            app.world()
                .resource::<SelectedMapSources>()
                .for_receipts(&requests.bindings.as_ref().unwrap().receipts)
                .unwrap()
        };
        let install =
            std::path::PathBuf::from(std::env::var("PCX_NATIVE_CHAPTER_INSTALL").unwrap());
        let rules = crate::menu_lighting::with_client_image(Some(&install), |source, bytes| {
            pcx_play::unit_panel_layout::Rules::reviewed_legacy(
                bytes,
                pcx_play::scripts::AssetIdentity {
                    source: source.into(),
                    edition: "selected test".into(),
                    version: "Legacy".into(),
                },
            )
        })
        .unwrap();
        let parameters = crate::menu_lighting::parameters(Some(&install)).unwrap();
        let palette = TeamPalette::read(
            &reader
                .resolve_bounded(r"UI\war3skins.txt", 1 << 20)
                .unwrap()
                .bytes,
        )
        .unwrap();
        let (plan, key) = {
            let mut session = app
                .world_mut()
                .resource_mut::<MapScriptSession<MapStartupHost>>();
            let objects = session.host().unwrap().objects();
            let (_, footman) = objects
                .executed_units()
                .find(|(_, u)| u.definition.rawcode == *b"hfoo")
                .unwrap();
            let footman_anim = footman.animation.as_ref().unwrap();
            let footman_plan = prepare(
                &reader,
                &footman_anim.model.member,
                &footman.definition,
                Some(&footman_anim.model),
                "selected test",
                &rules.portrait,
                campaign_actors::team_color(objects, footman).unwrap(),
                &palette,
                &parameters,
                objects.animation_rarity_rules().unwrap(),
            )
            .unwrap();
            assert!(!footman_plan.runtime.joints.joints().is_empty());
            assert_eq!(
                footman_plan.lighting.count(),
                1,
                "the scene supplies light when the model has none"
            );
            let (id, unit) = objects
                .executed_units()
                .find(|(_, u)| u.definition.rawcode == *b"Hart")
                .unwrap();
            let color = campaign_actors::team_color(objects, unit).unwrap();
            let expected = rules
                .portrait
                .member(&unit.animation.as_ref().unwrap().model.member)
                .unwrap();
            let animation = unit.animation.as_ref().unwrap();
            let plan = prepare(
                &reader,
                &animation.model.member,
                &unit.definition,
                Some(&animation.model),
                "selected test",
                &rules.portrait,
                color,
                &palette,
                &parameters,
                objects.animation_rarity_rules().unwrap(),
            )
            .unwrap();
            assert_eq!(plan.source.member, expected);
            assert!(plan.lighting.count() > 0);
            assert!(!plan.receipts.is_empty());
            (
                plan,
                Key {
                    unit: id,
                    model: animation.model.member.clone(),
                    color,
                    transmission: false,
                },
            )
        };
        let keep = app
            .world_mut()
            .resource_mut::<Assets<Image>>()
            .add(Image::default());
        let parent = app.world_mut().spawn(Node::default()).id();
        let mut plan = Some(plan);
        let mut key = Some(key);
        let layout = rules.portrait;
        app.world_mut()
            .run_system_once(move |mut commands: Commands, mut assets: DrawAssets| {
                let scene = spawn(
                    &mut commands,
                    &mut assets,
                    plan.take().unwrap(),
                    key.take().unwrap(),
                    parent,
                    Some(frame(layout.rect(1.).unwrap(), [1., 1.])),
                    parameters.cutout_reference,
                )
                .unwrap();
                commands.insert_resource(Fixture(Some(scene)));
            })
            .unwrap();
        let (root, camera, image, mask) = {
            let scene = app.world().resource::<Fixture>().0.as_ref().unwrap();
            (
                scene.root,
                scene.camera_entity,
                scene.image_node,
                scene.mask,
            )
        };
        app.world_mut()
            .run_system_once(
                |mut fixture: ResMut<Fixture>,
                 mut assets: DrawAssets,
                 mut visibility: Query<&mut Visibility>,
                 mut transforms: Query<&mut Transform>| {
                    let scene = fixture.0.as_mut().unwrap();
                    scene.elapsed = std::time::Duration::from_millis(300);
                    advance(scene, &mut assets, &mut visibility, &mut transforms, false).unwrap();
                },
            )
            .unwrap();
        assert!(app.world().get::<Camera>(camera).is_some());
        assert!(
            app.world()
                .get::<crate::menu_composition::MenuColourCamera>(camera)
                .is_some(),
            "numeric portrait inputs require the matching camera composition space"
        );
        assert_eq!(
            app.world().get::<bevy::camera::CompositingSpace>(camera),
            Some(&bevy::camera::CompositingSpace::Srgb)
        );
        app.world_mut()
            .run_system_once(
                |mut commands: Commands, mut fixture: ResMut<Fixture>, mut assets: DrawAssets| {
                    retire(&mut commands, fixture.0.take().unwrap(), &mut assets)
                },
            )
            .unwrap();
        for entity in [root, camera, image, mask] {
            assert!(app.world().get_entity(entity).is_err());
        }
        assert!(app.world().resource::<Assets<Mesh>>().is_empty());
        assert!(app.world().resource::<Assets<MenuMaterial>>().is_empty());
        assert!(
            app.world()
                .resource::<Assets<crate::menu_composition::RenderedImage>>()
                .is_empty()
        );
        assert!(app.world().resource::<Assets<Image>>().get(&keep).is_some());
        assert_eq!(app.world().resource::<Assets<Image>>().len(), 1);
    }

    /// A portrait with one joint, one idle sequence and no geosets.
    fn plan(joint_flags: u32) -> Plan {
        use pcx_gfx::mdx_runtime::{RuntimeInput, RuntimePlan};
        let interval = [0, 100u32];
        let mut sequence = vec![0; pcx_mdl::SEQUENCE_SIZE];
        sequence[..8].copy_from_slice(b"Portrait");
        sequence[84..88].copy_from_slice(&interval[1].to_le_bytes());
        let mut bytes = b"MDLXVERS".to_vec();
        bytes.extend(4u32.to_le_bytes());
        bytes.extend(800u32.to_le_bytes());
        for (tag, chunk) in [(b"MODL", vec![0; pcx_mdl::MODL_SIZE]), (b"SEQS", sequence)] {
            bytes.extend(tag);
            bytes.extend((chunk.len() as u32).to_le_bytes());
            bytes.extend(chunk);
        }
        let source = Arc::new(
            pcx_play::unit_model::Model::read(
                pcx_play::scripts::AssetIdentity {
                    source: "synthetic".into(),
                    edition: "fixture".into(),
                    version: "fixture".into(),
                },
                "synthetic.mdx".into(),
                bytes.into(),
                4096,
            )
            .unwrap(),
        );
        let runtime = RuntimePlan::checked(RuntimeInput {
            bones: vec![pcx_mdl::Bone {
                offset: 0,
                span: 104,
                name: "joint".into(),
                object_id: 0,
                parent_id: -1,
                flags: joint_flags,
                tracks: vec![],
                geoset_id: -1,
                geoset_anim_id: -1,
            }],
            helpers: vec![],
            pivots: pcx_mdl::Pivots(vec![[0.; 3]]),
            geosets: vec![],
            geoset_animations: vec![],
            materials: vec![],
            textures: vec![],
            texture_animations: vec![],
            global_sequences: vec![],
        })
        .unwrap();
        let camera = pcx_mdl::Camera {
            offset: 0,
            size: 120,
            name: "synthetic camera".into(),
            eye: [7., 4., 9.],
            target: [1., 0., 0.],
            field_of_view: 0.7,
            near: 1.,
            far: 97.,
            tracks: vec![],
        };
        Plan {
            animation: pcx_play::unit_model::Animation::new(source.clone(), 0.).unwrap(),
            source,
            model: pcx_gfx::LoadedModel {
                name: "synthetic".into(),
                minimum_extent: [0.; 3],
                maximum_extent: [0.; 3],
                meshes: vec![],
                bone_names: vec!["joint".into()],
                bone_parents: vec![-1],
                sequences: vec![],
            },
            textures: vec![],
            layers: vec![],
            interval,
            opacity: pcx_gfx::mdx_opacity::OpacityPlan::checked(&runtime, interval).unwrap(),
            selection: model_scene::texture_selection(&runtime, interval, "synthetic").unwrap(),
            uv: pcx_gfx::mdx_uv_translation::UvTranslationPlan::from_runtime(
                &runtime,
                interval,
                "synthetic",
            )
            .unwrap(),
            camera_plan: pcx_gfx::mdx_camera::CameraPlan::checked(&camera, interval, &[]).unwrap(),
            camera,
            lighting: crate::menu_lighting::tests::lighting(),
            tint: [1.; 3],
            receipts: vec![],
            idle: vec![0],
            idle_weights: vec![0.],
            talk: None,
            runtime,
        }
    }

    fn try_spawn(world: &mut World, joint_flags: u32) -> Result<Scene, String> {
        use bevy::ecs::system::RunSystemOnce;
        world.init_resource::<Assets<Mesh>>();
        world.init_resource::<Assets<Image>>();
        world.init_resource::<Assets<MenuMaterial>>();
        world.init_resource::<Assets<crate::menu_composition::RenderedImage>>();
        let parent = world.spawn_empty().id();
        let key = Key {
            unit: pcx_script::HandleId::new(std::num::NonZeroU64::MIN),
            model: "synthetic.mdx".into(),
            color: 0,
            transmission: true,
        };
        world
            .run_system_once(move |mut commands: Commands, mut assets: DrawAssets| {
                let plan = plan(joint_flags);
                spawn(
                    &mut commands,
                    &mut assets,
                    plan,
                    key.clone(),
                    parent,
                    None,
                    0.5,
                )
            })
            .unwrap()
    }

    #[test]
    fn a_refused_portrait_leaves_nothing_spawned() {
        // A camera-facing joint, alone and with an inheritance flag this renderer refuses.
        for (joint_flags, admitted) in [(0x8, true), (0x8 | 0x1, false)] {
            let mut world = World::new();
            let spawned = try_spawn(&mut world, joint_flags);
            assert_eq!(spawned.is_ok(), admitted, "{:?}", spawned.err());
            let left = world
                .query_filtered::<(), Or<(With<Transform>, With<Node>)>>()
                .iter(&world)
                .count();
            // Root, camera, mask and image.
            assert_eq!(left, if admitted { 4 } else { 0 });
        }
    }

    #[test]
    fn a_portrait_without_its_material_is_refused() {
        use bevy::ecs::system::RunSystemOnce;
        let mut world = World::new();
        let mut scene = try_spawn(&mut world, 0).unwrap();
        scene
            .geosets
            .bound
            .push((0, Entity::PLACEHOLDER, Handle::default()));
        let error = world
            .run_system_once(
                move |mut assets: DrawAssets,
                      mut visibility: Query<&mut Visibility>,
                      mut transforms: Query<&mut Transform>| {
                    advance(
                        &mut scene,
                        &mut assets,
                        &mut visibility,
                        &mut transforms,
                        false,
                    )
                },
            )
            .unwrap()
            .unwrap_err();
        assert!(error.contains("material ownership"), "{error}");
    }

    #[test]
    fn visibility_update_on_despawned_and_recycled_entity_does_not_panic() {
        let mut world = World::new();
        let stale = world.spawn(Visibility::Inherited).id();
        world.despawn(stale);
        let recycled = world.spawn(Transform::default()).id();
        assert_ne!(stale, recycled);
        world
            .commands()
            .entity(stale)
            .try_insert(Visibility::Hidden);
        world
            .commands()
            .entity(stale)
            .try_insert(Visibility::Inherited);
        world.flush();
        assert!(world.get::<Visibility>(recycled).is_none());
    }

    #[test]
    fn zero_transmission_portrait_means_no_portrait() {
        assert!(!transmission_has_portrait(0));
        assert!(transmission_has_portrait(i32::from_be_bytes(*b"ngol")));
    }
}
