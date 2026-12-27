//! Command-card `CommandButtonAutocast` particle overlays (`UI-ModalButtonOn.mdx`).
//!
//! `CCommandButton` (`0x62c14e..0x62c1d5`) attaches the skin's
//! `CommandButtonAutocast` model onto a `SPRITE` frame pinned with `SetAllPoints`
//! to the command slot for active autocast abilities and for the Hero Skills
//! button when unspent skill points remain (`#413`). A single shared
//! `ParticleScene` renders on `RenderLayers::layer(14)` into a shared
//! `RenderedImage` handle cloned onto every active slot.
use crate::{
    campaign_command_card::{CommandCardSet, CommandSlotAbility, HeroSkillPulse},
    campaign_hud::upper_buttons::{read, skin_file, text},
    mainmenu_scene::{
        self as model_scene, TextureBindings,
        particles::{self, Admission, ParticleAssets, ParticleMaterial, ParticleScene},
    },
};
use bevy::{
    camera::{RenderTarget, ScalingMode, visibility::RenderLayers},
    core_pipeline::tonemapping::{DebandDither, Tonemapping},
    ecs::system::SystemParam,
    prelude::*,
    render::render_resource::TextureFormat,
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
const SKIN: &str = r"UI\war3skins.txt";
const AUTOCAST_KEY: &str = "CommandButtonAutocast";
// Application read and render-target safety limits, not authored asset values.
const MODEL_BYTES: u64 = 4 << 20;
const TARGET_EDGE: f32 = 1024.;
const TARGET_PIXELS: u32 = 1 << 20;

struct SharedAutocast {
    root: Entity,
    camera: Entity,
    target: Handle<Image>,
    overlay: Handle<crate::menu_composition::RenderedImage>,
    size: UVec2,
    elapsed: Duration,
    particles: ParticleScene,
    _bindings: TextureBindings,
}

#[derive(Resource, Default)]
pub(crate) struct CommandOverlays {
    witness: Option<Weak<()>>,
    attempted: bool,
    autocast: Option<SharedAutocast>,
    /// Active button entity -> child overlay node entity.
    attached: HashMap<Entity, Entity>,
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
    overlays: ResMut<'w, Assets<crate::menu_composition::RenderedImage>>,
    meshes: ResMut<'w, Assets<Mesh>>,
    materials: ResMut<'w, Assets<ParticleMaterial>>,
    images: ResMut<'w, Assets<Image>>,
}

pub(crate) fn install(app: &mut App) {
    app.init_resource::<CommandOverlays>()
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
    let model_path = skin_file(&skin, &sections, AUTOCAST_KEY)?;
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
                clear_color: ClearColorConfig::Custom(Color::NONE),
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
    let overlay = assets.overlays.add(crate::menu_composition::RenderedImage {
        image: target.clone(),
        factor: 1,
    });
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
    if inputs.camera.active() {
        for (entity, ability, skill, _) in &inputs.slots {
            if should_pulse_button(objects, ability, skill) {
                want.insert(entity);
            }
        }
    }
    let race = objects
        .local_race_preference_constant()
        .map_err(|e| e.to_string());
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

fn resize(
    mut state: ResMut<CommandOverlays>,
    slots: Query<&ComputedNode>,
    mut cameras: Query<&mut Camera>,
    mut targets: ResMut<Assets<Image>>,
    mut overlays: ResMut<Assets<crate::menu_composition::RenderedImage>>,
) {
    let Some(sample_button) = state.attached.keys().next().copied() else {
        if let Some(autocast) = state.autocast.as_ref()
            && let Ok(mut camera) = cameras.get_mut(autocast.camera)
        {
            camera.is_active = false;
        }
        return;
    };
    let Some(autocast) = state.autocast.as_mut() else {
        return;
    };
    let (Ok(node), Ok(mut camera)) = (slots.get(sample_button), cameras.get_mut(autocast.camera))
    else {
        return;
    };
    camera.is_active = false;
    let size = match target_size(node.size()) {
        Ok(Some(size)) => size,
        Ok(None) => return,
        Err(error) => {
            state.last_error = Some(error.into());
            return;
        }
    };
    if size != autocast.size {
        let Some(mut image) = targets.get_mut(&autocast.target) else {
            state.last_error = Some("command autocast: render target removed".into());
            return;
        };
        *image = Image::new_target_texture(size.x, size.y, TextureFormat::Rgba8UnormSrgb, None);
        let Some(mut overlay) = overlays.get_mut(&autocast.overlay) else {
            state.last_error = Some("command autocast: display material removed".into());
            return;
        };
        overlay.image = autocast.target.clone();
        autocast.size = size;
    }
    camera.is_active = true;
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
}
