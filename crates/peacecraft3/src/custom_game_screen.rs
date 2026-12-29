//! Custom Game (`Skirmish`) screen UI wiring bounded map discovery and
//! admission from [`peacecraft3::custom_game`] into the authored FDF list
//! control.
//!
//! Geometry, labels, colors and fonts come strictly from the supplied
//! `Skirmish.fdf` (and `UI\war3skins.txt` when an install is selected). When
//! no recipe, no authored list control, or no maps are present, the screen
//! refuses gracefully via `Navigation::notice` instead of inventing fallback
//! coordinates, defaults, or map entries.

use std::path::{Path, PathBuf};

use bevy::input::mouse::MouseWheel;
use bevy::input_focus::{FocusCause, InputFocus, InputFocusVisible};
use bevy::picking::hover::Hovered;
use bevy::prelude::*;
use bevy::ui::InteractionDisabled;
use bevy::ui_widgets::Button;
use peacecraft3::browser_configuration::{ConfigurationInbox, Poll};
use peacecraft3::custom_game::{self, Discovery, DiscoveryBudget, SkirmishMap};
use peacecraft3::map_requests::MapRequestSet;

use crate::fdf::{Fdf, Rect};
use crate::launch::GameMode;
use crate::menu_screens::{Navigation, Screen};

// Caller-owned discovery policy ceilings (not original asset values).
const MAX_CUSTOM_MAPS: usize = 256;
const MAX_INVENTORY_ENTRIES: usize = pcx_play::install_source::MAX_LISTED_PATHS;
const MAX_BYTES_PER_MAP: u64 = pcx_play::install_source::MAX_ASSET_BYTES as u64;
const LAUNCH_BUTTON_FRAME: &str = "PlayGameButton";
const MAP_LIST_CONTAINER_FRAME: &str = "MapListContainer";
const MAP_LIST_BOX_FDF: &str = r"UI\FrameDef\Glue\MapListBox.fdf";
const MAP_LIST_BOX_FRAME: &str = "MapListBox";

#[derive(Debug, Clone, PartialEq, Eq)]
struct PanelSignature {
    install: Option<PathBuf>,
    mode: GameMode,
    list_frame: Option<String>,
    map_count: usize,
}

#[derive(Component, Clone, Copy)]
struct RowColors {
    normal: Color,
    highlight: Color,
}

/// Runtime state for the Custom Game (`Skirmish`) map list and launch flow.
#[derive(Resource, Default)]
pub(crate) struct CustomGameState {
    /// Install and mode the cached discovery ran for.
    discovered_for: Option<(PathBuf, GameMode)>,
    pub discovery: Option<Discovery>,
    pub selected: Option<usize>,
    launch_button: Option<String>,
    built_for: Option<PanelSignature>,
    row_font: Option<Handle<Font>>,
    /// In-flight configuration inbox request id and revision.
    pending: Option<(u32, u64)>,
    revision: u64,
    pub error: Option<String>,
}

impl CustomGameState {
    pub(crate) fn maps(&self) -> &[SkirmishMap] {
        self.discovery
            .as_ref()
            .map_or(&[], |discovery| discovery.maps.as_slice())
    }

    pub(crate) fn selected_map(&self) -> Option<&SkirmishMap> {
        self.selected.and_then(|index| self.maps().get(index))
    }

    fn next_revision(&mut self) -> u64 {
        self.revision = self.revision.wrapping_add(1);
        self.revision
    }
}

#[derive(Component)]
pub(crate) struct CustomGamePanel;

#[derive(Component)]
pub(crate) struct CustomGameListViewport;

#[derive(Component)]
pub(crate) struct CustomGameListScroller;

#[derive(Component, Default)]
pub(crate) struct CustomGameScrollState {
    viewport_size: Vec2,
    inverse_scale: f32,
}

#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SkirmishMapRow(pub usize);

#[derive(Component)]
pub(crate) struct SelectedSkirmishMapRow;

#[derive(Component)]
pub(crate) struct SkirmishLaunchButton;

#[derive(Component)]
struct CustomGameScrollTrack {
    inc_h: f32,
    dec_h: f32,
    thumb_h: f32,
    bar_h: f32,
}

#[derive(Component)]
struct CustomGameScrollThumb;

pub(crate) fn install(app: &mut App) {
    app.init_resource::<CustomGameState>()
        .add_systems(
            Update,
            (
                discover_maps,
                render_custom_game_panel,
                select_map_by_pointer,
                select_map_by_keyboard,
                sync_selected_row,
                sync_launch_button,
                map_list_scroll,
                sync_map_list_scrollbar,
                launch_selected,
            )
                .chain()
                .run_if(crate::button_actions::input_allowed)
                .run_if(crate::launch_gui::campaign_is_hidden)
                .before(MapRequestSet::Deliver)
                .before(crate::button_actions::clear),
        )
        .add_systems(Update, acknowledge_launch.before(MapRequestSet::Deliver));
}

/// Bounded cycle-safe traversal of `root`'s descendants in file order.
fn descendants(fdf: &Fdf, root: &str) -> Result<Vec<String>, String> {
    let start = fdf
        .frame(root)
        .ok_or_else(|| format!("Skirmish FDF is missing root frame {root:?}"))?;
    let mut out = Vec::new();
    let mut pending: Vec<String> = start.children.iter().rev().cloned().collect();
    let mut remaining = fdf.frames().len();
    while let Some(name) = pending.pop() {
        if remaining == 0 {
            return Err(format!(
                "Skirmish FDF child traversal exceeded parsed frame count at {name:?}"
            ));
        }
        remaining -= 1;
        let frame = fdf
            .frame(&name)
            .ok_or_else(|| format!("Skirmish FDF references unknown frame {name:?}"))?;
        out.push(name);
        pending.extend(frame.children.iter().rev().cloned());
    }
    Ok(out)
}

/// Locate the authored map list control or container inside `Screen::Skirmish`'s FDF root.
///
/// Legacy `Skirmish.fdf` authors no `LISTBOX`/`GLUELISTBOX`: it declares the plain
/// `FRAME` container `"MapListContainer"`, into which `CSkirmish` (`0x55bfa3..0x55bfce`)
/// instantiates `MapListBox.fdf`. Accepts an authored `LISTBOX`/`GLUELISTBOX` first
/// (or refuses when multiple exist without a unique `"map"` match), then falls back
/// to `"MapListContainer"` when it is an authored `FRAME` under `root`.
pub(crate) fn find_map_list_frame(fdf: &Fdf, root: &str) -> Result<String, String> {
    let names = descendants(fdf, root)?;
    let lists: Vec<String> = names
        .iter()
        .filter(|name| {
            fdf.frame(name)
                .is_some_and(|frame| matches!(frame.kind.as_str(), "LISTBOX" | "GLUELISTBOX"))
        })
        .cloned()
        .collect();
    match lists.as_slice() {
        [] => {
            if names.iter().any(|name| {
                name == MAP_LIST_CONTAINER_FRAME
                    && fdf.frame(name).is_some_and(|frame| frame.kind == "FRAME")
            }) {
                Ok(MAP_LIST_CONTAINER_FRAME.to_owned())
            } else {
                Err(format!(
                    "Skirmish FDF has no authored LISTBOX/GLUELISTBOX control under {root:?}"
                ))
            }
        }
        [single] => Ok(single.clone()),
        many => {
            let map_named: Vec<&String> = many
                .iter()
                .filter(|name| name.to_ascii_lowercase().contains("map"))
                .collect();
            match map_named.as_slice() {
                [single] => Ok((*single).clone()),
                _ => Err(format!(
                    "Skirmish FDF has ambiguous list controls under {root:?}: {}",
                    many.join(", ")
                )),
            }
        }
    }
}

/// Loads `UI\FrameDef\Glue\MapListBox.fdf` layered over `StandardTemplates.fdf`
/// so the map list panel receives the authored backdrop (`0x55bfa3..0x55bfce`).
fn load_map_list_box_fdf(install: Option<&Path>) -> Option<Fdf> {
    let install = install?;
    let templates_bytes =
        crate::mainmenu::art_bytes(Some(install), crate::mainmenu::STANDARD_TEMPLATES_FDF)?;
    let box_bytes = crate::mainmenu::art_bytes(Some(install), MAP_LIST_BOX_FDF)?;
    let templates = std::str::from_utf8(&templates_bytes).ok()?;
    let box_fdf = std::str::from_utf8(&box_bytes).ok()?;
    let mut fdf = Fdf::default();
    fdf.parse_into(templates).ok()?;
    fdf.parse_into(box_fdf).ok()?;
    fdf.frame(MAP_LIST_BOX_FRAME)?;
    Some(fdf)
}

fn map_list_inset(fdf: &Fdf) -> f32 {
    fdf.string(MAP_LIST_BOX_FRAME, "ControlBackdrop")
        .and_then(|backdrop| {
            fdf.numbers(&backdrop, "BackdropBackgroundInsets")
                .ok()
                .flatten()
        })
        .and_then(|values| match values.as_slice() {
            [a, b, c, d] if a == b && b == c && c == d && a.is_finite() && *a >= 0.0 => Some(*a),
            _ => None,
        })
        .unwrap_or(0.0)
}

/// Locate the authored launch button frame (`PlayGameButton`) if present under `root`.
pub(crate) fn find_launch_button(fdf: &Fdf, root: &str) -> Result<Option<String>, String> {
    let names = descendants(fdf, root)?;
    Ok(names.into_iter().find(|name| {
        name == LAUNCH_BUTTON_FRAME
            && fdf.frame(name).is_some_and(|frame| {
                matches!(
                    frame.kind.as_str(),
                    "GLUETEXTBUTTON" | "GLUEBUTTON" | "TEXTBUTTON" | "BUTTON"
                )
            })
    }))
}

fn discovery_budget() -> Result<DiscoveryBudget, String> {
    DiscoveryBudget::with_inventory(MAX_CUSTOM_MAPS, MAX_INVENTORY_ENTRIES, MAX_BYTES_PER_MAP)
        .map_err(|error| error.to_string())
}

fn display_label(map: &SkirmishMap) -> &str {
    if map.name.is_empty() {
        map.asset_path.as_str()
    } else {
        map.name.as_str()
    }
}

fn discovery_notice(discovery: &Discovery) -> Option<String> {
    if discovery.maps.is_empty() {
        if discovery.truncated {
            return Some(format!(
                "Custom Game: no valid maps found within discovery budget ({} examined, {} skipped).",
                discovery.examined,
                discovery.skipped.len()
            ));
        }
        return Some(format!(
            "Custom Game: no valid .w3m/.w3x maps found ({} skipped).",
            discovery.skipped.len()
        ));
    }
    if discovery.truncated {
        return match discovery.unexamined {
            Some(left) => Some(format!(
                "Custom Game: showing {} maps ({} unexamined beyond budget, {} skipped).",
                discovery.stored,
                left,
                discovery.skipped.len()
            )),
            None => Some(format!(
                "Custom Game: showing {} maps (inventory budget reached; remainder unknown, {} skipped).",
                discovery.stored,
                discovery.skipped.len()
            )),
        };
    }
    None
}

fn keyboard_step(current: Option<usize>, len: usize, down: bool) -> Option<usize> {
    if len == 0 {
        return None;
    }
    Some(match (current, down) {
        (None, true) => 0,
        (None, false) => len - 1,
        (Some(index), true) => (index + 1).min(len - 1),
        (Some(index), false) => index.saturating_sub(1),
    })
}

fn launch_button_enabled(has_recipe: bool, selected: Option<usize>, pending: bool) -> bool {
    has_recipe && selected.is_some() && !pending
}

fn discover_maps(
    launcher: Res<crate::launch_gui::Launcher>,
    chapters: Res<crate::native_campaign::Chapters>,
    mut navigation: ResMut<Navigation>,
    mut state: ResMut<CustomGameState>,
) {
    if navigation.screen != Screen::Skirmish {
        return;
    }
    let dir = crate::launch_gui::selected_install(&launcher);
    let Some(recipe) = chapters.recipe_for(&launcher) else {
        if state.discovered_for.take().is_some() || state.discovery.take().is_some() {
            state.selected = None;
        }
        if chapters.is_reading() {
            return;
        }
        let message = chapters
            .error
            .clone()
            .unwrap_or_else(|| "no admitted source recipe for custom game maps".into());
        state.error = Some(message.clone());
        navigation.notice = format!("Custom Game: {message}");
        return;
    };
    let dir = dir.expect("recipe_for checked selected install");
    let key = (dir, launcher.mode());
    if state.discovered_for.as_ref() == Some(&key) {
        return;
    }
    let result = recipe
        .base_resolver()
        .map_err(|error| error.to_string())
        .and_then(|resolver| {
            let budget = discovery_budget()?;
            Ok(custom_game::discover_custom_maps(&resolver, &budget))
        });
    state.discovered_for = Some(key);
    match result {
        Ok(discovery) => {
            if let Some(selected) = state.selected
                && selected >= discovery.maps.len()
            {
                state.selected = None;
            }
            if let Some(notice) = discovery_notice(&discovery) {
                navigation.notice = notice;
            }
            state.error = None;
            state.discovery = Some(discovery);
        }
        Err(error) => {
            state.discovery = None;
            state.selected = None;
            state.error = Some(error.clone());
            navigation.notice = format!("Custom Game: {error}");
        }
    }
}

#[derive(Clone)]
struct RowStyle {
    font: Handle<Font>,
    font_size: bevy::text::FontSize,
    normal: Color,
    highlight: Color,
    shadow: TextShadow,
    shadow_offset: Vec2,
    layout: TextLayout,
    line_height: bevy::text::LineHeight,
    row_height_vh: f32,
}

fn find_style_frame(fdf: &Fdf, list_frame: &str) -> Option<String> {
    if crate::menu_text::render_style(fdf, list_frame).is_ok() {
        return Some(list_frame.to_owned());
    }
    for key in ["ControlText", "ListBoxItemTemplate", "ItemTemplate"] {
        if let Some(name) = fdf.string(list_frame, key)
            && crate::menu_text::render_style(fdf, &name).is_ok()
        {
            return Some(name);
        }
    }
    if let Ok(children) = descendants(fdf, list_frame)
        && let Some(name) = children
            .into_iter()
            .find(|name| crate::menu_text::render_style(fdf, name).is_ok())
    {
        return Some(name);
    }
    if crate::menu_text::render_style(fdf, "StandardButtonTextTemplate").is_ok() {
        return Some("StandardButtonTextTemplate".to_owned());
    }
    None
}

fn row_style(
    install: Option<&Path>,
    fdf: &Fdf,
    list_frame: &str,
    fonts: &mut Assets<Font>,
) -> Result<RowStyle, String> {
    let style_frame = find_style_frame(fdf, list_frame)
        .ok_or_else(|| format!("Custom Game: no authored text style for {list_frame:?}"))?;
    let style = crate::menu_text::render_style(fdf, &style_frame)
        .map_err(|error| format!("Custom Game style {style_frame:?}: {error}"))?;
    let install = install.ok_or_else(|| "no selected install for custom game fonts".to_string())?;
    let skin_bytes = crate::mainmenu::art_bytes(Some(install), crate::mainmenu::SKIN_TABLE)
        .ok_or_else(|| "missing menu skin table".to_string())?;
    let skin = std::str::from_utf8(&skin_bytes).map_err(|error| error.to_string())?;
    let binding = crate::mainmenu::menu_font_file(skin, &style.font)
        .map_err(|error| format!("custom game font {:?}: {error}", style.font))?;
    let served = crate::mainmenu::served_font_name(&binding.file)
        .ok_or_else(|| format!("custom game font has no served name: {:?}", binding.file))?;
    let bytes = crate::mainmenu::art_bytes_named(Some(install), &binding.file, &served)
        .ok_or_else(|| format!("custom game font bytes unavailable: {:?}", binding.file))?;
    let handle = fonts.add(Font::from_bytes(bytes));
    let color = |rgba: [f32; 4]| Color::srgba(rgba[0], rgba[1], rgba[2], rgba[3]);
    let justify_h = match style.justify_h {
        crate::menu_text::JustifyH::Left => bevy::text::Justify::Left,
        crate::menu_text::JustifyH::Center => bevy::text::Justify::Center,
        crate::menu_text::JustifyH::Right => bevy::text::Justify::Right,
    };
    let row_height_vh = style.height / crate::mainmenu::FRAME_H * 100.0;
    if !row_height_vh.is_finite() || row_height_vh <= 0.0 {
        return Err(format!(
            "Custom Game style {style_frame:?}: non-positive font height"
        ));
    }
    Ok(RowStyle {
        font: handle,
        font_size: bevy::text::FontSize::Vh(row_height_vh),
        normal: color(style.colour),
        highlight: color(style.highlight),
        shadow: TextShadow {
            offset: Vec2::ZERO,
            color: color(style.shadow_colour),
        },
        shadow_offset: Vec2::from(style.shadow_offset),
        layout: TextLayout::new(justify_h, bevy::text::LineBreak::NoWrap),
        line_height: bevy::text::LineHeight::RelativeToFont(1.0),
        row_height_vh,
    })
}

fn rect_to_node(rect: Rect) -> Node {
    let left_pct = rect.left / crate::mainmenu::FRAME_W * 100.0;
    let top_pct = (crate::mainmenu::FRAME_H - rect.top()) / crate::mainmenu::FRAME_H * 100.0;
    let width_pct = rect.width / crate::mainmenu::FRAME_W * 100.0;
    let height_vh = rect.height / crate::mainmenu::FRAME_H * 100.0;
    Node {
        position_type: PositionType::Absolute,
        left: Val::Percent(left_pct),
        top: Val::Percent(top_pct),
        width: Val::Percent(width_pct),
        height: Val::Vh(height_vh),
        overflow: Overflow::clip(),
        ..default()
    }
}

fn map_list_scrollbar_width(fdf: &Fdf) -> f32 {
    fdf.width("MapListScrollBar")
        .or_else(|_| fdf.width("StandardScrollBarTemplate"))
        .ok()
        .filter(|w| w.is_finite() && *w >= 0.0)
        .unwrap_or(0.0)
}

/// Spawns the authored `MapListScrollBar` (`StandardScrollBarTemplate`) track,
/// up/down arrow buttons, and proportional-travel knob on the right edge of `viewport`.
fn spawn_map_list_scrollbar(commands: &mut Commands, viewport: Entity, fdf: &Fdf, rect: Rect) {
    let bar_frame = if fdf.frame("MapListScrollBar").is_some() {
        "MapListScrollBar"
    } else if fdf.frame("StandardScrollBarTemplate").is_some() {
        "StandardScrollBarTemplate"
    } else {
        return;
    };
    let bar_w = match fdf.width(bar_frame) {
        Ok(w) if w.is_finite() && w > 0.0 => w,
        _ => return,
    };
    let bar_h = rect.height;
    if !bar_h.is_finite() || bar_h <= 0.0 || !rect.width.is_finite() || rect.width <= 0.0 {
        return;
    }
    let part_size = |key: &str| -> Option<(String, Vec2)> {
        let name = fdf.string(bar_frame, key)?;
        let w = fdf.width(&name).ok()?;
        let h = fdf.height(&name).ok()?;
        (w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0).then_some((name, Vec2::new(w, h)))
    };
    let inc = part_size("ScrollBarIncButtonFrame");
    let dec = part_size("ScrollBarDecButtonFrame");
    let thumb = part_size("SliderThumbButtonFrame");
    let inc_h = inc.as_ref().map_or(0.0, |(_, s)| s.y);
    let dec_h = dec.as_ref().map_or(0.0, |(_, s)| s.y);
    let thumb_h = thumb.as_ref().map_or(0.0, |(_, s)| s.y);
    let track = commands
        .spawn((
            CustomGameScrollTrack {
                inc_h,
                dec_h,
                thumb_h,
                bar_h,
            },
            ZIndex(2),
            Pickable::IGNORE,
            Node {
                position_type: PositionType::Absolute,
                right: Val::Percent(0.0),
                top: Val::Percent(0.0),
                width: Val::Percent(bar_w / rect.width * 100.0),
                height: Val::Percent(100.0),
                ..default()
            },
        ))
        .id();
    commands.entity(viewport).add_child(track);
    if let Err(error) =
        crate::glue_menu::decorate_setting(commands, track, fdf, bar_frame, Vec2::new(bar_w, bar_h))
    {
        warn!("Custom Game {bar_frame} track: {error}");
    }
    let spawn_part =
        |commands: &mut Commands, name: &str, size: Vec2, top: Val, bottom: Val, is_thumb: bool| {
            let mut entity = commands.spawn((
                ZIndex(3),
                Pickable::IGNORE,
                Node {
                    position_type: PositionType::Absolute,
                    left: Val::Percent(((bar_w - size.x) * 0.5).max(0.0) / bar_w * 100.0),
                    top,
                    bottom,
                    width: Val::Percent(size.x / bar_w * 100.0),
                    height: Val::Percent(size.y / bar_h * 100.0),
                    ..default()
                },
            ));
            if is_thumb {
                entity.insert(CustomGameScrollThumb);
            }
            let id = entity.id();
            commands.entity(track).add_child(id);
            if let Err(error) = crate::glue_menu::decorate_setting(commands, id, fdf, name, size) {
                warn!("Custom Game {name}: {error}");
            }
        };
    if let Some((name, size)) = inc {
        spawn_part(commands, &name, size, Val::Percent(0.0), Val::Auto, false);
    }
    if let Some((name, size)) = dec {
        spawn_part(commands, &name, size, Val::Auto, Val::Percent(0.0), false);
    }
    if let Some((name, size)) = thumb {
        spawn_part(
            commands,
            &name,
            size,
            Val::Percent(inc_h / bar_h * 100.0),
            Val::Auto,
            true,
        );
    }
}

fn sync_map_list_scrollbar(
    scrollers: Query<(&ScrollPosition, &ComputedNode), With<CustomGameListScroller>>,
    tracks: Query<&CustomGameScrollTrack>,
    mut thumbs: Query<(&ChildOf, &mut Node), With<CustomGameScrollThumb>>,
) {
    let Ok((scroll, node)) = scrollers.single() else {
        return;
    };
    if !node.inverse_scale_factor().is_finite()
        || node.inverse_scale_factor() <= 0.0
        || !node.size().is_finite()
        || !node.content_size().is_finite()
    {
        return;
    }
    let max = ((node.content_size().y - node.size().y) * node.inverse_scale_factor()).max(0.0);
    let fraction = if max > 0.0 {
        (scroll.0.y / max).clamp(0.0, 1.0)
    } else {
        0.0
    };
    for (parent, mut thumb_node) in &mut thumbs {
        let Ok(track) = tracks.get(parent.parent()) else {
            continue;
        };
        let travel = (track.bar_h - track.inc_h - track.dec_h - track.thumb_h).max(0.0);
        let top = Val::Percent((track.inc_h + fraction * travel) / track.bar_h * 100.0);
        if thumb_node.top != top {
            thumb_node.top = top;
        }
    }
}

fn build_list_panel(
    commands: &mut Commands,
    panel: Entity,
    rect: Rect,
    maps: &[SkirmishMap],
    selected: Option<usize>,
    style: Option<&RowStyle>,
    backdrop_fdf: Option<&Fdf>,
) {
    commands.entity(panel).despawn_related::<Children>();
    let viewport = commands
        .spawn((CustomGameListViewport, Pickable::IGNORE, rect_to_node(rect)))
        .id();
    commands.entity(panel).add_child(viewport);
    let mut inset = 0.0;
    let mut scrollbar_width = 0.0;
    if let Some(fdf) = backdrop_fdf {
        inset = map_list_inset(fdf);
        scrollbar_width = map_list_scrollbar_width(fdf);
        if let Err(error) = crate::glue_menu::decorate_setting(
            commands,
            viewport,
            fdf,
            MAP_LIST_BOX_FRAME,
            Vec2::new(rect.width, rect.height),
        ) {
            warn!("Custom Game {MAP_LIST_BOX_FRAME} backdrop: {error}");
            inset = 0.0;
        }
        spawn_map_list_scrollbar(commands, viewport, fdf, rect);
    }
    let inset_x = Val::Percent(inset / crate::mainmenu::FRAME_W * 100.0);
    let inset_right = Val::Percent((inset + scrollbar_width) / crate::mainmenu::FRAME_W * 100.0);
    let inset_y = Val::Vh(inset / crate::mainmenu::FRAME_H * 100.0);
    let scroller = commands
        .spawn((
            CustomGameListScroller,
            CustomGameScrollState::default(),
            Hovered::default(),
            ScrollPosition::default(),
            ZIndex(1),
            Node {
                position_type: PositionType::Absolute,
                left: inset_x,
                right: inset_right,
                top: inset_y,
                bottom: inset_y,
                overflow: Overflow::scroll_y(),
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::Stretch,
                ..default()
            },
        ))
        .id();
    commands.entity(viewport).add_child(scroller);
    for (index, map) in maps.iter().enumerate() {
        let is_selected = selected == Some(index);
        let row_node = match style {
            Some(style) => Node {
                width: Val::Percent(100.0),
                min_height: Val::Vh(style.row_height_vh),
                flex_shrink: 0.0,
                ..default()
            },
            None => Node {
                width: Val::Percent(100.0),
                flex_shrink: 0.0,
                ..default()
            },
        };
        let mut row = commands.spawn((
            Button,
            Hovered::default(),
            SkirmishMapRow(index),
            crate::menu_screens::CampaignAction,
            bevy::input_focus::tab_navigation::TabIndex(i32::try_from(index).unwrap_or(i32::MAX)),
            row_node,
            Name::new(display_label(map).to_owned()),
        ));
        if is_selected {
            row.insert(SelectedSkirmishMapRow);
        }
        let row_id = row.id();
        commands.entity(scroller).add_child(row_id);
        let label = display_label(map).to_owned();
        let text_entity = match style {
            Some(style) => commands
                .spawn((
                    Text::new(label),
                    TextFont {
                        font: bevy::text::FontSource::Handle(style.font.clone()),
                        font_size: style.font_size,
                        ..default()
                    },
                    TextColor(if is_selected {
                        style.highlight
                    } else {
                        style.normal
                    }),
                    RowColors {
                        normal: style.normal,
                        highlight: style.highlight,
                    },
                    style.shadow,
                    crate::glue_menu::FrameShadow(style.shadow_offset),
                    style.layout,
                    style.line_height,
                    Pickable::IGNORE,
                ))
                .id(),
            None => commands.spawn((Text::new(label), Pickable::IGNORE)).id(),
        };
        commands.entity(row_id).add_child(text_entity);
    }
}

fn sync_selected_row(
    mut commands: Commands,
    state: Res<CustomGameState>,
    rows: Query<(
        Entity,
        &SkirmishMapRow,
        Has<SelectedSkirmishMapRow>,
        Option<&Children>,
    )>,
    mut texts: Query<(&mut TextColor, &RowColors)>,
) {
    for (entity, row, is_marked, children) in &rows {
        let should_select = state.selected == Some(row.0);
        if should_select && !is_marked {
            commands.entity(entity).insert(SelectedSkirmishMapRow);
        } else if !should_select && is_marked {
            commands.entity(entity).remove::<SelectedSkirmishMapRow>();
        }
        if let Some(children) = children {
            for child in children.iter() {
                if let Ok((mut color, colors)) = texts.get_mut(child) {
                    color.0 = if should_select {
                        colors.highlight
                    } else {
                        colors.normal
                    };
                }
            }
        }
    }
}

fn reanchor_list_focus(world: &mut World, panel: Entity, selected: Option<usize>) {
    let preserve = world
        .get_resource::<InputFocus>()
        .and_then(|focus| focus.get())
        .is_some_and(|focused| {
            world.get_entity(focused).is_ok() && world.get::<SkirmishMapRow>(focused).is_some()
        });
    if preserve {
        return;
    }
    let mut stack = vec![panel];
    let mut first = None;
    let mut preferred = None;
    while let Some(entity) = stack.pop() {
        if let Some(row) = world.get::<SkirmishMapRow>(entity) {
            if selected == Some(row.0) {
                preferred = Some(entity);
            }
            if first.is_none() {
                first = Some(entity);
            }
        }
        if let Some(children) = world.get::<Children>(entity) {
            stack.extend(children.iter());
        }
    }
    if let Some(target) = preferred.or(first)
        && let Some(mut focus) = world.get_resource_mut::<InputFocus>()
    {
        focus.set(target, FocusCause::Auto);
    }
}

#[allow(
    clippy::too_many_arguments,
    reason = "Bevy system querying UI layer, cache, launcher, fonts and state"
)]
fn render_custom_game_panel(
    mut commands: Commands,
    launcher: Res<crate::launch_gui::Launcher>,
    mut navigation: ResMut<Navigation>,
    cache: Option<Res<crate::launch_gui::MenuArtCache>>,
    mut state: ResMut<CustomGameState>,
    mut fonts: ResMut<Assets<Font>>,
    layers: Query<Entity, With<crate::launch_gui::MenuLayer>>,
    panels: Query<Entity, With<CustomGamePanel>>,
) {
    if navigation.screen != Screen::Skirmish {
        state.launch_button = None;
        if let Some(font) = state.row_font.take() {
            fonts.remove(font.id());
        }
        if state.built_for.take().is_some() {
            for panel in &panels {
                commands.entity(panel).despawn();
            }
        }
        return;
    }
    let dir = crate::launch_gui::selected_install(&launcher);
    let cached_fdf = cache.as_ref().and_then(|cache| cache.fdf.as_ref());
    let loaded_fdf;
    let fdf = if let Some(fdf) = cached_fdf {
        fdf
    } else if let Some(dir_ref) = dir.as_deref() {
        loaded_fdf = match crate::launch_gui::read_screen_fdf(Some(dir_ref), Screen::Skirmish) {
            Ok((fdf, _)) => fdf,
            Err(error) => {
                let message = format!("Custom Game: {error}");
                state.error = Some(message.clone());
                navigation.notice = message;
                return;
            }
        };
        &loaded_fdf
    } else {
        return;
    };
    state.launch_button = match find_launch_button(fdf, Screen::Skirmish.root()) {
        Ok(name) => name,
        Err(error) => {
            state.error = Some(error.clone());
            navigation.notice = error;
            return;
        }
    };
    let list_frame = match find_map_list_frame(fdf, Screen::Skirmish.root()) {
        Ok(name) => name,
        Err(error) => {
            if state.built_for.as_ref().map(|sig| &sig.list_frame) != Some(&None) {
                for panel in &panels {
                    commands.entity(panel).despawn();
                }
                if let Some(font) = state.row_font.take() {
                    fonts.remove(font.id());
                }
                state.built_for = Some(PanelSignature {
                    install: dir,
                    mode: launcher.mode(),
                    list_frame: None,
                    map_count: state.maps().len(),
                });
                state.error = Some(error.clone());
                navigation.notice = error;
            }
            return;
        }
    };
    let map_count = state.maps().len();
    let signature = PanelSignature {
        install: dir.clone(),
        mode: launcher.mode(),
        list_frame: Some(list_frame.clone()),
        map_count,
    };
    if state.built_for.as_ref() == Some(&signature) {
        return;
    }
    let rect = match fdf.rect(
        &list_frame,
        (crate::mainmenu::FRAME_W, crate::mainmenu::FRAME_H),
    ) {
        Ok(rect) => rect,
        Err(error) => {
            let message = format!("Custom Game list {list_frame:?}: {error}");
            state.error = Some(message.clone());
            navigation.notice = message;
            return;
        }
    };
    let style = row_style(dir.as_deref(), fdf, &list_frame, &mut fonts);
    if let Err(error) = &style
        && state.error.is_none()
    {
        navigation.notice = error.clone();
    }
    let panel = if let Ok(panel) = panels.single() {
        panel
    } else {
        let Ok(layer) = layers.single() else {
            return;
        };
        let panel = commands
            .spawn((
                Node {
                    position_type: PositionType::Absolute,
                    width: Val::Percent(100.0),
                    height: Val::Percent(100.0),
                    ..default()
                },
                CustomGamePanel,
                Pickable::IGNORE,
            ))
            .id();
        commands.entity(layer).add_child(panel);
        panel
    };
    if let Some(old_font) = state.row_font.take() {
        fonts.remove(old_font.id());
    }
    if let Ok(style) = &style {
        state.row_font = Some(style.font.clone());
    }
    let backdrop_fdf = if list_frame == MAP_LIST_CONTAINER_FRAME {
        load_map_list_box_fdf(dir.as_deref())
    } else {
        None
    };
    build_list_panel(
        &mut commands,
        panel,
        rect,
        state.maps(),
        state.selected,
        style.as_ref().ok(),
        backdrop_fdf.as_ref(),
    );
    let selected = state.selected;
    commands.queue(move |world: &mut World| {
        reanchor_list_focus(world, panel, selected);
    });
    state.built_for = Some(signature);
}

fn sync_launch_button(
    mut commands: Commands,
    navigation: Res<Navigation>,
    launcher: Res<crate::launch_gui::Launcher>,
    chapters: Res<crate::native_campaign::Chapters>,
    state: Res<CustomGameState>,
    buttons: Query<(
        Entity,
        &crate::glue_menu::GlueButton,
        Option<&SkirmishLaunchButton>,
        Has<InteractionDisabled>,
    )>,
) {
    if navigation.screen != Screen::Skirmish {
        return;
    }
    let Some(target_frame) = state.launch_button.as_deref() else {
        return;
    };
    let enabled = launch_button_enabled(
        chapters.recipe_for(&launcher).is_some(),
        state.selected,
        state.pending.is_some(),
    );
    for (entity, button, tagged, disabled) in &buttons {
        if button.frame != target_frame {
            continue;
        }
        if tagged.is_none() {
            commands
                .entity(entity)
                .insert((SkirmishLaunchButton, crate::menu_screens::CampaignAction));
        }
        if enabled && disabled {
            commands.entity(entity).remove::<InteractionDisabled>();
        } else if !enabled && !disabled {
            commands.entity(entity).insert(InteractionDisabled);
        }
    }
}

fn map_list_scroll(
    mut wheel: MessageReader<MouseWheel>,
    mut scrollers: Query<
        (
            Entity,
            &mut ScrollPosition,
            &Hovered,
            &Children,
            &mut CustomGameScrollState,
        ),
        With<CustomGameListScroller>,
    >,
    rows: Query<(Entity, &ChildOf, &Hovered), With<SkirmishMapRow>>,
    geometry: Query<(&ComputedNode, &UiGlobalTransform)>,
    focus: (Option<Res<InputFocus>>, Option<Res<InputFocusVisible>>),
) {
    let focused = focus.0.as_ref().and_then(|focus| focus.get());
    for event in wheel.read() {
        if !event.y.is_finite() {
            continue;
        }
        for (entity, mut scroll, hovered, children, _) in &mut scrollers {
            let hovering = hovered.get()
                || children
                    .iter()
                    .any(|child| rows.get(child).is_ok_and(|(_, _, h)| h.get()));
            if !hovering {
                continue;
            }
            let Ok((node, _)) = geometry.get(entity) else {
                continue;
            };
            let inv = node.inverse_scale_factor();
            if !inv.is_finite()
                || inv <= 0.0
                || !node.size().is_finite()
                || !node.content_size().is_finite()
            {
                continue;
            }
            let dy = match event.unit {
                bevy::input::mouse::MouseScrollUnit::Line => {
                    let Some(row) = children.iter().find_map(|child| geometry.get(child).ok())
                    else {
                        continue;
                    };
                    event.y * row.0.size().y * inv
                }
                bevy::input::mouse::MouseScrollUnit::Pixel => event.y * inv,
            };
            let max = ((node.content_size().y - node.size().y) * inv).max(0.0);
            if dy.is_finite() {
                scroll.0.y = (scroll.0.y - dy).clamp(0.0, max);
            }
        }
    }
    let Some(focused) = focused else {
        return;
    };
    if focus.1.is_some_and(|visible| !visible.0) {
        return;
    }
    let Ok((row_entity, parent, _)) = rows.get(focused) else {
        return;
    };
    let Ok((scroller_entity, mut scroll, _, _, mut state)) = scrollers.get_mut(parent.parent())
    else {
        return;
    };
    let Ok((viewport, viewport_transform)) = geometry.get(scroller_entity) else {
        return;
    };
    let Ok((row, row_transform)) = geometry.get(row_entity) else {
        return;
    };
    let inv = viewport.inverse_scale_factor();
    if !inv.is_finite() || inv <= 0.0 {
        return;
    }
    let current = (viewport.size(), inv);
    if state.viewport_size != current.0 || (state.inverse_scale - current.1).abs() > f32::EPSILON {
        state.viewport_size = current.0;
        state.inverse_scale = current.1;
    }
    let viewport_top = viewport_transform.affine().translation.y - viewport.size().y * 0.5;
    let viewport_bottom = viewport_top + viewport.size().y;
    let top = row_transform.affine().translation.y - row.size().y * 0.5;
    let bottom = top + row.size().y;
    let adjustment = if top < viewport_top {
        top - viewport_top
    } else if bottom > viewport_bottom {
        bottom - viewport_bottom
    } else {
        0.0
    };
    if adjustment != 0.0 {
        let max = ((viewport.content_size().y - viewport.size().y) * inv).max(0.0);
        scroll.0.y = (scroll.0.y + adjustment * inv).clamp(0.0, max);
    }
}

fn select_map_by_pointer(
    actions: Res<crate::button_actions::ButtonActions>,
    rows: Query<&SkirmishMapRow>,
    navigation: Res<Navigation>,
    mut state: ResMut<CustomGameState>,
) {
    if navigation.screen != Screen::Skirmish || navigation.transition_active {
        return;
    }
    for entity in &actions.entities {
        let Ok(row) = rows.get(*entity) else {
            continue;
        };
        if row.0 < state.maps().len() {
            state.selected = Some(row.0);
        }
    }
}

fn select_map_by_keyboard(
    keys: Option<Res<ButtonInput<KeyCode>>>,
    navigation: Res<Navigation>,
    mut state: ResMut<CustomGameState>,
    rows: Query<(Entity, &SkirmishMapRow)>,
    mut focus: Option<ResMut<InputFocus>>,
    mut focus_visible: Option<ResMut<InputFocusVisible>>,
) {
    if navigation.screen != Screen::Skirmish || navigation.transition_active {
        return;
    }
    let Some(keys) = keys else {
        return;
    };
    let down = keys.just_pressed(KeyCode::ArrowDown);
    let up = keys.just_pressed(KeyCode::ArrowUp);
    if down == up {
        return;
    }
    let len = state.maps().len();
    let Some(next) = keyboard_step(state.selected, len, down) else {
        return;
    };
    let focused_row = focus
        .as_deref()
        .and_then(|focus| focus.get())
        .is_some_and(|entity| rows.get(entity).is_ok());
    if !focused_row && state.selected.is_none() {
        return;
    }
    state.selected = Some(next);
    if let Some((entity, _)) = rows.iter().find(|(_, row)| row.0 == next)
        && let Some(focus) = focus.as_mut()
    {
        focus.set(entity, FocusCause::Auto);
        if let Some(visible) = focus_visible.as_mut() {
            visible.0 = true;
        }
    }
}

fn launch_selected(
    actions: Res<crate::button_actions::ButtonActions>,
    launch_buttons: Query<(), (With<SkirmishLaunchButton>, Without<InteractionDisabled>)>,
    launcher: Res<crate::launch_gui::Launcher>,
    chapters: Res<crate::native_campaign::Chapters>,
    inbox: Res<ConfigurationInbox>,
    mut navigation: ResMut<Navigation>,
    mut state: ResMut<CustomGameState>,
) {
    if navigation.screen != Screen::Skirmish || navigation.transition_active {
        return;
    }
    let triggered = actions
        .entities
        .iter()
        .any(|entity| launch_buttons.get(*entity).is_ok());
    if !triggered {
        return;
    }
    if state.pending.is_some() {
        return;
    }
    let Some(recipe) = chapters.recipe_for(&launcher).cloned() else {
        let message = "custom game launch requires an admitted source recipe".to_string();
        state.error = Some(message.clone());
        navigation.notice = format!("Custom Game: {message}");
        return;
    };
    let Some(map) = state.selected_map().cloned() else {
        let message = "select a map before launching".to_string();
        state.error = Some(message.clone());
        navigation.notice = format!("Custom Game: {message}");
        return;
    };
    let revision = state.next_revision();
    match custom_game::enqueue_selected(&inbox, recipe, &map, revision) {
        Ok(id) => {
            state.pending = Some((id, revision));
            state.error = None;
        }
        Err(error) => {
            state.error = Some(error.clone());
            navigation.notice = format!("Custom Game: {error}");
        }
    }
}

fn acknowledge_launch(
    inbox: Res<ConfigurationInbox>,
    mut navigation: ResMut<Navigation>,
    mut state: ResMut<CustomGameState>,
) {
    let Some((id, _)) = state.pending else {
        return;
    };
    match inbox.poll(id) {
        Ok(Poll::Pending) => {}
        Ok(Poll::Completed(outcome)) => {
            state.pending = None;
            if let Err(error) = outcome.result {
                let message = error.to_string();
                state.error = Some(message.clone());
                navigation.notice = format!("Custom Game: {message}");
            }
        }
        Err(error) => {
            state.pending = None;
            let message = error.to_string();
            state.error = Some(message.clone());
            navigation.notice = format!("Custom Game: {message}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::button_actions::ButtonActions;
    use bevy::ecs::system::RunSystemOnce;

    const SYNTHETIC_SKIRMISH_FDF: &str = r#"
Frame "FRAME" "Skirmish" {
    Width 0.8,
    Height 0.6,
    Frame "LISTBOX" "MapListBox" {
        Width 0.30,
        Height 0.40,
        SetPoint TOPLEFT, "Skirmish", TOPLEFT, 0.05, -0.08,
    }
    Frame "GLUETEXTBUTTON" "PlayGameButton" {
        Width 0.20,
        Height 0.05,
        SetPoint BOTTOMRIGHT, "Skirmish", BOTTOMRIGHT, -0.05, 0.05,
    }
}
"#;

    fn sample_maps() -> Vec<SkirmishMap> {
        vec![
            SkirmishMap {
                asset_path: "maps/scenario/(2)alpha.w3m".into(),
                name: "Alpha".into(),
                slots: 2,
            },
            SkirmishMap {
                asset_path: "maps/scenario/(4)untitled.w3m".into(),
                name: String::new(),
                slots: 4,
            },
            SkirmishMap {
                asset_path: "maps/scenario/(6)gamma.w3x".into(),
                name: "Gamma".into(),
                slots: 6,
            },
        ]
    }

    #[test]
    fn find_map_list_frame_selects_unique_listbox_and_refuses_missing_or_ambiguous() {
        let fdf = Fdf::parse(SYNTHETIC_SKIRMISH_FDF).unwrap();
        assert_eq!(find_map_list_frame(&fdf, "Skirmish").unwrap(), "MapListBox");
        assert_eq!(
            find_launch_button(&fdf, "Skirmish").unwrap(),
            Some("PlayGameButton".into())
        );

        let missing = Fdf::parse(
            "Frame \"FRAME\" \"Skirmish\" {\n\
                 Width 0.8,\n\
                 Height 0.6,\n\
             }\n",
        )
        .unwrap();
        assert!(find_map_list_frame(&missing, "Skirmish").is_err());

        let disambiguated = Fdf::parse(
            "Frame \"FRAME\" \"Skirmish\" {\n\
                 Width 0.8,\n\
                 Height 0.6,\n\
                 Frame \"LISTBOX\" \"PlayerListBox\" {\n\
                 }\n\
                 Frame \"GLUELISTBOX\" \"MapListBox\" {\n\
                 }\n\
             }\n",
        )
        .unwrap();
        assert_eq!(
            find_map_list_frame(&disambiguated, "Skirmish").unwrap(),
            "MapListBox"
        );

        let ambiguous = Fdf::parse(
            "Frame \"FRAME\" \"Skirmish\" {\n\
                 Width 0.8,\n\
                 Height 0.6,\n\
                 Frame \"LISTBOX\" \"LeftList\" {\n\
                 }\n\
                 Frame \"LISTBOX\" \"RightList\" {\n\
                 }\n\
             }\n",
        )
        .unwrap();
        assert!(find_map_list_frame(&ambiguous, "Skirmish").is_err());
    }

    #[test]
    fn find_map_list_frame_accepts_native_skirmish_map_list_container() {
        let native = Fdf::parse(
            "Frame \"FRAME\" \"Skirmish\" {\n\
                 Width 0.8,\n\
                 Height 0.6,\n\
                 Frame \"FRAME\" \"MapListContainer\" {\n\
                     Width 0.31675,\n\
                     Height 0.13375,\n\
                 }\n\
             }\n",
        )
        .unwrap();
        assert_eq!(
            find_map_list_frame(&native, "Skirmish").unwrap(),
            MAP_LIST_CONTAINER_FRAME
        );

        let wrong_kind = Fdf::parse(
            "Frame \"FRAME\" \"Skirmish\" {\n\
                 Frame \"TEXT\" \"MapListContainer\" {\n\
                 }\n\
             }\n",
        )
        .unwrap();
        assert!(find_map_list_frame(&wrong_kind, "Skirmish").is_err());
    }

    #[test]
    fn map_list_scrollbar_spawns_authored_parts_and_moves_thumb() {
        let fdf = Fdf::parse(
            "Frame \"SCROLLBAR\" \"MapListScrollBar\" {\n\
                 Width 0.0165,\n\
                 ScrollBarIncButtonFrame \"UpBtn\",\n\
                 ScrollBarDecButtonFrame \"DownBtn\",\n\
                 SliderThumbButtonFrame \"KnobBtn\",\n\
             }\n\
             Frame \"BUTTON\" \"UpBtn\" {\n\
                 Width 0.015,\n\
                 Height 0.015,\n\
             }\n\
             Frame \"BUTTON\" \"DownBtn\" {\n\
                 Width 0.015,\n\
                 Height 0.015,\n\
             }\n\
             Frame \"BUTTON\" \"KnobBtn\" {\n\
                 Width 0.01,\n\
                 Height 0.01,\n\
             }\n",
        )
        .unwrap();
        let rect = Rect {
            left: 0.0,
            bottom: 0.0,
            width: 0.30,
            height: 0.10,
        };
        let mut world = World::new();
        let viewport = world.spawn_empty().id();
        spawn_map_list_scrollbar(&mut world.commands(), viewport, &fdf, rect);
        world.flush();
        let track = world
            .query_filtered::<(Entity, &CustomGameScrollTrack), With<CustomGameScrollTrack>>()
            .single(&world)
            .unwrap()
            .1;
        assert_eq!(track.inc_h, 0.015);
        assert_eq!(track.dec_h, 0.015);
        assert_eq!(track.thumb_h, 0.01);
        assert_eq!(track.bar_h, 0.10);
        let node = ComputedNode {
            size: Vec2::new(100.0, 100.0),
            content_size: Vec2::new(100.0, 200.0),
            inverse_scale_factor: 1.0,
            ..Default::default()
        };
        world.spawn((
            CustomGameListScroller,
            ScrollPosition(Vec2::new(0.0, 50.0)),
            node,
        ));
        world.run_system_once(sync_map_list_scrollbar).unwrap();
        let thumb_node = world
            .query_filtered::<&Node, With<CustomGameScrollThumb>>()
            .single(&world)
            .unwrap();
        // fraction = 0.5, travel = 0.10 - 0.015 - 0.015 - 0.01 = 0.06, top = (0.015 + 0.03) / 0.10 = 45%.
        let Val::Percent(top) = thumb_node.top else {
            panic!("expected Percent thumb top, got {:?}", thumb_node.top);
        };
        assert!((top - 45.0).abs() < 0.01, "top={top}");
    }

    #[test]
    fn find_map_list_frame_refuses_cyclic_children() {
        let fdf = Fdf::parse(
            "Frame \"FRAME\" \"Skirmish\" {\n\
                 Frame \"FRAME\" \"A\" {\n\
                     Frame \"FRAME\" \"B\" {\n\
                         Frame \"FRAME\" \"A\" {\n\
                         }\n\
                     }\n\
                 }\n\
             }\n",
        )
        .unwrap();
        assert!(find_map_list_frame(&fdf, "Skirmish").is_err());
    }

    #[test]
    fn discovery_notice_reports_empty_skipped_and_truncated_states() {
        let empty = Discovery {
            maps: Vec::new(),
            skipped: vec![custom_game::DiscoverySkip {
                asset_path: "maps/bad.w3m".into(),
                error: "bad header".into(),
            }],
            examined: 1,
            read: 1,
            stored: 0,
            truncated: false,
            unexamined: Some(0),
            inventory_visited: 1,
            inventory_truncated: false,
        };
        let notice = discovery_notice(&empty).unwrap();
        assert!(notice.contains("no valid .w3m/.w3x maps found"));
        assert!(notice.contains("1 skipped"));

        let truncated_known = Discovery {
            maps: sample_maps(),
            skipped: Vec::new(),
            examined: 3,
            read: 3,
            stored: 3,
            truncated: true,
            unexamined: Some(2),
            inventory_visited: 5,
            inventory_truncated: false,
        };
        let notice = discovery_notice(&truncated_known).unwrap();
        assert!(notice.contains("2 unexamined beyond budget"));

        let truncated_unknown = Discovery {
            unexamined: None,
            inventory_truncated: true,
            ..truncated_known
        };
        assert!(
            discovery_notice(&truncated_unknown)
                .unwrap()
                .contains("remainder unknown")
        );
    }

    #[test]
    fn resolve_list_rect_uses_relative_authored_coordinates() {
        let fdf = Fdf::parse(SYNTHETIC_SKIRMISH_FDF).unwrap();
        let rect = fdf
            .rect(
                "MapListBox",
                (crate::mainmenu::FRAME_W, crate::mainmenu::FRAME_H),
            )
            .unwrap();
        let node = rect_to_node(rect);
        assert_eq!(node.position_type, PositionType::Absolute);
        assert!(matches!(node.left, Val::Percent(v) if (v - 6.25).abs() < 1e-4));
        assert!(matches!(node.width, Val::Percent(v) if (v - 37.5).abs() < 1e-4));
        assert!(matches!(node.height, Val::Vh(v) if (v - (0.40 / 0.60 * 100.0)).abs() < 1e-4));
    }

    #[test]
    fn keyboard_step_clamps_within_discovered_maps() {
        assert_eq!(keyboard_step(None, 0, true), None);
        assert_eq!(keyboard_step(None, 3, true), Some(0));
        assert_eq!(keyboard_step(None, 3, false), Some(2));
        assert_eq!(keyboard_step(Some(0), 3, false), Some(0));
        assert_eq!(keyboard_step(Some(0), 3, true), Some(1));
        assert_eq!(keyboard_step(Some(2), 3, true), Some(2));
    }

    #[test]
    fn launch_button_state_gates_on_selection_recipe_and_pending() {
        assert!(!launch_button_enabled(false, None, false));
        assert!(!launch_button_enabled(false, Some(0), false));
        assert!(!launch_button_enabled(true, None, false));
        assert!(!launch_button_enabled(true, Some(0), true));
        assert!(launch_button_enabled(true, Some(0), false));
    }

    #[test]
    fn panel_lists_maps_selects_via_pointer_and_keyboard_and_keeps_selection_on_refusal() {
        let mut app = App::new();
        app.insert_resource(Navigation {
            screen: Screen::Skirmish,
            ..default()
        });
        app.insert_resource(crate::launch_gui::Launcher::test_source(
            "/pcx-missing-install".into(),
            true,
        ));
        app.init_resource::<crate::native_campaign::Chapters>();
        app.insert_resource(ConfigurationInbox::default());
        app.insert_resource(ButtonActions::default());
        app.init_resource::<ButtonInput<KeyCode>>();
        app.init_resource::<InputFocus>();
        app.init_resource::<InputFocusVisible>();
        app.init_resource::<Assets<Font>>();
        let mut cache = crate::launch_gui::MenuArtCache::default();
        cache.fdf = Some(Fdf::parse(SYNTHETIC_SKIRMISH_FDF).unwrap());
        app.insert_resource(cache);
        app.insert_resource(CustomGameState {
            discovery: Some(Discovery {
                maps: sample_maps(),
                skipped: Vec::new(),
                examined: 3,
                read: 3,
                stored: 3,
                truncated: false,
                unexamined: Some(0),
                inventory_visited: 3,
                inventory_truncated: false,
            }),
            ..default()
        });
        let menu_layer = app.world_mut().spawn(crate::launch_gui::MenuLayer).id();
        let play_button = app
            .world_mut()
            .spawn((
                Button,
                crate::glue_menu::GlueButton {
                    frame: LAUNCH_BUTTON_FRAME.into(),
                    shortcut: None,
                    pushed_text_offset: None,
                },
            ))
            .id();
        let _ = menu_layer;

        app.world_mut()
            .run_system_once(render_custom_game_panel)
            .unwrap();
        app.world_mut().run_system_once(sync_launch_button).unwrap();

        let rows: Vec<(Entity, usize)> = app
            .world_mut()
            .query::<(Entity, &SkirmishMapRow)>()
            .iter(app.world())
            .map(|(entity, row)| (entity, row.0))
            .collect();
        assert_eq!(rows.len(), 3, "every discovered map must spawn a row");
        assert!(
            app.world()
                .entity(play_button)
                .contains::<InteractionDisabled>(),
            "launch button stays disabled with no recipe or selection"
        );
        // Empty authored title falls back to asset_path, never fabricated title.
        let untitled_entity = rows.iter().find(|(_, i)| *i == 1).unwrap().0;
        let untitled_name = app.world().get::<Name>(untitled_entity).unwrap().as_str();
        assert_eq!(untitled_name, "maps/scenario/(4)untitled.w3m");

        // Pointer click selects row 1 and marks it in place.
        app.world_mut().resource_mut::<ButtonActions>().entities = vec![untitled_entity];
        app.world_mut()
            .run_system_once(select_map_by_pointer)
            .unwrap();
        app.world_mut().run_system_once(sync_selected_row).unwrap();
        assert_eq!(app.world().resource::<CustomGameState>().selected, Some(1));
        assert!(
            app.world()
                .entity(untitled_entity)
                .contains::<SelectedSkirmishMapRow>()
        );

        // Keyboard ArrowDown moves selection, focus, and selected marker to row 2 without rebuild.
        app.world_mut()
            .resource_mut::<InputFocus>()
            .set(untitled_entity, FocusCause::Auto);
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::ArrowDown);
        app.world_mut()
            .run_system_once(select_map_by_keyboard)
            .unwrap();
        app.world_mut()
            .run_system_once(render_custom_game_panel)
            .unwrap();
        app.world_mut().run_system_once(sync_selected_row).unwrap();
        assert_eq!(app.world().resource::<CustomGameState>().selected, Some(2));
        let row2 = rows.iter().find(|(_, i)| *i == 2).unwrap().0;
        assert_eq!(app.world().resource::<InputFocus>().get(), Some(row2));
        assert!(
            !app.world()
                .entity(untitled_entity)
                .contains::<SelectedSkirmishMapRow>()
        );
        assert!(
            app.world()
                .entity(row2)
                .contains::<SelectedSkirmishMapRow>()
        );

        // Disabled launch button ignores clicks without raising a spurious error.
        app.world_mut().resource_mut::<ButtonActions>().entities = vec![play_button];
        app.world_mut().run_system_once(launch_selected).unwrap();
        assert_eq!(app.world().resource::<CustomGameState>().selected, Some(2));
        assert!(app.world().resource::<CustomGameState>().error.is_none());

        // Even if the button loses InteractionDisabled while no recipe is mounted,
        // launch_selected refuses gracefully and keeps selection.
        app.world_mut()
            .entity_mut(play_button)
            .remove::<InteractionDisabled>();
        app.world_mut().resource_mut::<ButtonActions>().entities = vec![play_button];
        app.world_mut().run_system_once(launch_selected).unwrap();
        assert_eq!(app.world().resource::<CustomGameState>().selected, Some(2));
        assert!(
            app.world()
                .resource::<CustomGameState>()
                .error
                .as_deref()
                .is_some_and(|e| e.contains("admitted source recipe"))
        );
    }

    #[test]
    fn render_panel_refuses_gracefully_without_listbox() {
        let mut app = App::new();
        app.insert_resource(Navigation {
            screen: Screen::Skirmish,
            ..default()
        });
        app.insert_resource(crate::launch_gui::Launcher::test_source(
            "/pcx-missing-install".into(),
            true,
        ));
        app.init_resource::<CustomGameState>();
        app.init_resource::<Assets<Font>>();
        let mut cache = crate::launch_gui::MenuArtCache::default();
        cache.fdf = Some(
            Fdf::parse(
                "Frame \"FRAME\" \"Skirmish\" {\n\
                     Width 0.8,\n\
                     Height 0.6,\n\
                 }\n",
            )
            .unwrap(),
        );
        app.insert_resource(cache);
        app.world_mut().spawn(crate::launch_gui::MenuLayer);
        app.world_mut()
            .run_system_once(render_custom_game_panel)
            .unwrap();
        assert!(
            app.world()
                .resource::<Navigation>()
                .notice
                .contains("no authored LISTBOX/GLUELISTBOX")
        );
        assert_eq!(
            app.world_mut()
                .query::<&SkirmishMapRow>()
                .iter(app.world())
                .count(),
            0
        );
    }

    #[test]
    fn wheel_scroll_derives_line_step_from_row_height_and_scales_pixels_by_inv() {
        use bevy::input::mouse::MouseScrollUnit;
        use bevy::input::touch::TouchPhase;
        const ROW_HEIGHT: f32 = 80.0;
        const INV: f32 = 0.5;
        let mut world = World::new();
        world.init_resource::<InputFocus>();
        world.init_resource::<InputFocusVisible>();
        world.init_resource::<Messages<MouseWheel>>();
        let scroller = world
            .commands()
            .spawn((
                CustomGameListScroller,
                CustomGameScrollState::default(),
                ScrollPosition::default(),
                Hovered(true),
                ComputedNode {
                    size: Vec2::new(200.0, 80.0),
                    content_size: Vec2::new(200.0, 4.0 * ROW_HEIGHT),
                    inverse_scale_factor: INV,
                    ..default()
                },
                UiGlobalTransform::from_xy(100.0, 100.0),
            ))
            .with_children(|parent| {
                for index in 0..4 {
                    parent.spawn((
                        SkirmishMapRow(index),
                        Hovered::default(),
                        ComputedNode {
                            size: Vec2::new(200.0, ROW_HEIGHT),
                            inverse_scale_factor: INV,
                            ..default()
                        },
                        UiGlobalTransform::from_xy(100.0, 100.0 + index as f32 * ROW_HEIGHT),
                    ));
                }
            })
            .id();
        world.flush();
        let system = world.register_system(map_list_scroll);

        // One line scrolls by row_height * inv (40.0), not a hardcoded pixel step.
        world.write_message(MouseWheel {
            unit: MouseScrollUnit::Line,
            x: 0.0,
            y: -1.0,
            window: Entity::PLACEHOLDER,
            phase: TouchPhase::Moved,
        });
        world.run_system(system).unwrap();
        assert_eq!(
            world.get::<ScrollPosition>(scroller).unwrap().0.y,
            ROW_HEIGHT * INV
        );

        // Pixel scroll scales by inverse_scale_factor (20.0 * 0.5 = 10.0).
        world.get_mut::<ScrollPosition>(scroller).unwrap().0.y = 0.0;
        world.resource_mut::<Messages<MouseWheel>>().clear();
        world.write_message(MouseWheel {
            unit: MouseScrollUnit::Pixel,
            x: 0.0,
            y: -20.0,
            window: Entity::PLACEHOLDER,
            phase: TouchPhase::Moved,
        });
        world.run_system(system).unwrap();
        assert_eq!(world.get::<ScrollPosition>(scroller).unwrap().0.y, 10.0);
    }

    #[test]
    fn leaving_skirmish_releases_row_font_without_growth() {
        let mut app = App::new();
        app.insert_resource(Navigation {
            screen: Screen::Skirmish,
            ..default()
        });
        app.insert_resource(crate::launch_gui::Launcher::test_source(
            "/pcx-missing-install".into(),
            true,
        ));
        let mut fonts = Assets::<Font>::default();
        let font = fonts.add(Font::from_bytes(vec![0]));
        app.insert_resource(fonts);
        let mut cache = crate::launch_gui::MenuArtCache::default();
        cache.fdf = Some(Fdf::parse(SYNTHETIC_SKIRMISH_FDF).unwrap());
        app.insert_resource(cache);
        app.insert_resource(CustomGameState {
            row_font: Some(font.clone()),
            discovery: Some(Discovery {
                maps: sample_maps(),
                skipped: Vec::new(),
                examined: 3,
                read: 3,
                stored: 3,
                truncated: false,
                unexamined: Some(0),
                inventory_visited: 3,
                inventory_truncated: false,
            }),
            ..default()
        });
        app.world_mut().spawn(crate::launch_gui::MenuLayer);
        app.world_mut()
            .run_system_once(render_custom_game_panel)
            .unwrap();
        let count_after_build = app.world().resource::<Assets<Font>>().len();
        // Repeated renders on unchanged signature do not allocate new font assets.
        for _ in 0..3 {
            app.world_mut()
                .run_system_once(render_custom_game_panel)
                .unwrap();
        }
        assert_eq!(
            app.world().resource::<Assets<Font>>().len(),
            count_after_build
        );
        // Leaving Skirmish releases the stored row_font handle.
        app.world_mut().resource_mut::<Navigation>().screen = Screen::Main;
        app.world_mut()
            .run_system_once(render_custom_game_panel)
            .unwrap();
        assert!(app.world().resource::<CustomGameState>().row_font.is_none());
        assert_eq!(app.world().resource::<Assets<Font>>().len(), 0);
    }
}
