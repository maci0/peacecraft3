//! Command-card `CommandButtonAutocast` (`UI-ModalButtonOn.mdx`) and
//! `CommandButtonCooldown` (`UI-Cooldown-Indicator.mdx`) overlays.
//!
//! `CCommandButton` (`0x62c14e..0x62c339`) attaches both skin models onto
//! `SPRITE` frames pinned with `SetAllPoints` to the command slot (`#413`).
//! Autocast uses a single shared `ParticleScene` on `RenderLayers::layer(14)`.
//! Cooldown instances share decoded geometry/textures and render side by side
//! along X on `RenderLayers::layer(15)` with per-button `TXAN` `KTAT`+`KTAR`
//! transforms (`uv' = R(q) * (uv + T)`, algebraically verified in `#423`).
use crate::{
    campaign_command_card::{CommandCardSet, CommandSlotAbility, HeroSkillPulse},
    campaign_hud::upper_buttons::{read, skin_file, text},
    mainmenu_scene::{
        self as model_scene, TextureBindings,
        particles::{self, Admission, ParticleAssets, ParticleMaterial, ParticleScene},
    },
    menu_material::{self, MenuMaterial},
};
use bevy::{
    asset::RenderAssetUsages,
    camera::{RenderTarget, ScalingMode, visibility::RenderLayers},
    core_pipeline::tonemapping::{DebandDither, Tonemapping},
    ecs::system::SystemParam,
    image::{ImageAddressMode, ImageSampler, ImageSamplerDescriptor},
    math::{Affine2, Mat2},
    mesh::{Indices, PrimitiveTopology},
    prelude::*,
    render::render_resource::{Extent3d, TextureDimension, TextureFormat},
};
use pcx_play::map_startup_host::MapStartupHost;
use peacecraft3::{
    browser_configuration::SelectedMapSources,
    campaign_camera::{CampaignCamera, CampaignCameraSet},
    campaign_presentation::CampaignPresentationSet,
    map_requests::MapRequests,
    map_script_session::MapScriptSession,
};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Weak},
    time::Duration,
};

const LAYER: usize = 14;
const COOLDOWN_LAYER: usize = 15;
const SKIN: &str = r"UI\war3skins.txt";
const AUTOCAST_KEY: &str = "CommandButtonAutocast";
const COOLDOWN_KEY: &str = "CommandButtonCooldown";
// Application read and render-target safety limits, not authored asset values.
const MODEL_BYTES: u64 = 4 << 20;
const TEXTURE_BYTES: u64 = 4 << 20;
const IMAGE_BYTES: usize = 16 << 20;
const TARGET_EDGE: f32 = 1024.;
const TARGET_PIXELS: u32 = 1 << 20;

struct SharedAutocast {
    root: Entity,
    camera: Entity,
    target: Handle<Image>,
    overlay: Handle<crate::glue_menu::AdditiveImage>,
    size: UVec2,
    elapsed: Duration,
    particles: ParticleScene,
    _bindings: TextureBindings,
}

struct CooldownMeshSpec {
    geoset: usize,
    mesh: Handle<Mesh>,
    texture: Handle<Image>,
    filter_mode: u32,
    shading_flags: u32,
    alpha_mode: AlphaMode,
}

struct PreparedCooldown {
    interval: [u32; 2],
    bounds: (Vec3, Vec3),
    uv: pcx_gfx::mdx_uv_translation::UvTransformPlan,
    opacity: pcx_gfx::mdx_opacity::OpacityPlan,
    meshes: Vec<CooldownMeshSpec>,
}

struct CooldownInstance {
    lane: usize,
    root: Entity,
    camera: Entity,
    overlay_node: Entity,
    target: Handle<Image>,
    overlay: Handle<crate::menu_composition::RenderedImage>,
    size: UVec2,
    meshes: Vec<(usize, Entity, Handle<MenuMaterial>)>,
    last_frame: Option<u32>,
}

#[derive(Resource, Default)]
pub(crate) struct CommandOverlays {
    witness: Option<Weak<()>>,
    attempted: bool,
    autocast: Option<SharedAutocast>,
    /// Active button entity -> child overlay node entity.
    attached: HashMap<Entity, Entity>,
    cooldown_attempted: bool,
    prepared_cooldown: Option<PreparedCooldown>,
    cooldowns: HashMap<Entity, CooldownInstance>,
    free_lanes: Vec<usize>,
    next_lane: usize,
    pub last_error: Option<String>,
}

type AutocastTarget<'w, 's> = Query<
    'w,
    's,
    (
        Entity,
        Option<&'static CommandSlotAbility>,
        Option<&'static HeroSkillPulse>,
        &'static ComputedNode,
    ),
    Or<(With<CommandSlotAbility>, With<HeroSkillPulse>)>,
>;

#[derive(SystemParam)]
struct Inputs<'w, 's> {
    sources: Res<'w, SelectedMapSources>,
    requests: Res<'w, MapRequests>,
    camera: Res<'w, CampaignCamera>,
    launcher: Option<Res<'w, crate::launch_gui::Launcher>>,
    time: Res<'w, Time>,
    slots: AutocastTarget<'w, 's>,
    cameras: Query<'w, 's, &'static Transform, With<Camera>>,
}

#[derive(SystemParam)]
struct DrawAssets<'w> {
    additive_overlays: ResMut<'w, Assets<crate::glue_menu::AdditiveImage>>,
    overlays: ResMut<'w, Assets<crate::menu_composition::RenderedImage>>,
    meshes: ResMut<'w, Assets<Mesh>>,
    materials: ResMut<'w, Assets<ParticleMaterial>>,
    menu_materials: ResMut<'w, Assets<MenuMaterial>>,
    images: ResMut<'w, Assets<Image>>,
}

pub(crate) fn install(app: &mut App) {
    app.init_resource::<CommandOverlays>()
        .init_resource::<Assets<Mesh>>()
        .init_resource::<Assets<MenuMaterial>>()
        .init_resource::<Assets<Image>>()
        .init_resource::<Assets<crate::glue_menu::AdditiveImage>>()
        .init_resource::<Assets<crate::menu_composition::RenderedImage>>()
        .add_systems(
            Update,
            project
                .after(CommandCardSet)
                .after(CampaignCameraSet)
                .before(CampaignPresentationSet),
        )
        .add_systems(PostUpdate, resize.after(bevy::ui::UiSystems::PostLayout));
}

fn clear(commands: &mut Commands, state: &mut CommandOverlays, witness: Option<Weak<()>>) {
    for (_, overlay) in state.attached.drain() {
        commands.entity(overlay).try_despawn();
    }
    if let Some(autocast) = state.autocast.take() {
        commands.entity(autocast.root).try_despawn();
    }
    for (_, instance) in state.cooldowns.drain() {
        commands.entity(instance.overlay_node).try_despawn();
        commands.entity(instance.root).try_despawn();
    }
    *state = CommandOverlays {
        witness,
        ..default()
    };
}

fn same_session(a: Option<&Weak<()>>, b: Option<&Weak<()>>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => Weak::ptr_eq(a, b),
        (None, None) => true,
        _ => false,
    }
}

fn should_pulse_button(
    objects: &pcx_play::playercolor_host::ObjectHost,
    ability: Option<&CommandSlotAbility>,
    skill: Option<&HeroSkillPulse>,
) -> bool {
    if let Some(slot) = ability
        && matches!(
            objects.unit_autocast_enabled(slot.unit, slot.ability),
            Ok(Some(true))
        )
    {
        return true;
    }
    if let Some(skill) = skill
        && objects
            .hero_unspent_skill_points(skill.unit)
            .is_some_and(|points| points > 0)
    {
        return true;
    }
    false
}

fn load_and_spawn(
    commands: &mut Commands,
    reader: &pcx_assets::Resolver,
    install: Option<&std::path::Path>,
    race: Option<String>,
    extent: Vec2,
    assets: &mut DrawAssets,
) -> Result<SharedAutocast, String> {
    let mut receipts = Vec::new();
    let skin = crate::menu_skin::SkinTable::parse(&text(reader, SKIN, &mut receipts)?)
        .map_err(|error| error.to_string())?;
    let sections = crate::campaign_hud::race_sections(&skin, race)?;
    let model_path = pcx_mdl::binary_model_path(&skin_file(&skin, &sections, AUTOCAST_KEY)?);
    let bytes = read(reader, &model_path, MODEL_BYTES, &mut receipts)?;
    let mdlx = pcx_mdl::Mdlx::parse(&bytes).map_err(|e| format!("{model_path}: {e}"))?;
    let sequence = mdlx
        .sequences(&bytes)
        .map_err(|e| format!("{model_path}: {e}"))?
        .into_iter()
        .next()
        .ok_or_else(|| format!("{model_path}: missing authored sequence"))?;
    let clip = pcx_gfx::mdx_particles::Clip {
        interval: [sequence.interval_start, sequence.interval_end],
        looping: !sequence.non_looping,
    };
    let runtime = pcx_gfx::mdx_runtime::RuntimePlan::parse(&bytes)
        .map_err(|e| format!("{model_path}: {e}"))?;
    let tex_paths = model_scene::texture_paths(&bytes).map_err(|e| format!("{model_path}: {e}"))?;
    let textures = model_scene::load_textures_from_paths(&tex_paths, |path| {
        read(reader, path, MODEL_BYTES, &mut receipts)
    })
    .map_err(|e| format!("{model_path}: {e}"))?;
    let parameters = crate::menu_lighting::with_client_image(install, |label, image| {
        let identity = pcx_play::campaign_inputs::client_identity(image, label);
        pcx_play::menu_lighting::Parameters::read(image, identity).map_err(|e| e.to_string())
    })?;
    let prepared = match particles::prepare(
        &model_path,
        &mdlx,
        &bytes,
        &runtime,
        &textures,
        Some((clip, None)),
        Some(&parameters),
    )
    .map_err(|e| format!("{model_path}: {e}"))?
    {
        Admission::Ready(prepared) => prepared,
        Admission::Absent => {
            return Err(format!("{model_path}: has no PRE2 emitters"));
        }
        Admission::Unsupported(error) => {
            return Err(format!("{model_path}: unsupported PRE2: {error}"));
        }
    };
    let root = commands
        .spawn((Transform::default(), Visibility::Inherited))
        .id();
    let target = assets.images.add(Image::new_target_texture(
        1,
        1,
        TextureFormat::Rgba8UnormSrgb,
        None,
    ));
    let camera = commands
        .spawn((
            Camera3d::default(),
            crate::menu_composition::MenuColourCamera,
            Camera {
                order: -1,
                is_active: false,
                // UI-ModalButtonOn.mdx emitters are pure PRE2 Additive; clearing
                // to opaque black keeps alpha = 1.0 for AdditiveImage.
                clear_color: ClearColorConfig::Custom(Color::BLACK),
                ..default()
            },
            RenderTarget::Image(target.clone().into()),
            Projection::Orthographic(OrthographicProjection {
                scaling_mode: ScalingMode::Fixed {
                    width: extent.x,
                    height: extent.y,
                },
                near: 0.0,
                far: 2.0,
                ..OrthographicProjection::default_3d()
            }),
            Transform::from_xyz(extent.x * 0.5, extent.y * 0.5, 1.0),
            Tonemapping::None,
            DebandDither::Disabled,
            RenderLayers::layer(LAYER),
            ChildOf(root),
        ))
        .id();
    let mut bindings = TextureBindings::default();
    let (mut scene, _) = prepared.spawn(
        commands,
        ParticleAssets {
            meshes: &mut assets.meshes,
            materials: &mut assets.materials,
            images: &mut assets.images,
        },
        &mut bindings,
        camera,
        &[],
        &runtime,
    );
    scene.attach_to(commands, root, LAYER);
    scene
        .start_at(Duration::ZERO)
        .map_err(|e| format!("{model_path}: {e}"))?;
    let overlay = assets
        .additive_overlays
        .add(crate::glue_menu::AdditiveImage::new(target.clone()));
    Ok(SharedAutocast {
        root,
        camera,
        target,
        overlay,
        size: UVec2::ONE,
        elapsed: Duration::ZERO,
        particles: scene,
        _bindings: bindings,
    })
}

/// Map remaining/duration linearly into `Stand` (`unverified inference` per `#413`).
fn cooldown_frame(interval: [u32; 2], remaining: f64, duration: f64) -> u32 {
    let progress = (1.0 - remaining / duration).clamp(0.0, 1.0);
    let span = interval[1].saturating_sub(interval[0]);
    interval[0].saturating_add((f64::from(span) * progress).round() as u32)
}

/// Convert `UvTransform` (`R(q) * (uv + T)`) to a Bevy `Affine2`.
fn affine_from_uv_transform(sample: pcx_gfx::mdx_uv_translation::UvTransform) -> Affine2 {
    let [c0, c1] = sample.rotation_cols();
    Affine2::from_mat2(Mat2::from_cols(Vec2::from_array(c0), Vec2::from_array(c1)))
        * Affine2::from_translation(Vec2::from_array(sample.offset))
}

fn alpha_mode_of(filter_mode: u32) -> Result<AlphaMode, String> {
    match filter_mode {
        0 | 6 => Ok(AlphaMode::Opaque),
        1 => Ok(AlphaMode::Mask(0.5)),
        2 => Ok(AlphaMode::Blend),
        3 | 4 => Ok(AlphaMode::Add),
        5 => Ok(AlphaMode::Multiply),
        other => Err(format!("unsupported cooldown filter mode {other}")),
    }
}

fn stand_bounds(
    meshes: &[pcx_gfx::LoadedMesh],
    opacity: &pcx_gfx::mdx_opacity::OpacityPlan,
    interval: [u32; 2],
) -> Result<(Vec3, Vec3), String> {
    let mut min = Vec3::splat(f32::INFINITY);
    let mut max = Vec3::splat(f32::NEG_INFINITY);
    let mut any = false;
    let mid = u32::midpoint(interval[0], interval[1]);
    for mesh in meshes {
        let visible = [interval[0], mid, interval[1]].into_iter().any(|frame| {
            opacity
                .sample(mesh.geoset, frame, 0)
                .is_some_and(|a| a > 0.0)
        });
        if !visible {
            continue;
        }
        for &p in &mesh.positions {
            let v = Vec3::from_array(p);
            if !v.is_finite() {
                return Err("cooldown mesh has nonfinite vertex".into());
            }
            min = min.min(v);
            max = max.max(v);
            any = true;
        }
    }
    if !any || max.x <= min.x || max.y <= min.y {
        return Err("cooldown Stand sequence has empty visible bounds".into());
    }
    Ok((min, max))
}

fn load_cooldown(
    reader: &pcx_assets::Resolver,
    race: Option<String>,
    images: &mut Assets<Image>,
    meshes: &mut Assets<Mesh>,
) -> Result<PreparedCooldown, String> {
    let mut receipts = Vec::new();
    let skin = crate::menu_skin::SkinTable::parse(&text(reader, SKIN, &mut receipts)?)
        .map_err(|error| error.to_string())?;
    let sections = crate::campaign_hud::race_sections(&skin, race)?;
    let model_path = pcx_mdl::binary_model_path(&skin_file(&skin, &sections, COOLDOWN_KEY)?);
    let bytes = read(reader, &model_path, MODEL_BYTES, &mut receipts)?;
    let mdlx = pcx_mdl::Mdlx::parse(&bytes).map_err(|e| format!("{model_path}: {e}"))?;
    let sequence = mdlx
        .sequences(&bytes)
        .map_err(|e| format!("{model_path}: {e}"))?
        .into_iter()
        .find(|seq| seq.name.eq_ignore_ascii_case("Stand"))
        .ok_or_else(|| format!("{model_path}: missing Stand sequence"))?;
    let interval = [sequence.interval_start, sequence.interval_end];
    let model =
        pcx_gfx::load_model(&bytes, &model_path).map_err(|e| format!("{model_path}: {e}"))?;
    let runtime = pcx_gfx::mdx_runtime::RuntimePlan::parse(&bytes)
        .map_err(|e| format!("{model_path}: {e}"))?;
    let opacity = pcx_gfx::mdx_opacity::OpacityPlan::checked(&runtime, interval)
        .map_err(|e| format!("{model_path}: {e}"))?;
    let uv =
        pcx_gfx::mdx_uv_translation::UvTransformPlan::from_runtime(&runtime, interval, &model_path)
            .map_err(|e| format!("{model_path}: {e}"))?;
    let bounds = stand_bounds(&model.meshes, &opacity, interval)
        .map_err(|e| format!("{model_path}: {e}"))?;
    let mid = u32::midpoint(interval[0], interval[1]);
    let mut tex_handles: HashMap<u32, Handle<Image>> = HashMap::new();
    let mut remaining_bytes = IMAGE_BYTES;
    let mut specs = Vec::new();
    for geo in &model.meshes {
        let visible = [interval[0], mid, interval[1]].into_iter().any(|frame| {
            opacity
                .sample(geo.geoset, frame, 0)
                .is_some_and(|a| a > 0.0)
        });
        if !visible {
            continue;
        }
        let layer = runtime
            .materials
            .get(geo.material_id as usize)
            .and_then(|m| m.layers.first())
            .ok_or_else(|| {
                format!(
                    "{model_path}: missing material layer for geoset {}",
                    geo.geoset
                )
            })?;
        let props = layer.properties;
        let alpha_mode =
            alpha_mode_of(props.filter_mode).map_err(|e| format!("{model_path}: {e}"))?;
        let texture = match tex_handles.get(&props.texture_id) {
            Some(handle) => handle.clone(),
            None => {
                let tex = runtime
                    .textures
                    .get(props.texture_id as usize)
                    .ok_or_else(|| format!("{model_path}: missing TEXS {}", props.texture_id))?;
                if tex.path.is_empty() {
                    return Err(format!(
                        "{model_path}: replaceable texture {} has no source",
                        props.texture_id
                    ));
                }
                let tex_bytes = read(reader, &tex.path, TEXTURE_BYTES, &mut receipts)?;
                let decoded = pcx_gfx::load_image_bounded(&tex_bytes, &tex.path, remaining_bytes)
                    .map_err(|e| format!("{}: {e}", tex.path))?;
                remaining_bytes = remaining_bytes
                    .checked_sub(
                        decoded
                            .rgba_bytes()
                            .ok_or_else(|| format!("{}: invalid image", tex.path))?,
                    )
                    .ok_or_else(|| format!("{}: image budget exceeded", tex.path))?;
                let mut image = Image::new(
                    Extent3d {
                        width: decoded.width,
                        height: decoded.height,
                        depth_or_array_layers: 1,
                    },
                    TextureDimension::D2,
                    decoded.rgba,
                    TextureFormat::Rgba8UnormSrgb,
                    RenderAssetUsages::default(),
                );
                let mut descriptor = ImageSamplerDescriptor::linear();
                descriptor.address_mode_u = if tex.flags & 1 != 0 {
                    ImageAddressMode::Repeat
                } else {
                    ImageAddressMode::ClampToEdge
                };
                descriptor.address_mode_v = if tex.flags & 2 != 0 {
                    ImageAddressMode::Repeat
                } else {
                    ImageAddressMode::ClampToEdge
                };
                image.sampler = ImageSampler::Descriptor(descriptor);
                let handle = images.add(image);
                tex_handles.insert(props.texture_id, handle.clone());
                handle
            }
        };
        let mut mesh = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::default(),
        );
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, geo.positions.clone());
        mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, geo.normals.clone());
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, geo.tex_coords.clone());
        mesh.insert_indices(Indices::U16(geo.indices.clone()));
        specs.push(CooldownMeshSpec {
            geoset: geo.geoset,
            mesh: meshes.add(mesh),
            texture,
            filter_mode: props.filter_mode,
            shading_flags: props.shading_flags,
            alpha_mode,
        });
    }
    if specs.is_empty() {
        return Err(format!("{model_path}: no visible geosets in Stand"));
    }
    Ok(PreparedCooldown {
        interval,
        bounds,
        uv,
        opacity,
        meshes: specs,
    })
}

fn spawn_cooldown_instance(
    commands: &mut Commands,
    prepared: &PreparedCooldown,
    button: Entity,
    lane: usize,
    frame: u32,
    assets: &mut DrawAssets,
) -> Result<CooldownInstance, String> {
    let (min, max) = prepared.bounds;
    let width = max.x - min.x;
    let height = max.y - min.y;
    let spacing = width.max(height) * 4.0;
    let slot_x = lane as f32 * spacing;
    let root = commands
        .spawn((Transform::from_xyz(slot_x, 0.0, 0.0), Visibility::Inherited))
        .id();
    let target = assets.images.add(Image::new_target_texture(
        1,
        1,
        TextureFormat::Rgba8UnormSrgb,
        None,
    ));
    let camera = commands
        .spawn((
            Camera3d::default(),
            crate::menu_composition::MenuColourCamera,
            Camera {
                order: -1,
                is_active: false,
                clear_color: ClearColorConfig::Custom(Color::NONE),
                ..default()
            },
            RenderTarget::Image(target.clone().into()),
            Projection::Orthographic(OrthographicProjection {
                scaling_mode: ScalingMode::Fixed { width, height },
                near: 0.0,
                far: (max.z - min.z) + 2.0,
                ..OrthographicProjection::default_3d()
            }),
            Transform::from_xyz((min.x + max.x) * 0.5, (min.y + max.y) * 0.5, max.z + 1.0),
            Tonemapping::None,
            DebandDither::Disabled,
            RenderLayers::layer(COOLDOWN_LAYER),
            ChildOf(root),
        ))
        .id();
    let mut meshes = Vec::with_capacity(prepared.meshes.len());
    for spec in &prepared.meshes {
        let sample = prepared
            .uv
            .sample(spec.geoset, frame, 0)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("missing UV transform for geoset {}", spec.geoset))?;
        let alpha = prepared
            .opacity
            .sample(spec.geoset, frame, 0)
            .unwrap_or(1.0)
            .clamp(0.0, 1.0);
        let material = menu_material::checked_source_mode(
            StandardMaterial {
                base_color: Color::srgba(1.0, 1.0, 1.0, alpha),
                base_color_texture: Some(spec.texture.clone()),
                uv_transform: affine_from_uv_transform(sample),
                perceptual_roughness: 1.0,
                unlit: spec.shading_flags & 1 != 0,
                fog_enabled: false,
                alpha_mode: spec.alpha_mode,
                cull_mode: None,
                ..default()
            },
            spec.filter_mode,
            spec.shading_flags,
        )
        .map_err(|e| e.to_string())?;
        let handle = assets.menu_materials.add(material);
        let entity = commands
            .spawn((
                Mesh3d(spec.mesh.clone()),
                MeshMaterial3d(handle.clone()),
                Transform::default(),
                if alpha > 0.0 {
                    Visibility::Inherited
                } else {
                    Visibility::Hidden
                },
                RenderLayers::layer(COOLDOWN_LAYER),
                bevy::render::batching::NoAutomaticBatching,
                ChildOf(root),
            ))
            .id();
        meshes.push((spec.geoset, entity, handle));
    }
    let overlay = assets.overlays.add(crate::menu_composition::RenderedImage {
        image: target.clone(),
        factor: 1,
    });
    let overlay_node = commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                left: Val::Percent(0.),
                top: Val::Percent(0.),
                width: Val::Percent(100.),
                height: Val::Percent(100.),
                ..default()
            },
            MaterialNode(overlay.clone()),
            Pickable::IGNORE,
            ChildOf(button),
        ))
        .id();
    Ok(CooldownInstance {
        lane,
        root,
        camera,
        overlay_node,
        target,
        overlay,
        size: UVec2::ONE,
        meshes,
        last_frame: Some(frame),
    })
}

fn project_cooldowns(
    commands: &mut Commands,
    state: &mut CommandOverlays,
    inputs: &Inputs,
    session: &MapScriptSession<MapStartupHost>,
    want: &HashMap<Entity, (f64, f64)>,
    race: &Result<Option<String>, String>,
    assets: &mut DrawAssets,
) -> Vec<(Entity, bool)> {
    let mut vis_updates = Vec::new();
    let stale: Vec<Entity> = state
        .cooldowns
        .keys()
        .copied()
        .filter(|button| !want.contains_key(button))
        .collect();
    for button in stale {
        if let Some(instance) = state.cooldowns.remove(&button) {
            state.free_lanes.push(instance.lane);
            commands.entity(instance.overlay_node).try_despawn();
            commands.entity(instance.root).try_despawn();
        }
    }
    if want.is_empty() {
        return vis_updates;
    }
    if state.prepared_cooldown.is_none() {
        if state.cooldown_attempted {
            return vis_updates;
        }
        state.cooldown_attempted = true;
        let (Some(context), Some(bindings)) =
            (session.context(), inputs.requests.bindings.as_ref())
        else {
            state.cooldown_attempted = false;
            return vis_updates;
        };
        if !inputs
            .requests
            .admission
            .shared_context()
            .as_ref()
            .is_some_and(|selected| Arc::ptr_eq(selected, context))
            || !inputs
                .requests
                .published_receipts
                .as_ref()
                .is_some_and(|published| Arc::ptr_eq(published, &bindings.receipts))
        {
            state.cooldown_attempted = false;
            return vis_updates;
        }
        let Some(reader) = inputs.sources.for_receipts(&bindings.receipts) else {
            state.cooldown_attempted = false;
            return vis_updates;
        };
        match race
            .clone()
            .and_then(|race| load_cooldown(&reader, race, &mut assets.images, &mut assets.meshes))
        {
            Ok(prepared) => {
                state.prepared_cooldown = Some(prepared);
            }
            Err(error) => {
                warn!("command cooldown overlay: {error}");
                state.last_error = Some(error);
                return vis_updates;
            }
        }
    }
    let CommandOverlays {
        prepared_cooldown: Some(prepared),
        cooldowns,
        free_lanes,
        next_lane,
        last_error,
        ..
    } = &mut *state
    else {
        return vis_updates;
    };
    for (&button, &(remaining, duration)) in want {
        let frame = cooldown_frame(prepared.interval, remaining, duration);
        if let Some(instance) = cooldowns.get_mut(&button) {
            if instance.last_frame == Some(frame) {
                continue;
            }
            instance.last_frame = Some(frame);
            for &(geoset, entity, ref handle) in &instance.meshes {
                let sample = match prepared.uv.sample(geoset, frame, 0) {
                    Ok(Some(sample)) => sample,
                    Ok(None) => continue,
                    Err(error) => {
                        *last_error = Some(error.to_string());
                        continue;
                    }
                };
                let alpha = prepared
                    .opacity
                    .sample(geoset, frame, 0)
                    .unwrap_or(1.0)
                    .clamp(0.0, 1.0);
                if let Some(mut material) = assets.menu_materials.get_mut(handle) {
                    material.base.uv_transform = affine_from_uv_transform(sample);
                    material.base.base_color = Color::srgba(1.0, 1.0, 1.0, alpha);
                }
                vis_updates.push((entity, alpha > 0.0));
            }
            continue;
        }
        let lane = free_lanes.pop().unwrap_or_else(|| {
            let lane = *next_lane;
            *next_lane += 1;
            lane
        });
        match spawn_cooldown_instance(commands, prepared, button, lane, frame, assets) {
            Ok(instance) => {
                cooldowns.insert(button, instance);
            }
            Err(error) => {
                free_lanes.push(lane);
                warn!("command cooldown spawn: {error}");
                *last_error = Some(error);
            }
        }
    }
    vis_updates
}

fn project(
    mut commands: Commands,
    mut state: ResMut<CommandOverlays>,
    inputs: Inputs,
    mut session: ResMut<MapScriptSession<MapStartupHost>>,
    mut assets: DrawAssets,
    card: Res<crate::campaign_command_card::CommandCard>,
    mut visibility: Query<&mut Visibility>,
) {
    let witness = session.session_witness();
    if !same_session(state.witness.as_ref(), witness.as_ref()) {
        clear(&mut commands, &mut state, witness.clone());
    }
    let Some(host) = session.host() else {
        return;
    };
    let objects = host.objects();
    let mut want = HashSet::new();
    let mut want_cooldown = HashMap::new();
    if inputs.camera.active() {
        for (entity, ability, skill, _) in &inputs.slots {
            if should_pulse_button(objects, ability, skill) {
                want.insert(entity);
            }
            if let Some(slot) = ability
                && let Ok(Some((remaining, duration))) =
                    objects.unit_ability_cooldown(slot.unit, slot.ability)
                && remaining.is_finite()
                && duration.is_finite()
                && remaining > 0.0
                && duration > 0.0
            {
                want_cooldown.insert(entity, (remaining, duration));
            }
        }
    }
    let race = objects
        .local_race_preference_constant()
        .map_err(|e| e.to_string());
    let vis_updates = project_cooldowns(
        &mut commands,
        &mut state,
        &inputs,
        &session,
        &want_cooldown,
        &race,
        &mut assets,
    );
    for (entity, shown) in vis_updates {
        if let Ok(mut vis) = visibility.get_mut(entity) {
            *vis = if shown {
                Visibility::Inherited
            } else {
                Visibility::Hidden
            };
        }
    }
    state.attached.retain(|button, overlay| {
        if want.contains(button) {
            true
        } else {
            commands.entity(*overlay).try_despawn();
            false
        }
    });
    if want.is_empty() {
        if let Some(autocast) = state.autocast.as_mut()
            && autocast.elapsed != Duration::ZERO
        {
            autocast.elapsed = Duration::ZERO;
            if let Err(error) = autocast.particles.start_at(Duration::ZERO) {
                state.last_error = Some(error.to_string());
            }
        }
        return;
    }
    if state.autocast.is_none() {
        if state.attempted {
            return;
        }
        let Some(extent) = card.slot_extent() else {
            return;
        };
        state.attempted = true;
        let (Some(context), Some(bindings)) =
            (session.context(), inputs.requests.bindings.as_ref())
        else {
            state.attempted = false;
            return;
        };
        if !inputs
            .requests
            .admission
            .shared_context()
            .as_ref()
            .is_some_and(|selected| Arc::ptr_eq(selected, context))
            || !inputs
                .requests
                .published_receipts
                .as_ref()
                .is_some_and(|published| Arc::ptr_eq(published, &bindings.receipts))
        {
            state.attempted = false;
            return;
        }
        let Some(reader) = inputs.sources.for_receipts(&bindings.receipts) else {
            state.attempted = false;
            return;
        };
        let install = inputs
            .launcher
            .as_deref()
            .and_then(crate::launch_gui::selected_install);
        match race.and_then(|race| {
            load_and_spawn(
                &mut commands,
                &reader,
                install.as_deref(),
                race,
                extent,
                &mut assets,
            )
        }) {
            Ok(autocast) => {
                state.autocast = Some(autocast);
                state.last_error = None;
            }
            Err(error) => {
                warn!("command autocast overlay: {error}");
                state.last_error = Some(error);
                return;
            }
        }
    }
    let CommandOverlays {
        autocast: Some(autocast),
        attached,
        last_error,
        ..
    } = &mut *state
    else {
        return;
    };
    for button in want {
        if attached.contains_key(&button) {
            continue;
        }
        let overlay_node = commands
            .spawn((
                Node {
                    position_type: PositionType::Absolute,
                    left: Val::Percent(0.),
                    top: Val::Percent(0.),
                    width: Val::Percent(100.),
                    height: Val::Percent(100.),
                    ..default()
                },
                MaterialNode(autocast.overlay.clone()),
                Pickable::IGNORE,
                ChildOf(button),
            ))
            .id();
        attached.insert(button, overlay_node);
    }
    let delta = inputs.time.delta();
    if delta.is_zero() {
        return;
    }
    let Ok(cam_transform) = inputs.cameras.get(autocast.camera) else {
        return;
    };
    let next = autocast.elapsed.saturating_add(delta);
    match autocast.particles.advance(
        delta,
        next,
        (cam_transform, Vec3::Z),
        &mut assets.meshes,
        &assets.materials,
        |entity| visibility.contains(entity),
    ) {
        Ok(changes) => {
            autocast.elapsed = next;
            for (entity, shown) in changes {
                if let Ok(mut vis) = visibility.get_mut(entity) {
                    *vis = if shown {
                        Visibility::Inherited
                    } else {
                        Visibility::Hidden
                    };
                }
            }
        }
        Err(error) => {
            warn!("command autocast advance: {error}");
            for entity in autocast.particles.disable() {
                if let Ok(mut vis) = visibility.get_mut(entity) {
                    *vis = Visibility::Hidden;
                }
            }
            *last_error = Some(error.to_string());
        }
    }
}

fn resize_target(
    node_size: Vec2,
    slot: (
        &mut UVec2,
        &Handle<Image>,
        &Handle<crate::menu_composition::RenderedImage>,
    ),
    camera: &mut Camera,
    targets: &mut Assets<Image>,
    overlays: &mut Assets<crate::menu_composition::RenderedImage>,
    label: &str,
) -> Result<(), String> {
    let (current_size, target, overlay) = slot;
    camera.is_active = false;
    let size = match target_size(node_size) {
        Ok(Some(size)) => size,
        Ok(None) => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    if size != *current_size {
        let Some(mut image) = targets.get_mut(target) else {
            return Err(format!("{label}: render target removed"));
        };
        *image = Image::new_target_texture(size.x, size.y, TextureFormat::Rgba8UnormSrgb, None);
        let Some(mut overlay_asset) = overlays.get_mut(overlay) else {
            return Err(format!("{label}: display material removed"));
        };
        overlay_asset.image = target.clone();
        *current_size = size;
    }
    camera.is_active = true;
    Ok(())
}

fn resize(
    mut state: ResMut<CommandOverlays>,
    slots: Query<&ComputedNode>,
    mut cameras: Query<&mut Camera>,
    mut targets: ResMut<Assets<Image>>,
    mut additive_overlays: ResMut<Assets<crate::glue_menu::AdditiveImage>>,
    mut overlays: ResMut<Assets<crate::menu_composition::RenderedImage>>,
) {
    let CommandOverlays {
        autocast,
        attached,
        cooldowns,
        last_error,
        ..
    } = &mut *state;
    if let Some(autocast) = autocast.as_mut()
        && let Ok(mut camera) = cameras.get_mut(autocast.camera)
    {
        if let Some(sample_button) = attached.keys().next().copied()
            && let Ok(node) = slots.get(sample_button)
        {
            camera.is_active = false;
            match target_size(node.size()) {
                Ok(Some(size)) => {
                    let mut ok = true;
                    if size != autocast.size {
                        if let Some(mut image) = targets.get_mut(&autocast.target) {
                            *image = Image::new_target_texture(
                                size.x,
                                size.y,
                                TextureFormat::Rgba8UnormSrgb,
                                None,
                            );
                            if let Some(mut overlay_asset) =
                                additive_overlays.get_mut(&autocast.overlay)
                            {
                                overlay_asset.texture = autocast.target.clone();
                                autocast.size = size;
                            } else {
                                *last_error =
                                    Some("command autocast: display material removed".into());
                                ok = false;
                            }
                        } else {
                            *last_error = Some("command autocast: render target removed".into());
                            ok = false;
                        }
                    }
                    camera.is_active = ok;
                }
                Ok(None) => {}
                Err(error) => *last_error = Some(error.into()),
            }
        } else {
            camera.is_active = false;
        }
    }
    for (&button, instance) in cooldowns.iter_mut() {
        let (Ok(node), Ok(mut camera)) = (slots.get(button), cameras.get_mut(instance.camera))
        else {
            continue;
        };
        if let Err(error) = resize_target(
            node.size(),
            (&mut instance.size, &instance.target, &instance.overlay),
            &mut camera,
            &mut targets,
            &mut overlays,
            "command cooldown",
        ) {
            *last_error = Some(error);
        }
    }
}

fn target_size(size: Vec2) -> Result<Option<UVec2>, &'static str> {
    if !size.is_finite() {
        return Err("command autocast: nonfinite render target");
    }
    if size.min_element() <= 0. {
        return Ok(None);
    }
    if size.max_element() > TARGET_EDGE {
        return Err("command autocast: render target dimension budget");
    }
    let size = size.ceil().as_uvec2();
    if size.x.checked_mul(size.y).is_none_or(|n| n > TARGET_PIXELS) {
        return Err("command autocast: render target pixel budget");
    }
    Ok(Some(size))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_size_checks_bounds_and_ceils_fractional_slots() {
        assert_eq!(target_size(Vec2::ZERO), Ok(None));
        assert_eq!(
            target_size(Vec2::new(62.2, 61.9)),
            Ok(Some(UVec2::new(63, 62)))
        );
        assert!(target_size(Vec2::new(f32::NAN, 32.)).is_err());
        assert!(target_size(Vec2::new(TARGET_EDGE + 1., 32.)).is_err());
    }

    #[test]
    fn cooldown_frame_maps_progress_clamped_to_stand_interval() {
        assert_eq!(cooldown_frame([0, 1000], 10.0, 10.0), 0);
        assert_eq!(cooldown_frame([0, 1000], 7.5, 10.0), 250);
        assert_eq!(cooldown_frame([0, 1000], 0.0, 10.0), 1000);
        assert_eq!(cooldown_frame([100, 1100], 20.0, 10.0), 100);
        assert_eq!(cooldown_frame([100, 1100], -2.0, 10.0), 1100);
    }

    #[test]
    fn affine_from_uv_transform_matches_translate_then_rotate_about_origin() {
        let s = std::f32::consts::FRAC_1_SQRT_2;
        let sample = pcx_gfx::mdx_uv_translation::UvTransform {
            coord_id: 0,
            offset: [0.0, -0.9],
            rotation: [0.0, 0.0, -s, s],
        };
        let affine = affine_from_uv_transform(sample);
        let uv = Vec2::new(0.25, 0.8);
        let got = affine.transform_point2(uv);
        let want = Vec2::from_array(sample.apply(uv.to_array()));
        assert!((got - want).length() < 1e-5, "got={got:?} want={want:?}");
    }

    #[test]
    fn stand_bounds_excludes_hidden_flash_geosets() {
        let make_mesh = |geoset, min: [f32; 2], max: [f32; 2], material_id| pcx_gfx::LoadedMesh {
            positions: vec![[min[0], min[1], 0.0], [max[0], max[1], 0.0]],
            normals: vec![[0.0, 0.0, 1.0]; 2],
            tex_coords: vec![[0.0, 0.0]; 2],
            indices: vec![],
            vertex_groups: vec![],
            bone_indices: vec![],
            group_counts: vec![],
            geoset,
            material_id,
        };
        let mut mat_visible = vec![0u8; 8];
        mat_visible.extend(b"LAYS");
        mat_visible.extend(1u32.to_le_bytes());
        mat_visible.extend(28u32.to_le_bytes());
        for word in [2u32, 1, 0, u32::MAX, 0, 1.0f32.to_bits()] {
            mat_visible.extend(word.to_le_bytes());
        }
        let mut mat_hidden = vec![0u8; 8];
        mat_hidden.extend(b"LAYS");
        mat_hidden.extend(1u32.to_le_bytes());
        mat_hidden.extend(28u32.to_le_bytes());
        for word in [3u32, 1, 0, u32::MAX, 0, 0.0f32.to_bits()] {
            mat_hidden.extend(word.to_le_bytes());
        }
        let runtime =
            pcx_gfx::mdx_runtime::RuntimePlan::checked(pcx_gfx::mdx_runtime::RuntimeInput {
                bones: vec![],
                helpers: vec![],
                pivots: pcx_mdl::Pivots::default(),
                geosets: vec![
                    pcx_gfx::mdx_runtime::GeosetInput {
                        vertex_count: 2,
                        material_id: 0,
                        matrix_joint_ids: vec![],
                    },
                    pcx_gfx::mdx_runtime::GeosetInput {
                        vertex_count: 2,
                        material_id: 1,
                        matrix_joint_ids: vec![],
                    },
                ],
                geoset_animations: vec![],
                materials: vec![
                    pcx_mdl::Material {
                        offset: 0,
                        len: mat_visible.len() as u32 + 4,
                        data: mat_visible,
                    },
                    pcx_mdl::Material {
                        offset: 0,
                        len: mat_hidden.len() as u32 + 4,
                        data: mat_hidden,
                    },
                ],
                textures: vec![pcx_mdl::Texture {
                    slot: 0,
                    path: "Synthetic\\Image.blp".into(),
                    flags: 2,
                }],
                texture_animations: vec![],
                global_sequences: vec![],
            })
            .unwrap();
        let opacity = pcx_gfx::mdx_opacity::OpacityPlan::checked(&runtime, [0, 1000]).unwrap();
        let meshes = vec![
            make_mesh(0, [0.0, 0.0], [0.04, 0.04], 0),
            make_mesh(1, [-0.1, -0.1], [0.2, 0.2], 1),
        ];
        let (min, max) = stand_bounds(&meshes, &opacity, [0, 1000]).unwrap();
        assert_eq!(min, Vec3::new(0.0, 0.0, 0.0));
        assert_eq!(max, Vec3::new(0.04, 0.04, 0.0));
    }
}
