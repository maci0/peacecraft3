//! Quest-button notification particles driven by `FlashQuestDialogButton`.
//!
//! The selected executable (`0x490330` -> `0x5ec460` -> `0x62fa40`) loads the
//! skin's `QuestChangedParticles` model onto a `SPRITE` frame pinned with
//! `SetAllPoints` to `UpperButtonBarQuestsButton`, clears the pending flash flag
//! when the quest dialog opens (`0x628375`), and replays the emitter while
//! active. Model path, sequence interval, pivot placement, emitter tracks and
//! texture come from the map's archives and client executable.
use crate::{
    campaign_hud::upper_buttons::{QuestsButton, read, skin_file, text},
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
use pcx_play::{map_startup_host::MapStartupHost, quest_session::QuestEvent};
use peacecraft3::{
    browser_configuration::SelectedMapSources,
    campaign_camera::{CampaignCamera, CampaignCameraSet},
    campaign_presentation::CampaignPresentationSet,
    map_requests::MapRequests,
    map_script_session::MapScriptSession,
};
use std::{
    sync::{Arc, Weak},
    time::Duration,
};

const LAYER: usize = 13;
const SKIN: &str = r"UI\war3skins.txt";
const SKIN_KEY: &str = "QuestChangedParticles";
const UI_SOUNDS: &str = r"UI\SoundInfo\UISounds.slk";
const QUEST_LOG_MODIFIED_SOUND: &str = "QuestLogModified";
// Application read and render-target safety limits, not authored asset values.
const MODEL_BYTES: u64 = 4 << 20;
const TARGET_EDGE: f32 = 2048.;
const TARGET_PIXELS: u32 = 1 << 20;

/// Tracks `FlashQuestDialogButton` events against quest-log open state.
#[derive(Default)]
struct FlashTracker {
    seen: usize,
    flashing: bool,
    pending_sound: bool,
}

impl FlashTracker {
    fn observe(&mut self, flash_count: usize, quest_log_open: bool) {
        if flash_count > self.seen {
            self.seen = flash_count;
            self.pending_sound = true;
            if !quest_log_open {
                self.flashing = true;
            }
        }
        if quest_log_open {
            self.flashing = false;
        }
    }

    fn take_pending_sound(&mut self) -> bool {
        std::mem::take(&mut self.pending_sound)
    }
}

struct ActiveFlash {
    root: Entity,
    camera: Entity,
    button: Entity,
    image_node: Entity,
    target: Handle<Image>,
    overlay: Handle<crate::glue_menu::AdditiveImage>,
    size: UVec2,
    elapsed: Duration,
    particles: ParticleScene,
    _bindings: TextureBindings,
}

#[derive(Resource, Default)]
pub(crate) struct QuestFlash {
    witness: Option<Weak<()>>,
    tracker: FlashTracker,
    attempted: bool,
    active: Option<ActiveFlash>,
    pub last_error: Option<String>,
}

#[derive(SystemParam)]
struct Inputs<'w, 's> {
    sources: Res<'w, SelectedMapSources>,
    requests: Res<'w, MapRequests>,
    camera: Res<'w, CampaignCamera>,
    hud: Res<'w, crate::campaign_hud::CampaignHud>,
    launcher: Option<Res<'w, crate::launch_gui::Launcher>>,
    time: Res<'w, Time>,
    quests_buttons:
        Query<'w, 's, (Entity, &'static crate::hud_render::SourceImageRect), With<QuestsButton>>,
    cameras: Query<'w, 's, &'static Transform, With<Camera>>,
}

#[derive(SystemParam)]
struct DrawAssets<'w> {
    overlays: ResMut<'w, Assets<crate::glue_menu::AdditiveImage>>,
    meshes: ResMut<'w, Assets<Mesh>>,
    materials: ResMut<'w, Assets<ParticleMaterial>>,
    images: ResMut<'w, Assets<Image>>,
}

#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct QuestFlashSet;

pub(crate) fn install(app: &mut App) {
    app.init_resource::<QuestFlash>()
        .init_resource::<Assets<crate::glue_menu::AdditiveImage>>()
        .add_systems(
            Update,
            (
                project
                    .in_set(QuestFlashSet)
                    .after(CampaignCameraSet)
                    .after(crate::campaign_hud::CampaignHudSet)
                    .before(CampaignPresentationSet),
                play_sound
                    .after(QuestFlashSet)
                    .after(crate::campaign_audio::CampaignAudioSet),
            ),
        )
        .add_systems(PostUpdate, resize.after(bevy::ui::UiSystems::PostLayout));
}

fn play_sound(
    mut state: ResMut<QuestFlash>,
    mut audio: ResMut<crate::campaign_audio::CampaignAudio>,
    sources: crate::campaign_audio::Sources,
    mut output: crate::campaign_audio::SoundOutput,
) {
    if !state.tracker.take_pending_sound() {
        return;
    }
    let effects = sources.settings.audio.effective_effects();
    if let Err(error) = audio.play(
        UI_SOUNDS,
        QUEST_LOG_MODIFIED_SOUND,
        effects,
        &mut output,
        None,
    ) {
        audio.report(error);
    }
}

fn clear(commands: &mut Commands, state: &mut QuestFlash, witness: Option<Weak<()>>) {
    if let Some(active) = state.active.take() {
        commands.entity(active.root).try_despawn();
        commands.entity(active.image_node).try_despawn();
    }
    *state = QuestFlash {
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

fn load_and_spawn(
    commands: &mut Commands,
    reader: &pcx_assets::Resolver,
    install: Option<&std::path::Path>,
    race: Option<String>,
    button: Entity,
    extent: Vec2,
    assets: &mut DrawAssets,
) -> Result<ActiveFlash, String> {
    let mut receipts = Vec::new();
    let skin = crate::menu_skin::SkinTable::parse(&text(reader, SKIN, &mut receipts)?)
        .map_err(|error| error.to_string())?;
    let sections = crate::campaign_hud::race_sections(&skin, race)?;
    let model_path = pcx_mdl::binary_model_path(&skin_file(&skin, &sections, SKIN_KEY)?);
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
                // UI-QuestButtonOn.mdx emitters are pure PRE2 Additive; clearing
                // to opaque black keeps alpha = 1.0 so AdditiveImage adds the
                // full particle RGB glow onto the button without losing energy.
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
        .overlays
        .add(crate::glue_menu::AdditiveImage::new(target.clone()));
    let image_node = commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                left: Val::Percent(0.),
                top: Val::Percent(0.),
                width: Val::Percent(100.),
                height: Val::Percent(100.),
                display: Display::None,
                ..default()
            },
            MaterialNode(overlay.clone()),
            Pickable::IGNORE,
            ChildOf(button),
        ))
        .id();
    Ok(ActiveFlash {
        root,
        camera,
        button,
        image_node,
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
    mut state: ResMut<QuestFlash>,
    inputs: Inputs,
    mut session: ResMut<MapScriptSession<MapStartupHost>>,
    mut assets: DrawAssets,
    mut nodes: Query<&mut Node>,
    mut visibility: Query<&mut Visibility>,
) {
    let witness = session.session_witness();
    if !same_session(state.witness.as_ref(), witness.as_ref()) {
        clear(&mut commands, &mut state, witness.clone());
    }
    let Some(host) = session.host() else {
        return;
    };
    let flash_count = host.objects().quest_events().map_or(0, |events| {
        events
            .iter()
            .filter(|e| matches!(e, QuestEvent::DialogButtonFlash))
            .count()
    });
    let race = host
        .objects()
        .local_race_preference_constant()
        .map_err(|e| e.to_string());
    state
        .tracker
        .observe(flash_count, inputs.hud.quest_log_open);
    let flashing = state.tracker.flashing;
    let shown = inputs.camera.active() && flashing;
    if !shown {
        if let Some(active) = state.active.as_mut() {
            if let Ok(mut node) = nodes.get_mut(active.image_node)
                && node.display != Display::None
            {
                node.display = Display::None;
            }
            if !flashing && active.elapsed != Duration::ZERO {
                active.elapsed = Duration::ZERO;
                if let Err(error) = active.particles.start_at(Duration::ZERO) {
                    state.last_error = Some(error.to_string());
                }
            }
        }
        return;
    }
    let Some((button, image_rect)) = inputs.quests_buttons.iter().next() else {
        return;
    };
    let needs_rebuild = state
        .active
        .as_ref()
        .is_some_and(|active| active.button != button || nodes.get(active.image_node).is_err());
    if needs_rebuild {
        if let Some(active) = state.active.take() {
            commands.entity(active.root).try_despawn();
            commands.entity(active.image_node).try_despawn();
        }
        state.attempted = false;
    }
    if state.active.is_none() {
        if state.attempted {
            return;
        }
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
        let extent = Vec2::new(
            image_rect.rect.width() * crate::mainmenu::FRAME_W,
            image_rect.rect.height() * crate::mainmenu::FRAME_H,
        );
        if !extent.is_finite() || extent.min_element() <= 0. {
            state.last_error = Some("quest flash: invalid button extent".into());
            return;
        }
        match race.and_then(|race| {
            load_and_spawn(
                &mut commands,
                &reader,
                install.as_deref(),
                race,
                button,
                extent,
                &mut assets,
            )
        }) {
            Ok(active) => {
                state.active = Some(active);
                state.last_error = None;
            }
            Err(error) => {
                warn!("quest flash: {error}");
                state.last_error = Some(error);
                return;
            }
        }
    }
    let Some(active) = state.active.as_mut() else {
        return;
    };
    if let Ok(mut node) = nodes.get_mut(active.image_node)
        && node.display != Display::Flex
    {
        node.display = Display::Flex;
    }
    let delta = inputs.time.delta();
    if delta.is_zero() {
        return;
    }
    let Ok(cam_transform) = inputs.cameras.get(active.camera) else {
        return;
    };
    let next = active.elapsed.saturating_add(delta);
    match active.particles.advance(
        delta,
        next,
        (cam_transform, Vec3::Z),
        &mut assets.meshes,
        &assets.materials,
        |entity| visibility.contains(entity),
    ) {
        Ok(changes) => {
            active.elapsed = next;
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
            warn!("quest flash advance: {error}");
            for entity in active.particles.disable() {
                if let Ok(mut vis) = visibility.get_mut(entity) {
                    *vis = Visibility::Hidden;
                }
            }
            state.last_error = Some(error.to_string());
        }
    }
}

fn resize(
    mut state: ResMut<QuestFlash>,
    camera_state: Res<CampaignCamera>,
    nodes: Query<&ComputedNode>,
    mut cameras: Query<&mut Camera>,
    mut targets: ResMut<Assets<Image>>,
    mut overlays: ResMut<Assets<crate::glue_menu::AdditiveImage>>,
) {
    let shown = camera_state.active() && state.tracker.flashing;
    let Some(active) = state.active.as_mut() else {
        return;
    };
    let (Ok(node), Ok(mut camera)) = (nodes.get(active.image_node), cameras.get_mut(active.camera))
    else {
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
    if size != active.size {
        let Some(mut image) = targets.get_mut(&active.target) else {
            state.last_error = Some("quest flash: render target removed".into());
            return;
        };
        *image = Image::new_target_texture(size.x, size.y, TextureFormat::Rgba8UnormSrgb, None);
        let Some(mut overlay) = overlays.get_mut(&active.overlay) else {
            state.last_error = Some("quest flash: display material removed".into());
            return;
        };
        overlay.texture = active.target.clone();
        active.size = size;
    }
    camera.is_active = true;
}

fn target_size(size: Vec2) -> Result<Option<UVec2>, &'static str> {
    if !size.is_finite() {
        return Err("quest flash: nonfinite render target");
    }
    if size.min_element() <= 0. {
        return Ok(None);
    }
    if size.max_element() > TARGET_EDGE {
        return Err("quest flash: render target dimension budget");
    }
    let size = size.ceil().as_uvec2();
    if size.x.checked_mul(size.y).is_none_or(|n| n > TARGET_PIXELS) {
        return Err("quest flash: render target pixel budget");
    }
    Ok(Some(size))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flash_tracker_latches_until_quest_dialog_opens_and_ignores_open_flashes() {
        let mut tracker = FlashTracker::default();
        assert!(!tracker.flashing);
        tracker.observe(0, false);
        assert!(!tracker.flashing);
        assert!(!tracker.take_pending_sound());
        tracker.observe(1, false);
        assert!(tracker.flashing);
        assert!(tracker.take_pending_sound());
        assert!(!tracker.take_pending_sound());
        // Opening the dialog clears the pending flash (`0x628375`).
        tracker.observe(1, true);
        assert!(!tracker.flashing);
        // A flash fired while already open still queues its sound without re-arming visuals.
        tracker.observe(2, true);
        assert!(!tracker.flashing);
        assert!(tracker.take_pending_sound());
        tracker.observe(2, false);
        assert!(!tracker.flashing);
        // A later flash while closed arms again.
        tracker.observe(3, false);
        assert!(tracker.flashing);
        assert!(tracker.take_pending_sound());
    }

    #[test]
    fn render_target_size_checks_bounds_and_ceils_fractional_extents() {
        assert_eq!(target_size(Vec2::ZERO), Ok(None));
        assert_eq!(
            target_size(Vec2::new(100.2, 24.1)),
            Ok(Some(UVec2::new(101, 25)))
        );
        assert!(target_size(Vec2::new(f32::NAN, 10.)).is_err());
        assert!(target_size(Vec2::new(TARGET_EDGE + 1., 10.)).is_err());
    }
}
