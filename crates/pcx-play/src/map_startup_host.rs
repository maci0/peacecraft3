//! Caller-qualified map host: one object arena and six neutral wrappers.
//! Asset bytes, profiles, budgets and runtime observations stay with the caller.
#[path = "map_startup_ai_bridge.rs"]
mod ai_bridge;
#[path = "map_startup_ai_checkpoint.rs"]
mod ai_checkpoint;
use crate::camera_margins::CameraMargins;
use crate::day_night;
use crate::file_sounds;
use crate::label_sounds::SoundBank;
use crate::map_admission::ParsedMapContext;
use crate::neutral_player::{NeutralError, SelectedMapNeutralHost, VerifiedNeutralRule};
use crate::playercolor_host::{
    ConditionBudget, DestructableBudget, DialogBudget, EnumHost, Error as HostError, FilterBudget,
    ForceBudget, ItemBudget, LeaderboardBudget, Limits, MapConfigBudget, ObjectHost,
    PlayerAdmissionError, PlayerAllianceBudget, PlayerBudget, PlayerStateRequestBudget,
    QuestBudget, RegionBudget, ResearchObservation, StartupSettings, StockBudget, TechLimitBudget,
    TimerHost, TriggerBudget, UnitBudget, UnitStateBudget,
};
use crate::sound_parameters::Banks;
use crate::startup_clock::StartupClock;
use pcx_objects::editor::defaults::DefaultTables;
use pcx_script::{HandleId, Host, Program, Value};
use pcx_sim::world::ObjectCatalog;
use std::sync::Arc;

#[path = "map_new_game.rs"]
mod new_game;
#[path = "preload_host.rs"]
mod preloading;

#[derive(Debug, thiserror::Error)]
pub enum MapStartupError {
    #[error(transparent)]
    Host(Box<HostError>),
    #[error(transparent)]
    Players(Box<PlayerAdmissionError>),
    #[error(transparent)]
    Neutral(#[from] NeutralError),
    #[error("startup observation `{0}` is not an admitted handle")]
    Observation(String),
    #[error("startup placement: {0}")]
    Placement(String),
}

impl From<HostError> for MapStartupError {
    fn from(error: HostError) -> Self {
        Self::Host(Box::new(error))
    }
}
impl From<PlayerAdmissionError> for MapStartupError {
    fn from(error: PlayerAdmissionError) -> Self {
        Self::Players(Box::new(error))
    }
}

#[derive(Clone, Debug)]
pub struct MapStartupBudgets {
    pub inventory: Option<crate::inventory::InventoryBudget>,
    pub player_removal: Option<crate::playercolor_host::PlayerRemovalBudget>,
    pub groups: usize,
    pub map_config: MapConfigBudget,
    pub players: PlayerBudget,
    pub filters: FilterBudget,
    /// None keeps `Condition` unsupported.
    pub conditions: Option<ConditionBudget>,
    pub forces: ForceBudget,
    pub state_requests: PlayerStateRequestBudget,
    pub alliances: PlayerAllianceBudget,
    pub start_priorities: usize,
    pub sound_starts: usize,
    pub map_music_bytes: usize,
    pub file_sound_eax_bytes: usize,
    pub stacked_sounds: usize,
    pub camera_setup_fields: usize,
    pub tech_limits: TechLimitBudget,
    pub tech_researched: TechLimitBudget,
    pub ability_availability: usize,
    pub destructables: DestructableBudget,
    pub units: UnitBudget,
    pub unit_states: UnitStateBudget,
    pub triggers: TriggerBudget,
    /// None keeps trigger-condition registration unsupported.
    pub trigger_conditions: Option<usize>,
    /// None keeps player-unit event registration unsupported.
    pub player_unit_events: Option<usize>,
    /// None keeps widget death-event registration unsupported.
    pub death_events: Option<usize>,
    /// None keeps `TriggerRegisterUnitInRange` unsupported. Registration does not place or deliver.
    pub unit_in_range: Option<usize>,
    /// None keeps player-event registration unsupported.
    pub player_events: Option<usize>,
    /// None keeps player-chat registration unsupported.
    pub player_chat_events: Option<usize>,
    /// None keeps region creation, rectangle requests and subscriptions unsupported.
    pub regions: Option<RegionBudget>,
    pub timer_events: usize,
    pub game_state_events: usize,
    pub player_state_events: usize,
    /// None keeps `TriggerRegisterUnitStateEvent` unsupported.
    pub unit_state_events: Option<usize>,
    /// None keeps stock slot natives unsupported.
    pub stock: Option<StockBudget>,
    /// None keeps quest and quest-item natives unsupported.
    pub quests: Option<QuestBudget>,
    /// None keeps script-created dialogs and dialog events unsupported.
    pub dialogs: Option<DialogBudget>,
    /// None keeps script leaderboards unsupported.
    pub leaderboards: Option<LeaderboardBudget>,
    /// None keeps `CreateItem` unsupported.
    pub items: Option<ItemBudget>,
    /// Pending `EndGame` requests awaiting the campaign consumer.
    pub game_exit: usize,
}

pub struct EnumContracts {
    pub context: String,
    pub names: Vec<String>,
    pub limits: Limits,
}

pub struct NeutralRuleSet {
    pub passive: Arc<VerifiedNeutralRule>,
    pub aggressive: Arc<VerifiedNeutralRule>,
    pub max_players: Arc<VerifiedNeutralRule>,
    pub victim: Arc<VerifiedNeutralRule>,
    pub extra: Arc<VerifiedNeutralRule>,
    pub slots: Arc<VerifiedNeutralRule>,
}
impl NeutralRuleSet {
    /// Opt in to the selected-successful-W3I reconstruction's first getter family.
    /// Discovery qualifies encodings, not the original active family or cache lifetime.
    pub fn discover_first_family(
        image: &[u8],
        origin: crate::scripts::AssetIdentity,
        budget: crate::neutral_player::DiscoveryBudget,
    ) -> Result<Self, NeutralError> {
        let [passive, aggressive, max_players, victim, extra, slots] =
            crate::neutral_rule_discovery::discover(image, origin, budget)?;
        Ok(Self {
            passive: Arc::new(passive),
            aggressive: Arc::new(aggressive),
            max_players: Arc::new(max_players),
            victim: Arc::new(victim),
            extra: Arc::new(extra),
            slots: Arc::new(slots),
        })
    }
}

pub struct StartupClockInput {
    pub clock: StartupClock,
    pub global_name: String,
    pub max_globals: usize,
    pub expression_depth: usize,
    pub expression_work: usize,
}

pub struct RandomInput {
    pub policy: Arc<crate::script_random::profile::Policy>,
    pub max_secondary: usize,
}

pub struct DefendSelection {
    pub tables: Arc<DefaultTables>,
    pub alias: String,
}

pub struct UnitGuardsInput {
    pub native: crate::unit_guard_rules::Rules,
    pub source: pcx_objects::editor::misc::CombatRules,
}

/// The Holy Light row, which the implementation is bound to.
pub const HOLY_LIGHT_ROW: [u8; 4] = *b"AHhb";
/// The Death Coil row, which the implementation is bound to.
pub const DEATH_COIL_ROW: [u8; 4] = *b"AUdc";

/// Host bound on Shift-queued orders per unit. The client's own limit is not established
/// (`docs/re-notes/input-smart-order.md`), so this is a resource bound, not a game rule.
const QUEUED_ORDERS_PER_UNIT: usize = 64;

pub struct HeroSkillsInput {
    pub rules: crate::hero_skills::Rules,
    pub abilities: pcx_objects::editor::Overlay,
    pub budget: crate::playercolor_host::HeroBudget,
    /// Bytes of the Holy Light `Targetart` model. `None` leaves Holy Light unadmitted.
    pub holy_light_art: Option<Vec<u8>>,
}

pub struct CurrentResearchInput {
    pub entries: Vec<ResearchObservation>,
    pub budget: TechLimitBudget,
}

#[derive(Clone, Debug)]
pub struct SettingsObservation {
    pub speed_global: String,
    pub fog_enabled: bool,
    pub fog_mask_enabled: bool,
}

#[derive(Clone, Debug)]
pub struct SlotObservation {
    pub player_number: i32,
    pub state_global: String,
}

#[derive(Clone, Debug)]
pub struct ControllerObservation {
    pub player_number: i32,
    pub control_global: String,
}

/// Explicit recreation new-game input, not the original engine's seed mixer.
#[derive(Clone, Debug)]
pub struct NewGameInput {
    pub player_colors: Option<crate::player_default_colors::Rules>,
    pub seed: i32,
    /// Selected client's initial passive alliances, applied after config and before main.
    pub initial_alliances: Option<crate::player_alliance_rules::Rules>,
    pub orders: Option<Arc<crate::order_registry::Registry>>,
    pub activity: Option<crate::unit_activity::Rules>,
    /// The map's `war3map.w3q` upgrade overrides, resolved by upgrade readers.
    pub upgrades: pcx_objects::editor::Overlay,
    /// Selected client's group-order rules; absent leaves group orders unsupported.
    pub group_orders: Option<crate::group_order_rules::Rules>,
    /// `GetGameTypeSelected` for the launch route (`game_type_rules`); None leaves it unsupported.
    pub game_type: Option<i32>,
    /// None leaves research queries unsupported rather than installing defaults.
    pub research: Option<crate::upgrade_research::Rules>,
    /// Source rules for a deferred placement cache, after stationary creations.
    pub placement_rules: Option<crate::unit_placement::Rules>,
    /// Selected client operands for construction-completion blight growth.
    pub blight_growth: Option<crate::terrain_blight::GrowthRules>,
    /// Selected common's unit-range event; absent leaves spatial delivery unset.
    pub unit_range_event: Option<String>,
    /// Selected `[Misc]` day rate; absent leaves time-of-day setters unsupported.
    pub day_cycle: Option<pcx_objects::editor::misc::DayCycle>,
    /// Selected game camera; absent leaves live camera natives unsupported.
    pub game_camera: Option<pcx_objects::editor::camera::GameCamera>,
    /// Selected hero attribute bonuses; absent leaves unit vitals unsupported.
    pub hero_vitals: Option<pcx_objects::editor::misc::HeroVitals>,
    /// Selected `[Misc]` combat rules; absent leaves attacks unsupported.
    pub combat: Option<pcx_objects::editor::misc::CombatRules>,
    /// Selected native `CAbilityAttack` timing scalars (`0xd01c1`, `0xd01af`, `AttackHalfAngle`,
    /// immobile acquire clamp).
    pub attack_timing: Option<crate::unit_activity::heading::attack_timing::Rules>,
}

pub struct ResolvedNewGame {
    player_colors: Option<crate::player_default_colors::Rules>,
    initial_alliances: Option<crate::player_alliance_rules::Rules>,
    startup_random: Option<crate::script_random::engine_seed::StartupRandomPolicies>,
    empty: HandleId,
    playing: HandleId,
    none: HandleId,
    creep: HandleId,
}

/// Source of the `GetDefaultDifficulty` fallback. The app supplies no profile input, so only
/// the native fallback applies; saved `.w3p`/registry profiles are not read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DefaultDifficultyObservation {
    /// `native_fallback` is the ordinal the selected image returns without a profile entry.
    NoProfile { native_fallback: i32 },
    /// An explicit profile-sourced ordinal. Admission validates it against the
    /// selected `ConvertGameDifficulty` domain exactly like the native fallback.
    Profile { ordinal: i32 },
}

impl DefaultDifficultyObservation {
    fn fallback(&self) -> i32 {
        match self {
            Self::NoProfile { native_fallback } => *native_fallback,
            Self::Profile { ordinal } => *ordinal,
        }
    }
}

/// `None` skips that admission. It does not install a lobby, speed or research default.
#[derive(Clone, Debug, Default)]
pub struct PostConfigObservations {
    /// Initialize the selected RNG before globals and derive a fresh roster after config.
    /// Participants and local player must be explicit. Do not mix with slot/controller snapshots.
    pub new_game: Option<NewGameInput>,
    /// This client's explicit source slot; not inferred from participants or controllers.
    pub local_player: Option<i32>,
    pub participants: Option<Vec<i32>>,
    pub settings: Option<SettingsObservation>,
    pub version_global: Option<String>,
    /// Selected `gamedifficulty` constant, an explicit game input.
    pub difficulty_global: Option<String>,
    /// Default difficulty for `GetDefaultDifficulty`, separate from the current difficulty.
    pub default_difficulty: Option<DefaultDifficultyObservation>,
    /// Explicit source numbers, including players not yet created by the script.
    pub slot_states: Option<Vec<SlotObservation>>,
    pub controllers: Option<Vec<ControllerObservation>>,
    /// Source-bound startup RNG consumer policies (24-row race resolution, `CAbilityWander`,
    /// and `CAbilityAttack` initial scan draw).
    pub startup_random: Option<crate::script_random::engine_seed::StartupRandomPolicies>,
}

pub struct ResolvedObservations {
    pub new_game: Option<ResolvedNewGame>,
    pub local_player: Option<i32>,
    pub participants: Option<Vec<i32>>,
    pub settings: Option<StartupSettings>,
    pub version: Option<HandleId>,
    pub difficulty: Option<HandleId>,
    pub default_difficulty: Option<i32>,
    pub slot_states: Option<Vec<(i32, HandleId)>>,
    pub controllers: Option<Vec<(i32, HandleId)>>,
}

#[path = "sound_playback.rs"]
pub mod sound_playback;

pub struct MapStartupInputs {
    /// Present only when an application consumer owns the matching source epoch.
    pub regular_music_rules: Option<Arc<crate::playercolor_host::RegularMusicRules>>,
    pub thematic_music_rules: Option<crate::playercolor_host::ThematicMusicRules>,
    pub regular_music_volume_rules:
        Option<Result<crate::playercolor_host::RegularMusicVolumeRules, String>>,
    /// Map members from the receiving chapter's selected source archive generation.
    pub cached_unit_source_maps: Vec<pcx_assets::AssetPath>,
    pub unit_decay: Option<crate::unit_decay::Rules>,
    pub unit_blend: Option<crate::unit_blend::Rules>,
    pub animation_rarity: Option<Result<crate::unit_animation_rarity::Rules, String>>,
    pub item_visibility: Option<crate::item_visibility::Rules>,
    pub preload: Option<crate::preload::Rules>,
    pub world_bounds: Option<[f32; 4]>,
    pub weather: Option<crate::weather::Input>,
    pub ally_colors: Option<crate::ally_color::Input>,
    pub ai_source: Option<crate::campaign_ai::SourceNames>,
    /// Image operands for the spatial chain owner; present exactly when the map script
    /// can start an AI player (see `campaign_host::ai_possible`).
    pub spatial_rules: Option<Arc<crate::spatial_pool::SpatialRules>>,
    /// Checked client operands used by campaign automatic target selection.
    pub targeting_policy: Option<crate::campaign_targeting_policy::TargetingPolicy>,
    /// Checked client operands used by ordinary campaign retreat decisions.
    pub flee_policy: Option<crate::campaign_flee_policy::FleePolicy>,
    /// Checked client operands used by campaign gathering associations.
    pub gathering_policy: Option<crate::campaign_gathering_policy::GatheringPolicy>,
    /// Checked client selector operands used by campaign captain targets.
    pub captain_policy: Option<crate::campaign_captain_policy::CaptainPolicy>,
    pub new_heroes_policy: Option<crate::campaign_new_heroes_policy::NewHeroesPolicy>,
    pub campaign_mode_policy: Option<crate::campaign_mode_policy::CampaignModePolicy>,
    pub slow_chopping_policy: Option<crate::campaign_slow_chopping_policy::SlowChoppingPolicy>,
    pub group_timed_life_policy:
        Option<crate::campaign_group_timed_life_policy::GroupTimedLifePolicy>,
    pub enumeration: EnumContracts,
    pub rules: NeutralRuleSet,
    pub budgets: MapStartupBudgets,
    pub camera: CameraMargins,
    pub day_night: day_night::Assets,
    pub label_sounds: SoundBank,
    pub label_sound_creation: Vec<SoundBank>,
    pub file_sounds: file_sounds::Assets,
    pub sound_parameters: Banks,
    /// Every `EnvironmentType` record from the selected sources; empty keeps NewSoundEnvironment unsupported.
    /// Records and executable tables; absent keeps NewSoundEnvironment unsupported.
    pub sound_environments: Option<crate::sound_environment::SoundEnvironmentInput>,
    pub sound_playback: Option<sound_playback::Rules>,
    pub resources: Option<crate::player_resources::Rules>,
    pub inventory: Option<crate::inventory::Rules>,
    /// Requires vitals and inventory admission; absent leaves automatic powerups unsupported.
    pub inventory_powerup: Option<crate::inventory_powerup::Rules>,
    /// Required with item budgets: class ordinals derived from the selected executable.
    pub item_classes: Option<crate::item_class_table::ItemClassTable>,
    /// Required with item budgets: sale rules derived from the loaded item metadata.
    pub item_sales: Option<crate::item_sales::ItemSaleTable>,
    /// Required with item budgets: charge and cooldown rules from the selected ItemData and ability rows.
    pub item_use: Option<crate::item_use_rules::Rules>,
    pub localization: Option<crate::script_localization::Bank>,
    pub unit_guards: Option<UnitGuardsInput>,
    pub player_removal_rules: Option<crate::player_removal_rules::Rules>,
    pub cheats: Option<crate::cheat_rules::Rules>,
    pub dialog_layout: Option<crate::dialog_layout::Rules>,
    pub message_layout: Option<crate::message_layout::Rules>,
    pub leaderboard_layout: Option<crate::leaderboard_layout::Rules>,
    pub clock: StartupClockInput,
    /// Explicit game time for positive-timeout timers; absent keeps TimerStart unsupported.
    pub timer_time: Option<f64>,
    /// Explicit trigger defaults and loaded timer event for callback delivery.
    pub trigger_runtime: Option<crate::playercolor_host::TriggerRuntimeInput>,
    /// Source-qualified parameters without an invented initial engine seed.
    pub random: Option<RandomInput>,
    /// Source-qualified static WPM queries; absent keeps IsTerrainPathable unsupported.
    pub terrain_pathing: Option<crate::terrain_pathing::TerrainPathing>,
    /// Selected real literal and operator policy; absent retains host arithmetic.
    pub numeric: Option<crate::script_numeric::NumericPolicy>,
    pub script_hash: Option<crate::playercolor_host::ScriptHashPolicy>,
    pub script_strings: Option<crate::playercolor_host::ScriptStringPolicy>,
    pub destructable_restore: Option<crate::playercolor_host::RestoreLifePolicy>,
    /// Source-qualified XP-factor limits; absent leaves the handicap natives unsupported.
    pub experience_handicap: Option<crate::player_handicap::Rules>,
    /// Source-qualified health-factor limits and unit-pool rounding.
    pub health_handicap: Option<crate::player_handicap::HealthRules>,
    pub native_sight: Option<crate::native_sight::Rules>,
    pub hero_skills: Option<HeroSkillsInput>,
    pub catalog: Arc<dyn ObjectCatalog + Send + Sync>,
    pub defend: DefendSelection,
    pub current_research: Option<CurrentResearchInput>,
    pub post_config: PostConfigObservations,
}

pub(crate) type NeutralStack = SelectedMapNeutralHost<
    SelectedMapNeutralHost<
        SelectedMapNeutralHost<
            SelectedMapNeutralHost<SelectedMapNeutralHost<SelectedMapNeutralHost<ObjectHost>>>,
        >,
    >,
>;

pub struct MapStartupHost {
    preload: Option<crate::preload::State>,
    sound_playback: Option<sound_playback::Rules>,
    inner: Option<NeutralStack>,
    ai: crate::campaign_ai::Runtime<NeutralStack>,
    ai_bridge: Option<ai_bridge::Frame>,
    ai_bridge_fault: Option<Arc<String>>,
    research: Option<CurrentResearchInput>,
    day_night_loader: Option<DayNightLoader>,
    placement_rules: Option<crate::unit_placement::Rules>,
    placement_tables: Option<Arc<pcx_objects::editor::defaults::DefaultTables>>,
    placement_loader: Option<PlacementLoader>,
}

type DayNightLoader = Box<dyn FnMut(&str, &str) -> Result<day_night::Assets, String> + Send + Sync>;
type PlacementLoader = Box<
    dyn FnMut(
            &ObjectHost,
            &crate::unit_placement::Rules,
            &pcx_objects::editor::defaults::DefaultTables,
        ) -> Result<crate::unit_placement::Placement, String>
        + Send
        + Sync,
>;

impl MapStartupHost {
    #[cfg(test)]
    pub(crate) fn timer_session_fixture(inner: NeutralStack) -> Self {
        Self {
            preload: None,
            sound_playback: None,
            inner: Some(inner),
            ai: crate::campaign_ai::Runtime::default(),
            ai_bridge: None,
            ai_bridge_fault: None,
            research: None,
            day_night_loader: None,
            placement_rules: None,
            placement_tables: None,
            placement_loader: None,
        }
    }

    fn world(&self) -> &NeutralStack {
        self.inner.as_ref().expect("map world is not lent to AI")
    }

    fn world_mut(&mut self) -> &mut NeutralStack {
        self.inner.as_mut().expect("map world is not lent to AI")
    }

    /// Per-player creation inputs; existing AI contexts retain their captured value.
    pub fn with_ai_melee_difficulty(
        mut self,
        input: crate::campaign_ai::melee_difficulty::Input,
    ) -> Self {
        self.ai.set_melee_difficulty(input);
        self
    }

    pub fn with_ai_pause_rules(
        mut self,
        rules: Result<crate::campaign_ai_pause_policy::Rules, String>,
    ) -> Self {
        self.ai.set_pause_rules(rules);
        self
    }

    pub fn with_ai_loader(
        mut self,
        loader: impl FnMut(&str) -> Result<Arc<crate::scripts::MapScripts>, String>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        self.ai.set_loader(loader);
        self
    }

    pub(crate) fn prepare_native_ai_sleep_admission(
        &mut self,
        work: &mut usize,
    ) -> Result<crate::campaign_ai::PreparedAiSleepRows, String> {
        self.ai
            .prepare_native_admission(self.inner.as_ref().ok_or("AI world is lent")?, work)
    }
    pub(crate) fn prepare_native_ai_sleep_rebase(
        &mut self,
        domain: crate::native_game_clock::Domain,
        work: &mut usize,
    ) -> Result<crate::campaign_ai::PreparedAiSleepRows, String> {
        self.ai
            .prepare_native_rebase(self.inner.as_ref().ok_or("AI world is lent")?, domain, work)
    }
    pub(crate) fn commit_native_ai_sleep_rows(
        &mut self,
        rows: crate::campaign_ai::PreparedAiSleepRows,
    ) {
        self.ai.commit_native_sleep_rows(rows);
    }
    pub(crate) fn next_native_ai_wake(
        &mut self,
        until: crate::native_game_clock::Point,
        work: &mut usize,
    ) -> Result<Option<crate::campaign_ai::AiWake>, crate::native_game_clock::QueueError> {
        self.ai.next_native_wake(until, work)
    }
    pub(crate) fn deliver_native_ai_wake(
        &mut self,
        wake: crate::campaign_ai::AiWake,
        work: &mut usize,
    ) -> Result<crate::campaign_ai::AiWakeDelivery, String> {
        self.arm_ai_bridge(wake.player)?;
        let mut captured = false;
        let result = self
            .ai
            .deliver_native_wake(&mut self.inner, wake, work, &mut captured);
        match &result {
            Ok(crate::campaign_ai::AiWakeDelivery::MapBridge) => {
                self.ai_bridge
                    .as_mut()
                    .expect("reserved AI bridge")
                    .ends_game_scope = true;
            }
            Ok(_) => self.ai_bridge = None,
            Err(error) if captured => self.abort_ai_bridge(error),
            Err(_) => self.ai_bridge = None,
        }
        result
    }
    pub(crate) fn next_ai_wake(&mut self, until: f64) -> Option<(f64, i32, u64)> {
        self.ai.next_wake(until)
    }

    pub(crate) fn resume_ai(
        &mut self,
        player: i32,
        ticket: u64,
    ) -> Result<Option<pcx_script::ScriptCall>, String> {
        self.arm_ai_bridge(player)?;
        let mut captured = false;
        if let Err(error) =
            self.ai
                .resume_with_capture(&mut self.inner, player, ticket, &mut captured)
        {
            if captured {
                self.abort_ai_bridge(&error);
            } else {
                self.ai_bridge = None;
            }
            return Err(error);
        }
        self.begin_pending_ai_bridge(player, false)
    }

    pub fn sound_playback(&self) -> Option<&sound_playback::Rules> {
        self.sound_playback.as_ref()
    }
    pub fn with_placement_loader(
        mut self,
        loader: impl FnMut(
            &ObjectHost,
            &crate::unit_placement::Rules,
            &pcx_objects::editor::defaults::DefaultTables,
        ) -> Result<crate::unit_placement::Placement, String>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        self.placement_loader = Some(Box::new(loader));
        self
    }
    /// Resolve the executed paths on this session's retained source reader.
    pub fn with_day_night_loader(
        mut self,
        loader: impl FnMut(&str, &str) -> Result<day_night::Assets, String> + Send + Sync + 'static,
    ) -> Self {
        self.day_night_loader = Some(Box::new(loader));
        self
    }
    pub fn context(&self) -> &Arc<ParsedMapContext> {
        self.world().context()
    }

    pub fn objects(&self) -> &ObjectHost {
        self.world().inner().inner().inner().inner().inner().inner()
    }

    pub fn objects_mut(&mut self) -> &mut ObjectHost {
        self.world_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
    }

    pub fn apply_post_config(
        &mut self,
        context: &Arc<ParsedMapContext>,
        observations: &ResolvedObservations,
    ) -> Result<(), MapStartupError> {
        let startup_random = observations
            .new_game
            .as_ref()
            .and_then(|roles| roles.startup_random.clone());
        let fresh = observations
            .new_game
            .as_ref()
            .map(|roles| self.fresh_observations(context, observations, roles))
            .transpose()?;
        let observations = fresh.as_ref().unwrap_or(observations);
        if let Some(number) = observations.local_player {
            self.objects_mut().admit_local_player(context, number)?;
        }
        if let Some(numbers) = &observations.participants {
            let mut players = Vec::new();
            players
                .try_reserve_exact(numbers.len())
                .map_err(|_| MapStartupError::Observation("startup participants".into()))?;
            for number in numbers {
                let id = self
                    .objects_mut()
                    .player_identity(*number)
                    .ok_or_else(|| MapStartupError::Observation(format!("player {number}")))?;
                players.push(id);
            }
            self.objects_mut()
                .admit_startup_force_players(context, &players)?;
        }
        if let Some(settings) = observations.settings {
            self.objects_mut()
                .admit_startup_settings(context, settings)?;
        }
        if let Some(version) = observations.version {
            self.objects_mut().admit_startup_version(context, version)?;
        }
        if let Some(fallback) = observations.default_difficulty {
            self.objects_mut()
                .admit_default_difficulty(context, fallback)?;
        }
        if let Some(difficulty) = observations.difficulty {
            self.objects_mut()
                .admit_game_difficulty(context, difficulty)?;
        }
        if let Some(states) = &observations.slot_states {
            self.objects_mut()
                .admit_startup_player_slot_numbers(context, states)?;
        }
        if let Some(entries) = &observations.controllers {
            self.objects_mut()
                .admit_startup_controllers(context, entries)?;
        }
        if let Some(policies) = startup_random {
            self.objects_mut().admit_startup_random_policies(policies)?;
            self.objects_mut().resolve_startup_player_races()?;
        }
        Ok(())
    }
}

pub fn resolve_observations(
    program: &Program,
    observations: &PostConfigObservations,
    mut read_global: impl FnMut(&str) -> Value,
) -> Result<ResolvedObservations, MapStartupError> {
    let mut handle = |name: &str| -> Result<HandleId, MapStartupError> {
        if program.global(name).is_none() {
            return Err(MapStartupError::Observation(name.to_owned()));
        }
        match read_global(name) {
            Value::Handle(id) => Ok(id),
            _ => Err(MapStartupError::Observation(name.to_owned())),
        }
    };
    let new_game = observations
        .new_game
        .as_ref()
        .map(|input| -> Result<_, MapStartupError> {
            Ok(ResolvedNewGame {
                player_colors: input.player_colors.clone(),
                initial_alliances: input.initial_alliances.clone(),
                startup_random: observations.startup_random.clone(),
                empty: handle("PLAYER_SLOT_STATE_EMPTY")?,
                playing: handle("PLAYER_SLOT_STATE_PLAYING")?,
                none: handle("MAP_CONTROL_NONE")?,
                creep: handle("MAP_CONTROL_CREEP")?,
            })
        })
        .transpose()?;
    let settings = match &observations.settings {
        Some(settings) => Some(StartupSettings {
            speed: handle(&settings.speed_global)?,
            fog_enabled: settings.fog_enabled,
            fog_mask_enabled: settings.fog_mask_enabled,
        }),
        None => None,
    };
    let version = match &observations.version_global {
        Some(name) => Some(handle(name)?),
        None => None,
    };
    let difficulty = match &observations.difficulty_global {
        Some(name) => Some(handle(name)?),
        None => None,
    };
    let mut slot_states = None;
    if let Some(rows) = &observations.slot_states {
        let mut resolved = Vec::new();
        resolved
            .try_reserve_exact(rows.len())
            .map_err(|_| MapStartupError::Observation("startup slot states".into()))?;
        for row in rows {
            resolved.push((row.player_number, handle(&row.state_global)?));
        }
        slot_states = Some(resolved);
    }
    let mut controllers = None;
    if let Some(rows) = &observations.controllers {
        let mut resolved = Vec::new();
        resolved
            .try_reserve_exact(rows.len())
            .map_err(|_| MapStartupError::Observation("startup controllers".into()))?;
        for row in rows {
            resolved.push((row.player_number, handle(&row.control_global)?));
        }
        controllers = Some(resolved);
    }
    Ok(ResolvedObservations {
        new_game,
        local_player: observations.local_player,
        participants: observations.participants.clone(),
        settings,
        version,
        difficulty,
        default_difficulty: observations
            .default_difficulty
            .as_ref()
            .map(DefaultDifficultyObservation::fallback),
        slot_states,
        controllers,
    })
}

pub fn assemble(
    context: Arc<ParsedMapContext>,
    inputs: MapStartupInputs,
) -> Result<MapStartupHost, MapStartupError> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        // Bevy can lend small render-thread stacks to compute work; admission must not inherit one.
        std::thread::Builder::new()
            .name("Campaign host admission".into())
            .stack_size(32 << 20)
            .spawn(move || assemble_inner(context, inputs))
            .map_err(|error| {
                MapStartupError::Observation(format!("host admission thread: {error}"))
            })?
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    }
    #[cfg(target_arch = "wasm32")]
    assemble_inner(context, inputs)
}

/// Test-fixture inline entry: runs admission on the calling thread, the
/// path `assemble` takes on wasm32. Lets tests compare threaded and
/// inline results without changing shipped dispatch.
#[cfg(feature = "test-fixtures")]
pub fn assemble_inline(
    context: Arc<ParsedMapContext>,
    inputs: MapStartupInputs,
) -> Result<MapStartupHost, MapStartupError> {
    assemble_inner(context, inputs)
}

fn assemble_inner(
    context: Arc<ParsedMapContext>,
    inputs: MapStartupInputs,
) -> Result<MapStartupHost, MapStartupError> {
    let MapStartupInputs {
        regular_music_rules,
        thematic_music_rules,
        regular_music_volume_rules,
        cached_unit_source_maps,
        unit_decay,
        unit_blend,
        animation_rarity,
        item_visibility,
        preload: _,
        world_bounds,
        weather,
        ally_colors,
        ai_source: _,
        spatial_rules: _,
        targeting_policy,
        flee_policy,
        gathering_policy,
        captain_policy,
        new_heroes_policy,
        campaign_mode_policy,
        slow_chopping_policy,
        group_timed_life_policy,
        enumeration,
        rules,
        budgets,
        camera,
        day_night,
        label_sounds,
        label_sound_creation,
        file_sounds,
        sound_parameters,
        sound_environments,
        sound_playback,
        resources,
        inventory,
        inventory_powerup,
        item_classes,
        item_sales,
        item_use,
        localization,
        unit_guards,
        player_removal_rules,
        cheats,
        dialog_layout,
        message_layout,
        leaderboard_layout,
        clock,
        timer_time,
        trigger_runtime,
        random,
        terrain_pathing,
        numeric,
        script_hash,
        script_strings,
        destructable_restore,
        experience_handicap,
        health_handicap,
        native_sight,
        hero_skills,
        catalog,
        defend,
        current_research,
        post_config,
    } = inputs;
    let enum_host = {
        let names: Vec<&str> = enumeration.names.iter().map(String::as_str).collect();
        EnumHost::checked_selected(
            context.scripts.shared_program(),
            &enumeration.context,
            &names,
            enumeration.limits,
        )?
    };
    let empty_abilities = pcx_objects::editor::Overlay::default();
    let abilities = hero_skills
        .as_ref()
        .map_or(&empty_abilities, |input| &input.abilities);
    let harvest_abilities = abilities.clone();
    let mut object = TimerHost::checked(enum_host)?
        .with_groups(budgets.groups)?
        .with_map_config(budgets.map_config)?
        .with_players(
            Arc::clone(&context),
            Arc::clone(&rules.slots),
            budgets.players,
        )?
        .with_filters(budgets.filters)?;
    if let Some(budget) = budgets.conditions {
        object = object.with_conditions(budget)?;
    }
    object = object
        .with_forces(budgets.forces)?
        .with_player_state_requests(budgets.state_requests)?
        .with_player_alliances(budgets.alliances)?
        .with_start_priorities(budgets.start_priorities)?
        .with_camera(camera)?
        .with_camera_bound_getters()?
        .with_day_night(day_night)?
        .with_label_sounds(label_sounds)?
        .with_label_sound_creation(label_sound_creation)?
        .with_sound_starts(budgets.sound_starts)?
        .with_map_music_selection(budgets.map_music_bytes)?
        .with_play_music(budgets.map_music_bytes)?
        .with_file_sounds(file_sounds, budgets.file_sound_eax_bytes)?
        .with_sound_parameter_banks(sound_parameters)?
        .with_sound_duration()?
        .with_startup_clock(
            clock.clock,
            &clock.global_name,
            clock.max_globals,
            clock.expression_depth,
            clock.expression_work,
        )?
        .with_rectangles()?
        .with_sound_properties()?
        .with_stacked_sounds(budgets.stacked_sounds)?
        .with_camera_setups(budgets.camera_setup_fields)?
        .with_player_tech_limits(budgets.tech_limits)?
        .with_player_tech_researched(budgets.tech_researched)?
        .with_player_abilities(budgets.ability_availability)?
        .with_destructables(budgets.destructables)?
        .with_unit_catalog(
            Arc::clone(&catalog),
            context.world.source.clone(),
            budgets.units,
        )?
        .with_cached_unit_source_maps(cached_unit_source_maps)?
        .with_unit_states(budgets.unit_states)?
        .with_resource_amounts(Arc::clone(&defend.tables))?
        .with_defend_ability(&defend.tables, &defend.alias)?
        .with_militia_ability(&defend.tables, abilities)?
        .with_unit_id_lookup(Arc::clone(&defend.tables))?;
    if let Some(rules) = unit_blend {
        object.admit_unit_blend(rules)?;
    }
    if let Some(rules) = thematic_music_rules {
        object = object.with_thematic_music_rules(rules)?;
    }
    if let Some(rules) = regular_music_volume_rules {
        object = object.with_regular_music_volume_rules(rules)?;
    }
    if let Some(rules) = regular_music_rules {
        // Application memory policy, independent of authored music lists.
        object = object.with_regular_music_journal(rules, 65_536)?;
    }
    // Retained SetUnitExploded flags only; explosion presentation is not implemented.
    object = object.with_unit_explosions(budgets.units.max_records)?;
    object = object.with_unit_food_use(budgets.units.max_records)?;
    if let Some(rules) = resources {
        object = object.with_player_resources(rules)?;
    }
    if let Some(rules) = cheats {
        object = object.with_cheat_queries(rules)?;
    }
    if context
        .scripts
        .program()
        .natives()
        .get("Location")
        .is_some()
    {
        object = object.with_locations()?;
    }
    if context
        .scripts
        .program()
        .natives()
        .get("AddSpecialEffectTarget")
        .is_some()
    {
        object = object.with_unit_effects()?;
    }
    if context
        .scripts
        .program()
        .natives()
        .get("CreateTimerDialog")
        .is_some()
    {
        object = object.with_timer_dialogs()?;
    }
    object = object.with_environment()?.with_volume_groups()?;
    if let Some(bounds) = world_bounds {
        object = object.with_world_bounds(bounds)?;
    }
    if let Some(input) = weather {
        object = object.with_weather(input)?;
    }
    if let Some(input) = sound_environments {
        object = object.with_sound_environments(input)?;
    }
    if let Some(rules) = &sound_playback {
        object.configure_volume_group_playback(rules.group_policy());
    }
    object = object
        .with_indicators(256)?
        .with_cinematic_scenes()?
        .with_selection()?;
    if context
        .scripts
        .program()
        .natives()
        .get("Location")
        .is_some()
    {
        object = object.with_fog_modifiers()?;
    }
    object = object.with_game_pause()?;
    if let Some(bank) = localization {
        object = object.with_localized_queries(bank)?;
    }
    let tables = defend.tables;
    let holy_light_art = hero_skills
        .as_ref()
        .and_then(|input| input.holy_light_art.clone());
    if let Some(input) = hero_skills {
        object = object.with_hero_skills(
            Arc::clone(&tables),
            context.sources.catalog.clone(),
            input.abilities,
            input.rules,
            input.budget,
        )?;
    }
    object = object
        .with_trigger_admission(budgets.triggers)?
        .with_timer_events(budgets.timer_events)?
        .with_game_state_events(budgets.game_state_events)?
        .with_player_state_events(budgets.player_state_events)?;
    if let Some(limit) = budgets.unit_state_events {
        object = object.with_unit_state_events(limit)?;
    }
    if let Some(limit) = budgets.trigger_conditions {
        object = object.with_trigger_conditions(limit)?;
    }
    if let Some(limit) = budgets.player_unit_events {
        object = object.with_player_unit_events(limit)?;
    }
    if let Some(limit) = budgets.death_events {
        object = object.with_death_events(limit)?;
    }
    if let Some(limit) = budgets.unit_in_range {
        object = object.with_unit_in_range(limit)?;
    }
    if let Some(limit) = budgets.player_events {
        object = object.with_player_events(limit)?;
    }
    if let Some(limit) = budgets.player_chat_events {
        object = object.with_player_chat_events(limit)?;
    }
    if context
        .scripts
        .program()
        .natives()
        .get("TriggerRegisterGameEvent")
        .is_some()
    {
        object = object.with_game_events()?;
    }
    match (player_removal_rules, budgets.player_removal) {
        (Some(rules), Some(budget)) => object = object.with_player_removal(rules, budget)?,
        (None, None) => {}
        _ => {
            return Err(MapStartupError::Observation(
                "player removal rules and budget must be supplied together".into(),
            ));
        }
    }
    if let Some(budget) = budgets.regions {
        object = object.with_regions(budget)?;
    }
    object = object.with_game_exit(budgets.game_exit)?;
    if context
        .scripts
        .program()
        .natives()
        .get("GetPlayerScore")
        .is_some()
    {
        object = object.with_player_scores()?;
    }
    if let Some(now) = timer_time {
        object = object.with_timer_runtime(now)?;
    }
    if let Some(input) = trigger_runtime {
        let parked = input.max_parked_threads;
        object = object.with_trigger_runtime(input)?;
        if context
            .scripts
            .program()
            .natives()
            .get("TriggerSleepAction")
            .is_some()
        {
            object.admit_thread_sleep(parked)?;
        }
    }
    if let Some(budget) = budgets.leaderboards {
        object = object.with_leaderboards(budget)?;
    }
    if let Some(budget) = budgets.dialogs {
        object = object.with_dialogs(budget)?;
    }
    if let Some(rules) = dialog_layout {
        object = object.with_dialog_layout(rules)?;
    }
    if let Some(rules) = leaderboard_layout {
        object = object.with_leaderboard_layout(rules)?;
    }
    if let Some(rules) = message_layout {
        object = object.with_message_layout(rules)?;
    }
    if let Some(policy) = numeric {
        object = object.with_script_numeric(policy);
        object.admit_native_game_clock()?;
    }
    if let Some(policy) = script_strings {
        object = object.with_script_strings(policy);
    }
    if let Some(policy) = script_hash {
        object = object.with_script_hash(policy);
    }
    if let Some(policy) = destructable_restore {
        object = object.with_destructable_restore(policy)?;
    }
    if let Some(rules) = experience_handicap {
        object = object.with_player_experience_handicap(rules)?;
    }
    if let Some(rules) = health_handicap {
        object = object.with_player_health_handicap(rules)?;
    }
    if let Some(rules) = native_sight {
        object = object.with_native_sight(rules)?;
    }
    if let Some(input) = random {
        object = object.with_script_random(input.policy, input.max_secondary)?;
    }
    if let Some(rules) = animation_rarity {
        object.admit_unit_animation_rarity(rules)?;
    }
    if let Some(input) = ally_colors {
        object.admit_ally_colors(input)?;
    }
    let mut placement_rules = None;
    if let Some(input) = post_config.new_game {
        let had_orders = input.orders.is_some();
        if let Some(orders) = input.orders {
            object = object.with_order_registry(orders)?;
        }
        if let Some(activity) = input.activity {
            object.admit_unit_activity(activity, 65536)?;
            object.admit_order_queue(crate::playercolor_host::QueueBudget {
                units: budgets.units.max_records,
                orders_per_unit: QUEUED_ORDERS_PER_UNIT,
            })?;
            object = object.with_harvest(
                Arc::clone(&tables),
                harvest_abilities,
                input.upgrades,
                crate::playercolor_host::harvest_runtime::Budget::new(
                    budgets.units.max_records,
                    65536,
                ),
            )?;
        }
        if let Some(rules) = input.group_orders {
            object = object.with_group_orders(rules)?;
        }
        if let Some(selected) = input.game_type {
            object = object.with_game_type(selected)?;
        }
        placement_rules = input.placement_rules;
        if let (Some(rules), Some(_)) = (&placement_rules, &input.hero_vitals) {
            let mut blight = crate::terrain_blight::InitialBlight::read(
                &context.terrain,
                rules.cell_size() * context.alignment.uniform_scale as f32,
                context.sources.map.clone(),
                context.input_budget.terrain_bytes / pcx_map::CORNER_RECORD,
            )
            .map_err(|e| {
                MapStartupError::Observation(format!("{}: {e}", context.sources.map.source))
            })?;
            if let Some(rules) = input.blight_growth {
                blight = blight.with_growth_rules(rules);
            }
            object.admit_initial_blight(blight)?;
        }
        if let Some(event) = input.unit_range_event {
            object.admit_unit_range_runtime(&event, 65536)?;
        }
        if let Some(cycle) = &input.day_cycle {
            object.admit_time_of_day(cycle)?;
            object.admit_shared_vision()?;
        }
        if let Some(camera) = &input.game_camera {
            object.admit_camera_view(camera)?;
        }
        if let Some(bonuses) = input.hero_vitals {
            object.admit_unit_vitals(bonuses)?;
        }
        if let Some(rules) = input.combat {
            object.admit_combat(rules, "attack")?;
            if let Some(timing) = input.attack_timing {
                object.admit_attack_timing(timing)?;
            }
            if object.has_hero_skills() {
                object.admit_water_elemental()?;
                object.admit_mirror_image()?;
            }
            if let (true, Some(art)) = (object.has_hero_skills(), holy_light_art.as_deref()) {
                object.admit_holy_light(art)?;
            }
            if object.has_hero_skills() {
                object.admit_chain_lightning()?;
                object.admit_unit_curses()?;
                object.admit_death_coil()?;
            }
            if object.has_hero_skills() && had_orders {
                object.admit_divine_shield()?;
            }
        }
        if let Some(rules) = input.research {
            object.admit_upgrade_research(&context, rules)?;
        }
        object.initialize_game_random(input.seed)?;
    }
    if let Some(input) = unit_guards {
        object = object.with_unit_guards(
            input.native,
            input.source,
            crate::playercolor_host::GuardBudget {
                max_units: budgets.units.max_records,
            },
        )?;
    }
    if let Some(rules) = unit_decay {
        object.admit_unit_decay(rules)?;
    }
    if let Some(policy) = targeting_policy {
        object.admit_campaign_targeting(&context, policy)?;
    }
    if let Some(policy) = flee_policy {
        object.admit_campaign_flee(&context, policy)?;
    }
    if let Some(policy) = gathering_policy {
        object.admit_campaign_gathering(&context, policy)?;
    }
    if let Some(policy) = captain_policy {
        object.admit_campaign_captains(&context, policy)?;
    }
    if let Some(policy) = new_heroes_policy {
        object.admit_campaign_new_heroes(&context, policy)?;
    }
    if let Some(policy) = campaign_mode_policy {
        object.admit_campaign_mode(&context, policy)?;
    }
    if let Some(policy) = slow_chopping_policy {
        object.admit_campaign_slow_chopping(&context, policy)?;
    }
    if let Some(policy) = group_timed_life_policy {
        object.admit_campaign_group_timed_life(&context, policy)?;
    }
    if let Some(input) = terrain_pathing {
        object = object.with_terrain_pathing(input)?;
    }
    if let Some(stock) = budgets.stock {
        object = object.with_stock(stock)?;
    }
    if let Some(quests) = budgets.quests {
        object = object.with_quests(quests)?;
    }
    if let Some(items) = budgets.items {
        object = object.with_item_catalog(catalog, context.world.source.clone(), items)?;
        if let Some(rules) = item_visibility {
            object = object.with_item_visibility(rules)?;
        }
        object = object.with_item_drops(items.max_records)?;
        let item_use = item_use.ok_or_else(|| {
            MapStartupError::Observation("item use requires charge and cooldown rules".into())
        })?;
        object = object.with_item_use(item_use, items.max_records)?;
        let classes = item_classes.ok_or_else(|| {
            MapStartupError::Observation("item queries require derived item classes".into())
        })?;
        object = object.with_item_queries(classes)?;
        let sales = item_sales.ok_or_else(|| {
            MapStartupError::Observation("item sale rules require loaded item metadata".into())
        })?;
        object = object.with_item_sales(sales)?;
    }
    match (inventory, budgets.inventory) {
        (Some(rules), Some(budget)) => object = object.with_inventory(rules, budget)?,
        (None, None) => {}
        _ => {
            return Err(MapStartupError::Observation(
                "inventory rules and budget must be supplied together".into(),
            ));
        }
    }
    if let Some(rules) = inventory_powerup {
        object = object.with_inventory_powerup(rules)?;
    }
    let slots = SelectedMapNeutralHost::try_new(Arc::clone(&context), rules.slots, object)?;
    let extra = SelectedMapNeutralHost::try_new(Arc::clone(&context), rules.extra, slots)?;
    let victim = SelectedMapNeutralHost::try_new(Arc::clone(&context), rules.victim, extra)?;
    let max_players =
        SelectedMapNeutralHost::try_new(Arc::clone(&context), rules.max_players, victim)?;
    let aggressive =
        SelectedMapNeutralHost::try_new(Arc::clone(&context), rules.aggressive, max_players)?;
    let inner = SelectedMapNeutralHost::try_new(context, rules.passive, aggressive)?;
    let neutral_passive = inner.selected_result();
    let neutral_aggressive = inner.inner().selected_result();
    let mut host = MapStartupHost {
        preload: None,
        sound_playback,
        inner: Some(inner),
        ai: crate::campaign_ai::Runtime::default(),
        ai_bridge: None,
        ai_bridge_fault: None,
        research: current_research,
        day_night_loader: None,
        placement_tables: placement_rules.as_ref().map(|_| tables),
        placement_rules,
        placement_loader: None,
    };
    host.objects_mut().set_neutral_passive(neutral_passive);
    host.objects_mut()
        .set_neutral_aggressive(neutral_aggressive);
    Ok(host)
}

impl Host for MapStartupHost {
    fn script_entry_error(&self) -> Option<String> {
        self.ai_bridge_fault
            .as_ref()
            .map(|fault| (**fault).clone())
            .or_else(|| self.inner.as_ref().and_then(Host::script_entry_error))
    }
    fn retain_script_failure(&mut self, diagnostic: &str) {
        if self.ai_bridge.is_some() || self.ai_bridge_fault.is_some() {
            self.retain_ai_bridge_failure(diagnostic.to_owned());
        } else if let Some(world) = self.inner.as_mut() {
            world.retain_script_failure(diagnostic);
        }
    }

    fn string_case(&self, bytes: &[u8], upper: bool) -> Result<pcx_script::ScriptString, String> {
        self.inner
            .as_ref()
            .ok_or("map world is not lent")?
            .string_case(bytes, upper)
    }
    fn substring(
        &self,
        bytes: &[u8],
        start: i32,
        end: i32,
    ) -> Result<Option<pcx_script::ScriptString>, String> {
        self.inner
            .as_ref()
            .ok_or("map world is not lent")?
            .substring(bytes, start, end)
    }
    fn string_hash(&self, bytes: &[u8]) -> Result<i32, String> {
        self.inner
            .as_ref()
            .ok_or("map world is not lent")?
            .string_hash(bytes)
    }
    fn begin_script_call(
        &mut self,
        name: &str,
        args: &[Value],
    ) -> Result<Option<pcx_script::ScriptCall>, String> {
        self.check_ai_observer_native(name)?;
        if matches!(name, "StartCampaignAI" | "StartMeleeAI")
            && crate::campaign_ai::AiWorld::has_map_player_state_callbacks(self.world())
        {
            return Err(format!(
                "{name}: requires its owning map VM after global initialization"
            ));
        }
        self.prepare_region_creation(name)?;
        self.world_mut().begin_script_call(name, args)
    }
    fn begin_initialized_script_call(
        &mut self,
        name: &str,
        args: &[Value],
        owner: pcx_script::eval::InitializedVmCall<'_>,
    ) -> Result<Option<pcx_script::ScriptCall>, String> {
        self.check_ai_observer_native(name)?;
        if matches!(name, "StartCampaignAI" | "StartMeleeAI") {
            if !owner.matches_program(self.context().scripts.program()) {
                return self.begin_script_call(name, args);
            }
            let (player, path) = self.campaign_ai_args(name, args)?;
            self.arm_ai_bridge(player)?;
            let mut captured = false;
            if let Err(error) =
                self.ai
                    .start_with_bridge(&mut self.inner, player, path, true, &mut captured)
            {
                if captured {
                    self.abort_ai_bridge(&error);
                } else {
                    self.ai_bridge = None;
                }
                return Err(error);
            }
            return self
                .begin_pending_ai_bridge(player, false)
                .map(|call| Some(call.unwrap_or(pcx_script::ScriptCall::Return(Value::Null))));
        }
        self.prepare_region_creation(name)?;
        self.world_mut()
            .begin_initialized_script_call(name, args, owner)
    }
    fn continue_script_call(&mut self, value: Value) -> Result<pcx_script::ScriptCall, String> {
        let call = self.world_mut().continue_script_call(value)?;
        self.finish_ai_map_call(call)
    }
    fn abort_script_calls(&mut self) {
        self.abort_ai_bridge("map observer execution failed");
        self.world_mut().abort_script_calls();
    }
    fn real_ops(&self) -> Option<&dyn pcx_script::RealOps> {
        self.world().real_ops()
    }
    fn checkpoint(&mut self, name: &str, args: &[Value]) -> Result<bool, String> {
        self.world_mut().checkpoint(name, args)
    }
    fn suspend(&mut self, name: &str, args: &[Value]) -> bool {
        if self.ai_bridge.is_some() && matches!(name, "TriggerSleepAction" | "TriggerWaitForSound")
        {
            return false;
        }
        self.world_mut().suspend(name, args)
    }
    fn park_thread(&mut self) -> Result<u64, String> {
        self.world_mut().park_thread()
    }
    fn resume_thread(&mut self, ticket: u64) -> Result<(), String> {
        self.world_mut().resume_thread(ticket)
    }
    fn leave_thread(&mut self) -> Result<(), String> {
        self.world_mut().leave_thread()
    }
    fn after_script_spawn(&mut self) -> Result<Option<pcx_script::ScriptCall>, String> {
        let call = self.world_mut().after_script_spawn()?;
        call.map(|call| self.finish_ai_map_call(call)).transpose()
    }

    fn native(&mut self, name: &str, args: &[Value]) -> Result<Value, String> {
        self.native_call_with_strings(name, args, None)
    }
    fn native_with_strings(
        &mut self,
        name: &str,
        args: &[Value],
        strings: &pcx_script::text::NativeStringLookup<'_>,
    ) -> Result<Value, String> {
        self.native_call_with_strings(name, args, Some(strings))
    }
    fn native_table_string(&self, id: u32) -> Result<Option<String>, String> {
        self.inner
            .as_ref()
            .ok_or("map world is not lent")?
            .context()
            .scripts
            .native_table_string(id)
    }
    fn table_string(&self, id: u32) -> Option<String> {
        self.world().table_string(id)
    }
    fn resolve_table_string(&self, id: u32) -> Result<Option<String>, String> {
        self.world().resolve_table_string(id)
    }
    fn code_tag(&self, tag: &str) -> Option<String> {
        self.world().code_tag(tag)
    }
}

impl MapStartupHost {
    fn prepare_unit_creation(&mut self, name: &str) -> Result<(), String> {
        if name == "CreateUnit"
            && let Some(rules) = &self.placement_rules
        {
            let mut loader = self
                .placement_loader
                .take()
                .ok_or("CreateUnit: fresh placement source loader is missing")?;
            let result = loader(
                self.objects(),
                rules,
                self.placement_tables
                    .as_deref()
                    .ok_or("CreateUnit: placement catalog is missing")?,
            );
            self.placement_loader = Some(loader);
            self.objects_mut()
                .admit_unit_placement(result?)
                .map_err(|e| e.to_string())?;
            self.objects_mut()
                .admit_shared_vision()
                .map_err(|e| e.to_string())?;
            self.placement_rules = None;
            self.placement_tables = None;
            self.placement_loader = None;
        }
        Ok(())
    }

    fn prepare_region_creation(&mut self, name: &str) -> Result<(), String> {
        if self.objects().has_region_subscriptions()
            && matches!(
                name,
                "CreateUnit" | "CreateUnitAtLoc" | "CreateCorpse" | "CreateBlightedGoldmine"
            )
        {
            self.prepare_unit_creation("CreateUnit")?;
        }
        Ok(())
    }

    fn native_call_with_strings(
        &mut self,
        name: &str,
        args: &[Value],
        strings: Option<&pcx_script::text::NativeStringLookup<'_>>,
    ) -> Result<Value, String> {
        self.check_ai_observer_native(name)?;
        if let Some(result) = self.preload_native(name, args) {
            return result;
        }
        if name == "PauseCompAI" {
            let scripts = &self.context().scripts;
            let declaration = scripts
                .program()
                .natives()
                .get(name)
                .ok_or("PauseCompAI: selected common does not declare the native")?;
            if scripts
                .digests
                .first()
                .is_none_or(|common| declaration.source != common.label)
                || declaration.is_constant
                || !declaration.also_declared_in.is_empty()
                || declaration.ret.array
                || declaration
                    .params
                    .iter()
                    .any(|parameter| parameter.ty.array)
                || declaration.params.len() != 2
                || declaration.params[0].ty.kind.name() != "player"
                || declaration.params[1].ty.kind.name() != "boolean"
                || declaration.ret.kind.name() != "nothing"
            {
                return Err("PauseCompAI: selected common declaration differs".into());
            }
            let [player, Value::Bool(pause)] = args else {
                return Err("PauseCompAI: expected player and boolean".into());
            };
            if matches!(player, Value::Null) {
                return Ok(Value::Null);
            }
            let Value::Handle(player) = player else {
                return Err("PauseCompAI: expected player identity".into());
            };
            let slots = self
                .objects()
                .player_slots()
                .ok_or("PauseCompAI: players are not admitted")?;
            let ordinal = (0..slots)
                .filter_map(|slot| i32::try_from(slot).ok())
                .find(|&slot| self.objects().player_identity(slot) == Some(*player))
                .ok_or("PauseCompAI: player is not a current identity")?;
            self.ai.pause(ordinal, *pause)?;
            return Ok(Value::Null);
        }
        if matches!(name, "StartCampaignAI" | "StartMeleeAI") {
            let (ordinal, path) = self.campaign_ai_args(name, args)?;
            self.ai.start(&mut self.inner, ordinal, path)?;
            return Ok(Value::Null);
        }
        if name == "CommandAI" {
            let scripts = &self.context().scripts;
            let declaration = scripts
                .program()
                .natives()
                .get(name)
                .ok_or("CommandAI: selected common does not declare the native")?;
            if scripts
                .digests
                .first()
                .is_none_or(|common| declaration.source != common.label)
                || declaration.params.len() != 3
                || declaration.params[0].ty.kind.name() != "player"
                || declaration.params[1].ty.kind.name() != "integer"
                || declaration.params[2].ty.kind.name() != "integer"
                || declaration.ret.kind.name() != "nothing"
            {
                return Err("CommandAI: selected common declaration differs".into());
            }
            let [Value::Handle(player), Value::Int(command), Value::Int(data)] = args else {
                return Err("CommandAI: expected player and two integers".into());
            };
            let slots = self
                .objects()
                .player_slots()
                .ok_or("CommandAI: players are not admitted")?;
            let ordinal = (0..slots)
                .filter_map(|slot| i32::try_from(slot).ok())
                .find(|&slot| self.objects().player_identity(slot) == Some(*player))
                .ok_or("CommandAI: player is not a current identity")?;
            self.objects_mut()
                .push_ai_command(ordinal, *command, *data)
                .map_err(|e| e.to_string())?;
            return Ok(Value::Null);
        }
        self.prepare_unit_creation(name)?;
        if name == "SetDayNightModels"
            && let [Value::Str(terrain), Value::Str(unit)] = args
        {
            let terrain = terrain
                .as_utf8()
                .map_err(|why| format!("SetDayNightModels: terrain path UTF8: {why}"))?;
            let unit = unit
                .as_utf8()
                .map_err(|why| format!("SetDayNightModels: unit path UTF8: {why}"))?;
            let loaded = self.objects().day_night_state().is_some_and(|state| {
                [terrain, unit].iter().all(|path| {
                    state
                        .assets()
                        .models()
                        .iter()
                        .any(|model| model.script_path() == *path)
                })
            });
            if !loaded && let Some(loader) = &mut self.day_night_loader {
                let assets = loader(terrain, unit)?;
                return self
                    .objects_mut()
                    .apply_day_night_assets(assets, [terrain, unit])
                    .map_err(|error| error.to_string());
            }
        }
        if name == "GetPlayerTechResearched"
            && let Some(pending) = self.research.take()
        {
            let context = Arc::clone(self.world().context());
            self.objects_mut()
                .admit_current_research(&context, pending.entries, pending.budget)
                .map_err(|error| error.to_string())?;
        }
        let result = match strings {
            Some(strings) => self.world_mut().native_with_strings(name, args, strings),
            None => self.world_mut().native(name, args),
        }?;
        if matches!(name, "CreateUnit" | "CreateUnitAtLoc")
            && let Value::Handle(unit_id) = result
        {
            let _ = self
                .objects_mut()
                .on_unit_created_startup_random(unit_id)
                .map_err(|error| error.to_string())?;
        }
        Ok(result)
    }
}
