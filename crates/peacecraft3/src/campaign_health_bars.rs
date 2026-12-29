//! World-space overhead unit health and mana bars (`HealthBarsCheckBox` /
//! `healthbars` and `Alt`-hold toggle).
//!
//! Layout, dimensions, border inset, skin keys (`SimpleHpBarConsoleSmall` /
//! `SimpleManaBarConsole`), HP colour ramp and mana tint are read from the
//! reviewed Legacy `Warcraft III.exe` 1.29.2.9231 image via
//! [`pcx_play::dialog_layout::health_bar_rules`]; the fill textures come from
//! `UI\war3skins.txt`; width scaling reuses `[SelectionCircle] ScaleFactor`
//! from `UI\MiscData.txt` (via [`crate::campaign_input::CampaignInput`]) and
//! the unit's `scale` field.
//!
//! Master visibility matches `0x5fccd0..0x5fcce6`
//! (`show_all = healthbars_opt ^ alt_held`). Per-unit bars appear for shown,
//! live, visible, non-Locust units when `show_all`, selected, or hovered; the
//! mana bar is additionally gated by `max_mana > 0.0` (`0x5f9ad0`).
//! World-Z head anchor reuses [`crate::campaign_actors::UnitActors::unit_health_bar_anchor`]
//! (the top of the model's `Stand` animation). `CPreselectUI`'s per-frame
//! `SetPoint` was not located in the binary pass, so that anchor and the Y offset
//! between HP and mana are unverified inferences: mana stacks flush beneath the
//! HP bar (`height_px` pitch).
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Weak},
};

use bevy::{ecs::system::SystemParam, prelude::*, ui::widget::NodeImageMode};
use pcx_play::{
    dialog_layout::{self, HealthBarRules},
    map_startup_host::MapStartupHost,
    playercolor_host::{ExecutedUnit, ObjectHost, VisionCapability, VisionState},
    scripts::AssetIdentity,
};
use pcx_script::HandleId;
use peacecraft3::{
    browser_configuration::SelectedMapSources,
    campaign_camera::{CampaignCamera, CampaignSceneCamera},
    campaign_presentation::{CampaignHud as HudRoot, CampaignInterface, CampaignPresentationSet},
    map_requests::MapRequests,
    map_script_session::MapScriptSession,
};

use crate::{
    campaign_hud::upper_buttons::{read, skin_file, text},
    menu_skin::SkinTable,
};

const SKIN: &str = r"UI\war3skins.txt";
const LOCUST: [u8; 4] = *b"Aloc";
const UI_EXTENT: [f32; 2] = [0.8, 0.6];
const MAX_TEXTURE_BYTES: u64 = 4 << 20;
const MAX_DECODED_BYTES: usize = 16 << 20;
/// Above the 3D scene and strictly below modal scrim (`5`), HUD (`10`) and
/// dialogs (`20`).
const BAR_Z_INDEX: i32 = 2;

struct BarEntities {
    outer: Entity,
    fill: Entity,
    mana_outer: Entity,
    mana_fill: Entity,
}

#[derive(Resource, Default)]
pub(crate) struct CampaignHealthBars {
    witness: Option<Weak<()>>,
    /// Fullscreen `CampaignHud` root every bar hangs from, so the presentation
    /// layer assigns it to the gameplay UI camera and the cinematic
    /// interface suppression covers it.
    root: Option<Entity>,
    attempted: bool,
    rules: Option<HealthBarRules>,
    hp_fill: Option<Handle<Image>>,
    mana_fill: Option<Handle<Image>>,
    bars: HashMap<HandleId, BarEntities>,
    /// Memoized unit `scale` reads for overhead health bars; cleared on session change.
    scalars: crate::campaign_actors::ScalarCache,
    pub last_error: Option<String>,
}

#[derive(SystemParam)]
struct Inputs<'w, 's> {
    camera: Res<'w, CampaignCamera>,
    hud: Res<'w, crate::campaign_hud::CampaignHud>,
    input: Res<'w, crate::campaign_input::CampaignInput>,
    cursor: Res<'w, crate::campaign_cursor::CampaignCursor>,
    actors: Res<'w, crate::campaign_actors::UnitActors>,
    keys: Res<'w, ButtonInput<KeyCode>>,
    navigation: Option<Res<'w, crate::menu_screens::Navigation>>,
    launcher: Option<Res<'w, crate::launch_gui::Launcher>>,
    requests: Res<'w, MapRequests>,
    sources: Res<'w, SelectedMapSources>,
    cameras: Query<'w, 's, (&'static Camera, &'static GlobalTransform), With<CampaignSceneCamera>>,
}

#[derive(SystemParam)]
struct BarNodes<'w, 's> {
    nodes: Query<'w, 's, &'static mut Node>,
    visibility: Query<'w, 's, &'static mut Visibility>,
    images: Query<'w, 's, &'static mut ImageNode>,
}

pub(crate) fn install(app: &mut App) {
    app.init_resource::<CampaignHealthBars>().add_systems(
        Update,
        project
            .after(crate::campaign_cursor::CampaignCursorSet)
            .after(crate::campaign_hud::CampaignHudSet)
            .before(CampaignPresentationSet),
    );
}

/// The live scene camera. Its render target is deliberately not examined: the
/// internal-resolution pass always retargets the scene camera onto an `Image`
/// whose scale factor keeps its logical viewport in window units.
pub(crate) fn live_scene_camera<'a>(
    cameras: impl IntoIterator<Item = (&'a Camera, &'a GlobalTransform)>,
) -> Option<(&'a Camera, &'a GlobalTransform)> {
    cameras.into_iter().find(|(camera, _)| camera.is_active)
}

/// Master toggle matching `0x5fccd0..0x5fcce6`: `healthbars ^ alt_held`.
pub(crate) fn should_show_all(option_enabled: bool, alt_held: bool) -> bool {
    option_enabled ^ alt_held
}

/// Bar width in WC3 `0.8 x 0.6` UI space (`ScaleFactor * scale * scale_mul`),
/// falling back to `rules.default_width` when scale inputs are absent or invalid.
pub(crate) fn bar_width_ui(
    scale_factor: Option<f32>,
    unit_scale: Option<f32>,
    rules: &HealthBarRules,
) -> f32 {
    match (scale_factor, unit_scale) {
        (Some(sf), Some(us)) if sf.is_finite() && us.is_finite() && sf > 0.0 && us > 0.0 => {
            let width = sf * us * rules.scale_mul;
            if width.is_finite() && width > 0.0 {
                width
            } else {
                rules.default_width
            }
        }
        _ => rules.default_width,
    }
}

/// Per-unit eligibility check for overhead health bar rendering.
#[allow(clippy::too_many_arguments)]
pub(crate) fn should_show_unit(
    shown: bool,
    dead: bool,
    has_locust: bool,
    visible: bool,
    life: f32,
    max_life: f32,
    show_all: bool,
    selected: bool,
    hovered: bool,
) -> bool {
    shown
        && !dead
        && !has_locust
        && visible
        && life.is_finite()
        && max_life.is_finite()
        && life > 0.0
        && max_life > 0.0
        && (show_all || selected || hovered)
}

/// Mana bar gate matching `0x5f9ad0` (`max_mana > 0.0`).
pub(crate) fn should_show_mana(max_mana: f32, mana: f32) -> bool {
    max_mana.is_finite() && max_mana > 0.0 && mana.is_finite() && mana >= 0.0
}

fn strip_quotes(raw: &str) -> &str {
    raw.trim()
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(raw.trim())
}

fn same_session(a: Option<&Weak<()>>, b: Option<&Weak<()>>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => Weak::ptr_eq(a, b),
        (None, None) => true,
        _ => false,
    }
}

fn clear_bars(
    commands: &mut Commands,
    state: &mut CampaignHealthBars,
    asset_images: &mut Assets<Image>,
) {
    state.bars.clear();
    if let Some(root) = state.root.take() {
        commands.entity(root).despawn();
    }
    let hp_id = state.hp_fill.take().map(|h| h.id());
    if let Some(id) = hp_id {
        asset_images.remove(id);
    }
    if let Some(mana) = state.mana_fill.take()
        && Some(mana.id()) != hp_id
    {
        asset_images.remove(mana.id());
    }
}

fn hide_all_bars(state: &CampaignHealthBars, visibility: &mut Query<&mut Visibility>) {
    for bar in state.bars.values() {
        if let Ok(mut vis) = visibility.get_mut(bar.outer) {
            *vis = Visibility::Hidden;
        }
        if let Ok(mut vis) = visibility.get_mut(bar.mana_outer) {
            *vis = Visibility::Hidden;
        }
    }
}

fn load_skin_texture(
    reader: &pcx_assets::Resolver,
    skin: &SkinTable,
    sections: &[String],
    key: &str,
    receipts: &mut Vec<peacecraft3::map_binding::AssetReceipt>,
) -> Result<(String, Image), String> {
    let raw_path = skin_file(skin, sections, key)?;
    let path = strip_quotes(&raw_path).to_string();
    let bytes = read(reader, &path, MAX_TEXTURE_BYTES, receipts)?;
    let decoded =
        pcx_gfx::load_image_bounded(&bytes, &path, MAX_DECODED_BYTES).map_err(|e| e.to_string())?;
    Ok((path, crate::menu_composition::image(&decoded)))
}

fn load_assets(
    launcher: Option<&crate::launch_gui::Launcher>,
    reader: &pcx_assets::Resolver,
    objects: &ObjectHost,
    asset_images: &mut Assets<Image>,
) -> Result<(HealthBarRules, Handle<Image>, Handle<Image>), String> {
    let install = launcher.and_then(crate::launch_gui::selected_install);
    let rules = crate::menu_lighting::with_client_image(install.as_deref(), |source, image| {
        dialog_layout::health_bar_rules(
            image,
            AssetIdentity {
                source: source.into(),
                edition: "selected menu client".into(),
                version: "reviewed Legacy 1.29.2.9231 health bar profile".into(),
            },
        )
    })?;
    let mut receipts = Vec::new();
    let skin_text = text(reader, SKIN, &mut receipts)?;
    let skin = SkinTable::parse(&skin_text).map_err(|e| format!("{SKIN}: {e:?}"))?;
    let race = objects
        .local_race_preference_constant()
        .map_err(|e| e.to_string())?;
    let sections = crate::campaign_hud::race_sections(&skin, race)?;
    let (hp_path, hp_image) =
        load_skin_texture(reader, &skin, &sections, &rules.hp_fill_key, &mut receipts)?;
    let hp_handle = asset_images.add(hp_image);
    let mana_raw = skin_file(&skin, &sections, &rules.mana_fill_key)?;
    let mana_path = strip_quotes(&mana_raw);
    let mana_handle = if mana_path.eq_ignore_ascii_case(&hp_path) {
        hp_handle.clone()
    } else {
        let (_, mana_image) = load_skin_texture(
            reader,
            &skin,
            &sections,
            &rules.mana_fill_key,
            &mut receipts,
        )?;
        asset_images.add(mana_image)
    };
    Ok((rules, hp_handle, mana_handle))
}

fn admitted_reader(
    session: &MapScriptSession<MapStartupHost>,
    requests: &MapRequests,
    sources: &SelectedMapSources,
) -> Option<Arc<pcx_assets::Resolver>> {
    let context = session.context()?;
    let bindings = requests.bindings.as_ref()?;
    let context_ok = requests
        .admission
        .shared_context()
        .as_ref()
        .is_some_and(|selected| Arc::ptr_eq(selected, context));
    let receipts_ok = requests
        .published_receipts
        .as_ref()
        .is_some_and(|published| Arc::ptr_eq(published, &bindings.receipts));
    (context_ok && receipts_ok)
        .then(|| sources.for_receipts(&bindings.receipts))
        .flatten()
}

fn is_unit_visible(
    objects: &ObjectHost,
    unit: &ExecutedUnit,
    gate: Option<(HandleId, bool, bool)>,
) -> bool {
    let Some((viewer, fog, mask)) = gate else {
        return true;
    };
    let Some(pos) = unit.position else {
        return false;
    };
    matches!(
        objects.vision_presented(viewer, pos, fog, mask),
        Ok(Some(VisionState::Visible))
    )
}

#[allow(clippy::too_many_arguments)]
fn spawn_bar(
    commands: &mut Commands,
    root: Entity,
    left_px: f32,
    top_px: f32,
    width_px: f32,
    height_px: f32,
    inset_x: f32,
    inset_y: f32,
    frac: f32,
    image: Handle<Image>,
    tint: Color,
    visible: bool,
) -> (Entity, Entity) {
    let vis = if visible {
        Visibility::Inherited
    } else {
        Visibility::Hidden
    };
    let outer = commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                left: Val::Px(left_px),
                top: Val::Px(top_px),
                width: Val::Px(width_px),
                height: Val::Px(height_px),
                padding: UiRect {
                    left: Val::Px(inset_x),
                    right: Val::Px(inset_x),
                    top: Val::Px(inset_y),
                    bottom: Val::Px(inset_y),
                },
                ..default()
            },
            BackgroundColor(Color::BLACK),
            Pickable::IGNORE,
            vis,
        ))
        .id();
    let fill = commands
        .spawn((
            Node {
                width: Val::Percent(frac * 100.0),
                height: Val::Percent(100.0),
                ..default()
            },
            ImageNode {
                image,
                color: tint,
                // Without this the fill keeps its texture's shape and shrinks to a strip.
                image_mode: NodeImageMode::Stretch,
                ..default()
            },
            Pickable::IGNORE,
        ))
        .id();
    commands.entity(outer).add_child(fill);
    commands.entity(root).add_child(outer);
    (outer, fill)
}

#[allow(clippy::too_many_arguments)]
fn update_bar(
    bar_nodes: &mut BarNodes,
    outer: Entity,
    fill: Entity,
    left_px: f32,
    top_px: f32,
    width_px: f32,
    height_px: f32,
    inset_x: f32,
    inset_y: f32,
    frac: f32,
    tint: Color,
    visible: bool,
) {
    if let Ok(mut vis) = bar_nodes.visibility.get_mut(outer) {
        *vis = if visible {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        };
    }
    if !visible {
        return;
    }
    if let Ok(mut node) = bar_nodes.nodes.get_mut(outer) {
        node.left = Val::Px(left_px);
        node.top = Val::Px(top_px);
        node.width = Val::Px(width_px);
        node.height = Val::Px(height_px);
        node.padding = UiRect {
            left: Val::Px(inset_x),
            right: Val::Px(inset_x),
            top: Val::Px(inset_y),
            bottom: Val::Px(inset_y),
        };
    }
    if let Ok(mut node) = bar_nodes.nodes.get_mut(fill) {
        node.width = Val::Percent(frac * 100.0);
    }
    if let Ok(mut img) = bar_nodes.images.get_mut(fill) {
        img.color = tint;
    }
}

fn bar_geometry_px(
    screen: Vec2,
    viewport: Vec2,
    bar_w_ui: f32,
    rules: &HealthBarRules,
) -> (f32, f32, f32, f32, f32, f32) {
    let width_px = (bar_w_ui / UI_EXTENT[0] * viewport.x).max(1.0);
    let height_px = (rules.height / UI_EXTENT[1] * viewport.y).max(1.0);
    let inset_x = (rules.border_inset / UI_EXTENT[0] * viewport.x).clamp(0.0, width_px * 0.5);
    let inset_y = (rules.border_inset / UI_EXTENT[1] * viewport.y).clamp(0.0, height_px * 0.5);
    let left_px = screen.x - width_px * 0.5;
    let top_px = screen.y - height_px;
    (left_px, top_px, width_px, height_px, inset_x, inset_y)
}

fn project(
    mut commands: Commands,
    mut state: ResMut<CampaignHealthBars>,
    inputs: Inputs,
    mut bar_nodes: BarNodes,
    mut asset_images: ResMut<Assets<Image>>,
    mut session: ResMut<MapScriptSession<MapStartupHost>>,
) {
    let witness = session.session_witness();
    if !same_session(state.witness.as_ref(), witness.as_ref()) {
        clear_bars(&mut commands, &mut state, &mut asset_images);
        *state = CampaignHealthBars {
            witness,
            ..default()
        };
    }
    let pending_reader = (!state.attempted)
        .then(|| admitted_reader(&session, &inputs.requests, &inputs.sources))
        .flatten();
    let Some(host) = session.host() else {
        hide_all_bars(&state, &mut bar_nodes.visibility);
        return;
    };
    let objects = host.objects();
    if let Some(reader) = pending_reader {
        state.attempted = true;
        match load_assets(
            inputs.launcher.as_deref(),
            &reader,
            objects,
            &mut asset_images,
        ) {
            Ok((rules, hp_fill, mana_fill)) => {
                state.rules = Some(rules);
                state.hp_fill = Some(hp_fill);
                state.mana_fill = Some(mana_fill);
            }
            Err(error) => {
                warn!("health bars: {error}");
                state.last_error = Some(error);
            }
        }
    }
    let Some(rules) = state.rules.clone() else {
        hide_all_bars(&state, &mut bar_nodes.visibility);
        return;
    };
    let (Some(hp_fill), Some(mana_fill)) = (state.hp_fill.clone(), state.mana_fill.clone()) else {
        hide_all_bars(&state, &mut bar_nodes.visibility);
        return;
    };
    let presentation = objects.presentation();
    let ui_hidden = !inputs.camera.active()
        || inputs.camera.menu_open()
        || inputs.hud.quest_log_open
        || presentation
            .is_some_and(|p| p.interface_visible == Some(false) || p.ui_enabled == Some(false));
    if ui_hidden {
        hide_all_bars(&state, &mut bar_nodes.visibility);
        return;
    }
    let Some((camera, transform)) = live_scene_camera(inputs.cameras.iter()) else {
        hide_all_bars(&state, &mut bar_nodes.visibility);
        return;
    };
    let Some(viewport) = camera.logical_viewport_size() else {
        hide_all_bars(&state, &mut bar_nodes.visibility);
        return;
    };
    let gate = match objects.vision_capability() {
        VisionCapability::Unadmitted | VisionCapability::Unavailable(_) => None,
        VisionCapability::Ready { fog, mask } => objects
            .local_player_settings()
            .map(|local| (local.identity, fog, mask)),
    };
    let opt_enabled = crate::menu_settings::gameplay::health_bars_enabled(
        inputs.navigation.as_deref().map(|n| &n.applied),
    );
    let alt_held = inputs.keys.pressed(KeyCode::AltLeft) || inputs.keys.pressed(KeyCode::AltRight);
    let show_all = should_show_all(opt_enabled, alt_held);
    let selected = objects.selection();
    let hovered = inputs.cursor.hovered_unit;
    let scale_factor = inputs.input.circles.as_ref().map(|c| c.scale_factor);
    let mut visible_ids = HashSet::new();
    let root = *state.root.get_or_insert_with(|| {
        commands
            .spawn((
                Node {
                    position_type: PositionType::Absolute,
                    width: Val::Percent(100.),
                    height: Val::Percent(100.),
                    ..default()
                },
                GlobalZIndex(BAR_Z_INDEX),
                HudRoot,
                CampaignInterface,
                Pickable::IGNORE,
                Name::new("Overhead unit bars"),
            ))
            .id()
    });

    for (id, unit) in objects.executed_units() {
        let is_selected = selected.contains(&id);
        let is_hovered = hovered == Some(id);
        if !(show_all || is_selected || is_hovered) {
            continue;
        }
        let Ok(Some(vitals)) = objects.unit_vitals(id) else {
            continue;
        };
        let dead = unit.combat.as_ref().is_some_and(|c| c.dead);
        let has_locust = unit.abilities.as_ref().is_some_and(|a| a.level(LOCUST) > 0);
        let visible = is_unit_visible(objects, unit, gate);
        if !should_show_unit(
            unit.shown,
            dead,
            has_locust,
            visible,
            vitals.life,
            vitals.max_life,
            show_all,
            is_selected,
            is_hovered,
        ) {
            continue;
        }
        let Some(anchor) = inputs.actors.unit_health_bar_anchor(id) else {
            continue;
        };
        let Ok(screen) = camera.world_to_viewport(transform, anchor) else {
            continue;
        };
        if !screen.x.is_finite() || !screen.y.is_finite() {
            continue;
        }
        let unit_scale = state.scalars.scalar(id, unit, "scale").ok();
        let bar_w_ui = bar_width_ui(scale_factor, unit_scale, &rules);
        let (left_px, base_top_px, width_px, height_px, inset_x, inset_y) =
            bar_geometry_px(screen, viewport, bar_w_ui, &rules);
        let has_mana = should_show_mana(vitals.max_mana, vitals.mana);
        let hp_top_px = if has_mana {
            base_top_px - height_px
        } else {
            base_top_px
        };
        let mana_top_px = base_top_px;
        let hp_frac = (vitals.life / vitals.max_life).clamp(0.0, 1.0);
        let [r, g, b, a] = rules.hp_colour(hp_frac);
        let hp_tint = crate::menu_composition::colour_u8(r, g, b, a);
        let mana_frac = if has_mana {
            (vitals.mana / vitals.max_mana).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let [mr, mg, mb, ma] = rules.mana_colour;
        let mana_tint = crate::menu_composition::colour_u8(mr, mg, mb, ma);
        visible_ids.insert(id);
        if let Some(bar) = state.bars.get(&id) {
            let (outer, fill, mana_outer, mana_fill_e) =
                (bar.outer, bar.fill, bar.mana_outer, bar.mana_fill);
            update_bar(
                &mut bar_nodes,
                outer,
                fill,
                left_px,
                hp_top_px,
                width_px,
                height_px,
                inset_x,
                inset_y,
                hp_frac,
                hp_tint,
                true,
            );
            update_bar(
                &mut bar_nodes,
                mana_outer,
                mana_fill_e,
                left_px,
                mana_top_px,
                width_px,
                height_px,
                inset_x,
                inset_y,
                mana_frac,
                mana_tint,
                has_mana,
            );
        } else {
            let (outer, fill) = spawn_bar(
                &mut commands,
                root,
                left_px,
                hp_top_px,
                width_px,
                height_px,
                inset_x,
                inset_y,
                hp_frac,
                hp_fill.clone(),
                hp_tint,
                true,
            );
            let (mana_outer, mana_fill_e) = spawn_bar(
                &mut commands,
                root,
                left_px,
                mana_top_px,
                width_px,
                height_px,
                inset_x,
                inset_y,
                mana_frac,
                mana_fill.clone(),
                mana_tint,
                has_mana,
            );
            state.bars.insert(
                id,
                BarEntities {
                    outer,
                    fill,
                    mana_outer,
                    mana_fill: mana_fill_e,
                },
            );
        }
    }

    // Hide pooled bars for units not shown this frame, and despawn handles
    // that no longer exist in the unit table.
    let stale: Vec<HandleId> = state
        .bars
        .keys()
        .copied()
        .filter(|id| !visible_ids.contains(id) && objects.executed_unit(*id).is_err())
        .collect();
    for id in stale {
        if let Some(bar) = state.bars.remove(&id) {
            commands.entity(bar.outer).despawn();
            commands.entity(bar.mana_outer).despawn();
        }
    }
    for (id, bar) in &state.bars {
        if !visible_ids.contains(id) {
            if let Ok(mut vis) = bar_nodes.visibility.get_mut(bar.outer) {
                *vis = Visibility::Hidden;
            }
            if let Ok(mut vis) = bar_nodes.visibility.get_mut(bar.mana_outer) {
                *vis = Visibility::Hidden;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_rules() -> HealthBarRules {
        HealthBarRules {
            default_width: 0.03,
            height: 0.004,
            scale_mul: 0.0005,
            border_inset: 0.001,
            high_threshold: 0.6,
            low_threshold: 0.3,
            mid_offset: 0.5,
            low_divisor: 0.8,
            channel_max: 255.0,
            hp_fill_key: "SimpleHpBarConsoleSmall".into(),
            mana_fill_key: "SimpleManaBarConsole".into(),
            mana_colour: [0, 0, 255, 255],
        }
    }

    #[test]
    fn fill_stretches_across_the_bar_instead_of_keeping_its_texture_shape() {
        let mut world = World::new();
        let root = world.spawn_empty().id();
        let (_, fill) = spawn_bar(
            &mut world.commands(),
            root,
            0.,
            0.,
            115.,
            8.,
            1.,
            1.,
            0.5,
            Handle::default(),
            Color::WHITE,
            true,
        );
        world.flush();
        let image = world.get::<ImageNode>(fill).unwrap();
        assert!(matches!(image.image_mode, NodeImageMode::Stretch));
        assert_eq!(world.get::<Node>(fill).unwrap().width, Val::Percent(50.));
    }

    #[test]
    fn scene_camera_is_found_whatever_its_render_target() {
        let transform = GlobalTransform::default();
        let image_target = Camera::default();
        let off = Camera {
            is_active: false,
            ..default()
        };
        assert!(live_scene_camera([(&image_target, &transform)]).is_some());
        assert!(live_scene_camera([(&off, &transform)]).is_none());
        assert!(live_scene_camera([(&off, &transform), (&image_target, &transform)]).is_some());
    }

    #[test]
    fn mana_bar_gates_on_positive_finite_max_mana() {
        assert!(should_show_mana(100.0, 100.0));
        assert!(should_show_mana(100.0, 0.0));
        assert!(!should_show_mana(0.0, 0.0));
        assert!(!should_show_mana(-10.0, 0.0));
        assert!(!should_show_mana(f32::NAN, 0.0));
        assert!(!should_show_mana(100.0, f32::NAN));
    }

    #[test]
    fn show_all_xor_truth_table_matches_native_toggle() {
        assert!(!should_show_all(false, false));
        assert!(should_show_all(false, true));
        assert!(should_show_all(true, false));
        assert!(!should_show_all(true, true));
    }

    #[test]
    fn bar_width_scales_from_selection_circle_and_falls_back_cleanly() {
        let rules = sample_rules();
        let scaled = bar_width_ui(Some(72.0), Some(1.2), &rules);
        assert!((scaled - 0.0432).abs() < 1e-6);
        assert_eq!(bar_width_ui(None, Some(1.0), &rules), 0.03);
        assert_eq!(bar_width_ui(Some(72.0), None, &rules), 0.03);
        assert_eq!(bar_width_ui(Some(0.0), Some(1.0), &rules), 0.03);
        assert_eq!(bar_width_ui(Some(f32::NAN), Some(1.0), &rules), 0.03);
    }

    #[test]
    fn should_show_unit_enforces_liveness_locust_vision_and_selection() {
        assert!(should_show_unit(
            true, false, false, true, 100.0, 100.0, true, false, false
        ));
        assert!(should_show_unit(
            true, false, false, true, 50.0, 100.0, false, true, false
        ));
        assert!(should_show_unit(
            true, false, false, true, 50.0, 100.0, false, false, true
        ));
        assert!(!should_show_unit(
            true, false, false, true, 50.0, 100.0, false, false, false
        ));
        assert!(!should_show_unit(
            false, false, false, true, 100.0, 100.0, true, true, true
        ));
        assert!(!should_show_unit(
            true, true, false, true, 100.0, 100.0, true, true, true
        ));
        assert!(!should_show_unit(
            true, false, true, true, 100.0, 100.0, true, true, true
        ));
        assert!(!should_show_unit(
            true, false, false, false, 100.0, 100.0, true, true, true
        ));
        assert!(!should_show_unit(
            true, false, false, true, 0.0, 100.0, true, true, true
        ));
        assert!(!should_show_unit(
            true, false, false, true, 50.0, 0.0, true, true, true
        ));
    }

    #[test]
    fn strip_quotes_removes_matching_outer_quotes_only() {
        assert_eq!(
            strip_quotes(r#""UI\Feedback\HpBarConsole\human-healthbar-fill.blp""#),
            r"UI\Feedback\HpBarConsole\human-healthbar-fill.blp"
        );
        assert_eq!(strip_quotes("plain.blp"), "plain.blp");
        assert_eq!(strip_quotes(r#""unclosed.blp"#), r#""unclosed.blp"#);
    }

    #[test]
    fn bar_geometry_maps_ui_units_to_centered_top_down_pixels() {
        let rules = sample_rules();
        let (left, top, w, h, ix, iy) = bar_geometry_px(
            Vec2::new(640.0, 480.0),
            Vec2::new(1280.0, 960.0),
            0.04,
            &rules,
        );
        assert!((w - 64.0).abs() < 1e-4);
        assert!((h - 6.4).abs() < 1e-4);
        assert!((ix - 1.6).abs() < 1e-4);
        assert!((iy - 1.6).abs() < 1e-4);
        assert!((left - 608.0).abs() < 1e-4);
        assert!((top - 473.6).abs() < 1e-4);
    }
}
