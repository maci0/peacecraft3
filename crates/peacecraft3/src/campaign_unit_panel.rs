//! Selected-unit text projected from the canonical world onto the source console.
use crate::hud_render::{SourceTextBox as PanelTextFrame, default_font_record, source_bottom};
use crate::{
    campaign_hud::upper_buttons::{read, skin_file, source_image_sampler, text},
    fdf::Fdf,
    menu_skin::SkinTable,
    menu_text,
};
use bevy::{ecs::system::SystemParam, prelude::*};
use pcx_play::{
    inventory_layout::{Rect, Rules as InventoryRules},
    map_startup_host::MapStartupHost,
    playercolor_host::ObjectHost,
    scripts::{AssetIdentity, MapScripts},
    unit_panel_layout::Rules,
};
use peacecraft3::{
    browser_configuration::SelectedMapSources,
    campaign_camera::CampaignCamera,
    campaign_presentation::{CampaignInterface, CampaignPresentationSet},
    map_binding::AssetReceipt,
    map_requests::MapRequests,
    map_script_session::MapScriptSession,
};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Weak};

const MEMBER: &str = r"UI\FrameDef\UI\SimpleInfoPanel.fdf";
const STRINGS: &str = r"UI\FrameDef\InfoPanelStrings.fdf";
const GLOBAL_STRINGS: &str = r"UI\FrameDef\GlobalStrings.fdf";
const CONSOLE: &str = r"UI\FrameDef\UI\ConsoleUI.fdf";
#[derive(Resource, Default)]
pub(crate) struct UnitPanel {
    witness: Option<Weak<()>>,
    attempted: bool,
    root: Option<Entity>,
    parent: Option<Entity>,
    source: Option<Source>,
    view: Option<View>,
    name_cache: Option<((pcx_script::HandleId, u64), String, Option<String>)>,
    buff_images: HashMap<String, Handle<Image>>,
    failed_buff_images: HashSet<String>,
    pub last_error: Option<String>,
}
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct UnitPanelSet;
impl UnitPanel {
    pub(crate) fn portrait_binding(&self) -> Option<(&Rules, [f32; 2], Entity)> {
        let source = self.source.as_ref()?;
        Some((&source.rules, source.viewport, self.parent?))
    }
    pub(crate) fn receipt_count(&self) -> usize {
        self.source.as_ref().map_or(0, |s| s.receipts.len())
    }
}
#[derive(Component)]
struct PanelTextMetrics {
    font: Handle<Font>,
    error: Option<String>,
}

fn space_panel_text(
    mut roots: Query<(
        &mut PanelTextMetrics,
        &crate::hud_render::SourceFont,
        &ComputedUiRenderTargetInfo,
        &Children,
        &mut bevy::text::TextLayoutInfo,
        &mut Node,
    )>,
    spans: Query<&TextSpan>,
    fonts: Res<Assets<Font>>,
    mut state: ResMut<UnitPanel>,
) {
    for (mut binding, raster, target, children, mut layout, mut node) in &mut roots {
        if !layout.is_changed() {
            continue;
        }
        let result = (|| -> Result<(), String> {
            let Some(font) = fonts.get(&binding.font) else {
                return Ok(());
            };
            let text = children
                .iter()
                .filter_map(|child| spans.get(child).ok())
                .map(|span| span.0.as_str())
                .collect::<String>();
            if let Some(width) = crate::hud_render::space_source_line(
                raster,
                target,
                font,
                &text,
                layout.bypass_change_detection(),
            )? {
                let width = Val::Px(width / target.scale_factor());
                if node.width != width {
                    node.width = width;
                }
            }
            Ok(())
        })();
        binding.error = result.err();
    }
    let errors = roots
        .iter()
        .filter_map(|(binding, ..)| binding.error.as_deref())
        .collect::<Vec<_>>();
    if !errors.is_empty() {
        state.last_error = Some(errors.join("; "));
    }
}

struct Source {
    font_policy: Arc<pcx_play::font_pair_policy::PairPolicy>,
    class: ClassHeader,
    experience: ExperienceBar,
    rules: Rules,
    viewport: [f32; 2],
    info: Rect,
    console: String,
    title_style: menu_text::TextStyle,
    title_offset: [f32; 2],
    fonts: [Handle<Font>; 3],
    status_text: String,
    status_rect: Rect,
    stat_height: f32,
    stat_font: Handle<Font>,
    label_style: menu_text::TextStyle,
    value_style: menu_text::TextStyle,
    rows: StatRows,
    hero_icons: [Handle<Image>; 3],
    armor_icons: Vec<Handle<Image>>,
    damage_icons: Vec<Handle<Image>>,
    receipts: Vec<AssetReceipt>,
}
struct ExperienceBar {
    offset: [f32; 2],
    height: f32,
    width: f32,
    fill: Handle<Image>,
    border: Handle<Image>,
    fill_size: Vec2,
}
struct ClassHeader {
    frame: String,
    style: menu_text::TextStyle,
    offset: [f32; 2],
    format: [String; 3],
}
impl ClassHeader {
    fn text(&self, level: i32, name: &str) -> Result<String, String> {
        if level <= 0 {
            return Err("unit panel: invalid hero level".into());
        }
        let [prefix, middle, suffix] = &self.format;
        let text = format!("{prefix}{level}{middle}{name}{suffix}");
        crate::rich_text::parse(&text).map_err(|e| e.to_string())?;
        Ok(text)
    }
}
struct StatRows {
    damage_height: f32,
    icon: [f32; 4],
    label_at: [f32; 2],
    value_at: [f32; 2],
    damage: String,
    armor: String,
    hero_icon: [f32; 2],
    hero_height: f32,
    hero_text_x: f32,
    hero_top_y: f32,
    strength_at: [f32; 2],
    hero_value_at: [f32; 2],
    hero_step_at: [f32; 2],
    strength: String,
    agility: String,
    intellect: String,
}
#[derive(Clone, Debug, PartialEq)]
struct View {
    class: Option<String>,
    experience: Option<f32>,
    unit: pcx_script::HandleId,
    name: String,
    health: String,
    mana: String,
    colour: u32,
    damage: String,
    armor: String,
    armor_icon: usize,
    damage_icon: Option<usize>,
    strength: String,
    agility: String,
    intelligence: String,
    hero_icon: Option<u8>,
    buffs: Vec<([u8; 4], String)>,
}
#[derive(Component)]
struct PanelRoot;
#[derive(SystemParam)]
struct Inputs<'w, 's> {
    requests: Res<'w, MapRequests>,
    sources: Res<'w, SelectedMapSources>,
    camera: Res<'w, CampaignCamera>,
    launcher: Option<Res<'w, crate::launch_gui::Launcher>>,
    frames: Query<'w, 's, (Entity, &'static crate::hud_render::HudSourceAttachment)>,
}

pub(crate) fn install(app: &mut App) {
    crate::campaign_portrait::install(app);
    app.init_resource::<UnitPanel>()
        .add_systems(
            Update,
            project
                .in_set(UnitPanelSet)
                .after(crate::hud_render::HudRenderSet)
                .after(crate::campaign_input::CampaignInputSet)
                .before(CampaignPresentationSet),
        )
        .add_systems(
            PostUpdate,
            space_panel_text
                .after(bevy::ui::widget::text_system)
                .in_set(crate::hud_render::SourceTextMetricsSet),
        );
}
fn project(
    mut commands: Commands,
    mut state: ResMut<UnitPanel>,
    mut session: ResMut<MapScriptSession<MapStartupHost>>,
    inputs: Inputs,
    mut fonts: ResMut<Assets<Font>>,
    mut images: ResMut<Assets<Image>>,
    mut nodes: Query<&mut Node, With<PanelRoot>>,
) {
    let witness = session.session_witness();
    let same = match (&state.witness, &witness) {
        (Some(a), Some(b)) => Weak::ptr_eq(a, b),
        (None, None) => true,
        _ => false,
    };
    if !same {
        if let Some(root) = state.root {
            commands.entity(root).try_despawn();
        }
        if let Some(source) = state.source.take() {
            let stat = source.stat_font.id();
            let shared = source.fonts.iter().any(|font| font.id() == stat);
            for font in source.fonts {
                fonts.remove(font.id());
            }
            if !shared {
                fonts.remove(stat);
            }
            for image in [source.experience.fill, source.experience.border] {
                images.remove(image.id());
            }
            for image in source.armor_icons.into_iter().chain(source.damage_icons) {
                images.remove(image.id());
            }
            for image in source.hero_icons {
                images.remove(image.id());
            }
        }
        for (_, image) in state.buff_images.drain() {
            images.remove(image.id());
        }
        state.failed_buff_images.clear();
        *state = UnitPanel {
            witness,
            ..default()
        };
    }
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
    let Some(context) = session.context().cloned() else {
        return;
    };
    let Some(host) = session.host() else {
        return;
    };
    if !state.attempted {
        if !inputs.camera.active() {
            return;
        }
        state.attempted = true;
        let install = inputs
            .launcher
            .as_deref()
            .and_then(crate::launch_gui::selected_install);
        let result = crate::menu_lighting::with_client_image(install.as_deref(), |path, image| {
            let origin = AssetIdentity {
                source: path.into(),
                edition: "selected campaign client".into(),
                version: "Legacy 1.29.2.9231 unit panel".into(),
            };
            Ok((
                Rules::reviewed_legacy(image, origin.clone())?,
                InventoryRules::reviewed_legacy(image, origin.clone())?,
                Arc::new(pcx_play::font_pair_policy::PairPolicy::read(image, origin)?),
            ))
        })
        .and_then(|(rules, inventory, font_policy)| {
            load(
                &reader,
                rules,
                inventory,
                font_policy,
                host.objects()
                    .local_race_preference_constant()
                    .map_err(|e| e.to_string())?,
                &mut fonts,
                &mut images,
            )
        });
        match result {
            Ok(source) => state.source = Some(source),
            Err(error) => state.last_error = Some(error),
        }
    }
    let Some(source) = state.source.as_ref() else {
        return;
    };
    let mut found_parent = None;
    let mut ambiguous = false;
    for (e, a) in &inputs.frames {
        if a.frame == source.console
            && a.source_member == CONSOLE
            && a.receipt_path == bindings.receipts.map.path.as_str()
            && a.binding_revision == bindings.revision
        {
            if found_parent.is_some() {
                ambiguous = true;
                break;
            }
            found_parent = Some(e);
        }
    }
    let Some(parent) = found_parent.filter(|_| !ambiguous) else {
        state.last_error = Some("unit panel awaits receipt-bound ConsoleUI parent".into());
        return;
    };
    if state.parent != Some(parent) || state.root.is_none_or(|root| nodes.get(root).is_err()) {
        if let Some(root) = state.root {
            commands.entity(root).try_despawn();
        }
        let root = commands
            .spawn((
                surface(true),
                PanelRoot,
                CampaignInterface,
                Pickable::IGNORE,
            ))
            .id();
        commands.entity(parent).add_child(root);
        state.root = Some(root);
        state.parent = Some(parent);
        state.view = None;
    }
    let UnitPanel {
        source, name_cache, ..
    } = &mut *state;
    let source = source.as_ref().unwrap();
    let texture_filters = source.rules.texture_filters;
    let result = wanted(host.objects(), &context.scripts, source, name_cache);
    let root = state.root.unwrap();
    let mut desired = match result {
        Ok(view) => {
            state.last_error = None;
            view
        }
        Err(error) => {
            state.last_error = Some(error);
            None
        }
    };
    // The portrait updater refreshes its colour only when the displayed life pair changes.
    if let (Some(previous), Some(next)) = (&state.view, &mut desired)
        && previous.unit == next.unit
        && previous.health == next.health
    {
        next.colour = previous.colour;
    }
    let wanted_display = if inputs.camera.active() && desired.is_some() {
        Display::Flex
    } else {
        Display::None
    };
    if let Ok(mut node) = nodes.get_mut(root) {
        if node.display != wanted_display {
            node.display = wanted_display;
        }
    } else {
        commands
            .entity(root)
            .insert(surface(wanted_display == Display::Flex));
    }
    let mut buff_changed = false;
    if let Some(view) = &desired
        && !view.buffs.is_empty()
        && let Ok(sampler) = source_image_sampler(false, texture_filters)
    {
        let mut dummy_receipts = Vec::new();
        for (_, path) in &view.buffs {
            if state.buff_images.contains_key(path) || state.failed_buff_images.contains(path) {
                continue;
            }
            match ui_image(&reader, path, &sampler, &mut dummy_receipts, &mut images) {
                Ok(handle) => {
                    state.buff_images.insert(path.clone(), handle);
                    buff_changed = true;
                }
                Err(error) => {
                    warn!("unit panel buff icon {path:?}: {error}");
                    state.failed_buff_images.insert(path.clone());
                }
            }
        }
    }
    if desired != state.view || buff_changed {
        commands.entity(root).despawn_children();
        if let Some(view) = &desired {
            paint(
                &mut commands,
                root,
                state.source.as_ref().unwrap(),
                view,
                &state.buff_images,
            );
        }
        state.view = desired;
    }
}
fn surface(shown: bool) -> Node {
    Node {
        position_type: PositionType::Absolute,
        width: percent(100),
        height: percent(100),
        display: if shown { Display::Flex } else { Display::None },
        ..default()
    }
}
fn normalize(input: &str) -> Result<String, String> {
    let mut result = String::new();
    for (index, raw) in input.lines().enumerate() {
        let line = raw.split_once("//").map_or(raw, |(l, _)| l).trim();
        if let Some(rest) = line.strip_prefix("String ") {
            result.push_str(&format!("Frame \"TEXT\" {rest}\n"));
        } else if let Some(rest) = line.strip_prefix("Texture ") {
            if !rest.starts_with('"') {
                return Err("unit panel: unnamed texture".into());
            }
            result.push_str(&format!("Frame \"TEXTURE\" {rest}\n"));
        } else if line.starts_with("Layer \"") && line.ends_with('{') {
            result.push_str(&format!("Frame \"LAYER\" \"$UnitPanelLayer{index}\" {{\n"));
        } else if let Some(rest) = line.strip_prefix("Font ") {
            result.push_str(&format!("FrameFont {rest}\n"));
        } else {
            result.push_str(line);
            result.push('\n');
        }
    }
    Ok(result)
}

fn title_style(
    input: &str,
    frame: &str,
    name: &str,
) -> Result<(menu_text::TextStyle, [f32; 2]), String> {
    let fdf = Fdf::parse(&normalize(input)?).map_err(|e| e.to_string())?;
    if fdf.frames().iter().filter(|f| f.name == name).count() != 1
        || fdf.frames().iter().filter(|f| f.name == frame).count() != 1
    {
        return Err("unit panel: ambiguous detail frame/title".into());
    }
    let title = fdf
        .frame(name)
        .filter(|f| f.parent.as_deref() == Some(frame))
        .ok_or("unit panel: title is not in selected detail frame")?;
    if title.kind != "TEXT" {
        return Err("unit panel: title kind".into());
    }
    let anchor = fdf
        .record(name, "Anchor")
        .ok_or("unit panel: missing title anchor")?;
    let values = anchor.split(',').map(str::trim).collect::<Vec<_>>();
    let ["TOP", x, y] = values.as_slice() else {
        return Err("unit panel: unsupported title anchor".into());
    };
    let number = |value: &str| {
        value
            .parse::<f32>()
            .ok()
            .filter(|n| n.is_finite())
            .ok_or_else(|| "unit panel: title offset".to_string())
    };
    Ok((
        menu_text::render_style(&fdf, name)?,
        [number(x)?, number(y)?],
    ))
}
fn native_horizontal(value: u32) -> menu_text::JustifyH {
    match value {
        0 => menu_text::JustifyH::Left,
        1 => menu_text::JustifyH::Center,
        2 => menu_text::JustifyH::Right,
        _ => unreachable!("validated native horizontal enum"),
    }
}
fn vertical(value: u32) -> menu_text::JustifyV {
    match value {
        0 => menu_text::JustifyV::Top,
        1 => menu_text::JustifyV::Middle,
        2 => menu_text::JustifyV::Bottom,
        _ => unreachable!("validated native vertical enum"),
    }
}
fn horizontal(value: menu_text::JustifyH) -> bevy::text::Justify {
    match value {
        menu_text::JustifyH::Left => bevy::text::Justify::Left,
        menu_text::JustifyH::Center => bevy::text::Justify::Center,
        menu_text::JustifyH::Right => bevy::text::Justify::Right,
    }
}
fn simple_defaults(style: &mut menu_text::TextStyle, fdf: &Fdf, name: &str, defaults: [u32; 2]) {
    if fdf.record(name, "FontJustificationH").is_none() {
        style.justify_h = native_horizontal(defaults[0]);
    }
    if fdf.record(name, "FontJustificationV").is_none() {
        style.justify_v = vertical(defaults[1]);
    }
}

fn load(
    reader: &pcx_assets::Resolver,
    rules: Rules,
    inventory: InventoryRules,
    font_policy: Arc<pcx_play::font_pair_policy::PairPolicy>,
    race: Option<String>,
    fonts: &mut Assets<Font>,
    images: &mut Assets<Image>,
) -> Result<Source, String> {
    let mut receipts = Vec::new();
    let skin = SkinTable::parse(&text(reader, r"UI\war3skins.txt", &mut receipts)?)
        .map_err(|e| e.to_string())?;
    let sections = crate::campaign_hud::race_sections(&skin, race)?;
    let console = skin_file(&skin, &sections, &inventory.console_key)?;
    let member = text(reader, MEMBER, &mut receipts)?;
    let (mut title_style, title_offset) = title_style(&member, &rules.frame, &rules.title)?;
    let fdf = Fdf::parse(&normalize(&member)?).map_err(|e| e.to_string())?;
    for frame in fdf.frames() {
        if let Some(font) = fdf.record(&frame.name, "FrameFont") {
            default_font_record(
                &frame.name,
                &font,
                fdf.record(&frame.name, "FontFlags").as_deref(),
            )?;
        }
    }
    simple_defaults(
        &mut title_style,
        &fdf,
        &rules.title,
        rules.default_justification,
    );
    let strings = text(reader, STRINGS, &mut receipts)?;
    let globals = text(reader, GLOBAL_STRINGS, &mut receipts)?;
    let mut label_style = menu_text::render_style(&fdf, "SimpleInfoPanelLabelTextTemplate")?;
    let mut value_style = menu_text::render_style(&fdf, "SimpleInfoPanelValueTextTemplate")?;
    simple_defaults(
        &mut label_style,
        &fdf,
        "SimpleInfoPanelLabelTextTemplate",
        rules.default_justification,
    );
    simple_defaults(
        &mut value_style,
        &fdf,
        "SimpleInfoPanelValueTextTemplate",
        rules.default_justification,
    );
    if !value_style.font.eq_ignore_ascii_case(&label_style.font) {
        return Err("unit panel: stat value font".into());
    }
    let mut class = class_header(&fdf, &rules.frame, &rules.title, &globals)?;
    simple_defaults(
        &mut class.style,
        &fdf,
        &class.frame,
        rules.default_justification,
    );
    if !class.style.font.eq_ignore_ascii_case(&value_style.font) {
        return Err("unit panel: unsupported class font differs from value font".into());
    }
    let rows = stat_rows(&fdf, &strings, &globals)?;
    let info = inventory.info_panel();
    let status_rect = rules.status.rect(info)?;
    let status_text = menu_text::global_string(&strings, &rules.status.text)
        .or_else(|| menu_text::global_string(&globals, &rules.status.text))
        .filter(|text| !text.trim().is_empty() && text.len() <= 4096)
        .ok_or_else(|| format!("unit panel: missing/invalid {}", rules.status.text))?;
    crate::rich_text::parse(&status_text).map_err(|e| e.to_string())?;
    if info.width <= rows.icon[0] + rows.icon[2] {
        return Err("unit panel: stat row wider than the information frame".into());
    }
    let (bar_offset, bar_height, bar_width) = experience_frame(
        &fdf,
        &rules.frame,
        &rules.title,
        &rules.experience.frame,
        rules.experience.width,
    )?;
    if bar_height <= rules.experience.inset * 2. {
        return Err("unit panel: XP inset exceeds bar height".into());
    }
    let damage_width = rules.damage_row_width();
    let icon_right = rows.icon[0] + rows.icon[2];
    if damage_width.partial_cmp(&icon_right) != Some(std::cmp::Ordering::Greater) {
        return Err("unit panel: stat row narrower than its icon".into());
    }
    let profile = SkinTable::parse(&text(reader, r"UI\MiscUI.txt", &mut receipts)?)
        .map_err(|e| e.to_string())?;
    let heights = profile
        .sections()
        .iter()
        .filter(|s| s.name.eq_ignore_ascii_case(&rules.section))
        .flat_map(|s| &s.entries)
        .filter(|(key, _)| key.eq_ignore_ascii_case(&rules.height))
        .map(|(_, value)| value)
        .collect::<Vec<_>>();
    let [height] = heights.as_slice() else {
        return Err("unit panel: ambiguous or missing portrait font height".into());
    };
    let stat_height = height
        .parse::<f32>()
        .ok()
        .filter(|v| v.is_finite() && *v > 0.)
        .ok_or("unit panel: invalid portrait font height")?;
    let mut decoded = Vec::new();
    let font_keys = [&title_style.font, &rules.font, &rules.status.font];
    for key in font_keys {
        let path = skin_file(&skin, &sections, key)?;
        let bytes = read(reader, &path, 16 << 20, &mut receipts)?;
        if !crate::hud_render::font_registers(&bytes) {
            return Err(format!("unit panel: unreadable font {path}"));
        }
        decoded.push(Font::from_bytes(bytes));
    }
    let loaded: [Handle<Font>; 3] = decoded
        .into_iter()
        .map(|font| fonts.add(font))
        .collect::<Vec<_>>()
        .try_into()
        .unwrap();
    let stat_font = if let Some(index) = font_keys
        .iter()
        .position(|key| key.eq_ignore_ascii_case(&label_style.font))
    {
        loaded[index].clone()
    } else {
        let path = skin_file(&skin, &sections, &label_style.font)?;
        let bytes = read(reader, &path, 16 << 20, &mut receipts)?;
        if !crate::hud_render::font_registers(&bytes) {
            return Err(format!("unit panel: unreadable font {path}"));
        }
        fonts.add(Font::from_bytes(bytes))
    };
    let sampler = source_image_sampler(false, rules.texture_filters)?;
    let mut armor_icons = Vec::new();
    for key in &rules.armor_icons.keys {
        let path = skin_file(&skin, &sections, key)?;
        armor_icons.push(ui_image(reader, &path, &sampler, &mut receipts, images)?);
    }
    let mut damage_icons = Vec::new();
    for key in &rules.damage_icons.keys {
        let path = skin_file(&skin, &sections, key)?;
        damage_icons.push(ui_image(reader, &path, &sampler, &mut receipts, images)?);
    }
    let mut hero_icons = Vec::new();
    for key in &rules.hero_icon_keys {
        let path = skin_file(&skin, &sections, key)?;
        hero_icons.push(ui_image(reader, &path, &sampler, &mut receipts, images)?);
    }
    let hero_icons = <[Handle<Image>; 3]>::try_from(hero_icons)
        .map_err(|_| "unit panel: hero icon count".to_string())?;
    let fill = ui_image(
        reader,
        &skin_file(&skin, &sections, &rules.experience.fill_key)?,
        &sampler,
        &mut receipts,
        images,
    )?;
    let border = ui_image(
        reader,
        &skin_file(&skin, &sections, &rules.experience.border_key)?,
        &sampler,
        &mut receipts,
        images,
    )?;
    let fill_size = images
        .get(&fill)
        .ok_or("unit panel: XP texture missing")?
        .size_f32();
    Ok(Source {
        font_policy,
        experience: ExperienceBar {
            offset: bar_offset,
            height: bar_height,
            width: bar_width,
            fill,
            border,
            fill_size,
        },
        class,
        rules,
        viewport: inventory.viewport,
        info,
        console,
        title_style,
        title_offset,
        fonts: loaded,
        status_text,
        status_rect,
        stat_height,
        stat_font,
        label_style,
        value_style,
        rows,
        hero_icons,
        armor_icons,
        damage_icons,
        receipts,
    })
}
fn ui_image(
    reader: &pcx_assets::Resolver,
    path: &str,
    sampler: &bevy::image::ImageSamplerDescriptor,
    receipts: &mut Vec<AssetReceipt>,
    images: &mut Assets<Image>,
) -> Result<Handle<Image>, String> {
    let bytes = read(reader, path, 4 << 20, receipts)?;
    let texture = pcx_gfx::load_image_bounded(&bytes, path, 16 << 20).map_err(|e| e.to_string())?;
    let mut image = crate::menu_composition::image(&texture);
    image.sampler = bevy::image::ImageSampler::Descriptor(sampler.clone());
    Ok(images.add(image))
}
fn hero_icon_index(primary: &str) -> Result<u8, String> {
    match primary {
        "STR" => Ok(0),
        "AGI" => Ok(1),
        "INT" => Ok(2),
        other => Err(format!("unit panel: hero icon {other}")),
    }
}
fn child<'a>(fdf: &'a Fdf, parent: &str, name: &str) -> Result<&'a crate::fdf::Frame, String> {
    let found = fdf
        .frames()
        .iter()
        .filter(|frame| frame.name == name && frame.parent.as_deref() == Some(parent))
        .collect::<Vec<_>>();
    let [frame] = found.as_slice() else {
        return Err(format!("unit panel: {parent}/{name}"));
    };
    Ok(frame)
}
fn anchor(props: &crate::fdf::Props, point: &str) -> Result<[f32; 2], String> {
    let value = props
        .records
        .iter()
        .find(|(key, _)| key == "Anchor")
        .map(|(_, value)| value.as_str())
        .ok_or("unit panel: missing anchor")?;
    let parts = value.split(',').map(str::trim).collect::<Vec<_>>();
    let [kind, x, y] = parts.as_slice() else {
        return Err("unit panel: anchor".into());
    };
    if *kind != point {
        return Err(format!("unit panel: anchor {kind}"));
    }
    let number = |text: &str| {
        text.trim_end_matches(',')
            .parse::<f32>()
            .ok()
            .filter(|n| n.is_finite())
            .ok_or_else(|| format!("unit panel: anchor {text}"))
    };
    Ok([number(x)?, number(y)?])
}
fn experience_frame(
    fdf: &Fdf,
    parent: &str,
    title: &str,
    name: &str,
    constructor_width: f32,
) -> Result<([f32; 2], f32, f32), String> {
    let bar = child(fdf, parent, name)?;
    if bar.kind != "SIMPLESTATUSBAR" || bar.props.set_points.len() != 1 {
        return Err("unit panel: unsupported hero XP bar frame".into());
    }
    let offset = point_offset(
        bar,
        crate::fdf::Point::Top,
        title,
        crate::fdf::Point::Bottom,
    )?;
    let height = bar
        .props
        .height
        .filter(|h| h.is_finite() && *h > 0.)
        .ok_or("unit panel: XP bar height missing/invalid")?;
    // FDF dimensions override the selected frame factory, not the parent span.
    let width = bar.props.width.unwrap_or(constructor_width);
    if !width.is_finite() || width <= 0. || offset.iter().any(|n| !n.is_finite()) {
        return Err("unit panel: invalid XP bar extent/anchor".into());
    }
    Ok((offset, height, width))
}

fn class_header(
    fdf: &Fdf,
    parent: &str,
    title: &str,
    globals: &str,
) -> Result<ClassHeader, String> {
    let panel = child(fdf, parent, "SimpleUnitStatsPanel")?;
    if !panel
        .props
        .records
        .iter()
        .any(|(key, _)| key == "SetAllPoints")
    {
        return Err("unit panel: class panel must follow detail frame".into());
    }
    let label = child(fdf, &panel.name, "SimpleClassValue")?;
    if label.kind != "TEXT"
        || label.props.set_points.len() != 1
        || label.props.width.is_some()
        || label.props.height.is_some()
        || fdf.record(&label.name, "FontJustificationH").as_deref() != Some("JUSTIFYCENTER")
    {
        return Err("unit panel: unsupported class label geometry".into());
    }
    let offset = point_offset(
        label,
        crate::fdf::Point::Top,
        title,
        crate::fdf::Point::Bottom,
    )?;
    if offset.iter().any(|v| !v.is_finite()) {
        return Err("unit panel: invalid class anchor".into());
    }
    let format = menu_text::global_string(globals, "INFOPANEL_LEVEL_CLASS")
        .ok_or("unit panel: missing level/class format")?;
    let (prefix, tail) = format
        .split_once("%u")
        .ok_or("unit panel: level conversion missing")?;
    let (middle, suffix) = tail
        .split_once("%s")
        .ok_or("unit panel: class conversion missing")?;
    if [prefix, middle, suffix].iter().any(|s| s.contains('%')) {
        return Err("unit panel: unsupported level/class conversions".into());
    }
    Ok(ClassHeader {
        frame: label.name.clone(),
        style: menu_text::render_style(fdf, &label.name)?,
        offset,
        format: [prefix.into(), middle.into(), suffix.into()],
    })
}
fn stat_rows(fdf: &Fdf, strings: &str, globals: &str) -> Result<StatRows, String> {
    let text = |key: &str| {
        menu_text::global_string(strings, key)
            .or_else(|| menu_text::global_string(globals, key))
            .ok_or_else(|| format!("unit panel: missing {key}"))
    };
    let icon = fdf
        .frame("InfoPanelIconTemplate")
        .ok_or("unit panel: icon template")?;
    let at = anchor(&icon.props, "TOPLEFT")?;
    let (Some(width), Some(height)) = (icon.props.width, icon.props.height) else {
        return Err("unit panel: icon size".into());
    };
    if width <= 0. || height <= 0. {
        return Err("unit panel: icon size".into());
    }
    let damage_height = fdf
        .height("SimpleInfoPanelIconDamage")
        .map_err(|e| e.to_string())?;
    if !damage_height.is_finite() || damage_height <= 0. {
        return Err("unit panel: damage row height".into());
    }
    let (label_at, value_at) = icon_text_anchors(fdf, "SimpleInfoPanelIconDamage")?;
    let armor_anchors = icon_text_anchors(fdf, "SimpleInfoPanelIconArmor")?;
    if armor_anchors != (label_at, value_at) {
        return Err("unit panel: armor text anchors".into());
    }
    let hero_icon = fdf
        .frame("InfoPanelIconHeroIcon")
        .ok_or("unit panel: hero icon")?;
    let hero_at = anchor(&hero_icon.props, "LEFT")?;
    let hero_width = fdf
        .width("InfoPanelIconHeroIcon")
        .map_err(|e| e.to_string())?;
    let hero_icon_height = fdf
        .height("InfoPanelIconHeroIcon")
        .map_err(|e| e.to_string())?;
    let hero_height = fdf
        .height("SimpleInfoPanelIconHero")
        .map_err(|e| e.to_string())?;
    if hero_width != width
        || hero_icon_height != height
        || hero_height <= 0.
        || !hero_at[1].is_finite()
    {
        return Err("unit panel: hero icon size".into());
    }
    let hero_text = child(
        fdf,
        "SimpleInfoPanelIconHero",
        "SimpleInfoPanelIconHeroText",
    )?;
    let hero_text_x = point_offset(
        hero_text,
        crate::fdf::Point::Left,
        "InfoPanelIconHeroIcon",
        crate::fdf::Point::Right,
    )?;
    let hero_top_y = point_offset(
        hero_text,
        crate::fdf::Point::Top,
        "SimpleInfoPanelIconHero",
        crate::fdf::Point::Top,
    )?;
    let strength = child(
        fdf,
        "SimpleInfoPanelIconHeroText",
        "InfoPanelIconHeroStrengthLabel",
    )?;
    let strength_at = anchor(&strength.props, "TOPLEFT")?;
    let hero_value_at = same_value_offset(
        fdf,
        &[
            (
                "InfoPanelIconHeroStrengthValue",
                "InfoPanelIconHeroStrengthLabel",
            ),
            (
                "InfoPanelIconHeroAgilityValue",
                "InfoPanelIconHeroAgilityLabel",
            ),
            (
                "InfoPanelIconHeroIntellectValue",
                "InfoPanelIconHeroIntellectLabel",
            ),
        ],
    )?;
    let agility_step = point_offset(
        child(
            fdf,
            "SimpleInfoPanelIconHeroText",
            "InfoPanelIconHeroAgilityLabel",
        )?,
        crate::fdf::Point::TopLeft,
        "InfoPanelIconHeroStrengthValue",
        crate::fdf::Point::BottomLeft,
    )?;
    let intellect_step = point_offset(
        child(
            fdf,
            "SimpleInfoPanelIconHeroText",
            "InfoPanelIconHeroIntellectLabel",
        )?,
        crate::fdf::Point::TopLeft,
        "InfoPanelIconHeroAgilityValue",
        crate::fdf::Point::BottomLeft,
    )?;
    if agility_step != intellect_step {
        return Err("unit panel: hero line step".into());
    }
    Ok(StatRows {
        damage_height,
        icon: [at[0], at[1], width, height],
        label_at,
        value_at,
        damage: text("COLON_DAMAGE")?,
        armor: text("COLON_ARMOR")?,
        hero_icon: hero_at,
        hero_height,
        hero_text_x: hero_text_x[0],
        hero_top_y: hero_top_y[1],
        strength_at,
        hero_value_at,
        hero_step_at: agility_step,
        strength: text("COLON_STRENGTH")?,
        agility: text("COLON_AGILITY")?,
        intellect: text("COLON_INTELLECT")?,
    })
}
fn icon_text_anchors(fdf: &Fdf, frame: &str) -> Result<([f32; 2], [f32; 2]), String> {
    let label = child(fdf, frame, "InfoPanelIconLabel")?;
    let value = child(fdf, frame, "InfoPanelIconValue")?;
    let [label_point] = label.props.set_points.as_slice() else {
        return Err(format!("unit panel: {frame} label anchor"));
    };
    let [value_point] = value.props.set_points.as_slice() else {
        return Err(format!("unit panel: {frame} value anchor"));
    };
    if label_point.point != crate::fdf::Point::TopLeft
        || label_point.relative_point != crate::fdf::Point::TopRight
        || label_point.relative != "InfoPanelIconBackdrop"
        || value_point.point != crate::fdf::Point::TopLeft
        || value_point.relative_point != crate::fdf::Point::BottomLeft
        || value_point.relative != "InfoPanelIconLabel"
    {
        return Err(format!("unit panel: {frame} text anchors"));
    }
    Ok((
        [label_point.x, label_point.y],
        [value_point.x, value_point.y],
    ))
}
fn point_offset(
    frame: &crate::fdf::Frame,
    point: crate::fdf::Point,
    relative: &str,
    relative_point: crate::fdf::Point,
) -> Result<[f32; 2], String> {
    let found = frame
        .props
        .set_points
        .iter()
        .filter(|anchor| {
            anchor.point == point
                && anchor.relative == relative
                && anchor.relative_point == relative_point
        })
        .collect::<Vec<_>>();
    let [anchor] = found.as_slice() else {
        return Err(format!("unit panel: {} anchor", frame.name));
    };
    Ok([anchor.x, anchor.y])
}
fn same_value_offset(fdf: &Fdf, pairs: &[(&str, &str)]) -> Result<[f32; 2], String> {
    let mut offset = None;
    for (value, label) in pairs {
        let point = point_offset(
            child(fdf, "SimpleInfoPanelIconHeroText", value)?,
            crate::fdf::Point::TopLeft,
            label,
            crate::fdf::Point::BottomLeft,
        )?;
        if offset.get_or_insert(point) != &point {
            return Err("unit panel: hero value anchor".into());
        }
    }
    offset.ok_or_else(|| "unit panel: hero value anchor".into())
}
fn profile_name(
    definition: &pcx_sim::world::Definition,
    key: &str,
    mut localized: impl FnMut(u32) -> Result<Option<String>, String>,
) -> Result<String, String> {
    use pcx_objects::editor::{FieldKind, FieldSource, SlkId};
    // Called every frame for the selected unit: scan for the one match
    // without collecting, and refuse as soon as a second appears.
    let mut field = None;
    for (id, f) in &definition.fields {
        let m = f.metadata.as_ref();
        let is_match = m.is_some_and(|m| {
            m.fourcc == *id
                && m.from == SlkId::UnitMetaData
                && m.kind == FieldKind::Token
                && matches!(&m.source, FieldSource::Profile { key: k, .. } if k.eq_ignore_ascii_case(key))
        });
        if is_match {
            if field.is_some() {
                return Err(format!("unit panel: missing/ambiguous profile {key}"));
            }
            field = Some(f);
        }
    }
    let Some(field) = field else {
        return Err(format!("unit panel: missing/ambiguous profile {key}"));
    };
    let value = match field
        .value
        .as_ref()
        .map_err(|e| format!("unit panel: {key}: {e:?}"))?
    {
        pcx_sim::world::FieldValue::Cell(s) => s.clone(),
        pcx_sim::world::FieldValue::Override(pcx_objects::Value::Str(s)) => {
            std::str::from_utf8(s).map_err(|e| e.to_string())?.into()
        }
        _ => return Err(format!("unit panel: non-string {key}")),
    };
    let value = if let Some(id) = pcx_script::text::trigstr_id(&value) {
        localized(id)?.ok_or_else(|| format!("unit panel: missing map string {value}"))?
    } else if value.starts_with("TRIGSTR_") {
        return Err(format!("unit panel: invalid map string {value}"));
    } else {
        value
    };
    // Application text-work limit, independent of authored name lengths.
    if value.len() > 4096 || value.trim().is_empty() || value.contains('\0') {
        return Err(format!("unit panel: empty/invalid {key}"));
    }
    Ok(value)
}
fn wanted(
    objects: &ObjectHost,
    scripts: &MapScripts,
    source: &Source,
    name_cache: &mut Option<((pcx_script::HandleId, u64), String, Option<String>)>,
) -> Result<Option<View>, String> {
    let rules = &source.rules;
    // Single-detail text is drawn only for exactly one selected unit. With two
    // or more units the group panel owns the information frame instead (the
    // detail frame and the group grid are both SetAllPoints children of the
    // same info frame, and the grid covers the detail rows; see
    // docs/re-notes/input-selection-rules.md). Portrait, inventory and the
    // command card follow the active subgroup's representative through
    // `active_unit`; this panel stays hidden so it cannot overlap that grid.
    let selection = objects.selection();
    if selection.len() != 1 {
        return Ok(None);
    }
    let id = &selection[0];
    let unit = objects.executed_unit(*id).map_err(|e| e.to_string())?;
    if !unit.shown || unit.combat.as_ref().is_some_and(|c| c.dead) {
        return Ok(None);
    }
    let abilities = unit
        .abilities
        .as_ref()
        .ok_or("unit panel: ability classification unavailable")?;
    let cache_key = (*id, unit.definition_revision);
    let (name, hero_base_name) = match name_cache {
        Some((k, cached_name, cached_hero_base)) if *k == cache_key => {
            (cached_name.clone(), cached_hero_base.clone())
        }
        _ => {
            let key = if abilities.hero.is_some() {
                "Propernames"
            } else {
                "Name"
            };
            let resolved_name = profile_name(&unit.definition, key, |id| scripts.table_string(id))?;
            // shortcut: creation does not retain a randomized proper-name choice yet; admit only single-name heroes.
            if abilities.hero.is_some() && resolved_name.contains(',') {
                return Err(
                    "unit panel: hero's creation-time proper-name choice is unavailable".into(),
                );
            }
            let resolved_hero_base = if abilities.hero.is_some() {
                Some(profile_name(&unit.definition, "Name", |id| {
                    scripts.table_string(id)
                })?)
            } else {
                None
            };
            *name_cache = Some((cache_key, resolved_name.clone(), resolved_hero_base.clone()));
            (resolved_name, resolved_hero_base)
        }
    };
    let vitals = unit
        .vitals
        .as_ref()
        .ok_or("unit panel: live vitals unavailable")?;
    if vitals.max_life <= 0. || !vitals.max_mana.is_finite() || vitals.max_mana < 0. {
        return Err("unit panel: invalid live maximum".into());
    }
    let stats = objects
        .unit_stat_snapshot(*id)
        .map_err(|error| error.to_string())?;
    let damage = match stats.damage {
        Some(damage) => {
            rules.damage_text(damage.minimum, damage.maximum, damage.natural, damage.bonus)?
        }
        None => String::new(),
    };
    let armor = rules.armor_text(stats.armor, stats.armor_bonus)?;
    let classes = objects.unit_upgrade_classes(*id)?;
    let armor_icon = rules.armor_icons.index(stats.defense, &classes)?;
    let damage_icon = stats
        .attack
        .map(|attack| rules.damage_icons.index(attack, &classes))
        .transpose()?;
    let hero_icon = match stats.attributes.as_ref() {
        Some(attributes) => Some(hero_icon_index(&attributes.primary)?),
        None => None,
    };
    let (strength, agility, intelligence) = if let Some(attributes) = stats.attributes {
        (
            rules.attribute_text(attributes.strength, attributes.strength_bonus)?,
            rules.attribute_text(attributes.agility, attributes.agility_bonus)?,
            rules.attribute_text(attributes.intelligence, attributes.intelligence_bonus)?,
        )
    } else {
        (String::new(), String::new(), String::new())
    };
    let class = abilities
        .hero
        .as_ref()
        .map(|hero| {
            let base = hero_base_name
                .as_deref()
                .ok_or_else(|| "unit panel: missing cached hero class name".to_string())?;
            source.class.text(hero.level, base)
        })
        .transpose()?;
    let experience = objects
        .hero_experience_range(*id)
        .map_err(|e| e.to_string())?
        .map(|range| rules.experience.fraction(range))
        .transpose()?;
    let buffs = objects
        .unit_buff_icons(*id)
        .map_err(|error| error.to_string())?;
    let view = View {
        experience,
        class,
        unit: *id,
        name,
        health: rules.readout(vitals.life, vitals.max_life, true)?,
        mana: if vitals.max_mana > 0. {
            rules.readout(vitals.mana, vitals.max_mana, false)?
        } else {
            String::new()
        },
        colour: rules.health_colour(vitals.life / vitals.max_life)?,
        damage,
        armor,
        armor_icon,
        damage_icon,
        strength,
        agility,
        intelligence,
        hero_icon,
        buffs,
    };
    for value in [
        &view.name,
        &view.health,
        &view.mana,
        &view.damage,
        &view.armor,
        &view.strength,
        &view.agility,
        &view.intelligence,
    ] {
        crate::rich_text::parse(value).map_err(|e| e.to_string())?;
    }
    Ok(Some(view))
}
fn colour(word: u32) -> Color {
    let [a, r, g, b] = word.to_be_bytes();
    crate::menu_composition::colour_u8(r, g, b, a)
}
fn label_frame(rect: Rect, viewport: [f32; 2], justify: bevy::text::Justify) -> Node {
    Node {
        position_type: PositionType::Absolute,
        left: percent(rect.x / viewport[0] * 100.),
        bottom: percent(rect.y / viewport[1] * 100.),
        width: percent(rect.width / viewport[0] * 100.),
        height: percent(rect.height / viewport[1] * 100.),
        flex_direction: FlexDirection::Column,
        align_items: match justify {
            bevy::text::Justify::Left => AlignItems::FlexStart,
            bevy::text::Justify::Right => AlignItems::FlexEnd,
            _ => AlignItems::Center,
        },
        justify_content: JustifyContent::FlexStart,
        ..default()
    }
}
#[expect(
    clippy::too_many_arguments,
    reason = "one leaf combines the source text records"
)]
fn text_node(
    commands: &mut Commands,
    parent: Entity,
    rect: Rect,
    viewport: [f32; 2],
    value: &str,
    font: &Handle<Font>,
    policy: &Arc<pcx_play::font_pair_policy::PairPolicy>,
    height: f32,
    justify: bevy::text::Justify,
    vertical: menu_text::JustifyV,
    intrinsic: Option<menu_text::JustifyH>,
    foreground: Color,
    shadow: Color,
    offset: [f32; 2],
) {
    let frame = commands
        .spawn((
            label_frame(
                Rect {
                    y: rect.y - rect.height,
                    ..rect
                },
                viewport,
                justify,
            ),
            Pickable::IGNORE,
        ))
        .id();
    commands.entity(parent).add_child(frame);
    let entity = commands
        .spawn((
            Node {
                flex_shrink: 0.,
                ..default()
            },
            Text::default(),
            crate::hud_render::source_font(policy, height / viewport[1]),
            PanelTextFrame {
                point: Vec2::new(
                    rect.x
                        + rect.width
                            * match intrinsic {
                                Some(menu_text::JustifyH::Center) => 0.5,
                                Some(menu_text::JustifyH::Right) => 1.,
                                _ => 0.,
                            },
                    rect.y,
                ),
                viewport: Vec2::from_array(viewport),
                width: intrinsic.is_none().then_some(rect.width),
                height: rect.height,
                font_height: height,
                anchor_h: intrinsic.unwrap_or(menu_text::JustifyH::Left),
                justify_h: match justify {
                    bevy::text::Justify::Left => menu_text::JustifyH::Left,
                    bevy::text::Justify::Right => menu_text::JustifyH::Right,
                    _ => menu_text::JustifyH::Center,
                },
                justify_v: vertical,
            },
            PanelTextMetrics {
                font: font.clone(),
                error: None,
            },
            TextFont {
                font: font.clone().into(),
                font_size: bevy::text::FontSize::Vh(height / viewport[1] * 100.),
                ..default()
            },
            TextColor(foreground),
            bevy::text::LineHeight::RelativeToFont(1.0),
            TextLayout::new(justify, bevy::text::LineBreak::NoWrap),
            TextShadow {
                offset: Vec2::ZERO,
                color: shadow,
            },
            crate::glue_menu::FrameShadow(Vec2::from(offset)),
            Pickable::IGNORE,
        ))
        .id();
    commands.entity(frame).add_child(entity);
    for span in crate::rich_text::parse(value)
        .expect("preflighted text")
        .spans
    {
        let child = commands
            .spawn((
                TextSpan::new(span.text),
                bevy::text::LineHeight::RelativeToFont(1.0),
                TextFont {
                    font: font.clone().into(),
                    font_size: bevy::text::FontSize::Vh(height / viewport[1] * 100.),
                    ..default()
                },
                TextColor(
                    span.colour
                        .map(|c| Color::linear_rgba(c[0], c[1], c[2], c[3]))
                        .unwrap_or(foreground),
                ),
            ))
            .id();
        commands.entity(entity).add_child(child);
    }
}
fn paint(
    commands: &mut Commands,
    root: Entity,
    source: &Source,
    view: &View,
    buff_images: &HashMap<String, Handle<Image>>,
) {
    let style = &source.title_style;
    let [r, g, b, a] = style.colour;
    let [sr, sg, sb, sa] = style.shadow_colour;
    text_node(
        commands,
        root,
        Rect {
            x: source.info.x + source.title_offset[0],
            y: source.info.y + source.info.height + source.title_offset[1],
            width: source.info.width,
            height: style.height,
        },
        source.viewport,
        &view.name,
        &source.fonts[0],
        &source.font_policy,
        style.height,
        horizontal(style.justify_h),
        style.justify_v,
        Some(menu_text::JustifyH::Center),
        Color::linear_rgba(r, g, b, a),
        Color::linear_rgba(sr, sg, sb, sa),
        style.shadow_offset,
    );
    if let Some(fraction) = view.experience {
        paint_experience(commands, root, source, fraction);
    }
    if let Some(value) = &view.class {
        let class = &source.class;
        let [r, g, b, a] = class.style.colour;
        let [sr, sg, sb, sa] = class.style.shadow_colour;
        text_node(
            commands,
            root,
            Rect {
                x: source.info.x + source.title_offset[0] + class.offset[0],
                y: source_bottom(
                    source.info.y + source.info.height + source.title_offset[1],
                    source.title_style.height,
                ) + class.offset[1],
                width: source.info.width,
                height: class.style.height,
            },
            source.viewport,
            value,
            &source.stat_font,
            &source.font_policy,
            class.style.height,
            horizontal(class.style.justify_h),
            class.style.justify_v,
            Some(menu_text::JustifyH::Center),
            Color::linear_rgba(r, g, b, a),
            Color::linear_rgba(sr, sg, sb, sa),
            class.style.shadow_offset,
        );
    }
    for (rect, value, foreground) in [
        (source.rules.health, &view.health, view.colour),
        (source.rules.mana, &view.mana, source.rules.mana_colour),
    ] {
        if value.is_empty() {
            continue;
        }
        text_node(
            commands,
            root,
            rect,
            source.viewport,
            value,
            &source.fonts[1],
            &source.font_policy,
            source.stat_height,
            match source.rules.justification {
                1 => bevy::text::Justify::Left,
                2 => bevy::text::Justify::Center,
                _ => bevy::text::Justify::Right,
            },
            vertical(source.rules.vertical_justification),
            None,
            colour(foreground),
            colour(source.rules.shadow),
            source.rules.shadow_offset,
        );
    }
    paint_stats(commands, root, source, view);
    let status = &source.rules.status;
    text_node(
        commands,
        root,
        Rect {
            y: source.status_rect.y + source.status_rect.height,
            ..source.status_rect
        },
        source.viewport,
        &source.status_text,
        &source.fonts[2],
        &source.font_policy,
        status.height,
        horizontal(native_horizontal(source.rules.default_justification[0])),
        vertical(source.rules.default_justification[1]),
        Some(menu_text::JustifyH::Right),
        colour(status.colour),
        colour(status.shadow),
        status.shadow_offset,
    );
    if !view.buffs.is_empty()
        && let Ok(bar) = status.bar_rect(source.info)
    {
        for (slot, (_, path)) in view.buffs.iter().enumerate() {
            let Some(handle) = buff_images.get(path) else {
                continue;
            };
            let rect = Rect {
                x: bar.x + slot as f32 * bar.height,
                y: bar.y,
                width: bar.height,
                height: bar.height,
            };
            commands.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    left: percent(rect.x / source.viewport[0] * 100.),
                    bottom: percent(rect.y / source.viewport[1] * 100.),
                    width: percent(rect.width / source.viewport[0] * 100.),
                    height: percent(rect.height / source.viewport[1] * 100.),
                    ..default()
                },
                ImageNode::new(handle.clone()).with_mode(bevy::ui::widget::NodeImageMode::Stretch),
                Pickable::IGNORE,
                ChildOf(root),
            ));
        }
    }
}
fn paint_experience(commands: &mut Commands, root: Entity, source: &Source, fraction: f32) {
    let bar = &source.experience;
    let rules = &source.rules.experience;
    let rect = Rect {
        x: source.info.x
            + source.title_offset[0]
            + (source.info.width - bar.width) / 2.
            + bar.offset[0],
        y: source_bottom(
            source.info.y + source.info.height + source.title_offset[1],
            source.title_style.height,
        ) + bar.offset[1]
            - bar.height,
        width: bar.width,
        height: bar.height,
    };
    let background = Rect {
        x: rect.x - rules.inset,
        y: rect.y - rules.inset,
        width: rect.width + 2. * rules.inset,
        height: rect.height + 2. * rules.inset,
    };
    commands.spawn((
        label_frame(background, source.viewport, bevy::text::Justify::Left),
        BackgroundColor(colour(rules.background)),
        Pickable::IGNORE,
        ChildOf(root),
    ));
    if fraction > 0. {
        let fill = Rect {
            width: rect.width * fraction,
            ..rect
        };
        commands.spawn((
            label_frame(fill, source.viewport, bevy::text::Justify::Left),
            image_placement(fill, source.viewport, root),
            ImageNode {
                image: bar.fill.clone(),
                image_mode: bevy::ui::widget::NodeImageMode::Stretch,
                color: colour(rules.tint),
                rect: Some(bevy::math::Rect::from_corners(
                    Vec2::ZERO,
                    Vec2::new(bar.fill_size.x * fraction, bar.fill_size.y),
                )),
                ..default()
            },
            Pickable::IGNORE,
            ChildOf(root),
        ));
    }
    paint_image(commands, root, source, rect, &bar.border);
}

fn paint_stats(commands: &mut Commands, root: Entity, source: &Source, view: &View) {
    // Recreate the observed stacked combat readouts using the authored row height;
    // the constructor's overlapping initial armor anchor is not its displayed layout.
    let top = source.info.y + source.info.height + source.rules.damage_row_dy();
    let left = source.info.x;
    let beside = left + source.rules.damage_row_width();
    if !view.damage.is_empty() {
        if let Some(index) = view.damage_icon {
            let [x, y, width, height] = source.rows.icon;
            paint_image(
                commands,
                root,
                source,
                Rect {
                    x: left + x,
                    y: top + y - height,
                    width,
                    height,
                },
                &source.damage_icons[index],
            );
        }
        paint_pair(
            commands,
            root,
            source,
            left,
            top,
            &source.rows.damage,
            &view.damage,
        );
    }
    if !view.armor.is_empty() {
        let [x, y, width, height] = source.rows.icon;
        paint_image(
            commands,
            root,
            source,
            Rect {
                x: left + x,
                y: top - source.rows.damage_height + y - height,
                width,
                height,
            },
            &source.armor_icons[view.armor_icon],
        );
        paint_pair(
            commands,
            root,
            source,
            left,
            top - source.rows.damage_height,
            &source.rows.armor,
            &view.armor,
        );
    }
    if view.hero_icon.is_some()
        || !view.strength.is_empty()
        || !view.agility.is_empty()
        || !view.intelligence.is_empty()
    {
        paint_hero(commands, root, source, beside, top, view);
    }
}
fn paint_hero(
    commands: &mut Commands,
    root: Entity,
    source: &Source,
    left: f32,
    top: f32,
    view: &View,
) {
    let rows = &source.rows;
    if let Some(index) = view.hero_icon {
        let center = top - rows.hero_height / 2. + rows.hero_icon[1];
        paint_image(
            commands,
            root,
            source,
            Rect {
                x: left + rows.hero_icon[0],
                y: center - rows.icon[3] / 2.,
                width: rows.icon[2],
                height: rows.icon[3],
            },
            &source.hero_icons[usize::from(index)],
        );
    }
    let text_left = left + rows.hero_icon[0] + rows.icon[2] + rows.hero_text_x;
    let text_top = top + rows.hero_top_y;
    let mut label_left = text_left + rows.strength_at[0];
    let mut label_top = text_top + rows.strength_at[1];
    for (label, value) in [
        (&rows.strength, &view.strength),
        (&rows.agility, &view.agility),
        (&rows.intellect, &view.intelligence),
    ] {
        paint_styled(
            commands,
            root,
            source,
            label_left,
            label_top,
            label,
            &source.label_style,
        );
        let value_left = label_left + rows.hero_value_at[0];
        let value_top = source_bottom(label_top, source.label_style.height) + rows.hero_value_at[1];
        paint_styled(
            commands,
            root,
            source,
            value_left,
            value_top,
            value,
            &source.value_style,
        );
        label_left = value_left + rows.hero_step_at[0];
        label_top = source_bottom(value_top, source.value_style.height) + rows.hero_step_at[1];
    }
}
fn image_placement(
    rect: Rect,
    viewport: [f32; 2],
    root: Entity,
) -> crate::hud_render::SourceImageRect {
    crate::hud_render::SourceImageRect {
        rect: bevy::math::Rect::from_corners(
            Vec2::new(
                rect.x / viewport[0],
                (viewport[1] - rect.y - rect.height) / viewport[1],
            ),
            Vec2::new(
                (rect.x + rect.width) / viewport[0],
                (viewport[1] - rect.y) / viewport[1],
            ),
        ),
        root: Some(root),
    }
}

fn paint_image(
    commands: &mut Commands,
    root: Entity,
    source: &Source,
    rect: Rect,
    image: &Handle<Image>,
) {
    let frame = commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                left: percent(rect.x / source.viewport[0] * 100.),
                bottom: percent(rect.y / source.viewport[1] * 100.),
                width: percent(rect.width / source.viewport[0] * 100.),
                height: percent(rect.height / source.viewport[1] * 100.),
                ..default()
            },
            image_placement(rect, source.viewport, root),
            ImageNode {
                image: image.clone(),
                image_mode: bevy::ui::widget::NodeImageMode::Stretch,
                ..default()
            },
            Pickable::IGNORE,
        ))
        .id();
    commands.entity(root).add_child(frame);
}
fn paint_pair(
    commands: &mut Commands,
    root: Entity,
    source: &Source,
    left: f32,
    top: f32,
    label: &str,
    value: &str,
) {
    let icon_left = left + source.rows.icon[0];
    let icon_top = top + source.rows.icon[1];
    let label_left = icon_left + source.rows.icon[2] + source.rows.label_at[0];
    let label_top = icon_top + source.rows.label_at[1];
    paint_styled(
        commands,
        root,
        source,
        label_left,
        label_top,
        label,
        &source.label_style,
    );
    let value_top = source_bottom(label_top, source.label_style.height) + source.rows.value_at[1];
    paint_styled(
        commands,
        root,
        source,
        label_left + source.rows.value_at[0],
        value_top,
        value,
        &source.value_style,
    );
}
fn paint_styled(
    commands: &mut Commands,
    root: Entity,
    source: &Source,
    left: f32,
    top: f32,
    text: &str,
    style: &menu_text::TextStyle,
) {
    let width = source.info.x + source.info.width - left;
    if text.is_empty() || width <= 0. {
        return;
    }
    let [r, g, b, a] = style.colour;
    let [sr, sg, sb, sa] = style.shadow_colour;
    text_node(
        commands,
        root,
        Rect {
            x: left,
            y: top,
            width,
            height: style.height,
        },
        source.viewport,
        text,
        &source.stat_font,
        &source.font_policy,
        style.height,
        horizontal(style.justify_h),
        style.justify_v,
        Some(menu_text::JustifyH::Left),
        Color::linear_rgba(r, g, b, a),
        Color::linear_rgba(sr, sg, sb, sa),
        style.shadow_offset,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn panel_text_box_preserves_source_edges_and_intrinsic_anchors_at_each_scale() {
        let mut frame = PanelTextFrame {
            point: Vec2::new(0.2, 0.1),
            viewport: Vec2::new(0.8, 0.6),
            width: None,
            height: 0.02,
            font_height: 0.02,
            anchor_h: menu_text::JustifyH::Left,
            justify_h: menu_text::JustifyH::Left,
            justify_v: menu_text::JustifyV::Top,
        };
        assert_eq!(
            frame.origin(Vec2::new(800., 600.), Vec2::new(30., 20.)),
            Vec2::new(200., 500.)
        );
        assert_eq!(
            frame.origin(Vec2::new(1600., 1200.), Vec2::new(60., 40.)),
            Vec2::new(400., 1000.)
        );
        frame.anchor_h = menu_text::JustifyH::Center;
        frame.justify_h = menu_text::JustifyH::Center;
        assert_eq!(
            frame.origin(Vec2::new(800., 600.), Vec2::new(30., 20.)),
            Vec2::new(185., 500.)
        );
        frame.anchor_h = menu_text::JustifyH::Right;
        frame.justify_h = menu_text::JustifyH::Right;
        assert_eq!(
            frame.origin(Vec2::new(800., 600.), Vec2::new(30., 20.)),
            Vec2::new(170., 500.)
        );
        frame.width = Some(0.1);
        frame.height = 0.06;
        frame.justify_v = menu_text::JustifyV::Middle;
        assert_eq!(
            frame.origin(Vec2::new(800., 600.), Vec2::new(30., 20.)),
            Vec2::new(170., 520.)
        );
        frame.justify_v = menu_text::JustifyV::Bottom;
        assert_eq!(
            frame.origin(Vec2::new(800., 600.), Vec2::new(30., 20.)),
            Vec2::new(170., 540.)
        );
    }
    #[test]
    fn source_bottom_retains_the_intermediate_midpoint_rounding() {
        let top = 0.1_f32;
        let height = 0.02_f32;
        assert_eq!(source_bottom(top, height), (top - height).next_up());
    }
    #[test]
    fn intrinsic_center_keeps_edge_conversion_before_half_pixel_rounding() {
        let physical = Vec2::new(1280., 960.);
        let viewport = Vec2::new(0.8, 0.6);
        let frame = PanelTextFrame {
            point: Vec2::new(1.5 / physical.x * viewport.x, 0.1),
            viewport,
            width: None,
            height: 0.02,
            font_height: 0.02,
            anchor_h: menu_text::JustifyH::Center,
            justify_h: menu_text::JustifyH::Center,
            justify_v: menu_text::JustifyV::Top,
        };
        assert_eq!(frame.origin(physical, Vec2::new(5., 1.)).x, -2.);
        assert_eq!(
            (frame.point.x / viewport.x * physical.x).round() + (-2.5_f32).round(),
            -1.
        );
    }
    #[test]
    fn panel_image_bounds_normalize_the_source_viewport_and_invert_y() {
        let mut world = World::new();
        let root = world.spawn_empty().id();
        let placement = image_placement(
            Rect {
                x: 0.25,
                y: 0.5,
                width: 0.5,
                height: 0.25,
            },
            [2., 1.],
            root,
        );
        assert_eq!(placement.root, Some(root));
        assert_eq!(placement.rect.min, Vec2::new(0.125, 0.25));
        assert_eq!(placement.rect.max, Vec2::new(0.375, 0.5));
    }
    #[test]
    fn experience_frame_keeps_authored_height_anchor_and_constructor_width() {
        let source = r#"Frame "SIMPLEFRAME" "P" {
            Frame "SIMPLESTATUSBAR" "XP" {
                SetPoint TOP, "Title", BOTTOM, 0.003, -0.007,
                Height 0.019,
            }
        }"#;
        let parse = |text: &str| Fdf::parse(text).unwrap();
        assert_eq!(
            experience_frame(&parse(source), "P", "Title", "XP", 0.213).unwrap(),
            ([0.003, -0.007], 0.019, 0.213)
        );
        let explicit = source.replace("Height 0.019,", "Height 0.019,\n Width 0.147,");
        assert_eq!(
            experience_frame(&parse(&explicit), "P", "Title", "XP", 0.213)
                .unwrap()
                .2,
            0.147
        );
        for bad in [
            source.replace("Height 0.019,", ""),
            source.replace("BOTTOM", "TOP"),
            source.replace("SIMPLESTATUSBAR", "SIMPLEFRAME"),
        ] {
            assert!(experience_frame(&parse(&bad), "P", "Title", "XP", 0.213).is_err());
        }
    }
    #[test]
    fn class_label_uses_authored_anchor_style_and_localized_format() {
        let raw = r#"
String "Value" {
 Font "FixtureClassFont",0.017,
 FontColor 0.2 0.3 0.4 0.7,
 FontShadowColor 0.1 0.2 0.3 0.8,
 FontShadowOffset 0.003 -0.004,
}
Frame "SIMPLEFRAME" "Detail" {
 Frame "SIMPLEFRAME" "SimpleUnitStatsPanel" {
  SetAllPoints,
  String "SimpleClassValue" INHERITS "Value" {
   SetPoint TOP, "Name", BOTTOM, 0.004, -0.009,
   FontJustificationH JUSTIFYCENTER,
  }
 }
}
"#;
        let fdf = Fdf::parse(&normalize(raw).unwrap()).unwrap();
        let globals = "\nINFOPANEL_LEVEL_CLASS \"Stage %u — %s!\",\n";
        let header = class_header(&fdf, "Detail", "Name", globals).unwrap();
        assert_eq!(header.offset, [0.004, -0.009]);
        assert_eq!(header.style.font, "FixtureClassFont");
        assert_eq!(header.style.height, 0.017);
        assert_eq!(header.style.colour, [0.2, 0.3, 0.4, 0.7]);
        assert_eq!(header.style.shadow_offset, [0.003, -0.004]);
        assert_eq!(
            header.text(7, "Fixture Seer").unwrap(),
            "Stage 7 — Fixture Seer!"
        );
        assert!(header.text(0, "Fixture Seer").is_err());
        assert!(class_header(&fdf, "Detail", "WrongName", globals).is_err());
        assert!(class_header(&fdf, "Detail", "Name", &globals.replace("%s", "%d")).is_err());
        assert!(class_header(&fdf, "Detail", "Name", &globals.replace("%u", "%u%u")).is_err());
        let left =
            Fdf::parse(&normalize(&raw.replace("JUSTIFYCENTER", "JUSTIFYLEFT")).unwrap()).unwrap();
        assert!(class_header(&left, "Detail", "Name", globals).is_err());
    }

    #[test]
    fn no_wrap_readouts_align_their_intrinsic_text_in_the_source_frame() {
        let rect = Rect {
            x: 0.2,
            y: 0.1,
            width: 0.4,
            height: 0.03,
        };
        for (justify, expected) in [
            (bevy::text::Justify::Left, AlignItems::FlexStart),
            (bevy::text::Justify::Center, AlignItems::Center),
            (bevy::text::Justify::Right, AlignItems::FlexEnd),
        ] {
            let node = label_frame(rect, [1., 2.], justify);
            assert_eq!(node.left, percent(20));
            assert_eq!(node.bottom, percent(5));
            assert_eq!(node.width, percent(40));
            assert_eq!(node.flex_direction, FlexDirection::Column);
            assert_eq!(node.align_items, expected);
            assert_eq!(node.justify_content, JustifyContent::FlexStart);
        }
    }
    #[test]
    fn title_inherits_source_font_colour_and_anchor_without_other_contexts_leaking() {
        let source = "String \"Style\" {\nFont \"FixtureFont\",0.023,\nFontColor 0.2 0.4 0.6 0.8,\n}\nFrame \"SIMPLEFRAME\" \"Panel\" {\nString \"Title\" INHERITS \"Style\" {\nAnchor TOP,0.01,-0.02,\n}\n}\nFrame \"SIMPLEFRAME\" \"Other\" {\nLayer \"ARTWORK\" {\nTexture \"Art\" {\nWidth 0.1,\n}\n}\n}\n";
        let (style, offset) = title_style(source, "Panel", "Title").unwrap();
        assert_eq!(style.font, "FixtureFont");
        assert_eq!(style.height, 0.023);
        assert_eq!(style.colour, [0.2, 0.4, 0.6, 0.8]);
        assert_eq!(offset, [0.01, -0.02]);
        let fdf = Fdf::parse(&normalize(source).unwrap()).unwrap();
        let mut derived = style;
        simple_defaults(&mut derived, &fdf, "Title", [2, 1]);
        assert_eq!(derived.justify_h, menu_text::JustifyH::Right);
        assert_eq!(derived.justify_v, menu_text::JustifyV::Middle);
        let authored = source.replace(
            "Anchor TOP,",
            "FontJustificationH JUSTIFYLEFT,\nFontJustificationV JUSTIFYBOTTOM,\nAnchor TOP,",
        );
        let fdf = Fdf::parse(&normalize(&authored).unwrap()).unwrap();
        let (mut derived, _) = title_style(&authored, "Panel", "Title").unwrap();
        simple_defaults(&mut derived, &fdf, "Title", [2, 1]);
        assert_eq!(derived.justify_h, menu_text::JustifyH::Left);
        assert_eq!(derived.justify_v, menu_text::JustifyV::Bottom);

        for bad in [
            source.replace("TOP,", "BOTTOM,"),
            source.replace("0.01,", "NaN,"),
            source.replace("\"Panel\"", "\"OtherPanel\""),
        ] {
            assert!(title_style(&bad, "Panel", "Title").is_err());
        }
    }
    fn definition() -> pcx_sim::world::Definition {
        use pcx_objects::editor::{FieldDef, FieldKind, FieldSource, ObjectKind, SlkId};
        use pcx_sim::world::{FieldValue, ObjectField};
        let id = *b"N001";
        pcx_sim::world::Definition {
            rawcode: *b"U001",
            base_rawcode: "U001".into(),
            kind: ObjectKind::Unit,
            modifications: Vec::new(),
            fields: [(
                id,
                ObjectField {
                    metadata: Some(FieldDef {
                        fourcc: id,
                        from: SlkId::UnitMetaData,
                        field: "Name".into(),
                        slk: "Profile".into(),
                        index: -1,
                        declared: "string".into(),
                        kind: FieldKind::Token,
                        category: "text".into(),
                        source: FieldSource::Profile {
                            key: "Name".into(),
                            index: -1,
                            slots: 1,
                        },
                        measured: true,
                    }),
                    value: Ok(FieldValue::Cell("TRIGSTR_42".into())),
                },
            )]
            .into(),
        }
    }
    #[test]
    fn names_use_effective_profile_metadata_and_the_retained_map_string() {
        let mut definition = definition();
        assert_eq!(
            profile_name(&definition, "name", |id| {
                assert_eq!(id, 42);
                Ok(Some("Map-authored Name".into()))
            })
            .unwrap(),
            "Map-authored Name"
        );
        assert!(profile_name(&definition, "name", |_| Ok(None)).is_err());
        let field = definition.fields.get_mut(b"N001").unwrap();
        field.value = Ok(pcx_sim::world::FieldValue::Override(
            pcx_objects::Value::Str(b"Changed name".to_vec()),
        ));
        assert_eq!(
            profile_name(&definition, "Name", |_| panic!("literal needs no WTS")).unwrap(),
            "Changed name"
        );
        definition
            .fields
            .get_mut(b"N001")
            .unwrap()
            .metadata
            .as_mut()
            .unwrap()
            .source = pcx_objects::editor::FieldSource::Column {
            slk: pcx_objects::editor::SlkId::UnitUi,
            column: "name".into(),
        };
        assert!(profile_name(&definition, "Name", |_| Ok(None)).is_err());
    }
    #[test]
    fn stat_rows_place_armor_with_damage_and_chain_hero_text_from_the_icon() {
        let source = r#"
Texture "InfoPanelIconTemplate" {
    Width 0.032,
    Height 0.032,
    Anchor TOPLEFT, 0.004, -0.001,
}
Frame "SIMPLEFRAME" "SimpleInfoPanelIconDamage" {
    Height 0.03125,
    Texture "InfoPanelIconBackdrop" INHERITS "InfoPanelIconTemplate" {
    }
    String "InfoPanelIconLabel" {
        SetPoint TOPLEFT, "InfoPanelIconBackdrop", TOPRIGHT, 0.0, -0.003,
    }
    String "InfoPanelIconValue" {
        SetPoint TOPLEFT, "InfoPanelIconLabel", BOTTOMLEFT, 0.005, -0.003,
    }
}
Frame "SIMPLEFRAME" "SimpleInfoPanelIconArmor" {
    Height 0.03125,
    Texture "InfoPanelIconBackdrop" INHERITS "InfoPanelIconTemplate" {
    }
    String "InfoPanelIconLabel" {
        SetPoint TOPLEFT, "InfoPanelIconBackdrop", TOPRIGHT, 0.0, -0.003,
    }
    String "InfoPanelIconValue" {
        SetPoint TOPLEFT, "InfoPanelIconLabel", BOTTOMLEFT, 0.005, -0.003,
    }
}
Frame "SIMPLEFRAME" "SimpleInfoPanelIconHero" {
    Height 0.0625,
    Texture "InfoPanelIconHeroIcon" INHERITS "InfoPanelIconTemplate" {
        Anchor LEFT, 0.004, 0.0,
    }
    Frame "SIMPLEFRAME" "SimpleInfoPanelIconHeroText" {
        SetPoint LEFT, "InfoPanelIconHeroIcon", RIGHT, 0.0, 0.0,
        SetPoint TOP, "SimpleInfoPanelIconHero", TOP, 0.0, 0.0,
        String "InfoPanelIconHeroStrengthLabel" {
            Anchor TOPLEFT, 0.0, -0.003,
        }
        String "InfoPanelIconHeroStrengthValue" {
            SetPoint TOPLEFT, "InfoPanelIconHeroStrengthLabel", BOTTOMLEFT, 0.005, 0.0,
        }
        String "InfoPanelIconHeroAgilityLabel" {
            SetPoint TOPLEFT, "InfoPanelIconHeroStrengthValue", BOTTOMLEFT, -0.005, -0.004,
        }
        String "InfoPanelIconHeroAgilityValue" {
            SetPoint TOPLEFT, "InfoPanelIconHeroAgilityLabel", BOTTOMLEFT, 0.005, 0.0,
        }
        String "InfoPanelIconHeroIntellectLabel" {
            SetPoint TOPLEFT, "InfoPanelIconHeroAgilityValue", BOTTOMLEFT, -0.005, -0.004,
        }
        String "InfoPanelIconHeroIntellectValue" {
            SetPoint TOPLEFT, "InfoPanelIconHeroIntellectLabel", BOTTOMLEFT, 0.005, 0.0,
        }
    }
}
"#;
        let strings = "COLON_DAMAGE \"Damage:\",\nCOLON_ARMOR \"Armor:\",\nCOLON_STRENGTH \"Strength:\",\nCOLON_AGILITY \"Agility:\",\nCOLON_INTELLECT \"Intelligence:\",\n";
        let fdf = Fdf::parse(&normalize(source).unwrap()).unwrap();
        let primary = strings.replace("COLON_ARMOR \"Armor:\",\n", "");
        let rows = stat_rows(&fdf, &primary, "COLON_ARMOR \"Armor:\",\n").unwrap();
        assert!(stat_rows(&fdf, &primary, "").is_err());
        assert_eq!(rows.damage_height, 0.03125);
        assert_eq!(
            stat_rows(&fdf, strings, "COLON_ARMOR \"other\",\n")
                .unwrap()
                .armor,
            "Armor:"
        );
        assert_eq!(
            (
                rows.damage.as_str(),
                rows.armor.as_str(),
                rows.strength.as_str(),
                rows.agility.as_str(),
                rows.intellect.as_str()
            ),
            (
                "Damage:",
                "Armor:",
                "Strength:",
                "Agility:",
                "Intelligence:"
            )
        );
        assert_eq!(rows.hero_icon, [0.004, 0.0]);
        assert_eq!(rows.hero_height, 0.0625);
        assert_eq!(hero_icon_index("STR").unwrap(), 0);
        assert_eq!(hero_icon_index("AGI").unwrap(), 1);
        assert_eq!(hero_icon_index("INT").unwrap(), 2);
        assert!(hero_icon_index("Neutral").is_err());
        assert_eq!(rows.hero_text_x, 0.0);
        assert_eq!(rows.hero_top_y, 0.0);
        assert_eq!(rows.strength_at, [0.0, -0.003]);
        assert_eq!(rows.hero_value_at, [0.005, 0.0]);
        assert_eq!(rows.hero_step_at, [-0.005, -0.004]);
    }
    #[test]
    fn default_raster_path_accepts_font_forms_and_refuses_nondefault_flags() {
        assert!(default_font_record("fixture", "\"Face\", 0.01", Some("\"FIXEDSIZE\"")).is_err());
        assert!(default_font_record("fixture", "\"Face\", 0.01, \"\"", None).is_ok());
        assert!(default_font_record("fixture", "\"Face\", 0.01, \"OUTLINE\"", None).is_err());
        assert!(default_font_record("fixture", "\"Face\", 0.01", None).is_ok());
    }
    #[cfg(all(feature = "test-fixtures", not(target_arch = "wasm32")))]
    #[test]
    #[ignore = "requires selected PCX_NATIVE_CHAPTER_* inputs"]
    fn selected_chapter_unit_panel_projects_live_selection_and_retires_it() {
        use bevy::ecs::system::RunSystemOnce;
        let mut app = crate::native_campaign::tests::started_app();
        let camera = app.world_mut().spawn_empty().id();
        app.insert_resource(CampaignCamera::active_for_test(camera))
            .init_resource::<UnitPanel>()
            .init_resource::<Assets<Font>>()
            .init_resource::<Assets<Image>>();
        let (revision, path, hero, other, witness) = {
            let mut session = app
                .world_mut()
                .resource_mut::<MapScriptSession<MapStartupHost>>();
            let witness = session.session_witness().unwrap();
            let host = session.host().unwrap();
            let units = host
                .objects()
                .executed_units()
                .filter(|(_, u)| u.shown && !u.combat.as_ref().is_some_and(|c| c.dead))
                .collect::<Vec<_>>();
            let hero = units
                .iter()
                .find(|(_, u)| u.definition.rawcode == *b"Hart")
                .unwrap()
                .0;
            let other = units
                .iter()
                .find(|(_, u)| u.abilities.as_ref().is_some_and(|a| a.hero.is_none()))
                .unwrap()
                .0;
            let requests = app.world().resource::<MapRequests>();
            let b = requests.bindings.as_ref().unwrap();
            (
                b.revision,
                b.receipts.map.path.to_string(),
                hero,
                other,
                witness,
            )
        };
        // The native rules select the console frame key; no test placement fits.
        let install =
            std::path::PathBuf::from(std::env::var("PCX_NATIVE_CHAPTER_INSTALL").unwrap());
        let rules = crate::menu_lighting::with_client_image(Some(&install), |path, bytes| {
            InventoryRules::reviewed_legacy(
                bytes,
                AssetIdentity {
                    source: path.into(),
                    edition: "test".into(),
                    version: "selected".into(),
                },
            )
        })
        .unwrap();
        let console = {
            let requests = app.world().resource::<MapRequests>();
            let b = requests.bindings.as_ref().unwrap();
            let reader = app
                .world()
                .resource::<SelectedMapSources>()
                .for_receipts(&b.receipts)
                .unwrap();
            let mut receipts = Vec::new();
            let skin =
                SkinTable::parse(&text(&reader, r"UI\war3skins.txt", &mut receipts).unwrap())
                    .unwrap();
            let mut session = app
                .world_mut()
                .resource_mut::<MapScriptSession<MapStartupHost>>();
            let sections = crate::campaign_hud::race_sections(
                &skin,
                session
                    .host()
                    .unwrap()
                    .objects()
                    .local_race_preference_constant()
                    .unwrap(),
            )
            .unwrap();
            skin_file(&skin, &sections, &rules.console_key).unwrap()
        };
        let parent = app
            .world_mut()
            .spawn(crate::hud_render::HudSourceAttachment {
                source_label: "selected fixture".into(),
                frame: console,
                source_member: CONSOLE.into(),
                receipt_path: path,
                binding_revision: revision,
            })
            .id();
        let select = |world: &mut World, ids: &[pcx_script::HandleId]| {
            world
                .resource_mut::<MapScriptSession<MapStartupHost>>()
                .host()
                .unwrap()
                .objects_mut()
                .select_units(ids, true)
        };
        select(app.world_mut(), &[hero]);
        app.world_mut().run_system_once(project).unwrap();
        let state = app.world().resource::<UnitPanel>();
        assert!(state.last_error.is_none(), "{:?}", state.last_error);
        assert_eq!(state.view.as_ref().unwrap().name, "Arthas");
        assert!(state.view.as_ref().unwrap().class.is_some());
        assert!(state.view.as_ref().unwrap().damage.contains(" - "));
        assert!(!state.view.as_ref().unwrap().strength.is_empty());
        assert!(!state.view.as_ref().unwrap().armor.is_empty());
        assert_eq!(state.parent, Some(parent));
        assert!(state.receipt_count() > 0);
        assert!(Weak::ptr_eq(state.witness.as_ref().unwrap(), &witness));
        let status_text = state.source.as_ref().unwrap().status_text.clone();
        let status_font = state.source.as_ref().unwrap().fonts[2].id();
        let policy = state.source.as_ref().unwrap().font_policy.clone();
        let previous = state.view.as_ref().unwrap().health.clone();
        let source = state.source.as_ref().unwrap();
        let view = state.view.as_ref().unwrap();
        let expected = [
            source.armor_icons[view.armor_icon].id(),
            source.damage_icons[view.damage_icon.unwrap()].id(),
        ];
        let owned_icons = source
            .armor_icons
            .iter()
            .chain(&source.damage_icons)
            .cloned()
            .collect::<Vec<_>>();
        let image_root = state.root.unwrap();
        let raster_roots = app
            .world_mut()
            .query::<(
                &crate::hud_render::SourceFont,
                &bevy::ui::widget::TextAtlasFilter,
                &bevy::ui::widget::TextAlphaTest,
            )>()
            .iter(app.world())
            .filter(|(font, _, _)| Arc::ptr_eq(&font.policy, &policy))
            .inspect(|(_, filter, alpha)| {
                assert_eq!(
                    matches!(**filter, bevy::ui::widget::TextAtlasFilter::Nearest),
                    policy.default_font_point_sampling()
                );
                assert_eq!(alpha.0, policy.font_alpha_reference());
            })
            .count();
        assert!(
            raster_roots > 0,
            "unit-panel labels must bind the selected raster policy"
        );
        let mut spans = app.world_mut().query::<&TextSpan>();
        assert_eq!(
            spans
                .iter(app.world())
                .filter(|span| span.0 == status_text)
                .count(),
            1
        );
        let mut query = app
            .world_mut()
            .query::<(&ImageNode, &crate::hud_render::SourceImageRect)>();
        for expected in expected {
            let mounted = query
                .iter(app.world())
                .filter(|(image, _)| image.image.id() == expected)
                .collect::<Vec<_>>();
            assert_eq!(mounted.len(), 1);
            assert_eq!(
                mounted[0].0.image_mode,
                bevy::ui::widget::NodeImageMode::Stretch
            );
            assert_eq!(mounted[0].1.root, Some(image_root));
        }
        {
            use pcx_script::{Host, Value};
            let mut session = app
                .world_mut()
                .resource_mut::<MapScriptSession<MapStartupHost>>();
            let life = session.global("UNIT_STATE_LIFE").unwrap();
            let objects = session.host().unwrap().objects_mut();
            objects
                .native(
                    "SetUnitState",
                    &[Value::Handle(hero), life, Value::Real(7.2)],
                )
                .unwrap();
        }
        app.world_mut().run_system_once(project).unwrap();
        assert_ne!(
            app.world()
                .resource::<UnitPanel>()
                .view
                .as_ref()
                .unwrap()
                .health,
            previous
        );
        select(app.world_mut(), &[other]);
        app.world_mut().run_system_once(project).unwrap();
        assert_eq!(
            app.world()
                .resource::<UnitPanel>()
                .view
                .as_ref()
                .unwrap()
                .unit,
            other
        );
        assert!(
            app.world()
                .resource::<UnitPanel>()
                .view
                .as_ref()
                .unwrap()
                .class
                .is_none()
        );
        select(app.world_mut(), &[]);
        app.world_mut().run_system_once(project).unwrap();
        let state = app.world().resource::<UnitPanel>();
        assert!(state.view.is_none());
        assert_eq!(
            app.world()
                .get::<Node>(state.root.unwrap())
                .unwrap()
                .display,
            Display::None
        );
        let root = state.root.unwrap();
        app.world_mut()
            .resource_mut::<MapScriptSession<MapStartupHost>>()
            .clear();
        app.world_mut().run_system_once(project).unwrap();
        assert!(app.world().resource::<UnitPanel>().source.is_none());
        assert!(app.world().get_entity(root).is_err());
        assert!(!app.world().resource::<Assets<Font>>().contains(status_font));
        assert!(
            owned_icons
                .iter()
                .all(|image| !app.world().resource::<Assets<Image>>().contains(image.id()))
        );
    }
}
