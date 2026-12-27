//! The campaign loading screen drawn from the selected `UI\FrameDef\Glue\Loading.fdf`:
//! the background sprite model at the sequence the map selects (or the
//! map-supplied model, or the race-selected melee background), the progress bar
//! sprite posed by the bar's progress, and the title, subtitle and text frames
//! or the melee panel. See `docs/re-notes/campaign-loading-screen.md`.
use crate::campaign_score_model::{
    self, AuthoredBackground, ScoreBackgroundState, ScoreSceneHandles,
};
use crate::fdf::{Fdf, Point, Rect};
use crate::mainmenu::{FRAME_H, FRAME_W};
use crate::menu_material::MenuMaterial;
use bevy::camera::visibility::RenderLayers;
use bevy::prelude::*;
use peacecraft3::campaign_loading::{
    CampaignLoading, LoadingKind, LoadingRequest, Phase, melee_race_key,
};
use peacecraft3::campaign_score_layout::includes;
use peacecraft3::global_strings::global_string;
use std::sync::Arc;

const FDF_PATH: &str = r"UI\FrameDef\Glue\Loading.fdf";
const STRINGS_PATH: &str = r"UI\FrameDef\GlobalStrings.fdf";
const UI_FILE_BYTES: u64 = 4 << 20;
const FONT_BYTES: u64 = 32 << 20;
/// Skin key that names the bar model (`UI\war3skins.txt`).
const BAR_MODEL_KEY: &str = "LoadingProgressBar";
/// Upper bound on one texture read for a map-supplied loading model, matching
/// the background model's own ceiling in `campaign_score_model`.
const CUSTOM_TEXTURE_BYTES: u64 = 16 << 20;
/// Upper bound on the melee minimap image admitted from the map.
const MINIMAP_IMAGE_BYTES: usize = 8 << 20;

const ROOT: &str = "Loading";
const BACKGROUND: &str = "LoadingBackground";
const BAR: &str = "LoadingBar";
const BAR_TEXT: &str = "LoadingBarText";
const TEXT_STACK: [&str; 3] = ["LoadingTitleText", "LoadingSubtitleText", "LoadingText"];
const KEY_LOADING: &str = "LOADING_LOADING";
const KEY_PRESS: &str = "LOADING_PRESS_A_KEY";
const KEY_WAITING: &str = "LOADING_WAITING_FOR_PLAYERS";
const MELEE_PANEL: &str = "LoadingMeleePanel";
const MELEE_MINIMAP: &str = "MinimapImage";
const MELEE_MAP_NAME: &str = "LoadingMeleeMapName";
const MELEE_TYPE_LABEL: &str = "LoadingMeleeGameTypeLabel";
const MELEE_TYPE_VALUE: &str = "LoadingMeleeGameTypeValue";
const MELEE_SLOT_CONTAINER: &str = "LoadingMeleePlayerContainer";
const MELEE_SLOT: &str = "LoadingPlayerSlot";
const MELEE_SLOT_LEVEL: &str = "LoadingPlayerSlotLevel";
const MELEE_SLOT_NAME: &str = "LoadingPlayerSlotName";
const MELEE_SLOT_RACE: &str = "LoadingPlayerSlotRace";
const MELEE_SLOT_BACKDROP: &str = "LoadingPlayerSlotBackdrop";

/// Composition order of this screen's cameras: above the menu, the campaign view
/// and the cinematic filter. Not a source asset value.
const CAMERA_ORDER: isize = 1000;
/// Render layer of the screen's models, apart from menu/score (7), fade (8),
/// portrait (9), time indicator (10), and cursor (11).
const MODEL_LAYER: usize = 12;
/// Sprite art is 2D; the recreation draws it without scene lighting.
const SPRITES_UNLIT: bool = true;

#[derive(Component)]
struct LoadingCamera;

#[derive(Component)]
struct LoadingRoot;

/// What the view built for one screen.
struct Built {
    root: Entity,
    models: Entity,
    cameras: [Entity; 3],
    handles: ScoreSceneHandles,
    fonts: Vec<Handle<Font>>,
    /// The `LoadingBarText` container, whose label changes with the phase.
    bar_text: Entity,
    bar_style: crate::menu_text::TextStyle,
    bar_font: Handle<Font>,
    font_policy: Option<Arc<pcx_play::font_pair_policy::PairPolicy>>,
    strings: String,
    shown: Phase,
    label: Entity,
}

#[derive(Resource, Default)]
struct LoadingView {
    generation: u64,
    built: Option<Built>,
}

pub fn install(app: &mut App) {
    app.init_resource::<LoadingView>().add_systems(
        Update,
        (sync_view, fit_cameras, drive_bar)
            .chain()
            .after(peacecraft3::campaign_loading::CampaignLoadingSet),
    );
}

fn read_text(request: &LoadingRequest, path: &str) -> Result<String, String> {
    let asset = request
        .resolver
        .resolve_bounded(path, UI_FILE_BYTES)
        .map_err(|e| format!("{path}: {e}"))?;
    String::from_utf8(asset.bytes).map_err(|_| format!("{path}: not UTF-8 text"))
}

fn load_fdf(request: &LoadingRequest) -> Result<(Fdf, String), String> {
    let screen = read_text(request, FDF_PATH)?;
    let mut fdf = Fdf::default();
    for path in includes(&screen) {
        fdf.parse_into(&read_text(request, path)?)
            .map_err(|e| format!("{path}: {e}"))?;
    }
    fdf.parse_into(&screen)
        .map_err(|e| format!("{FDF_PATH}: {e}"))?;
    Ok((fdf, read_text(request, STRINGS_PATH)?))
}

/// Where the title, subtitle and text frames sit, in frame units (Y up).
#[derive(Debug, Clone, PartialEq)]
struct TextStack {
    /// Distance from the screen's right edge to the stack's right edge.
    right: f32,
    /// Distance from the screen's top edge to the stack's top edge.
    top: f32,
    width: f32,
    /// Space above each frame, below the one before it.
    gaps: Vec<f32>,
}

/// The first frame hangs from the screen's top right; each next frame hangs from the
/// bottom of the one before at the same width, so they share one column whose height
/// the text itself decides. Any other anchoring refuses.
fn text_stack(fdf: &Fdf, frames: &[&str]) -> Result<TextStack, String> {
    let anchor = |frame: &str| {
        fdf.set_point(frame)
            .ok_or_else(|| format!("{frame}: no SetPoint"))
    };
    let width = |frame: &str| fdf.width(frame).map_err(|e| format!("{frame}: {e}"));
    let [first, rest @ ..] = frames else {
        return Err("no text frames".into());
    };
    let a = anchor(first)?;
    if (a.point, a.relative.as_str(), a.relative_point) != (Point::TopRight, ROOT, Point::TopRight)
    {
        return Err(format!("{first}: expected a TOPRIGHT anchor on {ROOT}"));
    }
    let stack_width = width(first)?;
    let mut gaps = vec![0.0];
    let mut previous = *first;
    for frame in rest {
        let a = anchor(frame)?;
        if (a.point, a.relative.as_str(), a.relative_point) != (Point::Top, previous, Point::Bottom)
            || a.x != 0.0
            || width(frame)? != stack_width
        {
            return Err(format!(
                "{frame}: expected a TOP anchor on the bottom of {previous} at the same width"
            ));
        }
        gaps.push(-a.y);
        previous = frame;
    }
    Ok(TextStack {
        right: -a.x,
        top: -a.y,
        width: stack_width,
        gaps,
    })
}

/// The bar sprite's origin: its bottom-left anchored to the screen's bottom left.
fn bar_origin(fdf: &Fdf, root: Rect) -> Result<(f32, f32), String> {
    let a = fdf
        .set_point(BAR)
        .ok_or_else(|| format!("{BAR}: no SetPoint"))?;
    if (a.point, a.relative.as_str(), a.relative_point)
        != (Point::BottomLeft, ROOT, Point::BottomLeft)
    {
        return Err(format!("{BAR}: expected a BOTTOMLEFT anchor on {ROOT}"));
    }
    let (x, y) = root.point(Point::BottomLeft);
    Ok((x + a.x, y + a.y))
}

fn apply_loading_font_policy(
    commands: &mut Commands,
    line: Entity,
    style: &crate::menu_text::TextStyle,
    font_policy: Option<&Arc<pcx_play::font_pair_policy::PairPolicy>>,
) {
    commands.entity(line).insert((
        bevy::text::FontHinting::Disabled,
        bevy::text::LineHeight::RelativeToFont(1.0),
    ));
    if let Some(policy) = font_policy {
        commands.entity(line).insert(crate::hud_render::source_font(
            policy,
            style.height / FRAME_H,
        ));
    }
}

fn bar_label(
    commands: &mut Commands,
    parent: Entity,
    value: &str,
    style: &crate::menu_text::TextStyle,
    font: &Handle<Font>,
    font_policy: Option<&Arc<pcx_play::font_pair_policy::PairPolicy>>,
) -> Result<Entity, String> {
    let line = crate::campaign_script_dialogs::label(commands, parent, value, style, font)?;
    commands.entity(line).insert(Node {
        width: Val::Auto,
        flex_shrink: 0.,
        ..default()
    });
    apply_loading_font_policy(commands, line, style, font_policy);
    Ok(line)
}

/// The bar text: bottom centre of the screen, moved by the anchor offset.
fn bar_text_offset(fdf: &Fdf) -> Result<(f32, f32), String> {
    let a = fdf
        .set_point(BAR_TEXT)
        .ok_or_else(|| format!("{BAR_TEXT}: no SetPoint"))?;
    if (a.point, a.relative.as_str(), a.relative_point) != (Point::Bottom, ROOT, Point::Bottom) {
        return Err(format!("{BAR_TEXT}: expected a BOTTOM anchor on {ROOT}"));
    }
    Ok((a.x, a.y))
}

/// One melee text run: the holder the caller fills with the authored style and
/// font, reporting failures per frame like the campaign column does.
struct MeleeText {
    holder: Entity,
    frame: &'static str,
    value: String,
}

/// The melee panel: the map's minimap image at its authored frame, the map name
/// above it, the game-type line below it, and one row per authored player slot.
/// Every position and size below comes from the selected `Loading.fdf`; only the
/// stacking of slot rows inside their container is a recreation choice (the
/// container names no per-row anchor). The `LoadingPlayerSlotLevel` frame takes
/// no value and the ready highlight no visibility, because neither source is
/// decoded; their frames are still validated against the selected FDF. Text is
/// returned unfilled so the caller's shared label helper owns font loading.
#[allow(clippy::too_many_arguments)]
fn build_melee_panel(
    commands: &mut Commands,
    fdf: &Fdf,
    strings: &str,
    melee: &peacecraft3::campaign_loading::MeleeScreen,
    resolver: &pcx_assets::Resolver,
    stores: &mut Stores,
    root: Entity,
    handles: &mut ScoreSceneHandles,
) -> Result<Vec<MeleeText>, String> {
    if !fdf.frames().iter().any(|frame| frame.name == MELEE_PANEL) {
        return Err(format!("{MELEE_PANEL}: no such frame"));
    }
    // The level frame is validated but takes no value: its source is not decoded.
    fdf.width(MELEE_SLOT_LEVEL)
        .map_err(|e| format!("{MELEE_SLOT_LEVEL}: {e}"))?;
    let mut texts = Vec::new();
    let viewport = (FRAME_W, FRAME_H);
    let root_rect = fdf
        .rect(ROOT, viewport)
        .map_err(|e| format!("{ROOT}: {e}"))?;
    // Minimap texture at its authored frame, when the map ships one.
    let minimap_rect = fdf
        .rect(MELEE_MINIMAP, viewport)
        .map_err(|e| format!("{MELEE_MINIMAP}: {e}"))?;
    if let Some(minimap) = &melee.minimap {
        match pcx_gfx::load_mipmapped_image_bounded(
            &minimap.bytes,
            &minimap.name,
            MINIMAP_IMAGE_BYTES,
        ) {
            Ok(texture) => {
                let image = stores.images.add(crate::menu_composition::image(&texture));
                handles.images.push(image.clone());
                commands.spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        left: pct(minimap_rect.left, FRAME_W),
                        bottom: pct(minimap_rect.bottom, FRAME_H),
                        width: pct(minimap_rect.width, FRAME_W),
                        height: pct(minimap_rect.height, FRAME_H),
                        ..default()
                    },
                    ImageNode::new(image),
                    ChildOf(root),
                ));
            }
            Err(error) => warn!("loading screen {MELEE_MINIMAP} refused: {error}"),
        }
    }
    let anchor = |frame: &str| {
        fdf.set_point(frame)
            .ok_or_else(|| format!("{frame}: no SetPoint"))
    };
    // Map name above the minimap, at its authored offset.
    let name_at = anchor(MELEE_MAP_NAME)?;
    if (
        name_at.point,
        name_at.relative.as_str(),
        name_at.relative_point,
    ) != (Point::Bottom, MELEE_MINIMAP, Point::Top)
    {
        return Err(format!(
            "{MELEE_MAP_NAME}: expected a BOTTOM anchor on the top of {MELEE_MINIMAP}"
        ));
    }
    let name_holder = commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                left: pct(minimap_rect.left + name_at.x, FRAME_W),
                bottom: pct(
                    minimap_rect.bottom + minimap_rect.height + name_at.y,
                    FRAME_H,
                ),
                width: pct(minimap_rect.width, FRAME_W),
                ..default()
            },
            ChildOf(root),
        ))
        .id();
    texts.push(MeleeText {
        holder: name_holder,
        frame: MELEE_MAP_NAME,
        value: melee.map_name.clone(),
    });
    // Game-type line below the minimap, at its authored offsets. The value is
    // the shipped `MELEE` or `NON_MELEE` string the request selected.
    let type_at = anchor(MELEE_TYPE_LABEL)?;
    if (
        type_at.point,
        type_at.relative.as_str(),
        type_at.relative_point,
    ) != (Point::Top, MELEE_MINIMAP, Point::Bottom)
    {
        return Err(format!(
            "{MELEE_TYPE_LABEL}: expected a TOP anchor on the bottom of {MELEE_MINIMAP}"
        ));
    }
    let type_width = fdf
        .width(MELEE_TYPE_LABEL)
        .map_err(|e| format!("{MELEE_TYPE_LABEL}: {e}"))?;
    let type_top = minimap_rect.bottom + type_at.y;
    let type_holder = commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                left: pct(minimap_rect.left + type_at.x, FRAME_W),
                top: pct(FRAME_H - type_top, FRAME_H),
                width: pct(type_width, FRAME_W),
                ..default()
            },
            ChildOf(root),
        ))
        .id();
    let type_label = global_string(strings, "COLON_GAME_TYPE")
        .ok_or_else(|| format!("{STRINGS_PATH}: missing COLON_GAME_TYPE"))?;
    // The value hangs below the label by the label's authored font height, the
    // same metric the shared label helper will draw with.
    let type_height = crate::menu_text::render_style(fdf, MELEE_TYPE_LABEL)
        .map_err(|e| format!("{MELEE_TYPE_LABEL}: {e}"))?
        .height;
    texts.push(MeleeText {
        holder: type_holder,
        frame: MELEE_TYPE_LABEL,
        value: type_label,
    });
    let value_at = anchor(MELEE_TYPE_VALUE)?;
    if (
        value_at.point,
        value_at.relative.as_str(),
        value_at.relative_point,
    ) != (Point::Top, MELEE_TYPE_LABEL, Point::Bottom)
    {
        return Err(format!(
            "{MELEE_TYPE_VALUE}: expected a TOP anchor on the bottom of {MELEE_TYPE_LABEL}"
        ));
    }
    let value_width = fdf
        .width(MELEE_TYPE_VALUE)
        .map_err(|e| format!("{MELEE_TYPE_VALUE}: {e}"))?;
    let value_holder = commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                left: pct(minimap_rect.left + type_at.x + value_at.x, FRAME_W),
                top: pct(FRAME_H - (type_top - type_height + value_at.y), FRAME_H),
                width: pct(value_width, FRAME_W),
                ..default()
            },
            ChildOf(root),
        ))
        .id();
    let type_value = global_string(strings, melee.game_type.global_key())
        .ok_or_else(|| format!("{STRINGS_PATH}: missing {}", melee.game_type.global_key()))?;
    texts.push(MeleeText {
        holder: value_holder,
        frame: MELEE_TYPE_VALUE,
        value: type_value,
    });
    // Player slots stacked downward from the container anchor, one authored
    // row height each. Rows show the backdrop with the name and race.
    let slot_at = anchor(MELEE_SLOT_CONTAINER)?;
    if (
        slot_at.point,
        slot_at.relative.as_str(),
        slot_at.relative_point,
    ) != (Point::Left, ROOT, Point::Left)
    {
        return Err(format!(
            "{MELEE_SLOT_CONTAINER}: expected a LEFT anchor on {ROOT}"
        ));
    }
    let (_, container_y) = root_rect.point(Point::Left);
    let slot_width = fdf
        .width(MELEE_SLOT)
        .map_err(|e| format!("{MELEE_SLOT}: {e}"))?;
    let slot_height = fdf
        .height(MELEE_SLOT)
        .map_err(|e| format!("{MELEE_SLOT}: {e}"))?;
    let slot_backdrop = fdf.string(MELEE_SLOT_BACKDROP, "BackdropBackground");
    for (index, slot) in melee.slots.iter().enumerate() {
        let row_top = container_y + slot_at.y - index as f32 * slot_height;
        let row = commands
            .spawn((
                Node {
                    position_type: PositionType::Absolute,
                    left: pct(slot_at.x, FRAME_W),
                    top: pct(FRAME_H - row_top, FRAME_H),
                    width: pct(slot_width, FRAME_W),
                    height: pct(slot_height, FRAME_H),
                    ..default()
                },
                ChildOf(root),
            ))
            .id();
        if let Some(art) = slot_backdrop.as_deref().filter(|art| !art.is_empty()) {
            match resolver
                .resolve_bounded(art, MINIMAP_IMAGE_BYTES as u64)
                .map(|asset| asset.bytes)
            {
                Ok(raw) => {
                    match pcx_gfx::load_mipmapped_image_bounded(&raw, art, MINIMAP_IMAGE_BYTES) {
                        Ok(texture) => {
                            let image = stores.images.add(crate::menu_composition::image(&texture));
                            handles.images.push(image.clone());
                            commands.spawn((
                                Node {
                                    position_type: PositionType::Absolute,
                                    left: percent(0),
                                    top: percent(0),
                                    width: percent(100),
                                    height: percent(100),
                                    ..default()
                                },
                                ImageNode::new(image),
                                ChildOf(row),
                            ));
                        }
                        Err(error) => {
                            warn!("loading screen slot backdrop refused: {error}")
                        }
                    }
                }
                Err(error) => warn!("loading screen slot backdrop refused: {error}"),
            }
        }
        let name_holder = commands
            .spawn((
                Node {
                    position_type: PositionType::Absolute,
                    left: pct(0.024, slot_width),
                    top: percent(0),
                    width: percent(62),
                    height: percent(100),
                    ..default()
                },
                ChildOf(row),
            ))
            .id();
        texts.push(MeleeText {
            holder: name_holder,
            frame: MELEE_SLOT_NAME,
            value: slot.name.clone(),
        });
        let race_key = melee_race_key(slot.race);
        let race_holder = commands
            .spawn((
                Node {
                    position_type: PositionType::Absolute,
                    right: pct(0.024, slot_width),
                    top: percent(0),
                    width: percent(34),
                    height: percent(100),
                    ..default()
                },
                ChildOf(row),
            ))
            .id();
        match global_string(strings, race_key) {
            Some(race) => texts.push(MeleeText {
                holder: race_holder,
                frame: MELEE_SLOT_RACE,
                value: race,
            }),
            None => warn!("loading screen {MELEE_SLOT_RACE} refused: missing {race_key}"),
        }
    }
    Ok(texts)
}

/// Model frame of the bar at `fraction` of its sequence.
fn bar_frame(interval: [u32; 2], fraction: f32) -> u32 {
    let length = interval[1].saturating_sub(interval[0]);
    interval[0] + (f64::from(length) * f64::from(fraction.clamp(0.0, 1.0))).round() as u32
}

fn pct(value: f32, whole: f32) -> Val {
    percent(value / whole * 100.0)
}

fn teardown(
    commands: &mut Commands,
    built: Built,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<MenuMaterial>,
    images: &mut Assets<Image>,
    fonts: &mut Assets<Font>,
) {
    campaign_score_model::release_handles(&built.handles, meshes, materials, images);
    for font in &built.fonts {
        fonts.remove(font.id());
    }
    for entity in [built.root, built.models].into_iter().chain(built.cameras) {
        commands.entity(entity).despawn();
    }
}

struct Stores<'a> {
    meshes: &'a mut Assets<Mesh>,
    materials: &'a mut Assets<MenuMaterial>,
    images: &'a mut Assets<Image>,
    fonts: &'a mut Assets<Font>,
}

fn font_for(
    request: &LoadingRequest,
    skin: &str,
    style: &crate::menu_text::TextStyle,
    stores: &mut Stores,
    loaded: &mut Vec<(String, Handle<Font>)>,
) -> Result<Handle<Font>, String> {
    let binding =
        crate::mainmenu::menu_font_file(skin, &style.font).map_err(|e| format!("{e:?}"))?;
    if let Some((_, handle)) = loaded.iter().find(|(file, _)| *file == binding.file) {
        return Ok(handle.clone());
    }
    let bytes = request
        .resolver
        .resolve_bounded(&binding.file, FONT_BYTES)
        .map_err(|e| format!("{}: {e}", binding.file))?
        .bytes;
    if !crate::hud_render::font_registers(&bytes) {
        return Err(format!("{}: font has no readable face", binding.file));
    }
    let handle = stores.fonts.add(Font::from_bytes(bytes));
    loaded.push((binding.file, handle.clone()));
    Ok(handle)
}

fn build(
    commands: &mut Commands,
    request: &Arc<LoadingRequest>,
    window: UVec2,
    stores: &mut Stores,
    font_policy: Option<Arc<pcx_play::font_pair_policy::PairPolicy>>,
) -> Result<Built, String> {
    let (fdf, strings) = load_fdf(request)?;
    let viewport = (FRAME_W, FRAME_H);
    let root_rect = fdf
        .rect(ROOT, viewport)
        .map_err(|e| format!("{ROOT}: {e}"))?;
    let skin = read_text(request, crate::mainmenu::SKIN_TABLE)?;
    let skin_table = crate::menu_skin::SkinTable::parse(&skin).map_err(|e| e.to_string())?;
    let bar_model = skin_table
        .unique_file(BAR_MODEL_KEY)
        .map_err(|e| format!("{BAR_MODEL_KEY}: {e}"))?
        .file;

    // Models. The background is the sequence the map selects, the
    // map-supplied model at its first sequence, or the race-selected melee
    // background at its first sequence (that sequence is not decoded).
    let background_rect = fdf
        .rect(BACKGROUND, viewport)
        .map_err(|e| format!("{BACKGROUND}: {e}"))?;
    let (bar_x, bar_y) = bar_origin(&fdf, root_rect)?;
    let mut background = match &request.kind {
        LoadingKind::Campaign { screen, .. } => {
            let sequence = usize::try_from(screen.sequence)
                .map_err(|_| format!("sequence {} is out of range", screen.sequence))?;
            let plan = AuthoredBackground {
                frame: BACKGROUND.into(),
                model: screen.model.clone(),
                rect: background_rect,
                unlit: SPRITES_UNLIT,
            };
            match &request.custom {
                Some(custom) if custom.path == screen.model => {
                    let mut read = |path: &str| {
                        request
                            .resolver
                            .resolve_bounded(path, CUSTOM_TEXTURE_BYTES)
                            .map(|asset| asset.bytes)
                            .map_err(|e| e.to_string())
                    };
                    campaign_score_model::prepare_sequence_from_bytes(
                        custom.bytes.clone(),
                        &custom.path,
                        &plan,
                        Some(sequence),
                        &mut read,
                    )?
                }
                _ => campaign_score_model::prepare_sequence(
                    &request.resolver,
                    &plan,
                    Some(sequence),
                )?,
            }
        }
        LoadingKind::Melee(melee) => campaign_score_model::prepare_sequence(
            &request.resolver,
            &AuthoredBackground {
                frame: BACKGROUND.into(),
                model: melee.background.clone(),
                rect: background_rect,
                unlit: SPRITES_UNLIT,
            },
            None,
        )?,
    };
    background.driven = false;
    let mut bar = campaign_score_model::prepare_sequence(
        &request.resolver,
        &AuthoredBackground {
            frame: BAR.into(),
            model: bar_model,
            rect: Rect {
                left: bar_x,
                bottom: bar_y,
                width: 0.0,
                height: 0.0,
            },
            unlit: SPRITES_UNLIT,
        },
        None,
    )?;
    bar.driven = true;
    let plans = vec![background, bar];
    let (low, high) = plans
        .iter()
        .fold((f32::MAX, f32::MIN), |(low, high), plan| {
            (
                low.min(plan.model.minimum_extent[2]),
                high.max(plan.model.maximum_extent[2]),
            )
        });
    // Zero-size drawable: refuse to build viewports from a 1×1 invention;
    // `sync_view` retries once the window has a real extent.
    let frame_box =
        crate::launch_gui::frame_viewport(window).ok_or("loading screen: zero-size window")?;
    let models = commands
        .spawn((
            Transform::default(),
            Visibility::default(),
            Name::new("Loading models"),
        ))
        .id();
    let mut handles = campaign_score_model::spawn_backgrounds_on(
        commands,
        crate::mainmenu_scene::GeosetAssets {
            meshes: &mut *stores.meshes,
            materials: &mut *stores.materials,
            images: &mut *stores.images,
        },
        models,
        plans,
        MODEL_LAYER,
    )?;

    // Cameras: black bars, the 4:3 model view, the 4:3 interface. All three
    // carry the menu working channels, so this screen is qualified in the same
    // colour space as the menu captures: numeric source channels through
    // blending, no filmic transform. `MenuColourCamera` also requires the sRGB
    // compositing space.
    let bars = commands
        .spawn((
            Camera2d,
            Camera {
                order: CAMERA_ORDER,
                clear_color: ClearColorConfig::Custom(Color::BLACK),
                ..default()
            },
            RenderLayers::none(),
            crate::menu_composition::MenuColourCamera,
            LoadingCamera,
        ))
        .id();
    // Authored vertices sit exactly on the extent's z bounds; pad so they stay inside clip depth.
    let (near, far) = crate::menu_sprites::panel_depth_range(low, high);
    let model_camera = commands
        .spawn((
            Camera3d::default(),
            Projection::Orthographic(OrthographicProjection {
                scaling_mode: bevy::camera::ScalingMode::Fixed {
                    width: FRAME_W,
                    height: FRAME_H,
                },
                near,
                far,
                ..OrthographicProjection::default_3d()
            }),
            Transform::from_xyz(FRAME_W / 2.0, FRAME_H / 2.0, 0.0),
            Camera {
                order: CAMERA_ORDER + 1,
                viewport: Some(frame_box.clone()),
                clear_color: ClearColorConfig::None,
                ..default()
            },
            bevy::core_pipeline::tonemapping::Tonemapping::None,
            bevy::core_pipeline::tonemapping::DebandDither::Disabled,
            RenderLayers::layer(MODEL_LAYER),
            crate::menu_composition::MenuColourCamera,
            LoadingCamera,
        ))
        .id();
    let ui_camera = commands
        .spawn((
            Camera2d,
            Camera {
                order: CAMERA_ORDER + 2,
                viewport: Some(frame_box),
                clear_color: ClearColorConfig::None,
                ..default()
            },
            RenderLayers::none(),
            crate::menu_composition::MenuColourCamera,
            LoadingCamera,
        ))
        .id();

    // Text.
    let root = commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                width: percent(100),
                height: percent(100),
                ..default()
            },
            UiTargetCamera(ui_camera),
            GlobalZIndex(i32::MAX),
            Pickable {
                should_block_lower: true,
                is_hoverable: false,
            },
            LoadingRoot,
            Name::new("Campaign loading screen"),
        ))
        .id();
    let mut loaded = Vec::new();
    let policy_ref = font_policy.as_ref();
    let mut label = |commands: &mut Commands,
                     stores: &mut Stores,
                     parent: Entity,
                     frame: &str,
                     value: &str|
     -> Result<(Entity, crate::menu_text::TextStyle, Handle<Font>), String> {
        let style = crate::menu_text::render_style(&fdf, frame)?;
        let font = font_for(request, &skin, &style, stores, &mut loaded)?;
        let line = crate::campaign_script_dialogs::label(commands, parent, value, &style, &font)?;
        apply_loading_font_policy(commands, line, &style, policy_ref);
        Ok((line, style, font))
    };
    match &request.kind {
        LoadingKind::Campaign { text, .. } => {
            let stack = text_stack(&fdf, &TEXT_STACK)?;
            let column = commands
                .spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        right: pct(stack.right, FRAME_W),
                        top: pct(stack.top, FRAME_H),
                        width: pct(stack.width, FRAME_W),
                        flex_direction: FlexDirection::Column,
                        ..default()
                    },
                    ChildOf(root),
                ))
                .id();
            for ((frame, value), gap) in TEXT_STACK
                .iter()
                .zip([&text.title, &text.subtitle, &text.text])
                .zip(&stack.gaps)
            {
                let holder = commands
                    .spawn((
                        Node {
                            width: percent(100),
                            margin: UiRect::top(pct(*gap, FRAME_H)),
                            ..default()
                        },
                        ChildOf(column),
                    ))
                    .id();
                if value.is_empty() {
                    continue;
                }
                if let Err(error) = label(commands, stores, holder, frame, value) {
                    warn!("loading screen {frame} refused: {error}");
                }
            }
        }
        LoadingKind::Melee(melee) => {
            for item in build_melee_panel(
                commands,
                &fdf,
                &strings,
                melee,
                &request.resolver,
                stores,
                root,
                &mut handles,
            )? {
                if let Err(error) = label(commands, stores, item.holder, item.frame, &item.value) {
                    warn!("loading screen {} refused: {error}", item.frame);
                }
            }
        }
    }
    let (dx, dy) = bar_text_offset(&fdf)?;
    let bar_text = commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                left: pct(dx, FRAME_W),
                bottom: pct(dy, FRAME_H),
                width: percent(100),
                justify_content: JustifyContent::Center,
                ..default()
            },
            ChildOf(root),
        ))
        .id();
    let key = KEY_LOADING;
    let value =
        global_string(&strings, key).ok_or_else(|| format!("{STRINGS_PATH}: missing {key}"))?;
    global_string(&strings, KEY_PRESS)
        .ok_or_else(|| format!("{STRINGS_PATH}: missing {KEY_PRESS}"))?;
    global_string(&strings, KEY_WAITING)
        .ok_or_else(|| format!("{STRINGS_PATH}: missing {KEY_WAITING}"))?;
    let (line, bar_style, bar_font) = {
        let style = crate::menu_text::render_style(&fdf, BAR_TEXT)?;
        let font = font_for(request, &skin, &style, stores, &mut loaded)?;
        let line = bar_label(commands, bar_text, &value, &style, &font, policy_ref)?;
        (line, style, font)
    };
    let fonts = loaded.into_iter().map(|(_, handle)| handle).collect();
    Ok(Built {
        root,
        models,
        cameras: [bars, model_camera, ui_camera],
        handles,
        fonts,
        bar_text,
        bar_style,
        bar_font,
        font_policy,
        strings,
        shown: Phase::Loading,
        label: line,
    })
}

#[derive(bevy::ecs::system::SystemParam)]
struct ViewStores<'w> {
    meshes: ResMut<'w, Assets<Mesh>>,
    materials: ResMut<'w, Assets<MenuMaterial>>,
    images: ResMut<'w, Assets<Image>>,
    fonts: ResMut<'w, Assets<Font>>,
}

#[cfg(feature = "test-fixtures")]
#[derive(Resource)]
struct CaptureExtent(UVec2);

fn sync_view(
    mut commands: Commands,
    mut loading: ResMut<CampaignLoading>,
    mut view: ResMut<LoadingView>,
    mut stores: ViewStores,
    windows: Query<&Window>,
    launcher: Option<Res<crate::launch_gui::Launcher>>,
    #[cfg(feature = "test-fixtures")] capture_extent: Option<Res<CaptureExtent>>,
) {
    let mut s = Stores {
        meshes: &mut stores.meshes,
        materials: &mut stores.materials,
        images: &mut stores.images,
        fonts: &mut stores.fonts,
    };
    let wanted = loading.shown().then(|| loading.generation());
    if (view.generation != loading.generation() || wanted.is_none())
        && let Some(built) = view.built.take()
    {
        teardown(
            &mut commands,
            built,
            s.meshes,
            s.materials,
            s.images,
            s.fonts,
        );
    }
    let (Some(generation), Some(request)) = (wanted, loading.request().cloned()) else {
        return;
    };
    if view.built.is_none() && view.generation != generation {
        // Zero-size (minimized) or absent window: wait for a real extent
        // instead of building the screen into a 1×1 viewport. Generation
        // is only consumed once `build` succeeds or definitively refuses.
        let window = windows
            .single()
            .ok()
            .map(|w| UVec2::new(w.physical_width(), w.physical_height()))
            .filter(|size| size.min_element() > 0);
        #[cfg(feature = "test-fixtures")]
        let window = window.or_else(|| capture_extent.map(|e| e.0));
        let Some(window) = window else {
            return;
        };
        view.generation = generation;
        let install = launcher
            .as_deref()
            .and_then(crate::launch_gui::selected_install);
        let font_policy =
            match crate::menu_lighting::with_client_image(install.as_deref(), |source, image| {
                pcx_play::font_pair_policy::PairPolicy::read(
                    image,
                    pcx_play::scripts::AssetIdentity {
                        source: source.into(),
                        edition: "selected campaign client".into(),
                        version: "reviewed Legacy 1.29.2.9231 loading screen font image".into(),
                    },
                )
                .map(Arc::new)
            }) {
                Ok(policy) => Some(policy),
                Err(error) => {
                    warn!("loading screen font policy unavailable: {error}");
                    None
                }
            };
        match build(&mut commands, &request, window, &mut s, font_policy) {
            Ok(built) => view.built = Some(built),
            Err(error) => {
                warn!("campaign loading screen refused: {error}");
                loading.cancel();
            }
        }
        return;
    }
    // The bar text follows the phase.
    if let Some(built) = view.built.as_mut()
        && built.shown != loading.phase()
    {
        let key = match loading.phase() {
            Phase::AwaitKey => KEY_PRESS,
            Phase::WaitingForPeers => KEY_WAITING,
            _ => KEY_LOADING,
        };
        if let Some(value) = global_string(&built.strings, key) {
            commands.entity(built.label).despawn();
            match bar_label(
                &mut commands,
                built.bar_text,
                &value,
                &built.bar_style,
                &built.bar_font,
                built.font_policy.as_ref(),
            ) {
                Ok(line) => built.label = line,
                Err(error) => warn!("loading screen bar text refused: {error}"),
            }
        }
        built.shown = loading.phase();
    }
}

fn fit_cameras(windows: Query<&Window>, mut cameras: Query<&mut Camera, With<LoadingCamera>>) {
    let Ok(window) = windows.single() else {
        return;
    };
    let full = UVec2::new(window.physical_width(), window.physical_height());
    // Zero-size drawable (minimized): keep the last valid viewport.
    let Some(desired) = crate::launch_gui::frame_viewport(full) else {
        return;
    };
    for mut camera in &mut cameras {
        // The black bar camera is the only one without a viewport and is left alone.
        let Some(current) = camera.viewport.as_ref() else {
            continue;
        };
        if (current.physical_position, current.physical_size)
            != (desired.physical_position, desired.physical_size)
        {
            camera.viewport = Some(desired.clone());
        }
    }
}

fn drive_bar(
    loading: Res<CampaignLoading>,
    mut states: Query<&mut ScoreBackgroundState>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<MenuMaterial>>,
    mut visibility: Query<&mut Visibility>,
) {
    if !loading.shown() {
        return;
    }
    let fraction = loading.fraction();
    for mut state in &mut states {
        if !state.driven {
            continue;
        }
        let frame = bar_frame(state.interval, fraction);
        let elapsed = u64::from(frame - state.interval[0]);
        campaign_score_model::pose(
            &mut state,
            frame,
            elapsed,
            &mut meshes,
            &mut materials,
            &mut visibility,
        );
    }
}

/// Builds the screen in a bare world, for tests of original assets.
#[cfg(all(feature = "test-fixtures", not(target_arch = "wasm32")))]
#[cfg(test)]
pub(crate) mod harness {
    use super::*;
    use bevy::ecs::system::RunSystemOnce;

    /// What a built screen shows.
    pub(crate) struct Shown {
        /// Every text run, in spawn order.
        pub texts: Vec<String>,
        /// Poses of the bar at the start, middle and end of its progress.
        pub bar_frames: Vec<u32>,
    }

    /// Render the screen for `request` at `stages` reached stages to a 1280x960 offscreen
    /// target on a Vulkan adapter, and write it as a binary PPM to `out`. No window is
    /// opened. The target holds the menu working channels (`Rgba8Unorm`, numeric
    /// source bytes, no filmic transform), the same colour space the menu captures
    /// are qualified in. When `PCX_LOADING_REFERENCE_PPM` names a reference PPM of
    /// the same dimensions, the capture is also compared against it and the
    /// channel-wise difference is logged; the reference stays a local file and
    /// is never committed.
    pub(crate) fn capture(
        request: LoadingRequest,
        stages: usize,
        out: &std::path::Path,
    ) -> Result<(), String> {
        use bevy::{
            asset::AssetPlugin,
            camera::RenderTarget,
            render::{
                RenderPlugin,
                gpu_readback::{Readback, ReadbackComplete},
                render_resource::{PollType, TextureFormat, TextureUsages},
                renderer::RenderDevice,
                settings::{Backends, RenderCreation, WgpuSettings},
            },
            window::ExitCondition,
            winit::WinitPlugin,
        };
        const WIDTH: u32 = 1280;
        const HEIGHT: u32 = 960;
        const FRAMES: usize = 160;
        const READ_AT: usize = 110;
        #[derive(Resource, Default)]
        struct Shot(Vec<u8>);
        let mut app = App::new();
        app.add_plugins(
            DefaultPlugins
                .set(WindowPlugin {
                    primary_window: None,
                    exit_condition: ExitCondition::DontExit,
                    ..default()
                })
                .set(AssetPlugin {
                    file_path: concat!(env!("CARGO_MANIFEST_DIR"), "/assets").into(),
                    ..default()
                })
                .set(RenderPlugin {
                    synchronous_pipeline_compilation: true,
                    render_creation: RenderCreation::Automatic(Box::new(WgpuSettings {
                        backends: Some(Backends::VULKAN),
                        ..default()
                    })),
                    ..default()
                })
                .disable::<WinitPlugin>()
                .disable::<bevy::log::LogPlugin>()
                .disable::<bevy::audio::AudioPlugin>(),
        )
        .add_plugins(crate::menu_composition::MenuCompositionPlugin)
        .add_plugins(crate::mainmenu_scene::ParticleMaterialPlugin)
        .add_plugins(MaterialPlugin::<MenuMaterial>::default())
        .init_resource::<crate::button_actions::ButtonActions>()
        .init_resource::<LoadingView>()
        .init_resource::<Shot>();
        crate::glue_menu::install(&mut app);
        app.add_systems(
            Update,
            (
                sync_view,
                drive_bar,
                campaign_score_model::animate_backgrounds,
            )
                .chain(),
        );
        let mut loading = CampaignLoading::default();
        loading.begin(
            request,
            &peacecraft3::map_requests::MapRequests::default(),
            None,
            false,
        );
        app.insert_resource(loading);
        app.insert_resource(CaptureExtent(UVec2::new(WIDTH, HEIGHT)));
        app.finish();
        app.cleanup();
        app.update();
        app.update();
        let mut image = Image::new_target_texture(WIDTH, HEIGHT, TextureFormat::Rgba8Unorm, None);
        image.texture_descriptor.usage |= TextureUsages::COPY_SRC;
        let target = app.world_mut().resource_mut::<Assets<Image>>().add(image);
        let cameras: Vec<Entity> = {
            let world = app.world_mut();
            let mut query = world.query_filtered::<Entity, With<LoadingCamera>>();
            query.iter(world).collect()
        };
        if cameras.len() != 3 {
            return Err(format!("{} loading cameras, expected 3", cameras.len()));
        }
        for camera in cameras {
            let mut entity = app.world_mut().entity_mut(camera);
            entity.insert(RenderTarget::Image(target.clone().into()));
            if let Some(mut camera) = entity.get_mut::<Camera>() {
                camera.viewport = None;
            }
        }
        for frame in 0..FRAMES {
            let signals = [
                peacecraft3::campaign_loading::Signals {
                    admitted: true,
                    ..Default::default()
                },
                peacecraft3::campaign_loading::Signals {
                    admitted: true,
                    prepared: true,
                    ..Default::default()
                },
                peacecraft3::campaign_loading::Signals {
                    admitted: true,
                    prepared: true,
                    published: true,
                    ..Default::default()
                },
            ];
            if let Some(reached) = stages.checked_sub(1).and_then(|i| signals.get(i)) {
                app.world_mut()
                    .resource_mut::<CampaignLoading>()
                    .observe(*reached);
            }
            if frame == READ_AT {
                app.world_mut()
                    .spawn(Readback::texture(target.clone()))
                    .observe(|event: On<ReadbackComplete>, mut shot: ResMut<Shot>| {
                        shot.0.clone_from(&event.data);
                    });
            }
            app.update();
            app.world()
                .resource::<RenderDevice>()
                .wgpu_device()
                .poll(PollType::Wait {
                    submission_index: None,
                    timeout: Some(std::time::Duration::from_secs(10)),
                })
                .map_err(|e| e.to_string())?;
        }
        let data = &app.world().resource::<Shot>().0;
        let (width, height) = (WIDTH as usize, HEIGHT as usize);
        if data.is_empty() || !data.len().is_multiple_of(height) {
            return Err(format!("readback returned {} bytes", data.len()));
        }
        let stride = data.len() / height;
        let mut ppm = format!("P6\n{WIDTH} {HEIGHT}\n255\n").into_bytes();
        for row in data.chunks(stride).take(height) {
            for pixel in row[..width * 4].chunks(4) {
                ppm.extend_from_slice(&pixel[..3]);
            }
        }
        std::fs::write(out, ppm).map_err(|e| e.to_string())?;
        if let Some(reference) = std::env::var_os("PCX_LOADING_REFERENCE_PPM") {
            let mut raw = Vec::with_capacity(width * height * 4);
            for row in data.chunks(stride).take(height) {
                raw.extend_from_slice(&row[..width * 4]);
            }
            match compare_against(&raw, std::path::Path::new(&reference)) {
                Ok(compared) => warn!(
                    "loading capture compared against {}: mean_abs={:.3} max_abs={} differing={:.4}",
                    std::path::Path::new(&reference).display(),
                    compared.mean_abs,
                    compared.max_abs,
                    compared.differing,
                ),
                Err(error) => warn!("loading capture comparison refused: {error}"),
            }
        }
        Ok(())
    }

    /// Compare a working-space `Rgba8` capture against a binary-PPM reference of
    /// the same dimensions. The reference must already live in the menu working
    /// channels; converting an original-client screenshot into those channels is
    /// the caller's documented step, not something this helper invents.
    pub(crate) fn compare_against(
        capture: &[u8],
        reference: &std::path::Path,
    ) -> Result<pcx_play::campaign_loading::ImageComparison, String> {
        let bytes = std::fs::read(reference).map_err(|e| format!("{reference:?}: {e}"))?;
        let pixels = parse_p6(&bytes)?;
        pcx_play::campaign_loading::compare_images(capture, &pixels).map_err(|e| e.to_owned())
    }

    /// Read a binary PPM (`P6`, 255 max, no comments) into packed `Rgba8`.
    fn parse_p6(bytes: &[u8]) -> Result<Vec<u8>, String> {
        let mut fields = Vec::with_capacity(3);
        let mut start = 0;
        for _ in 0..3 {
            let end = bytes[start..]
                .iter()
                .position(|b| *b == b'\n')
                .ok_or("reference: truncated header")?;
            fields.push(&bytes[start..start + end]);
            start += end + 1;
        }
        let [magic, dims, max] = fields[..] else {
            return Err("reference: truncated header".into());
        };
        if magic != b"P6" || max != b"255" {
            return Err("reference: not a binary PPM with max 255".into());
        }
        let dims = std::str::from_utf8(dims).map_err(|_| "reference: bad dimensions")?;
        let (width, height) = dims
            .split_once(' ')
            .and_then(|(w, h)| Some((w.parse::<usize>().ok()?, h.parse::<usize>().ok()?)))
            .ok_or("reference: bad dimensions")?;
        let pixels = &bytes[start..];
        if pixels.len() != width * height * 3 {
            return Err("reference: pixel length does not match its dimensions".into());
        }
        let mut out = Vec::with_capacity(width * height * 4);
        for rgb in pixels.chunks(3) {
            out.extend_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
        }
        Ok(out)
    }

    /// Build, label and pose the screen for `request` without a GPU or window.
    pub(crate) fn show(request: LoadingRequest) -> Result<Shown, String> {
        let mut world = World::new();
        world.init_resource::<Assets<Mesh>>();
        world.init_resource::<Assets<MenuMaterial>>();
        world.init_resource::<Assets<Image>>();
        world.init_resource::<Assets<Font>>();
        let request = Arc::new(request);
        world
            .run_system_once({
                let request = Arc::clone(&request);
                move |mut commands: Commands, mut stores: ViewStores| {
                    let mut s = Stores {
                        meshes: &mut stores.meshes,
                        materials: &mut stores.materials,
                        images: &mut stores.images,
                        fonts: &mut stores.fonts,
                    };
                    build(&mut commands, &request, UVec2::new(1280, 960), &mut s, None).map(|_| ())
                }
            })
            .map_err(|e| e.to_string())??;
        let mut texts = world.query::<&TextSpan>();
        let texts = texts.iter(&world).map(|span| span.0.clone()).collect();
        let mut states = world.query::<&ScoreBackgroundState>();
        let driven: Vec<_> = states.iter(&world).filter(|s| s.driven).collect();
        let [bar] = driven[..] else {
            return Err(format!("{} driven backgrounds, expected 1", driven.len()));
        };
        let bar_frames = [0.0, 0.5, 1.0]
            .into_iter()
            .map(|fraction| bar_frame(bar.interval, fraction))
            .collect();
        Ok(Shown { texts, bar_frames })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FDF: &str = r#"
Frame "FRAME" "Loading" {
    SetAllPoints,
}
Frame "SPRITE" "LoadingBar" {
    SetPoint BOTTOMLEFT, "Loading", BOTTOMLEFT, 0.01, 0.0025,
}
Frame "TEXT" "LoadingBarText" {
    SetPoint BOTTOM, "Loading", BOTTOM, 0.02, 0.057,
}
Frame "TEXT" "LoadingTitleText" {
    Width 0.36,
    SetPoint TOPRIGHT, "Loading", TOPRIGHT, -0.025, -0.295,
}
Frame "TEXT" "LoadingSubtitleText" {
    Width 0.36,
    SetPoint TOP, "LoadingTitleText", BOTTOM, 0.0, -0.003,
}
Frame "TEXT" "LoadingText" {
    Width 0.36,
    SetPoint TOP, "LoadingSubtitleText", BOTTOM, 0.0, -0.01,
}
"#;

    fn fdf(text: &str) -> Fdf {
        let mut fdf = Fdf::default();
        fdf.parse_into(text).unwrap();
        fdf
    }

    #[test]
    fn the_text_column_is_read_from_the_anchors() {
        let stack = text_stack(&fdf(FDF), &TEXT_STACK).unwrap();
        assert!((stack.right - 0.025).abs() < 1e-6);
        assert!((stack.top - 0.295).abs() < 1e-6);
        assert_eq!(stack.width, 0.36);
        assert_eq!(stack.gaps.len(), 3);
        assert_eq!(stack.gaps[0], 0.0);
        assert!((stack.gaps[1] - 0.003).abs() < 1e-6);
        assert!((stack.gaps[2] - 0.01).abs() < 1e-6);
    }

    #[test]
    fn an_anchor_or_width_the_column_cannot_express_refuses() {
        let narrower = FDF.replace(
            "Width 0.36,\n    SetPoint TOP, \"LoadingTitleText\"",
            "Width 0.2,\n    SetPoint TOP, \"LoadingTitleText\"",
        );
        assert_ne!(narrower, FDF);
        assert!(text_stack(&fdf(&narrower), &TEXT_STACK).is_err());
        let offset = FDF.replace("BOTTOM, 0.0, -0.003", "BOTTOM, 0.01, -0.003");
        assert!(text_stack(&fdf(&offset), &TEXT_STACK).is_err());
        let moved = FDF.replace(
            "TOPRIGHT, \"Loading\", TOPRIGHT",
            "TOPLEFT, \"Loading\", TOPLEFT",
        );
        assert!(text_stack(&fdf(&moved), &TEXT_STACK).is_err());
    }

    #[test]
    fn the_bar_and_its_text_sit_where_their_anchors_put_them() {
        let f = fdf(FDF);
        let root = f.rect(ROOT, (0.8, 0.6)).unwrap();
        let (x, y) = bar_origin(&f, root).unwrap();
        assert!((x - 0.01).abs() < 1e-6 && (y - 0.0025).abs() < 1e-6);
        assert_eq!(bar_text_offset(&f).unwrap(), (0.02, 0.057));
        let moved = FDF.replace("BOTTOMLEFT, 0.01", "BOTTOMRIGHT, 0.01");
        assert!(bar_origin(&fdf(&moved), root).is_err());
    }

    #[test]
    fn the_bar_pose_follows_its_fraction_and_never_leaves_the_sequence() {
        assert_eq!(bar_frame([3333, 26800], 0.0), 3333);
        assert_eq!(bar_frame([3333, 26800], 1.0), 26800);
        assert_eq!(bar_frame([0, 1000], 0.25), 250);
        assert_eq!(bar_frame([0, 1000], 7.0), 1000);
        assert_eq!(bar_frame([40, 40], 0.5), 40);
    }
}
