//! Learned command icons under the receipt-bound, authored console parent.
use crate::campaign_hud::upper_buttons::{read, skin_file, source_image_sampler, text};
use bevy::{
    ecs::system::SystemParam, picking::events::PointerPress, prelude::*, ui_widgets::Button,
};
use pcx_play::{
    ability_profile,
    command_hotkey::{CustomKeys, Field, Hotkey, at_rank},
    command_layout::Rules,
    hero_bar_layout,
    map_startup_host::MapStartupHost,
    playercolor_host::ObjectHost,
};
use pcx_script::HandleId;
use peacecraft3::{
    browser_configuration::SelectedMapSources,
    campaign_camera::{CampaignCamera, CampaignCameraSet},
    campaign_presentation::{CampaignInterface, CampaignPresentationSet},
    map_binding::AssetReceipt,
    map_requests::MapRequests,
    map_script_session::MapScriptSession,
};
use std::{
    collections::HashMap,
    sync::{Arc, Weak},
};

mod group_panel;

const SKIN: &str = r"UI\war3skins.txt";
const CONSOLE: &str = r"UI\FrameDef\UI\ConsoleUI.fdf";
// Application read/cache ceilings, not authored icon dimensions or slot counts.
const MAX_IMAGES: usize = 64;
const MAX_RETAINED: usize = 32 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    TargetUnit,
    Immediate,
    Train(i32),
    /// Cancels the shared training queue's FIFO `slot` of the button's unit.
    /// The slot is the position in
    /// [`pcx_play::playercolor_host::ObjectHost::unit_training_queue`], not a
    /// script order id: the public `"cancel"` string converts to zero and is
    /// not a working cancellation order.
    TrainCancel(usize),
    BuildMenu,
    Build(i32),
    BuildCancel,
    CancelConstruction,
    Standard(pcx_play::standard_command::Kind),
    /// Opens the research submenu on this same grid.
    SkillMenu,
    /// Returns from the research submenu to the cast grid.
    SkillCancel,
    /// `SelectHeroSkill` for one admitted learnable alias.
    Learn(i32),
    /// A learned ability with authored `Art` and `Buttonpos` but no implemented command.
    /// Drawn in its slot; pressing it issues no order.
    DisplayOnly,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum SkillPage {
    #[default]
    Main,
    Skills,
    Builds,
}

#[derive(Component, Clone)]
pub(crate) struct ButtonOrder {
    pub unit: HandleId,
    pub kind: Kind,
    pub session: Weak<()>,
    /// Order id from the learned cast command. Cast clicks issue this id.
    pub order: Option<i32>,
}

/// A card button a key press reaches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ButtonPress {
    pub kind: Kind,
    pub order: Option<i32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CardUnavailable {
    Build(pcx_play::playercolor_host::BuildUnavailable),
    Train(pcx_play::playercolor_host::TrainUnavailable),
}

#[path = "campaign_command_overlays.rs"]
mod overlays;

#[derive(Component, Clone, Copy, Debug)]
pub(crate) struct CommandSlotAbility {
    pub(crate) unit: HandleId,
    pub(crate) ability: [u8; 4],
}

#[derive(Component, Clone, Copy, Debug)]
pub(crate) struct HeroSkillPulse {
    pub(crate) unit: HandleId,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Icon {
    active: bool,
    rank: Option<i32>,
    blocked_learning: bool,
    unavailable: Option<CardUnavailable>,
    kind: Kind,
    data: IconData,
    tooltip: Result<ability_profile::Tooltip, String>,
    mana_cost: Option<i32>,
    order: Option<i32>,
    ability: Option<[u8; 4]>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct IconData {
    art: String,
    position: [usize; 2],
    hotkey: Option<Hotkey>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct View {
    unit: HandleId,
    icons: Vec<Icon>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Header {
    current: Option<i32>,
    held: bool,
    hero: Option<(i32, i32)>,
    unit: HandleId,
    owner: HandleId,
    local: i32,
    shown: bool,
    dead: Option<bool>,
    movable: bool,
    can_attack: bool,
    constructing: bool,
}
struct Signature {
    header: Header,
    abilities: Vec<([u8; 4], i32, bool)>,
    builds: Vec<pcx_play::playercolor_host::BuildOption>,
    trains: Vec<pcx_play::playercolor_host::TrainOption>,
}

fn header(objects: &ObjectHost) -> Result<Option<Header>, String> {
    let Some(unit) = objects.active_unit()? else {
        return Ok(None);
    };
    let record = objects
        .executed_unit(unit)
        .map_err(|error| error.to_string())?;
    let local = objects
        .local_player_number()
        .ok_or("command card has no local player")?;
    if objects
        .player_settings(record.owner)
        .map_err(|error| error.to_string())?
        .number
        != local
    {
        return Ok(None);
    }
    Ok(Some(Header {
        current: record
            .activity
            .as_ref()
            .map(|_| objects.current_unit_order(unit))
            .transpose()
            .map_err(|e| e.to_string())?,
        held: record.activity.as_ref().is_some_and(|a| a.held()),
        hero: record
            .abilities
            .as_ref()
            .and_then(|a| a.hero.as_ref())
            .map(|h| (h.level, h.skill_points)),
        unit,
        owner: record.owner,
        local,
        shown: record.shown,
        dead: record.combat.as_ref().map(|combat| combat.dead),
        movable: record.activity.as_ref().is_some_and(|a| a.movable()),
        can_attack: record.combat.as_ref().is_some_and(|c| c.weapon.is_some()),
        constructing: objects
            .unit_construction(unit)
            .map_err(|e| e.to_string())?
            .is_some(),
    }))
}

fn unchanged(objects: &ObjectHost, previous: Option<&Signature>) -> Result<bool, String> {
    let current = header(objects)?;
    let (Some(current), Some(previous)) = (current, previous) else {
        return Ok(current.is_none() && previous.is_none());
    };
    if current != previous.header {
        return Ok(false);
    }
    let record = objects
        .executed_unit(current.unit)
        .map_err(|error| error.to_string())?;
    let mut old = previous.abilities.iter();
    for (ability, rank) in record
        .abilities
        .iter()
        .flat_map(|abilities| abilities.levels())
    {
        let available = objects
            .unit_ability_available(current.unit, ability)
            .map_err(|error| error.to_string())?;
        if old.next() != Some(&(ability, rank, available)) {
            return Ok(false);
        }
    }
    Ok(old.next().is_none()
        && build_options(objects, current.unit)? == previous.builds
        && train_options(objects, current.unit)? == previous.trains)
}

fn build_options(
    objects: &ObjectHost,
    unit: HandleId,
) -> Result<Vec<pcx_play::playercolor_host::BuildOption>, String> {
    if objects
        .unit_build_menu_ability(unit)
        .map_err(|e| e.to_string())?
        .is_none()
    {
        return Ok(Vec::new());
    }
    objects.unit_build_options(unit).map_err(|e| e.to_string())
}

fn train_options(
    objects: &ObjectHost,
    unit: HandleId,
) -> Result<Vec<pcx_play::playercolor_host::TrainOption>, String> {
    objects.unit_train_options(unit).map_err(|e| e.to_string())
}

fn snapshot(objects: &ObjectHost) -> Result<Option<Signature>, String> {
    let Some(header) = header(objects)? else {
        return Ok(None);
    };
    let record = objects
        .executed_unit(header.unit)
        .map_err(|error| error.to_string())?;
    let abilities = record
        .abilities
        .iter()
        .flat_map(|abilities| abilities.levels())
        .map(|(ability, rank)| {
            objects
                .unit_ability_available(header.unit, ability)
                .map(|available| (ability, rank, available))
                .map_err(|error| error.to_string())
        })
        .collect::<Result<Vec<_>, _>>()?;
    let builds = build_options(objects, header.unit)?;
    let trains = train_options(objects, header.unit)?;
    Ok(Some(Signature {
        header,
        abilities,
        builds,
        trains,
    }))
}

struct Source {
    active_art: String,
    active_material: Option<Handle<crate::glue_menu::AdditiveImage>>,
    badge_art: String,
    badge_font: Option<Handle<Font>>,
    badge_height: f32,
    disabled_path: String,
    rules: Rules,
    console: String,
    standard: Vec<(pcx_play::standard_command::Command, String)>,
    skill: (pcx_play::standard_command::MenuButton, String),
    cancel: (pcx_play::standard_command::MenuButton, String),
    cancel_build: (pcx_play::standard_command::MenuButton, String),
    /// `CustomKeys.txt` entries; empty when the option is off or no file exists.
    custom_keys: CustomKeys,
    /// Independent of the command grid: a failure here leaves the card mounted.
    hero_bar: Result<HeroBarSource, String>,
    /// Independent of the grid and the hero rows; draws its bars in the hero bar's styling.
    group_panel: Result<group_panel::Source, String>,
    images: HashMap<String, Handle<Image>>,
    failed: HashMap<String, String>,
    retained: usize,
    receipts: Vec<AssetReceipt>,
}

/// A button's hotkey: the `CustomKeys.txt` entry of its section when one exists, else the
/// profile's own. `section` is the object code or `Cmd` profile name, `rank` the zero-based
/// level the button stands for.
fn resolve_hotkey(
    custom: &CustomKeys,
    section: &str,
    field: Field,
    rank: usize,
    profile: Option<Hotkey>,
) -> Option<Hotkey> {
    match custom.get(section, field) {
        Some(custom) => at_rank(custom, rank),
        None => profile,
    }
}

impl Source {
    fn hotkey(
        &self,
        section: &str,
        field: Field,
        rank: usize,
        profile: Option<Hotkey>,
    ) -> Option<Hotkey> {
        resolve_hotkey(&self.custom_keys, section, field, rank, profile)
    }

    /// As [`Self::hotkey`] for sources that hold a letter.
    fn letter_hotkey(
        &self,
        section: &str,
        field: Field,
        rank: usize,
        letter: Option<char>,
    ) -> Option<Hotkey> {
        self.hotkey(
            section,
            field,
            rank,
            letter.and_then(|letter| Hotkey::letter(letter).ok()),
        )
    }
}

/// The `CustomKeys.txt` section of an object code.
fn section_of(code: [u8; 4]) -> String {
    pcx_objects::fourcc_text(code)
}

/// Hero-bar layout from the client and the skin art for its two status bars.
struct HeroBarSource {
    rules: hero_bar_layout::Rules,
    health_art: String,
    mana_art: String,
}

/// One hero-bar row: the unit and its authored icon.
#[derive(Clone, Debug, PartialEq, Eq)]
struct HeroRow {
    unit: HandleId,
    art: String,
}

/// Selects the hero. The press belongs to the hero bar, not to a command order.
#[derive(Component, Clone)]
pub(crate) struct HeroBarButton {
    unit: HandleId,
    session: Weak<()>,
}

/// A status-bar fill whose width follows the hero's live vitals.
struct HeroFill {
    entity: Entity,
    /// Full bar width as a percentage of the viewport width.
    full: f32,
    fraction: f32,
}

#[derive(Resource, Default)]
pub(crate) struct CommandCard {
    witness: Option<Weak<()>>,
    source: Option<Source>,
    attempted: bool,
    root: Option<Entity>,
    parent: Option<Entity>,
    view: Option<View>,
    page: SkillPage,
    shown: SkillPage,
    modal_disabled: bool,
    signature: Option<Signature>,
    pending_pointer: bool,
    custom_keys_settled: bool,
    pub last_error: Option<String>,
    hero_root: Option<Entity>,
    hero_parent: Option<Entity>,
    hero_rows: Vec<HeroRow>,
    hero_modal_disabled: bool,
    hero_fills: Vec<HeroFill>,
    pub hero_error: Option<String>,
    group: group_panel::State,
}

impl CommandCard {
    pub(crate) fn world_frame(&self) -> Option<[f32; 4]> {
        let rules = &self.source.as_ref()?.rules;
        let r = rules.world_frame;
        Some([
            r.x / rules.viewport[0],
            1. - (r.y + r.height) / rules.viewport[1],
            r.width / rules.viewport[0],
            r.height / rules.viewport[1],
        ])
    }

    pub fn receipt_count(&self) -> usize {
        self.source
            .as_ref()
            .map_or(0, |source| source.receipts.len())
    }

    /// The enabled button of `unit`'s card that a pressed key triggers, first in card order.
    /// `keys` are virtual-key codes. Only the buttons on the shown page count, as on the
    /// client's card (`0x638ed0` walks the button grid).
    pub(crate) fn button_for_keys(&self, unit: HandleId, keys: &[u32]) -> Option<ButtonPress> {
        if self.last_error.is_some() {
            return None;
        }
        self.view
            .iter()
            .filter(|view| view.unit == unit)
            .flat_map(|view| &view.icons)
            .filter(|icon| icon.unavailable.is_none() && !icon.blocked_learning)
            .find(|icon| {
                icon.data
                    .hotkey
                    .is_some_and(|hotkey| keys.iter().any(|&key| hotkey.matches(key)))
            })
            .map(|icon| ButtonPress {
                kind: icon.kind,
                order: icon.order,
            })
    }

    #[cfg(test)]
    #[allow(
        dead_code,
        reason = "test-only helper; consumed by feature-gated tests"
    )]
    pub(crate) fn build_page_open(&self) -> bool {
        self.page == SkillPage::Builds
    }

    #[cfg(test)]
    #[allow(
        dead_code,
        reason = "test-only helper; consumed by feature-gated tests"
    )]
    pub(crate) fn skill_page_open(&self) -> bool {
        self.page == SkillPage::Skills
    }

    /// The source is built and its `CustomKeys.txt` overrides are not settled yet.
    pub(crate) fn wants_custom_keys(&self) -> bool {
        !self.custom_keys_settled && self.source.is_some()
    }

    /// Settles the overrides (possibly none) and rebuilds the shown buttons with them.
    pub(crate) fn set_custom_keys(&mut self, keys: CustomKeys) {
        self.custom_keys_settled = true;
        if let Some(source) = &mut self.source {
            source.custom_keys = keys;
        }
        self.signature = None;
    }

    /// Shows `buttons` for `unit` without a mounted console, for input tests.
    #[cfg(test)]
    #[allow(
        dead_code,
        reason = "test-only helper; consumed by feature-gated tests"
    )]
    pub(crate) fn show_buttons(&mut self, unit: HandleId, buttons: &[(Kind, Option<Hotkey>)]) {
        self.view = Some(View {
            unit,
            icons: buttons
                .iter()
                .map(|&(kind, hotkey)| Icon {
                    active: false,
                    rank: None,
                    blocked_learning: false,
                    unavailable: None,
                    kind,
                    data: IconData {
                        art: String::new(),
                        position: [0, 0],
                        hotkey,
                    },
                    tooltip: Err("input test".into()),
                    mana_cost: None,
                    order: None,
                    ability: None,
                })
                .collect(),
        });
    }

    pub(crate) fn open_builds(&mut self) {
        self.page = SkillPage::Builds;
    }

    pub(crate) fn open_skills(&mut self) {
        self.page = SkillPage::Skills;
    }

    pub(crate) fn close_skills(&mut self) {
        self.page = SkillPage::Main;
    }

    pub(crate) fn slot_extent(&self) -> Option<Vec2> {
        let slot = self.source.as_ref()?.rules.slot(0, 0).ok()?;
        Some(Vec2::new(slot.width, slot.height))
    }
}

#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct CommandCardSet;

#[derive(SystemParam)]
struct Inputs<'w, 's> {
    materials: ResMut<'w, Assets<crate::glue_menu::AdditiveImage>>,
    requests: Res<'w, MapRequests>,
    sources: Res<'w, SelectedMapSources>,
    camera: Res<'w, CampaignCamera>,
    prepared: Res<'w, crate::hud_render::HudPrepare>,
    launcher: Option<Res<'w, crate::launch_gui::Launcher>>,
    hud: Option<Res<'w, crate::campaign_hud::CampaignHud>>,
    frames: Query<'w, 's, (Entity, &'static crate::hud_render::HudSourceAttachment)>,
}

pub(crate) fn install(app: &mut App) {
    overlays::install(app);
    app.init_resource::<CommandCard>()
        .init_resource::<Assets<crate::glue_menu::AdditiveImage>>()
        .add_observer(capture_press)
        .add_systems(
            Update,
            (capture, project)
                .chain()
                .in_set(CommandCardSet)
                .after(crate::hud_render::HudRenderSet)
                .after(CampaignCameraSet)
                .after(crate::campaign_hud::CampaignHudSet)
                .before(CampaignPresentationSet),
        )
        .add_systems(
            Update,
            crate::campaign_custom_keys::load.after(CommandCardSet),
        )
        .add_systems(
            Update,
            select_hero
                .after(CommandCardSet)
                .before(crate::button_actions::clear),
        )
        .add_systems(
            Update,
            group_panel::click
                .after(CommandCardSet)
                .before(crate::button_actions::clear),
        );
}

// Presses the card owns: command buttons and hero-bar buttons.
type PressTarget = Or<(
    With<ButtonOrder>,
    With<HeroBarButton>,
    With<group_panel::GroupButton>,
)>;

fn capture_press(
    event: On<PointerPress>,
    buttons: Query<(), PressTarget>,
    mut card: ResMut<CommandCard>,
    presentation: Option<Res<peacecraft3::campaign_presentation::CampaignPresentation>>,
) {
    if buttons.contains(event.entity) && crate::button_actions::input_allowed(presentation) {
        card.pending_pointer = true;
    }
}

fn capture(mut card: ResMut<CommandCard>, mut hud: ResMut<crate::campaign_hud::CampaignHud>) {
    hud.pointer_consumed |= std::mem::take(&mut card.pending_pointer);
}

fn wanted(objects: &ObjectHost, source: &Source, page: SkillPage) -> Result<Option<View>, String> {
    let Some(unit) = objects.active_unit()? else {
        return Ok(None);
    };
    let record = objects
        .executed_unit(unit)
        .map_err(|error| error.to_string())?;
    if objects
        .player_settings(record.owner)
        .map_err(|error| error.to_string())?
        .number
        != objects
            .local_player_number()
            .ok_or("command card has no local player")?
    {
        return Ok(None);
    }
    if objects
        .unit_construction(unit)
        .map_err(|e| e.to_string())?
        .is_some()
    {
        let (cancel, art) = &source.cancel_build;
        return Ok(Some(View {
            unit,
            icons: vec![Icon {
                active: false,
                rank: None,
                blocked_learning: false,
                unavailable: None,
                kind: Kind::CancelConstruction,
                data: IconData {
                    art: art.clone(),
                    position: cancel.position,
                    hotkey: source.hotkey("CmdCancelBuild", Field::Hotkey, 0, Some(cancel.hotkey)),
                },
                tooltip: Ok(cancel.tooltip.clone()),
                mana_cost: None,
                order: None,
                ability: None,
            }],
        }));
    }
    if page == SkillPage::Builds {
        return building_page(objects, unit, source);
    }
    if page == SkillPage::Skills {
        return research_page(objects, unit, source);
    }
    let mut icons = Vec::new();
    let current = record
        .activity
        .as_ref()
        .map(|_| objects.current_unit_order(unit))
        .transpose()
        .map_err(|e| e.to_string())?;
    for (profile, art) in &source.standard {
        if let Some(order) = objects
            .standard_command_order(unit, profile.kind)
            .map_err(|e| e.to_string())?
        {
            if icons
                .iter()
                .any(|icon: &Icon| icon.data.position == profile.position)
            {
                return Err("standard commands collide at the same authored Buttonpos".into());
            }
            icons.push(Icon {
                active: current.is_some_and(|current| {
                    standard_active(
                        profile.kind,
                        order,
                        current,
                        record.activity.as_ref().is_some_and(|a| a.held()),
                    )
                }),
                rank: None,
                blocked_learning: false,
                unavailable: None,
                kind: Kind::Standard(profile.kind),
                data: IconData {
                    art: art.clone(),
                    position: profile.position,
                    hotkey: source.hotkey(
                        profile.kind.profile(),
                        Field::Hotkey,
                        0,
                        Some(profile.hotkey),
                    ),
                },
                tooltip: Ok(profile.tooltip.clone()),
                mana_cost: None,
                order: None,
                ability: None,
            });
        }
    }
    let mut represented = Vec::new();
    for (kind, command) in [
        (Kind::TargetUnit, objects.holy_light_command(unit)),
        (Kind::TargetUnit, objects.chain_lightning_command(unit)),
        (Kind::Immediate, objects.water_elemental_command(unit)),
    ] {
        if let Some(command) = command.map_err(|error| error.to_string())? {
            represented.push(command.ability);
            let data = objects
                .ability_button(unit, command.ability)
                .map_err(|error| error.to_string())?
                .ok_or("command has no learned presentation")?;
            pcx_assets::AssetPath::new(&data.art).map_err(|error| error.to_string())?;
            if icons
                .iter()
                .any(|icon: &Icon| icon.data.position == data.position)
            {
                return Err("implemented commands collide at the same authored Buttonpos".into());
            }
            let tooltip = objects
                .ability_tooltip(unit, command.ability)
                .map_err(|e| e.to_string())
                .and_then(|tip| tip.ok_or("command has no learned tooltip".into()));
            let mana_cost = objects
                .ability_mana_cost(unit, command.ability)
                .ok()
                .flatten();
            icons.push(Icon {
                active: false,
                rank: None,
                blocked_learning: false,
                unavailable: None,
                kind,
                data: IconData {
                    art: data.art,
                    position: data.position,
                    hotkey: source.letter_hotkey(
                        &section_of(command.ability),
                        Field::Hotkey,
                        usize::try_from(data.rank.saturating_sub(1)).unwrap_or(0),
                        Some(command.hotkey),
                    ),
                },
                tooltip,
                mana_cost,
                order: Some(command.order),
                ability: Some(command.ability),
            });
        }
    }
    for option in train_options(objects, unit)? {
        let kind = option.kind.to_be_bytes();
        let definition = objects
            .unit_catalog()
            .map_err(|e| e.to_string())?
            .resolve(kind)
            .map_err(|e| format!("training unit {kind:?}: {e:?}"))?;
        let command = pcx_play::training_command::Command::read(&definition)?;
        if icons
            .iter()
            .any(|icon| icon.data.position == command.position)
        {
            return Err("training commands collide at the same authored Buttonpos".into());
        }
        icons.push(Icon {
            active: false,
            rank: None,
            blocked_learning: false,
            unavailable: option.unavailable.map(CardUnavailable::Train),
            kind: Kind::Train(command.kind),
            data: IconData {
                art: command.art,
                position: command.position,
                hotkey: source.letter_hotkey(
                    &section_of(command.kind.to_be_bytes()),
                    Field::Hotkey,
                    0,
                    command.hotkey,
                ),
            },
            tooltip: train_tooltip(command.tooltip, &option),
            mana_cost: None,
            order: None,
            ability: None,
        });
    }
    if let Some(command) = objects
        .unit_build_menu_command(unit)
        .map_err(|e| e.to_string())?
    {
        if icons
            .iter()
            .any(|icon| icon.data.position == command.position)
        {
            return Err("build menu collides at the authored Buttonpos".into());
        }
        icons.push(Icon {
            active: false,
            rank: None,
            blocked_learning: false,
            unavailable: None,
            kind: Kind::BuildMenu,
            data: IconData {
                art: command.art,
                position: command.position,
                hotkey: source.letter_hotkey(
                    &section_of(command.ability),
                    Field::Hotkey,
                    0,
                    command.hotkey,
                ),
            },
            tooltip: command.tooltip,
            mana_cost: None,
            order: None,
            ability: None,
        });
    }
    let listed = objects
        .learnable_skills(unit)
        .map_err(|error| error.to_string())?;
    if !listed.is_empty() {
        let (button, art) = &source.skill;
        if icons
            .iter()
            .any(|icon: &Icon| icon.data.position == button.position)
        {
            return Err("hero abilities collide at the same authored Buttonpos".into());
        }
        icons.push(Icon {
            active: false,
            rank: None,
            blocked_learning: false,
            unavailable: None,
            kind: Kind::SkillMenu,
            data: IconData {
                art: art.clone(),
                position: button.position,
                hotkey: source.hotkey("CmdSelectSkill", Field::Hotkey, 0, Some(button.hotkey)),
            },
            tooltip: Ok(button.tooltip.clone()),
            mana_cost: None,
            order: None,
            ability: None,
        });
    }
    represented.extend(
        objects
            .unit_build_menu_ability(unit)
            .map_err(|e| e.to_string())?,
    );
    let learned = objects
        .learned_ability_buttons(unit)
        .map_err(|error| error.to_string())?;
    for data in display_only(learned, &represented, &icons) {
        pcx_assets::AssetPath::new(&data.art).map_err(|error| error.to_string())?;
        let tooltip = objects
            .ability_tooltip(unit, data.ability)
            .map_err(|e| e.to_string())
            .and_then(|tip| tip.ok_or("command has no learned tooltip".into()));
        let mana_cost = objects.ability_mana_cost(unit, data.ability).ok().flatten();
        icons.push(Icon {
            active: false,
            rank: None,
            blocked_learning: false,
            unavailable: None,
            kind: Kind::DisplayOnly,
            data: IconData {
                art: data.art,
                position: data.position,
                hotkey: None,
            },
            tooltip,
            mana_cost,
            order: None,
            ability: Some(data.ability),
        });
    }
    Ok(Some(View { unit, icons }))
}

/// Learned buttons the card does not already draw. The first button in a slot wins, so an
/// implemented command is never displaced; ability order decides between display-only
/// buttons that share a slot (for example gather and return-resources).
fn display_only(
    learned: Vec<ability_profile::Button>,
    represented: &[[u8; 4]],
    icons: &[Icon],
) -> Vec<ability_profile::Button> {
    let mut taken: Vec<[usize; 2]> = icons.iter().map(|icon| icon.data.position).collect();
    let mut shown = Vec::new();
    for button in learned {
        if represented.contains(&button.ability) || taken.contains(&button.position) {
            continue;
        }
        taken.push(button.position);
        shown.push(button);
    }
    shown
}

fn building_page(
    objects: &ObjectHost,
    unit: HandleId,
    source: &Source,
) -> Result<Option<View>, String> {
    if objects
        .unit_build_menu_ability(unit)
        .map_err(|e| e.to_string())?
        .is_none()
    {
        return Ok(None);
    }
    let mut icons = Vec::new();
    for choice in crate::campaign_build_ui::choices(objects, unit)? {
        let command = choice.command;
        if icons
            .iter()
            .any(|icon: &Icon| icon.data.position == command.position)
        {
            return Err("building choices collide at the authored Buttonpos".into());
        }
        icons.push(Icon {
            active: false,
            rank: None,
            blocked_learning: false,
            unavailable: choice.unavailable.map(CardUnavailable::Build),
            kind: Kind::Build(command.kind),
            data: IconData {
                art: command.art,
                position: command.position,
                hotkey: source.letter_hotkey(
                    &section_of(command.kind.to_be_bytes()),
                    Field::Hotkey,
                    0,
                    command.hotkey,
                ),
            },
            tooltip: command.tooltip,
            mana_cost: None,
            order: None,
            ability: None,
        });
    }
    let (cancel, art) = &source.cancel;
    if icons
        .iter()
        .any(|icon| icon.data.position == cancel.position)
    {
        return Err("build cancel collides at the authored Buttonpos".into());
    }
    icons.push(Icon {
        active: false,
        rank: None,
        blocked_learning: false,
        unavailable: None,
        kind: Kind::BuildCancel,
        data: IconData {
            art: art.clone(),
            position: cancel.position,
            hotkey: source.hotkey("CmdCancel", Field::Hotkey, 0, Some(cancel.hotkey)),
        },
        tooltip: Ok(cancel.tooltip.clone()),
        mana_cost: None,
        order: None,
        ability: None,
    });
    Ok(Some(View { unit, icons }))
}

fn research_page(
    objects: &ObjectHost,
    unit: HandleId,
    source: &Source,
) -> Result<Option<View>, String> {
    let mut icons = Vec::new();
    for skill in objects
        .learnable_skills(unit)
        .map_err(|error| error.to_string())?
    {
        let Some(icon) = objects
            .research_icon(unit, skill.alias)
            .map_err(|error| error.to_string())?
        else {
            continue;
        };
        if icons
            .iter()
            .any(|existing: &Icon| existing.data.position == icon.position)
        {
            return Err("research icons collide at the same authored Researchbuttonpos".into());
        }
        icons.push(Icon {
            active: false,
            rank: Some(icon.rank),
            blocked_learning: icon.block.is_some(),
            unavailable: None,
            kind: Kind::Learn(i32::from_be_bytes(icon.ability)),
            data: IconData {
                art: icon.art,
                position: icon.position,
                hotkey: source.letter_hotkey(
                    &section_of(icon.ability),
                    Field::Researchhotkey,
                    usize::try_from(icon.rank.saturating_sub(1)).unwrap_or(0),
                    Some(icon.hotkey),
                ),
            },
            tooltip: Ok(pcx_play::ability_profile::Tooltip {
                title: icon.title,
                description: icon.description,
            }),
            mana_cost: None,
            order: None,
            ability: None,
        });
    }
    let (button, art) = &source.cancel;
    if icons
        .iter()
        .any(|icon| icon.data.position == button.position)
    {
        return Err("research cancel collides with a research icon".into());
    }
    icons.push(Icon {
        active: false,
        rank: None,
        blocked_learning: false,
        unavailable: None,
        kind: Kind::SkillCancel,
        data: IconData {
            art: art.clone(),
            position: button.position,
            hotkey: source.hotkey("CmdCancel", Field::Hotkey, 0, Some(button.hotkey)),
        },
        tooltip: Ok(button.tooltip.clone()),
        mana_cost: None,
        order: None,
        ability: None,
    });
    Ok(Some(View { unit, icons }))
}

fn read_standard_profiles(
    reader: &pcx_assets::Resolver,
    receipts: &mut Vec<AssetReceipt>,
) -> Result<
    (
        Vec<pcx_play::standard_command::Command>,
        pcx_play::standard_command::MenuButton,
        pcx_play::standard_command::MenuButton,
        pcx_play::standard_command::MenuButton,
    ),
    String,
> {
    use pcx_objects::editor::{Editor, EditorReadLimits, TxtRole};
    let listed: Vec<String> = [TxtRole::CommandFunc, TxtRole::CommandStrings]
        .into_iter()
        .flat_map(|role| role.files().iter().map(|path| (*path).to_owned()))
        .collect();
    let editor = Editor::from_reader(
        std::path::Path::new("selected command UI resolver"),
        &listed,
        EditorReadLimits {
            max_listed_paths: listed.len(),
            max_asset_bytes: 4 << 20,
            max_aggregate_input_bytes: 8 << 20,
        },
        |path| {
            if listed.iter().any(|member| member == path) {
                read(reader, path, 4 << 20, receipts)
                    .map(Some)
                    .map_err(std::io::Error::other)
            } else {
                Ok(None)
            }
        },
    )
    .map_err(|e| e.to_string())?;
    let standard = pcx_play::standard_command::Kind::ALL
        .into_iter()
        .map(|kind| pcx_play::standard_command::Command::read(&editor, kind))
        .collect::<Result<Vec<_>, _>>()?;
    let skill = pcx_play::standard_command::MenuButton::read(&editor, "CmdSelectSkill")?;
    let cancel = pcx_play::standard_command::MenuButton::read(&editor, "CmdCancel")?;
    let cancel_build = pcx_play::standard_command::MenuButton::read(&editor, "CmdCancelBuild")?;
    Ok((standard, skill, cancel, cancel_build))
}

fn reset(
    commands: &mut Commands,
    card: &mut CommandCard,
    images: &mut Assets<Image>,
    fonts: &mut Assets<Font>,
    materials: &mut Assets<crate::glue_menu::AdditiveImage>,
    witness: Option<Weak<()>>,
) {
    for root in [card.root, card.hero_root, card.group.root()]
        .into_iter()
        .flatten()
    {
        commands.entity(root).try_despawn();
    }
    if let Some(source) = card.source.take() {
        if let Some(material) = source.active_material {
            materials.remove(material.id());
        }
        if let Ok(mut group) = source.group_panel {
            group.release(materials);
        }
        if let Some(font) = source.badge_font {
            fonts.remove(font.id());
        }
        for image in source.images.values() {
            images.remove(image.id());
        }
    }
    *card = CommandCard {
        witness,
        ..default()
    };
}

fn image(
    reader: &pcx_assets::Resolver,
    source: &mut Source,
    path: &str,
    images: &mut Assets<Image>,
) -> Result<Handle<Image>, String> {
    if let Some(image) = source.images.get(path) {
        return Ok(image.clone());
    }
    if let Some(error) = source.failed.get(path) {
        return Err(error.clone());
    }
    if source.images.len() + source.failed.len() >= MAX_IMAGES {
        return Err("command image cache budget exceeded".into());
    }
    let result: Result<Handle<Image>, String> = (|| {
        let mut receipts = Vec::new();
        let bytes = read(reader, path, 4 << 20, &mut receipts)?;
        let remaining = MAX_RETAINED
            .checked_sub(source.retained)
            .ok_or("command image aggregate budget")?;
        let texture = pcx_gfx::load_image_bounded(&bytes, path, remaining.min(16 << 20))
            .map_err(|error| error.to_string())?;
        let retained = source
            .retained
            .checked_add(texture.rgba_bytes().ok_or("command image size")?)
            .filter(|bytes| *bytes <= MAX_RETAINED)
            .ok_or("command image aggregate budget")?;
        let mut decoded = crate::menu_composition::image(&texture);
        decoded.sampler = bevy::image::ImageSampler::Descriptor(source_image_sampler(
            source.rules.icon_repeat,
            source.rules.icon_filters,
        )?);
        let handle = images.add(decoded);
        source.images.insert(path.into(), handle.clone());
        source.retained = retained;
        source.receipts.extend(receipts);
        Ok(handle)
    })();
    if let Err(error) = &result {
        source.failed.insert(path.into(), error.clone());
    }
    result
}

fn standard_active(
    kind: pcx_play::standard_command::Kind,
    order: i32,
    current: i32,
    held: bool,
) -> bool {
    use pcx_play::standard_command::Kind;
    if held {
        return kind == Kind::Hold;
    }
    if kind == Kind::Hold {
        return false;
    }
    (kind == Kind::Stop && current == 0) || current == order
}

fn command_art(source: &Source, icon: &Icon, modal_disabled: bool) -> Result<String, String> {
    if icon.blocked_learning {
        return source
            .rules
            .disabled_art(&source.disabled_path, &icon.data.art);
    }
    if modal_disabled
        && let Ok(disabled) = source
            .rules
            .disabled_art(&source.disabled_path, &icon.data.art)
        && source.images.contains_key(&disabled)
    {
        return Ok(disabled);
    }
    Ok(icon.data.art.clone())
}

/// The authored unavailability reason, for tooltips. Names the gate, not a
/// workaround: the enqueue path re-checks the same gate and refuses there.
fn train_unavailable_reason(
    unavailable: pcx_play::playercolor_host::TrainUnavailable,
) -> &'static str {
    use pcx_play::playercolor_host::TrainUnavailable as Unavailable;
    match unavailable {
        Unavailable::Paused => "the producer is paused",
        Unavailable::Hero => "hero training is not admitted",
        Unavailable::QueueFull => "the training queue is full",
        Unavailable::Requirements => "requirements are not met",
        Unavailable::Limit => "the tech limit is reached",
        Unavailable::Resources => "more gold or lumber is needed",
        Unavailable::Food => "more food capacity is needed",
    }
}

/// The button's authored tip with its resolved cost, per-entry cancellation
/// refund and readiness appended. Costs and refunds resolve the same unit
/// catalog and map overrides the enqueue path uses.
fn train_tooltip(
    tooltip: Result<ability_profile::Tooltip, String>,
    option: &pcx_play::playercolor_host::TrainOption,
) -> Result<ability_profile::Tooltip, String> {
    let mut tip = tooltip?;
    tip.description.push_str(&format!(
        "|n|nCost: {} gold, {} lumber, {} food, {} sec.|nRefund on cancel: {} gold, {} lumber.",
        option.gold,
        option.lumber,
        option.food,
        option.duration,
        option.refund_gold,
        option.refund_lumber
    ));
    if let Some(unavailable) = option.unavailable {
        tip.description.push_str(&format!(
            "|nUnavailable: {}.",
            train_unavailable_reason(unavailable)
        ));
    }
    Ok(tip)
}

fn paint(
    commands: &mut Commands,
    root: Entity,
    source: &Source,
    view: &View,
    witness: &Weak<()>,
    modal_disabled: bool,
) -> Result<(), String> {
    let mut nodes = Vec::new();
    for icon in &view.icons {
        let rect = source
            .rules
            .slot(icon.data.position[0], icon.data.position[1])?;
        let art = command_art(source, icon, modal_disabled)?;
        let image = source
            .images
            .get(&art)
            .ok_or("command icon is not decoded")?
            .clone();
        nodes.push((
            Node {
                position_type: PositionType::Absolute,
                left: Val::Percent(rect.x / source.rules.viewport[0] * 100.),
                bottom: Val::Percent(rect.y / source.rules.viewport[1] * 100.),
                width: Val::Percent(rect.width / source.rules.viewport[0] * 100.),
                height: Val::Percent(rect.height / source.rules.viewport[1] * 100.),
                ..default()
            },
            image,
            icon.kind,
            icon.active,
            icon.rank,
            icon.order,
            rect,
            &icon.tooltip,
            icon.mana_cost,
            icon.unavailable.is_some() || icon.blocked_learning,
            icon.ability,
        ));
    }
    if view.icons.iter().any(|icon| icon.rank.is_some())
        && (source.badge_font.is_none() || !source.images.contains_key(&source.badge_art))
    {
        return Err("command rank overlay is not decoded".into());
    }
    if view.icons.iter().any(|icon| icon.active) && source.active_material.is_none() {
        return Err("active command overlay is not decoded".into());
    }
    // Anchor command-card tooltips to the full authored command grid so lower-row
    // abilities (e.g. Holy Light) display flush above the card instead of overlapping it.
    let card_bounds = match (
        source.rules.slot(0, 0),
        source
            .rules
            .slot(source.rules.columns - 1, source.rules.rows - 1),
    ) {
        (Ok(tl), Ok(br)) => {
            let min_x = tl.x.min(br.x);
            let min_y = tl.y.min(br.y);
            let max_x = (tl.x + tl.width).max(br.x + br.width);
            let max_y = (tl.y + tl.height).max(br.y + br.height);
            Some(pcx_play::inventory_layout::Rect {
                x: min_x,
                y: min_y,
                width: max_x - min_x,
                height: max_y - min_y,
            })
        }
        _ => None,
    };
    commands.entity(root).despawn_children();
    for (node, image, kind, active, rank, order, rect, tooltip, mana_cost, disabled, ability) in
        nodes
    {
        commands.entity(root).with_children(|parent| {
            let mut button = parent.spawn((
                node,
                Button,
                bevy::picking::hover::Hovered::default(),
                crate::campaign_inventory::TooltipAnchor {
                    rect: card_bounds.unwrap_or(rect),
                    viewport: source.rules.viewport,
                },
                crate::campaign_inventory::FixedUberTooltip,
                ButtonOrder {
                    unit: view.unit,
                    kind,
                    session: witness.clone(),
                    order,
                },
            ));
            if let Some(ability) = ability {
                button.insert(CommandSlotAbility {
                    unit: view.unit,
                    ability,
                });
            }
            if kind == Kind::SkillMenu {
                button.insert(HeroSkillPulse { unit: view.unit });
            }
            let placement = crate::hud_render::SourceImageRect {
                rect: Rect::from_corners(
                    Vec2::new(
                        rect.x / source.rules.viewport[0],
                        (source.rules.viewport[1] - rect.y - rect.height)
                            / source.rules.viewport[1],
                    ),
                    Vec2::new(
                        (rect.x + rect.width) / source.rules.viewport[0],
                        (source.rules.viewport[1] - rect.y) / source.rules.viewport[1],
                    ),
                ),
                root: Some(root),
            };
            // Leaf art preserves source quads without moving the button's overlay children.
            button.with_children(|button| {
                button.spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        width: Val::Percent(100.),
                        height: Val::Percent(100.),
                        ..default()
                    },
                    ImageNode::new(image).with_mode(bevy::ui::widget::NodeImageMode::Stretch),
                    placement,
                    Pickable::IGNORE,
                ));
            });
            if disabled {
                button.insert(bevy::ui::InteractionDisabled);
            }
            if active {
                button.with_children(|button| {
                    button.spawn((
                        Node {
                            position_type: PositionType::Absolute,
                            width: Val::Percent(100.),
                            height: Val::Percent(100.),
                            ..default()
                        },
                        placement,
                        MaterialNode(
                            source
                                .active_material
                                .as_ref()
                                .expect("preflighted active art")
                                .clone(),
                        ),
                        Pickable::IGNORE,
                    ));
                });
            }
            if let Some(rank) = rank {
                let badge = &source.rules.badge;
                let art = source
                    .images
                    .get(&source.badge_art)
                    .expect("preflighted badge art");
                let font = source.badge_font.as_ref().expect("preflighted badge font");
                let [a, r, g, b] = badge.colour.to_be_bytes();
                button.with_children(|button| {
                    button
                        .spawn((
                            Node {
                                position_type: PositionType::Absolute,
                                right: Val::Percent(-badge.offset[0] / rect.width * 100.),
                                bottom: Val::Percent(badge.offset[1] / rect.height * 100.),
                                width: Val::Percent(badge.size[0] / rect.width * 100.),
                                height: Val::Percent(badge.size[1] / rect.height * 100.),
                                ..default()
                            },
                            ImageNode::new(art.clone())
                                .with_mode(bevy::ui::widget::NodeImageMode::Stretch),
                            Pickable::IGNORE,
                        ))
                        .with_children(|badge_node| {
                            badge_node
                                .spawn((
                                    Node {
                                        position_type: PositionType::Absolute,
                                        left: Val::Percent(
                                            badge.text_offset[0] / badge.size[0] * 100.,
                                        ),
                                        bottom: Val::Percent(
                                            badge.text_offset[1] / badge.size[1] * 100.,
                                        ),
                                        width: Val::Percent(100.),
                                        height: Val::Percent(100.),
                                        align_items: AlignItems::Center,
                                        justify_content: JustifyContent::Center,
                                        ..default()
                                    },
                                    Pickable::IGNORE,
                                ))
                                .with_children(|text| {
                                    text.spawn((
                                        Text::new(rank.to_string()),
                                        TextFont {
                                            font: font.clone().into(),
                                            font_size: bevy::text::FontSize::Vh(
                                                source.badge_height / source.rules.viewport[1]
                                                    * 100.,
                                            ),
                                            ..default()
                                        },
                                        TextColor(crate::menu_composition::colour_u8(r, g, b, a)),
                                        TextLayout::new(
                                            bevy::text::Justify::Center,
                                            bevy::text::LineBreak::NoWrap,
                                        ),
                                        bevy::text::LineHeight::RelativeToFont(1.0),
                                        Pickable::IGNORE,
                                    ));
                                });
                        });
                });
            }
            match tooltip {
                Ok(tip) => {
                    button.insert(crate::campaign_inventory::ControlTooltip {
                        name: tip.title.clone(),
                        ubertip: tip.description.clone(),
                        mana_cost,
                    });
                }
                Err(error) => {
                    button.insert(crate::campaign_inventory::TooltipFailure(error.clone()));
                }
            }
        });
    }
    Ok(())
}

fn root_node(display: Display) -> Node {
    Node {
        position_type: PositionType::Absolute,
        width: Val::Percent(100.),
        height: Val::Percent(100.),
        display,
        ..default()
    }
}

fn project(
    mut commands: Commands,
    mut card: ResMut<CommandCard>,
    mut inputs: Inputs,
    mut session: ResMut<MapScriptSession<MapStartupHost>>,
    mut images: ResMut<Assets<Image>>,
    mut fonts: ResMut<Assets<Font>>,
    mut nodes: Query<&mut Node>,
) {
    let witness = session.session_witness();
    if !same_session(card.witness.as_ref(), witness.as_ref()) {
        reset(
            &mut commands,
            &mut card,
            &mut images,
            &mut fonts,
            &mut inputs.materials,
            witness.clone(),
        );
    }
    let (Some(witness), Some(context)) = (witness, session.context().cloned()) else {
        return;
    };
    let Some(bindings) = inputs.requests.bindings.as_ref().filter(|bindings| {
        inputs
            .requests
            .published_receipts
            .as_ref()
            .is_some_and(|receipts| Arc::ptr_eq(receipts, &bindings.receipts))
            && inputs
                .requests
                .admission
                .shared_context()
                .is_some_and(|admitted| Arc::ptr_eq(&admitted, &context))
    }) else {
        return;
    };
    if !inputs.prepared.mounted_for(&context, bindings.revision) {
        return;
    }
    let Some(reader) = inputs.sources.for_receipts(&bindings.receipts) else {
        return;
    };
    let Some(host) = session.host() else { return };
    if !card.attempted {
        card.attempted = true;
        let result = (|| {
            let install = inputs
                .launcher
                .as_deref()
                .and_then(crate::launch_gui::selected_install);
            let (rules, hero_rules, group_layout) =
                crate::menu_lighting::with_client_image(install.as_deref(), |label, image| {
                    let identity = pcx_play::campaign_inputs::client_identity(image, label);
                    Ok((
                        Rules::reviewed_legacy(image, identity.clone())?,
                        hero_bar_layout::Rules::reviewed_legacy(image, identity.clone()),
                        group_panel::Layout::read(image, identity),
                    ))
                })?;
            let mut receipts = Vec::new();
            let skin = crate::menu_skin::SkinTable::parse(&text(&reader, SKIN, &mut receipts)?)
                .map_err(|error| error.to_string())?;
            let sections = crate::campaign_hud::race_sections(
                &skin,
                host.objects()
                    .local_race_preference_constant()
                    .map_err(|error| error.to_string())?,
            )?;
            let console = skin_file(&skin, &sections, &rules.console_key)?;
            let (commands, skill, cancel, cancel_build) =
                read_standard_profiles(&reader, &mut receipts)?;
            let resolve = |art_key: &str, position: [usize; 2]| -> Result<String, String> {
                let art = skin_file(&skin, &sections, art_key)?;
                pcx_assets::AssetPath::new(&art).map_err(|e| e.to_string())?;
                rules.slot(position[0], position[1])?;
                Ok(art)
            };
            let standard = commands
                .into_iter()
                .map(|profile| {
                    let art = resolve(&profile.art_key, profile.position)?;
                    Ok((profile, art))
                })
                .collect::<Result<Vec<_>, String>>()?;
            let skill = {
                let art = resolve(&skill.art_key, skill.position)?;
                (skill, art)
            };
            let cancel = {
                let art = resolve(&cancel.art_key, cancel.position)?;
                (cancel, art)
            };
            let cancel_build = {
                let art = resolve(&cancel_build.art_key, cancel_build.position)?;
                (cancel_build, art)
            };
            let hero_bar = hero_rules.and_then(|hero| {
                let health_art = skin_file(&skin, &sections, &hero.health.fill_key)?;
                let mana_art = skin_file(&skin, &sections, &hero.mana.fill_key)?;
                Ok(HeroBarSource {
                    rules: hero,
                    health_art,
                    mana_art,
                })
            });
            let group_panel = group_layout.and_then(|layout| {
                let art = skin_file(&skin, &sections, layout.highlight_key())?;
                Ok(group_panel::Source::new(layout, art))
            });
            let active_art = skin_file(&skin, &sections, &rules.active_key)?;
            let badge_art = skin_file(&skin, &sections, &rules.badge.art_key)?;
            let font_path = skin_file(&skin, &sections, &rules.badge.font_key)?;
            let font_bytes = read(&reader, &font_path, 16 << 20, &mut receipts)?;
            if !crate::hud_render::font_registers(&font_bytes) {
                return Err(format!("command badge font is unreadable: {font_path}"));
            }
            let profile = crate::menu_skin::SkinTable::parse(&text(
                &reader,
                r"UI\MiscUI.txt",
                &mut receipts,
            )?)
            .map_err(|e| e.to_string())?;
            let heights = profile
                .sections()
                .iter()
                .filter(|s| s.name.eq_ignore_ascii_case(&rules.badge.section))
                .flat_map(|s| &s.entries)
                .filter(|(key, _)| key.eq_ignore_ascii_case(&rules.badge.height_key))
                .map(|(_, value)| value)
                .collect::<Vec<_>>();
            let [height] = heights.as_slice() else {
                return Err("command badge font height missing or ambiguous".into());
            };
            let badge_height = height
                .parse::<f32>()
                .ok()
                .filter(|h| h.is_finite() && *h > 0.)
                .ok_or("command badge font height is invalid")?;
            text(&reader, CONSOLE, &mut receipts)?;
            let badge_font = Some(fonts.add(Font::from_bytes(font_bytes)));
            Ok::<_, String>(Source {
                active_art,
                active_material: None,
                badge_art,
                badge_font,
                badge_height,
                disabled_path: skin_file(&skin, &sections, &rules.disabled_key)?,
                rules,
                console,
                standard,
                skill,
                cancel,
                cancel_build,
                custom_keys: CustomKeys::default(),
                hero_bar,
                group_panel,
                receipts,
                images: HashMap::new(),
                failed: HashMap::new(),
                retained: 0,
            })
        })();
        match result {
            Ok(source) => card.source = Some(source),
            Err(error) => {
                card.last_error = Some(error);
                return;
            }
        }
    }
    let Some(mut source) = card.source.take() else {
        return;
    };
    let result = (|| {
        let mut parents = inputs
            .frames
            .iter()
            .filter(|(_, frame)| {
                frame.frame == source.console
                    && frame.source_member == CONSOLE
                    && frame.binding_revision == bindings.revision
                    && frame.receipt_path == bindings.receipts.map.path.as_str()
            })
            .map(|(entity, _)| entity);
        let Some(parent) = parents.next() else {
            return Err("command card awaits its mounted console parent".into());
        };
        if parents.next().is_some() {
            return Err("command card console parent is ambiguous".into());
        }
        let mut rebuilt = false;
        if card.parent != Some(parent) || card.root.is_none_or(|root| nodes.get(root).is_err()) {
            if let Some(root) = card.root {
                commands.entity(root).try_despawn();
            }
            let root = commands
                .spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        width: Val::Percent(100.),
                        height: Val::Percent(100.),
                        ..default()
                    },
                    CampaignInterface,
                    Pickable::IGNORE,
                ))
                .id();
            commands.entity(parent).add_child(root);
            card.parent = Some(parent);
            card.root = Some(root);
            rebuilt = true;
        }
        // Tables are immutable in a published session; avoid rebuilding metadata every frame.
        let changed = !unchanged(host.objects(), card.signature.as_ref())?;
        if changed
            && let (Some(next), Some(previous)) = (header(host.objects())?, card.signature.as_ref())
            && next.unit != previous.header.unit
        {
            card.page = SkillPage::Main;
        }
        let page_changed = card.shown != card.page;
        let modal_disabled = inputs.camera.menu_open()
            || inputs.hud.as_deref().is_some_and(|hud| hud.quest_log_open);
        let modal_changed = card.modal_disabled != modal_disabled;
        card.modal_disabled = modal_disabled;
        if changed || page_changed {
            card.view = wanted(host.objects(), &source, card.page)?;
            card.shown = card.page;
            if changed {
                card.signature = snapshot(host.objects())?;
            }
        }
        let root = card.root.expect("command root");
        let visible = inputs.camera.active()
            && card
                .view
                .as_ref()
                .is_some_and(|view| !view.icons.is_empty());
        let display = if visible {
            Display::Flex
        } else {
            Display::None
        };
        if nodes.get(root).map_or(true, |node| node.display != display) {
            commands.entity(root).insert(root_node(display));
        }
        if rebuilt || changed || page_changed || modal_changed || card.last_error.is_some() {
            if let Some(view) = &card.view {
                if view.icons.iter().any(|icon| icon.active) && source.active_material.is_none() {
                    let art = source.active_art.clone();
                    let texture = image(&reader, &mut source, &art, &mut images)?;
                    source.active_material = Some(
                        inputs
                            .materials
                            .add(crate::glue_menu::AdditiveImage::new(texture)),
                    );
                }
                if view.icons.iter().any(|icon| icon.rank.is_some()) {
                    let art = source.badge_art.clone();
                    image(&reader, &mut source, &art, &mut images)?;
                }
                for icon in &view.icons {
                    if modal_disabled
                        && !icon.blocked_learning
                        && let Ok(disabled) = source
                            .rules
                            .disabled_art(&source.disabled_path, &icon.data.art)
                    {
                        let _ = image(&reader, &mut source, &disabled, &mut images);
                    }
                    let art = command_art(&source, icon, modal_disabled)?;
                    image(&reader, &mut source, &art, &mut images)?;
                }
                paint(&mut commands, root, &source, view, &witness, modal_disabled)?;
            } else {
                commands.entity(root).despawn_children();
            }
        }
        Ok::<_, String>(())
    })();
    if result.is_err()
        && let Some(root) = card.root
        && nodes
            .get(root)
            .map_or(true, |node| node.display != Display::None)
    {
        commands.entity(root).insert(root_node(Display::None));
    }
    card.last_error = result.err();
    card.hero_error = sync_hero_bar(
        &mut HeroFrame {
            commands: &mut commands,
            images: &mut images,
            nodes: &mut nodes,
        },
        &mut card,
        &mut source,
        &reader,
        host.objects(),
        &witness,
        inputs.camera.active(),
    )
    .err();
    card.group.error = group_panel::sync(
        &mut HeroFrame {
            commands: &mut commands,
            images: &mut images,
            nodes: &mut nodes,
        },
        &mut inputs.materials,
        &mut card,
        &mut source,
        &reader,
        group_panel::Live {
            objects: host.objects(),
            witness: &witness,
            active: inputs.camera.active(),
        },
    )
    .err();
    card.source = Some(source);
}

/// Bevy handles the hero bar writes through.
struct HeroFrame<'a, 'cw, 'cs, 'qw, 'qs, 'n> {
    commands: &'a mut Commands<'cw, 'cs>,
    images: &'a mut Assets<Image>,
    nodes: &'a mut Query<'qw, 'qs, &'n mut Node>,
}

/// One painted hero: its row identity and live status-bar fractions.
struct HeroEntry {
    row: HeroRow,
    health: f32,
    /// Zero when the hero has no mana pool, which leaves the bar empty.
    mana: f32,
}

fn fraction(value: f32, maximum: f32) -> f32 {
    (value / maximum).clamp(0., 1.)
}

/// Living, shown heroes of the local player in unit creation order, at most one per grid row.
/// Native hero ordering, overflow past the grid and dead-hero presentation are not qualified.
fn hero_entries(objects: &ObjectHost, rows: usize) -> Result<Vec<HeroEntry>, String> {
    let Some(local) = objects.local_player_number() else {
        return Ok(Vec::new());
    };
    let mut entries = Vec::new();
    for (unit, record) in objects.executed_units() {
        if entries.len() == rows {
            break;
        }
        if !record.abilities.as_ref().is_some_and(|a| a.hero.is_some())
            || !record.shown
            || record.combat.as_ref().is_none_or(|combat| combat.dead)
            || objects
                .player_settings(record.owner)
                .map_err(|error| error.to_string())?
                .number
                != local
        {
            continue;
        }
        let vitals = record
            .vitals
            .as_ref()
            .ok_or("hero bar: live vitals unavailable")?;
        if !vitals.max_life.is_finite()
            || vitals.max_life <= 0.
            || !vitals.max_mana.is_finite()
            || vitals.max_mana < 0.
        {
            return Err("hero bar: invalid live maximum".into());
        }
        entries.push(HeroEntry {
            row: HeroRow {
                unit,
                art: pcx_play::training_command::icon(&record.definition)?,
            },
            health: fraction(vitals.life, vitals.max_life),
            mana: if vitals.max_mana > 0. {
                fraction(vitals.mana, vitals.max_mana)
            } else {
                0.
            },
        });
    }
    Ok(entries)
}

fn hero_source(source: &Source) -> Result<&HeroBarSource, String> {
    source.hero_bar.as_ref().map_err(Clone::clone)
}

fn colour(argb: u32) -> Color {
    let [a, r, g, b] = argb.to_be_bytes();
    crate::menu_composition::colour_u8(r, g, b, a)
}

fn viewport_node(rect: pcx_play::inventory_layout::Rect, viewport: [f32; 2]) -> Node {
    Node {
        position_type: PositionType::Absolute,
        left: Val::Percent(rect.x / viewport[0] * 100.),
        bottom: Val::Percent(rect.y / viewport[1] * 100.),
        width: Val::Percent(rect.width / viewport[0] * 100.),
        height: Val::Percent(rect.height / viewport[1] * 100.),
        ..default()
    }
}

/// Mounts the hero rows under the console parent and follows the heroes' live vitals.
/// Rows are rebuilt only when the hero set or an icon changes; otherwise only fill widths move.
fn sync_hero_bar(
    frame: &mut HeroFrame<'_, '_, '_, '_, '_, '_>,
    card: &mut CommandCard,
    source: &mut Source,
    reader: &pcx_assets::Resolver,
    objects: &ObjectHost,
    witness: &Weak<()>,
    active: bool,
) -> Result<(), String> {
    let modal_disabled = card.modal_disabled;
    let Some(parent) = card.parent else {
        return Ok(());
    };
    let hero = hero_source(source)?;
    let entries = hero_entries(objects, hero.rules.rows)?;
    let rows: Vec<HeroRow> = entries.iter().map(|entry| entry.row.clone()).collect();
    let display = if active && !entries.is_empty() {
        Display::Flex
    } else {
        Display::None
    };
    let mounted = card
        .hero_root
        .filter(|root| frame.nodes.get(*root).is_ok())
        .filter(|_| {
            card.hero_parent == Some(parent)
                && card.hero_rows == rows
                && card.hero_modal_disabled == modal_disabled
        });
    if let Some(root) = mounted {
        if frame
            .nodes
            .get(root)
            .is_ok_and(|node| node.display != display)
        {
            frame.commands.entity(root).insert(root_node(display));
        }
        for (index, entry) in entries.iter().enumerate() {
            for (slot, value) in [(2 * index, entry.health), (2 * index + 1, entry.mana)] {
                let fill = card
                    .hero_fills
                    .get_mut(slot)
                    .ok_or("hero bar fill is missing")?;
                if fill.fraction != value {
                    fill.fraction = value;
                    frame
                        .nodes
                        .get_mut(fill.entity)
                        .map_err(|_| "hero bar fill node is missing")?
                        .width = Val::Percent(fill.full * value);
                }
            }
        }
        return Ok(());
    }
    if let Some(root) = card.hero_root.take() {
        frame.commands.entity(root).try_despawn();
    }
    card.hero_fills.clear();
    card.hero_rows.clear();
    let (health_art, mana_art) = (hero.health_art.clone(), hero.mana_art.clone());
    let icons = rows
        .iter()
        .map(|row| {
            if modal_disabled
                && let Ok(disabled) = source.rules.disabled_art(&source.disabled_path, &row.art)
                && let Ok(handle) = image(reader, source, &disabled, frame.images)
            {
                return Ok(handle);
            }
            image(reader, source, &row.art, frame.images)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let fills = [
        image(reader, source, &health_art, frame.images)?,
        image(reader, source, &mana_art, frame.images)?,
    ];
    let hero = hero_source(source)?;
    let rules = &hero.rules;
    let root = frame
        .commands
        .spawn((root_node(display), CampaignInterface, Pickable::IGNORE))
        .id();
    frame.commands.entity(parent).add_child(root);
    for (index, (entry, icon)) in entries.iter().zip(icons).enumerate() {
        let button = rules.button(index)?;
        frame.commands.spawn((
            viewport_node(button, rules.viewport),
            ImageNode::new(icon).with_mode(bevy::ui::widget::NodeImageMode::Stretch),
            Button,
            bevy::picking::hover::Hovered::default(),
            HeroBarButton {
                unit: entry.row.unit,
                session: witness.clone(),
            },
            ChildOf(root),
        ));
        for (bar, style, texture, value) in [
            (
                rules.health_bar(index)?,
                &rules.health,
                &fills[0],
                entry.health,
            ),
            (rules.mana_bar(index)?, &rules.mana, &fills[1], entry.mana),
        ] {
            let outset = pcx_play::inventory_layout::Rect {
                x: bar.x - rules.inset,
                y: bar.y - rules.inset,
                width: bar.width + 2. * rules.inset,
                height: bar.height + 2. * rules.inset,
            };
            frame.commands.spawn((
                viewport_node(outset, rules.viewport),
                BackgroundColor(colour(rules.background)),
                Pickable::IGNORE,
                ChildOf(root),
            ));
            let full = bar.width / rules.viewport[0] * 100.;
            let mut node = viewport_node(bar, rules.viewport);
            node.width = Val::Percent(full * value);
            let entity = frame
                .commands
                .spawn((
                    node,
                    ImageNode::new(texture.clone())
                        .with_mode(bevy::ui::widget::NodeImageMode::Stretch)
                        .with_color(colour(style.tint)),
                    Pickable::IGNORE,
                    ChildOf(root),
                ))
                .id();
            card.hero_fills.push(HeroFill {
                entity,
                full,
                fraction: value,
            });
        }
    }
    card.hero_root = Some(root);
    card.hero_parent = Some(parent);
    card.hero_rows = rows;
    card.hero_modal_disabled = modal_disabled;
    Ok(())
}

/// A hero-bar press selects that hero, replacing the selection.
fn select_hero(
    actions: Res<crate::button_actions::ButtonActions>,
    buttons: Query<&HeroBarButton, Without<bevy::ui::InteractionDisabled>>,
    controls: HeroControls,
    mut session: ResMut<MapScriptSession<MapStartupHost>>,
) {
    let witness = session.session_witness();
    let Some(host) = session.host() else { return };
    if !crate::campaign_input::commands_available(
        &controls.view,
        &controls.hud,
        &controls.dialogs,
        host,
    ) {
        return;
    }
    for entity in &actions.entities {
        let Ok(button) = buttons.get(*entity) else {
            continue;
        };
        if !witness
            .as_ref()
            .is_some_and(|current| Weak::ptr_eq(current, &button.session))
        {
            continue;
        }
        let objects = host.objects_mut();
        let local = objects.local_player_number();
        let owned = objects
            .executed_unit(button.unit)
            .ok()
            .and_then(|record| objects.player_settings(record.owner).ok())
            .is_some_and(|player| Some(player.number) == local);
        if owned {
            objects.select_units(&[button.unit], true);
        }
    }
}

#[derive(SystemParam)]
struct HeroControls<'w> {
    view: Res<'w, CampaignCamera>,
    hud: Res<'w, crate::campaign_hud::CampaignHud>,
    dialogs: Res<'w, crate::campaign_script_dialogs::CampaignScriptDialogs>,
}

fn same_session(a: Option<&Weak<()>>, b: Option<&Weak<()>>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => Weak::ptr_eq(a, b),
        (None, None) => true,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::{
        camera::NormalizedRenderTarget,
        ecs::system::RunSystemOnce,
        picking::{
            backend::HitData,
            events::Pointer,
            pointer::{Location, PointerButton, PointerId},
        },
    };
    use pcx_play::scripts::AssetIdentity;

    fn fixture_menu() -> (pcx_play::standard_command::MenuButton, String) {
        (
            pcx_play::standard_command::MenuButton {
                art_key: "fixture".into(),
                position: [0, 0],
                hotkey: Hotkey::letter('O').unwrap(),
                tooltip: pcx_play::ability_profile::Tooltip {
                    title: "fixture".into(),
                    description: "fixture".into(),
                },
            },
            "fixture".into(),
        )
    }

    fn selected_icons() -> (Source, View, pcx_assets::Resolver) {
        use pcx_assets::{Addon, ArchiveLayer, AssetMode, Behaviour, Build, GameMode, Resolver};
        use pcx_objects::editor::defaults::{DefaultTables, Family};
        let dir = std::path::PathBuf::from(
            std::env::var_os("PCX_NATIVE_CHAPTER_INSTALL").expect("set PCX_NATIVE_CHAPTER_INSTALL"),
        );
        let path = std::env::var("PCX_WAR3_EXE").expect("set PCX_WAR3_EXE");
        let bytes = std::fs::read(&path).unwrap();
        let identity = pcx_play::campaign_inputs::client_identity(&bytes, &path);
        let rules = Rules::reviewed_legacy(&bytes, identity.clone()).unwrap();
        let tables = DefaultTables::open(&dir, identity.version).unwrap();
        let mut icons = Vec::new();
        for (ability, kind) in [(*b"AHhb", Kind::TargetUnit), (*b"AHwe", Kind::Immediate)] {
            let row = pcx_objects::fourcc_text(ability);
            let object = tables.object(Family::Ability, &row).unwrap();
            let art = object.profile("Art");
            let [art] = art.as_slice() else {
                panic!("{row}: expected one source Art")
            };
            let position = object.profile("Buttonpos");
            let [position] = position.as_slice() else {
                panic!("{row}: expected one source Buttonpos")
            };
            let position: Vec<usize> = position
                .text
                .split(',')
                .map(|v| v.trim().parse().unwrap())
                .collect();
            icons.push(Icon {
                active: false,
                rank: None,
                blocked_learning: false,
                unavailable: None,
                kind,
                tooltip: Err("standalone icon fixture has no learned unit".into()),
                mana_cost: None,
                data: IconData {
                    art: art.text.to_owned(),
                    position: position.try_into().unwrap(),
                    hotkey: None,
                },
                order: None,
                ability: None,
            });
        }
        let reader = Resolver::new(
            GameMode {
                build: Build::V1_29b,
                addon: Addon::NoAddon,
                assets: AssetMode::Vanilla,
                behaviour: Behaviour::Vanilla,
            },
            None,
            vec![ArchiveLayer {
                priority: 0,
                source: Box::new(pcx_play::install_source::InstallSource::open(&dir).unwrap()),
            }],
        )
        .unwrap();
        (
            Source {
                active_art: String::new(),
                active_material: None,
                badge_art: String::new(),
                badge_font: None,
                badge_height: 0.,
                disabled_path: "fixture-disabled/".into(),
                rules,
                console: "synthetic component parent".into(),
                standard: Vec::new(),
                skill: fixture_menu(),
                cancel: fixture_menu(),
                cancel_build: fixture_menu(),
                custom_keys: CustomKeys::default(),
                hero_bar: Err("fixture".into()),
                group_panel: Err("fixture".into()),
                images: HashMap::new(),
                failed: HashMap::new(),
                retained: 0,
                receipts: Vec::new(),
            },
            View {
                unit: HandleId::new(std::num::NonZeroU64::new(7).unwrap()),
                icons,
            },
            reader,
        )
    }

    #[test]
    #[ignore = "requires PCX_NATIVE_CHAPTER_INSTALL and PCX_WAR3_EXE; reads local original icons"]
    fn selected_original_icons_decode_once_and_missing_assets_are_cached() {
        let (mut source, view, reader) = selected_icons();
        let mut images = Assets::<Image>::default();
        for icon in &view.icons {
            let handle = image(&reader, &mut source, &icon.data.art, &mut images).unwrap();
            let receipt_count = source.receipts.len();
            let retained = source.retained;
            let decoded = images.get(&handle).unwrap();
            assert!(decoded.width() > 0 && decoded.height() > 0);
            assert!(decoded.data.as_ref().is_some_and(|data| !data.is_empty()));
            assert_eq!(
                image(&reader, &mut source, &icon.data.art, &mut images)
                    .unwrap()
                    .id(),
                handle.id()
            );
            assert_eq!(source.receipts.len(), receipt_count);
            assert_eq!(source.retained, retained);
            assert!(
                source
                    .receipts
                    .iter()
                    .any(|receipt| receipt.path
                        == pcx_assets::AssetPath::new(&icon.data.art).unwrap())
            );
        }
        assert_eq!(images.len(), view.icons.len());
        assert!(source.retained > 0 && source.retained <= MAX_RETAINED);
        let missing = "PCX-Fixture-Missing-Command-Icon.blp";
        let first = image(&reader, &mut source, missing, &mut images).unwrap_err();
        assert_eq!(
            image(&reader, &mut source, missing, &mut images).unwrap_err(),
            first
        );
        assert_eq!(source.failed.len(), 1);
    }

    #[cfg(all(feature = "test-fixtures", not(target_arch = "wasm32")))]
    #[test]
    #[ignore = "requires selected unchanged Human01 PCX_NATIVE_CHAPTER_* inputs; no campaign progression claim"]
    fn selected_chapter_learned_tooltips_expand_both_source_spells_at_every_rank() {
        drop(learned_tooltip_fixture());
    }

    #[cfg(all(feature = "test-fixtures", not(target_arch = "wasm32")))]
    fn learned_tooltip_fixture() -> (
        Option<String>,
        Vec<(ability_profile::Button, ability_profile::Tooltip)>,
    ) {
        use pcx_objects::editor::{
            SlkId,
            defaults::{DefaultTables, Family},
        };
        use pcx_script::{Host, Value};
        let dir = std::path::PathBuf::from(std::env::var_os("PCX_NATIVE_CHAPTER_INSTALL").unwrap());
        let client = dir.join("Warcraft III.exe");
        let identity = pcx_play::campaign_inputs::client_identity(
            &std::fs::read(&client).unwrap(),
            &client.display().to_string(),
        );
        let tables = DefaultTables::open(&dir, identity.version).unwrap();
        let mage = tables
            .rawcodes(Family::Unit)
            .find(|row| {
                tables
                    .object(Family::Unit, row)
                    .unwrap()
                    .cell(SlkId::UnitAbilities, "heroAbilList")
                    .is_ok_and(|cell| cell.text.split(',').any(|id| id.trim() == "AHwe"))
            })
            .expect("a source hero with Water Elemental")
            .as_bytes()
            .try_into()
            .unwrap();
        let mut app = crate::native_campaign::tests::started_app();
        let mut session = app
            .world_mut()
            .resource_mut::<MapScriptSession<MapStartupHost>>();
        let holy = match session.global("gg_unit_Hart_0023") {
            Some(Value::Handle(unit)) => unit,
            other => panic!("Human01 Arthas: {other:?}"),
        };
        let objects = session.host().unwrap().objects_mut();
        let record = objects.executed_unit(holy).unwrap();
        let position = record.position.unwrap_or([record.x, record.y]);
        let args = [
            Value::Handle(record.owner),
            Value::Int(i32::from_be_bytes(mage)),
            Value::Real(position[0]),
            Value::Real(position[1]),
            Value::Real(record.face),
        ];
        let water = match objects.native("CreateUnit", &args).unwrap() {
            Value::Handle(unit) => unit,
            other => panic!("source mage creation: {other:?}"),
        };
        let race = objects.local_race_preference_constant().unwrap();
        let mut learned = Vec::new();
        for (unit, ability) in [(holy, *b"AHhb"), (water, *b"AHwe")] {
            let row = pcx_objects::fourcc_text(ability);
            let source = tables.object(Family::Ability, &row).unwrap();
            let number = |column: &str| {
                source
                    .cell(SlkId::AbilityData, column)
                    .unwrap()
                    .text
                    .parse::<i32>()
                    .unwrap()
            };
            let levels = number("levels");
            // The native caps this boundary request using the admitted source progression.
            objects
                .native(
                    "SetHeroLevel",
                    &[
                        Value::Handle(unit),
                        Value::Int(i32::MAX),
                        Value::Bool(false),
                    ],
                )
                .unwrap();
            for rank in 1..=levels {
                if objects
                    .executed_unit(unit)
                    .unwrap()
                    .abilities
                    .as_ref()
                    .unwrap()
                    .level(ability)
                    < rank
                {
                    objects
                        .native(
                            "SelectHeroSkill",
                            &[Value::Handle(unit), Value::Int(i32::from_be_bytes(ability))],
                        )
                        .unwrap();
                }
                assert_eq!(
                    objects
                        .executed_unit(unit)
                        .unwrap()
                        .abilities
                        .as_ref()
                        .unwrap()
                        .level(ability),
                    rank
                );
                let tip = objects.ability_tooltip(unit, ability).unwrap().unwrap();
                assert_eq!(
                    tip.title,
                    source
                        .profile_element("Tip", rank - 1, levels as u32)
                        .unwrap()
                        .text
                );
                assert!(!tip.description.is_empty() && !tip.description.contains(['<', '>']));
                let readiness = match &ability {
                    b"AHhb" => objects.holy_light_readiness(unit),
                    b"AHwe" => objects.water_elemental_readiness(unit),
                    _ => unreachable!("fixture only learns the two implemented spells"),
                }
                .unwrap()
                .unwrap();
                assert_eq!(readiness.mana_cost, number(&format!("Cost{rank}")) as f32);
                let record = objects.executed_unit(unit).unwrap();
                assert_eq!(readiness.mana, record.vitals.map(|vitals| vitals.mana));
                assert_eq!(readiness.paused, record.paused_since.is_some());
                assert_eq!(readiness.cooldown_remaining, 0.0);
                let duration_args = [
                    Value::Handle(unit),
                    Value::Int(i32::from_be_bytes(ability)),
                    Value::Int(rank),
                ];
                let original_duration = number(&format!("Cool{rank}")) as f32;
                let source_duration_args =
                    [Value::Int(i32::from_be_bytes(ability)), Value::Int(rank)];
                assert_eq!(
                    objects
                        .native("BlzGetAbilityCooldown", &source_duration_args)
                        .unwrap(),
                    Value::Real(original_duration)
                );
                assert_eq!(
                    objects
                        .native("BlzGetUnitAbilityCooldown", &duration_args)
                        .unwrap(),
                    Value::Real(original_duration)
                );
                let mut duration_set = duration_args.to_vec();
                duration_set.push(Value::Real(original_duration * 1.5));
                objects
                    .native("BlzSetUnitAbilityCooldown", &duration_set)
                    .unwrap();
                assert_eq!(
                    objects
                        .native("BlzGetAbilityCooldown", &source_duration_args)
                        .unwrap(),
                    Value::Real(original_duration)
                );
                assert_eq!(
                    objects
                        .native("BlzGetUnitAbilityCooldown", &duration_args)
                        .unwrap(),
                    Value::Real(original_duration * 1.5)
                );
                duration_set[3] = Value::Real(original_duration);
                objects
                    .native("BlzSetUnitAbilityCooldown", &duration_set)
                    .unwrap();
                assert_eq!(
                    objects
                        .native("UnitResetCooldown", &[Value::Handle(unit)])
                        .unwrap(),
                    Value::Null
                );
                assert_eq!(
                    objects
                        .native(
                            "BlzGetUnitAbilityCooldownRemaining",
                            &[Value::Handle(unit), Value::Int(i32::from_be_bytes(ability))]
                        )
                        .unwrap(),
                    Value::Real(0.0)
                );
                assert_eq!(
                    objects
                        .native(
                            "BlzEndUnitAbilityCooldown",
                            &[Value::Handle(unit), Value::Int(i32::from_be_bytes(ability))]
                        )
                        .unwrap(),
                    Value::Null
                );
                println!("ability={row} rank={rank} references_expanded=true");
                learned.push((objects.ability_button(unit, ability).unwrap().unwrap(), tip));
            }
        }
        (race, learned)
    }

    #[cfg(all(feature = "test-fixtures", not(target_arch = "wasm32")))]
    #[test]
    #[ignore = "requires unchanged Human01 and selected PCX_NATIVE_CHAPTER_* inputs and PCX_WAR3_EXE"]
    fn selected_chapter_mounts_the_card_under_its_admitted_console_and_retires_it() {
        use bevy::ecs::system::RunSystemOnce;
        use pcx_script::{Host, Value};
        let mut app = crate::native_campaign::tests::started_app();
        let camera = app.world_mut().spawn_empty().id();
        app.insert_resource(CampaignCamera::active_for_test(camera))
            .init_resource::<Assets<Image>>()
            .init_resource::<Assets<Font>>()
            .init_resource::<Assets<crate::glue_menu::BackdropImage>>()
            .init_resource::<Assets<crate::glue_menu::AdditiveImage>>()
            .init_resource::<crate::campaign_messages::MessageHistory>()
            .init_resource::<crate::campaign_audio::CampaignAudio>()
            .init_resource::<peacecraft3::game_input::GameInput>()
            .init_resource::<crate::campaign_box_select::BoxSelect>()
            .init_resource::<crate::campaign_script_dialogs::CampaignScriptDialogs>()
            .init_resource::<ButtonInput<KeyCode>>();
        crate::campaign_hud::install(&mut app);
        crate::hud_render::install(&mut app);
        install(&mut app);
        let unit = {
            let mut session = app
                .world_mut()
                .resource_mut::<MapScriptSession<MapStartupHost>>();
            let unit = match session.global("gg_unit_Hart_0023") {
                Some(Value::Handle(unit)) => unit,
                other => panic!("the explicit Human01 fixture needs Arthas: {other:?}"),
            };
            let objects = session.host().unwrap().objects_mut();
            // Operator selection/learning, independent of cinematic progression.
            if objects.holy_light_command(unit).unwrap().is_none() {
                objects
                    .native(
                        "SelectHeroSkill",
                        &[
                            Value::Handle(unit),
                            Value::Int(i32::from_be_bytes(*b"AHhb")),
                        ],
                    )
                    .unwrap();
            }
            for old in objects.selection().to_vec() {
                objects
                    .native("SelectUnit", &[Value::Handle(old), Value::Bool(false)])
                    .unwrap();
            }
            objects
                .native("SelectUnit", &[Value::Handle(unit), Value::Bool(true)])
                .unwrap();
            unit
        };
        for _ in 0..6 {
            app.update();
        }
        let expected_standard = {
            let mut session = app
                .world_mut()
                .resource_mut::<MapScriptSession<MapStartupHost>>();
            let objects = session.host().unwrap().objects();
            pcx_play::standard_command::Kind::ALL
                .into_iter()
                .filter(|&kind| {
                    objects
                        .standard_command_order(unit, kind)
                        .unwrap()
                        .is_some()
                })
                .collect::<Vec<_>>()
        };
        let (root, parent, owned, buttons) = {
            let card = app.world().resource::<CommandCard>();
            let hud = app.world().resource::<crate::hud_render::HudMount>();
            assert!(hud.error.is_none(), "HUD mount: {:?}", hud.error);
            assert!(
                app.world()
                    .resource::<crate::hud_render::HudPrepare>()
                    .refusal
                    .is_none(),
                "HUD preparation: {:?}",
                app.world()
                    .resource::<crate::hud_render::HudPrepare>()
                    .refusal
            );
            assert!(
                card.last_error.is_none(),
                "command card: {:?}",
                card.last_error
            );
            let source = card.source.as_ref().expect("selected command source");
            let root = card.root.expect("command root");
            let parent = card.parent.expect("console parent");
            assert_eq!(app.world().get::<ChildOf>(root).unwrap().parent(), parent);
            let attachment = app
                .world()
                .get::<crate::hud_render::HudSourceAttachment>(parent)
                .unwrap();
            assert_eq!(attachment.frame, source.console);
            let buttons = app.world().get::<Children>(root).unwrap();
            assert!(!buttons.is_empty());
            for kind in pcx_play::standard_command::Kind::ALL {
                assert_eq!(
                    buttons.iter().any(|child| app
                        .world()
                        .get::<ButtonOrder>(child)
                        .is_some_and(|button| button.kind == Kind::Standard(kind))),
                    expected_standard.contains(&kind),
                    "source availability for standard {kind:?}"
                );
            }
            for child in buttons {
                assert_eq!(app.world().get::<ButtonOrder>(*child).unwrap().unit, unit);
                let art = app.world().get::<Children>(*child).unwrap()[0];
                assert_eq!(
                    app.world().get::<ImageNode>(art).unwrap().image_mode,
                    bevy::ui::widget::NodeImageMode::Stretch,
                    "command art must fill the authored frame independently of image aspect"
                );
                assert_eq!(
                    app.world()
                        .get::<crate::hud_render::SourceImageRect>(art)
                        .unwrap()
                        .root,
                    Some(root)
                );
                let tooltip = app
                    .world()
                    .get::<crate::campaign_inventory::ControlTooltip>(*child)
                    .expect("source-ranked tooltip must reach its mounted button");
                assert!(!tooltip.name.is_empty() && !tooltip.ubertip.contains(['<', '>']));
            }
            assert!(card.hero_error.is_none(), "hero bar: {:?}", card.hero_error);
            let hero_root = card.hero_root.expect("hero bar root");
            assert_eq!(
                app.world().get::<ChildOf>(hero_root).unwrap().parent(),
                parent
            );
            let rows = app
                .world()
                .get::<Children>(hero_root)
                .unwrap()
                .iter()
                .filter(|child| app.world().get::<HeroBarButton>(*child).is_some())
                .count();
            assert!(rows >= 1 && rows == card.hero_rows.len());
            assert_eq!(card.hero_fills.len(), rows * 2);
            for fill in &card.hero_fills {
                assert!((0.0..=1.0).contains(&fill.fraction));
                let node = app.world().get::<Node>(fill.entity).unwrap();
                assert_eq!(node.width, Val::Percent(fill.full * fill.fraction));
            }
            (
                root,
                parent,
                source.images.values().cloned().collect::<Vec<_>>(),
                buttons.iter().collect::<Vec<_>>(),
            )
        };
        for _ in 0..3 {
            app.update();
        }
        assert_eq!(app.world().resource::<CommandCard>().root, Some(root));
        assert_eq!(
            app.world()
                .get::<Children>(root)
                .unwrap()
                .iter()
                .collect::<Vec<_>>(),
            buttons
        );
        let expected_sections = app
            .world()
            .resource::<crate::hud_render::HudSourcePolicy>()
            .race_sections
            .clone();
        let mut next = crate::native_campaign::tests::started_app();
        let replacement = next
            .world_mut()
            .remove_resource::<MapScriptSession<MapStartupHost>>()
            .unwrap();
        let next_requests = next.world_mut().remove_resource::<MapRequests>().unwrap();
        let next_sources = next
            .world_mut()
            .remove_resource::<SelectedMapSources>()
            .unwrap();
        let old_context = app
            .world()
            .resource::<MapRequests>()
            .admission
            .shared_context()
            .unwrap();
        assert!(!Arc::ptr_eq(&old_context, replacement.context().unwrap()));
        app.insert_resource(replacement);
        app.world_mut().run_system_once(project).unwrap();
        assert!(app.world().get_entity(root).is_err());
        assert!(
            app.world().get_entity(parent).is_ok(),
            "the card does not own the console"
        );
        app.update();
        assert!(
            app.world().get_entity(parent).is_err(),
            "the HUD owner retires the console when its source session changes"
        );
        for image in owned {
            assert!(
                app.world()
                    .resource::<Assets<Image>>()
                    .get(&image)
                    .is_none()
            );
        }
        assert!(app.world().resource::<CommandCard>().source.is_none());
        assert!(
            app.world().resource::<CommandCard>().root.is_none(),
            "a lookalike session cannot use the previous context's bindings"
        );
        assert!(
            !app.world()
                .contains_resource::<crate::hud_render::HudSourcePolicy>(),
            "the previous session's HUD source policy must retire too"
        );
        app.insert_resource(next_requests)
            .insert_resource(next_sources);
        for _ in 0..6 {
            app.update();
        }
        assert_eq!(
            app.world()
                .resource::<crate::hud_render::HudSourcePolicy>()
                .race_sections,
            expected_sections
        );
        let card = app.world().resource::<CommandCard>();
        assert!(
            card.last_error.is_none(),
            "replacement card: {:?}",
            card.last_error
        );
        assert!(
            card.source.is_some() && card.root.is_some(),
            "coherent publication must mount a new card"
        );
        assert_ne!(card.root, Some(root));
        app.world_mut()
            .resource_mut::<MapScriptSession<MapStartupHost>>()
            .clear();
        app.update();
        assert!(app.world().resource::<CommandCard>().root.is_none());
    }

    #[cfg(all(feature = "test-fixtures", not(target_arch = "wasm32")))]
    #[test]
    #[ignore = "requires live desktop, selected install/executable, and PCX_COMMAND_CARD_ABILITY=AHhb|AHwe"]
    fn selected_original_command_icon_native_component() {
        native_component(false);
    }

    #[cfg(all(feature = "test-fixtures", not(target_arch = "wasm32")))]
    #[test]
    #[ignore = "requires live desktop and unchanged Human01 PCX_NATIVE_CHAPTER_* plus PCX_COMMAND_CARD_ABILITY=AHhb|AHwe"]
    fn selected_original_command_tooltip_native_component() {
        native_component(true);
    }

    #[cfg(all(feature = "test-fixtures", not(target_arch = "wasm32")))]
    fn native_component(with_tooltip: bool) {
        let (mut source, mut view, reader) = selected_icons();
        let ability = std::env::var("PCX_COMMAND_CARD_ABILITY").expect("choose a fixture ability");
        assert!(matches!(ability.as_str(), "AHhb" | "AHwe"));
        view.icons.retain(|icon| match ability.as_str() {
            "AHhb" => icon.kind == Kind::TargetUnit,
            "AHwe" => icon.kind == Kind::Immediate,
            _ => false,
        });
        assert_eq!(view.icons.len(), 1);
        let race = if with_tooltip {
            let (race, learned) = learned_tooltip_fixture();
            let (data, tip) = learned
                .into_iter()
                .rfind(|(data, _)| data.ability.as_slice() == ability.as_bytes())
                .unwrap();
            view.icons[0].data = IconData {
                art: data.art,
                position: data.position,
                hotkey: None,
            };
            view.icons[0].tooltip = Ok(tip);
            race
        } else {
            None
        };
        let mut app = App::new();
        app.add_plugins(
            DefaultPlugins
                .set(WindowPlugin {
                    primary_window: Some(Window {
                        title: "PeaceCraft command card fixture".into(),
                        resolution: (1280_u32, 960_u32).into(),
                        ..default()
                    }),
                    ..default()
                })
                .set(bevy::winit::WinitPlugin {
                    run_on_any_thread: true,
                })
                .disable::<bevy::audio::AudioPlugin>(),
        );
        let camera = app.world_mut().spawn(Camera2d).id();
        {
            let mut images = app.world_mut().resource_mut::<Assets<Image>>();
            for icon in &view.icons {
                image(&reader, &mut source, &icon.data.art, &mut images).unwrap();
            }
        }
        let root = app.world_mut().spawn(root_node(Display::Flex)).id();
        let session = Arc::new(());
        let mut queue = bevy::ecs::world::CommandQueue::default();
        paint(
            &mut Commands::new(&mut queue, app.world()),
            root,
            &source,
            &view,
            &Arc::downgrade(&session),
            false,
        )
        .unwrap();
        queue.apply(app.world_mut());
        if with_tooltip {
            let path = std::env::var("PCX_WAR3_EXE").unwrap();
            let bytes = std::fs::read(&path).unwrap();
            crate::campaign_inventory::tooltip_component_fixture(
                &mut app,
                &reader,
                &bytes,
                pcx_play::campaign_inputs::client_identity(&bytes, &path),
                race,
                root,
                camera,
            );
            app.add_systems(
                PostUpdate,
                (|windows: Query<&Window>,
                  buttons: Query<(&ComputedNode, &UiGlobalTransform), With<ButtonOrder>>,
                  mut previous: Local<Option<UVec2>>| {
                    let Ok(window) = windows.single() else { return };
                    let size = window.physical_size();
                    let Ok((node, transform)) = buttons.single() else {
                        return;
                    };
                    if node.size().min_element() <= 0.0 || *previous == Some(size) {
                        return;
                    }
                    let centre = transform.to_scale_angle_translation().2;
                    if centre.x <= 0.0
                        || centre.y <= 0.0
                        || centre.x >= size.x as f32
                        || centre.y >= size.y as f32
                    {
                        return;
                    }
                    println!(
                        "CONTROL_CENTER width={} height={} x={} y={}",
                        size.x, size.y, centre.x, centre.y
                    );
                    *previous = Some(size);
                })
                .after(bevy::ui::UiSystems::PostLayout),
            );
        }
        // Watchdog only; screenshots and exact geometry checks establish the visual result.
        app.add_systems(Update, |time: Res<Time<Real>>| {
            assert!(time.elapsed_secs() < 45.)
        });
        assert!(matches!(app.run(), AppExit::Success));
    }

    #[test]
    #[ignore = "requires PCX_WAR3_EXE for the selected command geometry; images are synthetic"]
    fn selected_client_card_preflights_replacement_and_releases_only_owned_assets() {
        let path = std::env::var("PCX_WAR3_EXE").expect("set PCX_WAR3_EXE");
        let rules = Rules::reviewed_legacy(
            &std::fs::read(&path).unwrap(),
            AssetIdentity {
                source: path,
                edition: "selected local client".into(),
                version: "reviewed image".into(),
            },
        )
        .unwrap();
        let mut images = Assets::<Image>::default();
        let owned = images.add(Image::default());
        let unrelated = images.add(Image::default());
        let mut fonts = Assets::<Font>::default();
        let owned_font = fonts.add(Font::from_bytes(Vec::new()));
        let unrelated_font = fonts.add(Font::from_bytes(Vec::new()));
        let mut materials = Assets::<crate::glue_menu::AdditiveImage>::default();
        let owned_material = materials.add(crate::glue_menu::AdditiveImage::new(owned.clone()));
        let unrelated_material =
            materials.add(crate::glue_menu::AdditiveImage::new(unrelated.clone()));
        let source = Source {
            active_art: String::new(),
            active_material: Some(owned_material.clone()),
            badge_art: String::new(),
            badge_font: Some(owned_font.clone()),
            badge_height: 0.,
            disabled_path: "fixture-disabled/".into(),
            rules,
            console: "synthetic parent".into(),
            standard: Vec::new(),
            skill: fixture_menu(),
            cancel: fixture_menu(),
            cancel_build: fixture_menu(),
            custom_keys: CustomKeys::default(),
            hero_bar: Err("fixture".into()),
            group_panel: Err("fixture".into()),
            images: HashMap::from([("fixture".into(), owned.clone())]),
            failed: HashMap::new(),
            retained: 0,
            receipts: Vec::new(),
        };
        let mut world = World::new();
        let root = world.spawn(Node::default()).id();
        let session = Arc::new(());
        let witness = Arc::downgrade(&session);
        let mut view = View {
            unit: HandleId::new(std::num::NonZeroU64::new(7).unwrap()),
            icons: vec![Icon {
                active: true,
                rank: None,
                blocked_learning: false,
                unavailable: None,
                kind: Kind::TargetUnit,
                tooltip: Err("synthetic icon-only fixture".into()),
                mana_cost: None,
                data: IconData {
                    art: "fixture".into(),
                    position: [0, 0],
                    hotkey: None,
                },
                order: None,
                ability: None,
            }],
        };
        let mut queue = bevy::ecs::world::CommandQueue::default();
        paint(
            &mut Commands::new(&mut queue, &world),
            root,
            &source,
            &view,
            &witness,
            false,
        )
        .unwrap();
        queue.apply(&mut world);
        let child = world.get::<Children>(root).unwrap()[0];
        assert_eq!(world.get::<ButtonOrder>(child).unwrap().unit, view.unit);
        let image = world.get::<Children>(child).unwrap()[0];
        let overlay = world.get::<Children>(child).unwrap()[1];
        let placement = world
            .get::<crate::hud_render::SourceImageRect>(image)
            .unwrap();
        assert!(world.get::<ImageNode>(child).is_none());
        assert_eq!(placement.root, Some(root));
        assert_eq!(
            placement.rect,
            world
                .get::<crate::hud_render::SourceImageRect>(overlay)
                .unwrap()
                .rect
        );
        assert_eq!(
            world
                .get::<MaterialNode<crate::glue_menu::AdditiveImage>>(overlay)
                .unwrap()
                .0
                .id(),
            owned_material.id()
        );
        let rect = source.rules.slot(0, 0).unwrap();
        let viewport = Vec2::from_array(source.rules.viewport);
        assert!(
            (placement.rect.size() * viewport - Vec2::new(rect.width, rect.height)).length()
                < f32::EPSILON
        );
        assert!(
            (placement.rect.min * viewport - Vec2::new(rect.x, viewport.y - rect.y - rect.height))
                .length()
                < f32::EPSILON
        );
        assert_eq!(
            world.get::<Node>(child).unwrap().width,
            Val::Percent(rect.width / source.rules.viewport[0] * 100.)
        );
        view.icons[0].rank = Some(7);
        assert!(
            paint(
                &mut Commands::new(&mut queue, &world),
                root,
                &source,
                &view,
                &witness,
                false,
            )
            .is_err()
        );
        queue.apply(&mut world);
        assert_eq!(world.get::<Children>(root).unwrap()[0], child);
        view.icons[0].rank = None;
        view.icons.push(Icon {
            active: false,
            rank: None,
            blocked_learning: false,
            unavailable: None,
            kind: Kind::Immediate,
            tooltip: Err("synthetic icon-only fixture".into()),
            mana_cost: None,
            data: IconData {
                art: "fixture".into(),
                position: [source.rules.columns, 0],
                hotkey: None,
            },
            order: None,
            ability: None,
        });
        assert!(
            paint(
                &mut Commands::new(&mut queue, &world),
                root,
                &source,
                &view,
                &witness,
                false,
            )
            .is_err()
        );
        queue.apply(&mut world);
        assert_eq!(world.get::<Children>(root).unwrap()[0], child);
        assert_eq!(world.get::<Children>(root).unwrap().len(), 1);
        let mut card = CommandCard {
            root: Some(root),
            source: Some(source),
            witness: Some(witness),
            ..default()
        };
        reset(
            &mut Commands::new(&mut queue, &world),
            &mut card,
            &mut images,
            &mut fonts,
            &mut materials,
            None,
        );
        queue.apply(&mut world);
        assert!(world.get_entity(root).is_err());
        assert!(world.get_entity(child).is_err());
        assert!(images.get(&owned).is_none());
        assert!(images.get(&unrelated).is_some());
        assert!(fonts.get(&owned_font).is_none());
        assert!(fonts.get(&unrelated_font).is_some());
        assert!(materials.get(&owned_material).is_none());
        assert!(materials.get(&unrelated_material).is_some());
        assert!(card.root.is_none() && card.source.is_none() && card.witness.is_none());
    }

    #[test]
    fn session_identity_is_not_interchangeable_with_another_live_session() {
        let first = Arc::new(());
        let second = Arc::new(());
        let first_witness = Arc::downgrade(&first);
        assert!(same_session(
            Some(&first_witness),
            Some(&Arc::downgrade(&first))
        ));
        assert!(!same_session(
            Some(&first_witness),
            Some(&Arc::downgrade(&second))
        ));
        assert!(!same_session(Some(&first_witness), None));
        drop(first);
        assert!(!same_session(
            Some(&first_witness),
            Some(&Arc::downgrade(&second))
        ));
        assert!(same_session(None, None));
    }

    #[test]
    fn command_press_consumes_world_pointer_once_without_consuming_unrelated_presses() {
        let mut app = App::new();
        app.init_resource::<CommandCard>()
            .init_resource::<crate::campaign_hud::CampaignHud>()
            .add_observer(capture_press);
        let session = Arc::new(());
        let button = app
            .world_mut()
            .spawn(ButtonOrder {
                unit: HandleId::new(std::num::NonZeroU64::new(7).unwrap()),
                kind: Kind::TargetUnit,
                session: Arc::downgrade(&session),
                order: None,
            })
            .id();
        let unrelated = app.world_mut().spawn_empty().id();
        let press = |entity| PointerPress {
            entity,
            pointer: Pointer::new(
                PointerId::Mouse,
                Location {
                    target: NormalizedRenderTarget::None {
                        width: 1,
                        height: 1,
                    },
                    position: Vec2::ZERO,
                },
            ),
            button: PointerButton::Primary,
            hit: HitData::new(entity, 0.0, None, None),
            count: 1,
        };
        app.world_mut().trigger(press(unrelated));
        app.world_mut().run_system_once(capture).unwrap();
        assert!(
            !app.world()
                .resource::<crate::campaign_hud::CampaignHud>()
                .pointer_consumed
        );
        app.world_mut().trigger(press(button));
        app.world_mut().run_system_once(capture).unwrap();
        assert!(
            app.world()
                .resource::<crate::campaign_hud::CampaignHud>()
                .pointer_consumed
        );
        app.world_mut()
            .resource_mut::<crate::campaign_hud::CampaignHud>()
            .pointer_consumed = false;
        app.world_mut().run_system_once(capture).unwrap();
        assert!(
            !app.world()
                .resource::<crate::campaign_hud::CampaignHud>()
                .pointer_consumed
        );
    }
    fn icon(kind: Kind, hotkey: Option<Hotkey>) -> Icon {
        Icon {
            active: false,
            rank: None,
            blocked_learning: false,
            unavailable: None,
            kind,
            data: IconData {
                art: "fixture/icon.blp".into(),
                position: [0, 0],
                hotkey,
            },
            tooltip: Err("fixture".into()),
            mana_cost: None,
            order: None,
            ability: None,
        }
    }

    fn letter(letter: char) -> Option<Hotkey> {
        Some(Hotkey::letter(letter).unwrap())
    }

    const KEY_Q: u32 = 0x51;
    const KEY_W: u32 = 0x57;
    const KEY_ESCAPE: u32 = 0x1B;

    #[test]
    fn a_key_reaches_the_enabled_button_of_the_shown_unit_with_that_hotkey() {
        let unit = HandleId::new(std::num::NonZeroU64::new(7).unwrap());
        let other = HandleId::new(std::num::NonZeroU64::new(8).unwrap());
        let train = Kind::Train(i32::from_be_bytes(*b"uNEW"));
        let mut card = CommandCard {
            view: Some(View {
                unit,
                icons: vec![icon(train, letter('Q'))],
            }),
            ..Default::default()
        };
        let press = |card: &CommandCard, unit, keys: &[u32]| card.button_for_keys(unit, keys);
        assert_eq!(
            press(&card, unit, &[KEY_Q]),
            Some(ButtonPress {
                kind: train,
                order: None
            })
        );
        assert_eq!(press(&card, unit, &[KEY_W]), None);
        assert_eq!(press(&card, unit, &[]), None);
        assert_eq!(press(&card, other, &[KEY_Q]), None);
        card.last_error = Some("source mismatch".into());
        assert_eq!(press(&card, unit, &[KEY_Q]), None);
    }

    #[test]
    fn unavailable_and_blocked_buttons_ignore_their_key_and_icons_without_one_never_match() {
        let unit = HandleId::new(std::num::NonZeroU64::new(51).unwrap());
        let build = Kind::Build(i32::from_be_bytes(*b"bNEW"));
        let learn = Kind::Learn(i32::from_be_bytes(*b"AHhb"));
        let mut card = CommandCard {
            view: Some(View {
                unit,
                icons: vec![
                    icon(Kind::DisplayOnly, None),
                    icon(build, letter('Q')),
                    icon(learn, letter('W')),
                ],
            }),
            ..default()
        };
        {
            let icons = &mut card.view.as_mut().unwrap().icons;
            icons[1].unavailable = Some(CardUnavailable::Build(
                pcx_play::playercolor_host::BuildUnavailable::Resources,
            ));
            icons[2].blocked_learning = true;
        }
        assert_eq!(card.button_for_keys(unit, &[KEY_Q, KEY_W]), None);
        {
            let icons = &mut card.view.as_mut().unwrap().icons;
            icons[1].unavailable = None;
            icons[2].blocked_learning = false;
        }
        assert_eq!(card.button_for_keys(unit, &[KEY_Q]).unwrap().kind, build);
        assert_eq!(card.button_for_keys(unit, &[KEY_W]).unwrap().kind, learn);
        // Two keys in one frame: the first button in card order wins.
        assert_eq!(
            card.button_for_keys(unit, &[KEY_W, KEY_Q]).unwrap().kind,
            build
        );
    }

    #[test]
    fn both_stored_cancel_codes_reach_the_cancel_button_with_escape() {
        let unit = HandleId::new(std::num::NonZeroU64::new(9).unwrap());
        for stored in ["27", "512"] {
            let hotkey = pcx_play::command_hotkey::parse_ranked(stored).unwrap()[0];
            let card = CommandCard {
                view: Some(View {
                    unit,
                    icons: vec![icon(Kind::SkillCancel, hotkey)],
                }),
                ..default()
            };
            assert_eq!(
                card.button_for_keys(unit, &[KEY_ESCAPE]).unwrap().kind,
                Kind::SkillCancel,
                "{stored}"
            );
            assert_eq!(card.button_for_keys(unit, &[KEY_Q]), None, "{stored}");
        }
    }

    #[test]
    fn custom_keys_replace_the_profile_hotkey_per_section_field_and_rank() {
        let custom = CustomKeys::parse(
            "[hfoo]\nHotkey=T\n[Rhme]\nHotkey=X,Y,Z\n[AHre]\nResearchhotkey=U\n[CmdMove]\nHotkey=\n",
        )
        .unwrap();
        let key = |letter| Hotkey::letter(letter).ok();
        let resolve = |custom: &CustomKeys, section, field, rank, profile| {
            resolve_hotkey(custom, section, field, rank, profile)
        };
        // An overridden section replaces the profile; others keep it.
        assert_eq!(
            resolve(&custom, "hfoo", Field::Hotkey, 0, key('F')),
            key('T')
        );
        assert_eq!(
            resolve(&custom, "hpea", Field::Hotkey, 0, key('P')),
            key('P')
        );
        // The field matters: `Researchhotkey` does not touch `Hotkey`.
        assert_eq!(
            resolve(&custom, "AHre", Field::Hotkey, 0, key('R')),
            key('R')
        );
        assert_eq!(
            resolve(&custom, "AHre", Field::Researchhotkey, 0, key('R')),
            key('U')
        );
        // One entry per rank, the last one serving higher ranks.
        for (rank, expected) in [(0, 'X'), (1, 'Y'), (2, 'Z'), (5, 'Z')] {
            assert_eq!(
                resolve(&custom, "Rhme", Field::Hotkey, rank, key('M')),
                key(expected)
            );
        }
        // An empty override removes the hotkey.
        assert_eq!(
            resolve(&custom, "CmdMove", Field::Hotkey, 0, key('M')),
            None
        );
        let none = CustomKeys::default();
        assert_eq!(resolve(&none, "hfoo", Field::Hotkey, 0, key('F')), key('F'));
    }

    #[test]
    #[ignore = "requires PCX_WAR3_EXE selecting a reviewed local client image"]
    fn set_custom_keys_stores_source_keys_resolves_hotkey_settles_and_invalidates_signature() {
        let path = std::env::var("PCX_WAR3_EXE").expect("set PCX_WAR3_EXE");
        let bytes = std::fs::read(&path).unwrap();
        let identity = AssetIdentity {
            source: path,
            edition: "selected local client".into(),
            version: "reviewed image".into(),
        };
        let rules = Rules::reviewed_legacy(&bytes, identity).unwrap();
        let source = Source {
            active_art: String::new(),
            active_material: None,
            badge_art: String::new(),
            badge_font: None,
            badge_height: 0.,
            disabled_path: "fixture-disabled/".into(),
            rules,
            console: "synthetic parent".into(),
            standard: Vec::new(),
            skill: fixture_menu(),
            cancel: fixture_menu(),
            cancel_build: fixture_menu(),
            custom_keys: CustomKeys::default(),
            hero_bar: Err("fixture".into()),
            group_panel: Err("fixture".into()),
            images: HashMap::new(),
            failed: HashMap::new(),
            retained: 0,
            receipts: Vec::new(),
        };
        let unit = HandleId::new(std::num::NonZeroU64::new(7).unwrap());
        let owner = HandleId::new(std::num::NonZeroU64::new(9).unwrap());
        let populated = Signature {
            header: Header {
                current: None,
                held: false,
                hero: None,
                unit,
                owner,
                local: 1,
                shown: true,
                dead: None,
                movable: true,
                can_attack: false,
                constructing: false,
            },
            abilities: Vec::new(),
            builds: Vec::new(),
            trains: Vec::new(),
        };
        let mut card = CommandCard {
            source: Some(source),
            signature: Some(populated),
            ..default()
        };
        assert!(
            card.signature.is_some(),
            "signature must be populated before invalidation"
        );
        assert!(!card.custom_keys_settled);
        card.set_custom_keys(CustomKeys::parse("[CmdMove]\nHotkey=T\n").unwrap());
        let stored = card
            .source
            .as_ref()
            .expect("source present")
            .custom_keys
            .get("CmdMove", Field::Hotkey)
            .expect("CmdMove Hotkey stored");
        assert_eq!(
            pcx_play::command_hotkey::at_rank(stored, 0),
            Some(Hotkey::letter('T').unwrap())
        );
        let profile = Some(Hotkey::letter('F').unwrap());
        assert_eq!(
            card.source
                .as_ref()
                .unwrap()
                .hotkey("CmdMove", Field::Hotkey, 0, profile),
            Some(Hotkey::letter('T').unwrap()),
            "Source::hotkey must resolve T over synthetic profile F"
        );
        assert!(card.custom_keys_settled, "set_custom_keys must settle");
        assert!(
            card.signature.is_none(),
            "populated signature must be invalidated"
        );
    }
}

#[cfg(test)]
mod active_tests {
    use super::standard_active;
    use pcx_play::standard_command::Kind;
    #[test]
    fn idle_stop_hold_and_admitted_nonstock_orders_select_one_standard_icon() {
        assert!(standard_active(Kind::Stop, 17, 0, false));
        assert!(!standard_active(Kind::Hold, 23, 0, false));
        assert!(standard_active(Kind::Hold, 23, 41, true));
        assert!(!standard_active(Kind::Attack, 41, 41, true));
        assert!(standard_active(Kind::Move, 31, 31, false));
        assert!(!standard_active(Kind::Stop, 17, 31, false));
        assert!(standard_active(Kind::Attack, 41, 41, false));
        assert!(!standard_active(Kind::Move, 31, 41, false));
    }
}

#[cfg(test)]
mod display_only_tests {
    use super::{Icon, IconData, Kind, ability_profile::Button, display_only};

    fn button(ability: &[u8; 4], position: [usize; 2]) -> Button {
        Button {
            ability: *ability,
            rank: 1,
            art: format!("{}.blp", String::from_utf8_lossy(ability)),
            position,
        }
    }

    fn icon(position: [usize; 2]) -> Icon {
        Icon {
            active: false,
            rank: None,
            blocked_learning: false,
            unavailable: None,
            kind: Kind::TargetUnit,
            data: IconData {
                art: "implemented.blp".into(),
                position,
                hotkey: None,
            },
            tooltip: Err("fixture".into()),
            mana_cost: None,
            order: Some(1),
            ability: None,
        }
    }

    #[test]
    fn learned_buttons_fill_only_free_slots_and_skip_represented_abilities() {
        let learned = vec![
            button(b"AAAA", [0, 2]),
            button(b"BBBB", [1, 2]),
            button(b"CCCC", [1, 2]),
            button(b"DDDD", [2, 2]),
            button(b"EEEE", [3, 1]),
        ];
        let shown = display_only(learned, &[*b"DDDD"], &[icon([0, 2])]);
        let abilities: Vec<_> = shown.iter().map(|b| b.ability).collect();
        assert_eq!(abilities, vec![*b"BBBB", *b"EEEE"]);
    }

    #[test]
    fn no_learned_buttons_leave_the_card_unchanged() {
        assert!(display_only(Vec::new(), &[], &[icon([0, 0])]).is_empty());
    }
}
