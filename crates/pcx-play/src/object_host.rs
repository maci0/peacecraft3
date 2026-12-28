#[cfg(test)]
use super::Limits;
use super::{Entry, EnumHost, Error, Failure, below};
use pcx_script::{HandleId, Host, Value, ast::Expr};
use std::sync::Arc;
type PreparedDefaultAutocast = ([u8; 4], f64, Option<crate::native_game_clock::Point>);

/// Opt-in session objects and authored map/player setup in one bounded arena.
/// Timer delivery uses explicit game time; world enumeration remains unsupported.
/// Active timed buff applied by positive autocast (`Bblo`/`Bfae`/`Binf`).
#[derive(Clone, Copy, Debug, PartialEq)]
struct TimedAutocastBuff {
    target: HandleId,
    rawcode: [u8; 4],
    expires_at: f64,
    effect: TimedBuffEffect,
}

/// Active ordinary completed-unit repair started by `Ahrp`/`Arep` autocast (`0xbb5cc0`).
struct ActiveAutocastRepair {
    worker: HandleId,
    owner: HandleId,
    target: HandleId,
    life_rate: f32,
    gold_interval: Option<f64>,
    lumber_interval: Option<f64>,
    next_gold_at: Option<f64>,
    next_lumber_at: Option<f64>,
    last_at: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum TimedBuffEffect {
    /// `CAbilityBloodlust` / `CAbilityFrenzy` (`0xbfc810`): `DataA` attack speed, `DataB` move speed.
    Bloodlust { attack_speed: f32, move_speed: f32 },
    /// `CAbilityFaerieFire` (`0xc3cde0`): `DataA` armor reduction (stored positive, applied negated).
    FaerieFire { armor_reduction: f32 },
    /// `CAbilityInnerFire` (`0xbf11c0`): `DataA` damage fraction, `DataB` armor bonus, `DataC` life regen.
    InnerFire {
        damage_fraction: f32,
        armor_bonus: f32,
        life_regen: f32,
    },
}

pub struct ObjectHost {
    cheat_queries: Option<crate::cheat_rules::Rules>,
    fog_modifiers: bool,
    shared_vision: Option<vision::VisionSlot>,
    native_sight: Option<Arc<crate::native_sight::Rules>>,
    selection: Option<Vec<HandleId>>,
    /// A unit of the subgroup the player last chose; see `subgroups` in `selection_subgroup_host.rs`.
    active_subgroup: Option<HandleId>,
    select_enabled: Option<bool>,
    drag_select_enabled: Option<bool>,
    preselect_enabled: Option<bool>,
    unit_selectable: std::collections::BTreeMap<HandleId, bool>,
    pings: Vec<indicators::MinimapPing>,
    cinematic_scene: Option<Option<cinematic_scene::CinematicScene>>,
    cinematic_media: cinematic_scene::CinematicMedia,
    dialogs: Option<dialogs::DialogState>,
    leaderboards: Option<leaderboards::LeaderboardState>,
    indicators: Option<(Vec<indicators::Indicator>, usize)>,
    combat: Option<combat::Rules>,
    combat_trace: Option<combat::CombatTrace>,
    holy_light: Option<holy_light::Rules>,
    death_coil: Option<death_coil::Rules>,
    chain_lightning: Option<chain_lightning::Rules>,
    curses: Option<unit_curse::State>,
    orbs: orb::State,
    auras: aura::State,
    purges: purge::State,
    reincarnation: reincarnation::State,
    summoning: Option<unit_summon::State>,
    mirror_image: Option<unit_mirror_image::State>,
    morph_active: Vec<HandleId>,
    /// Units that left the rooted state through an accepted `unroot`; see `unit_root_host.rs`.
    uprooted: std::collections::BTreeSet<HandleId>,
    /// Units currently executing `CAbilityRoot::unroot` (`0xd00c6` -> `0xd01e5` after `HeroDur`).
    unrooting: std::collections::BTreeMap<HandleId, (i32, f64)>,
    /// Original `combat.defense` (`[unit+0x1ec]`) saved before `CAbilityRoot::unroot` wrote `DataD`.
    rooted_defense: std::collections::BTreeMap<HandleId, usize>,
    /// Transport unit currently carrying each loaded unit (`IsUnitInTransport`, `IsUnitLoaded`).
    unit_loaded_in: std::collections::BTreeMap<HandleId, HandleId>,
    /// Uniform model scale set by `SetUnitScale` (`scaleX`; `scaleY`/`scaleZ` ignored per `0x4abb60`).
    unit_model_scale: std::collections::BTreeMap<HandleId, f32>,
    /// Permanent agility adjustment from `SetHeroAgi`, keyed by unit handle.
    hero_permanent_agility: std::collections::BTreeMap<HandleId, i32>,
    /// Permanent intelligence adjustment from `SetHeroInt`, keyed by unit handle.
    hero_permanent_intelligence: std::collections::BTreeMap<HandleId, i32>,
    morph_fault: Option<String>,
    unit_expirations: std::collections::BTreeMap<HandleId, f64>,
    training: unit_training::State,
    events: event_delivery::Delivery,
    unit_decay: Option<crate::unit_decay::Rules>,
    unit_vitals: Option<unit_vitals::Rules>,
    unit_buffs: unit_buff::State,
    placement_events_inline: [Option<placement_events::PackedEvent>; 8],
    placement_events: Vec<crate::ai_placement::PlacementEvent>,
    placement_events_incomplete: bool,
    divine_shield: divine_shield::State,
    volume_groups: Option<volume_groups::State>,
    camera_view: Option<camera_view::CameraView>,
    scene: Option<scene::Environment>,
    weather: Option<weather::State>,
    doodads: Option<Vec<crate::campaign_placement::PlacedDoodad>>,
    threads: thread::Threads,
    time_of_day: Option<time_of_day::TimeOfDay>,
    locations: bool,
    effects: bool,
    timer_dialogs: bool,
    unit_activity: Option<unit_activity::State>,
    harvest: Option<harvest_runtime::State>,
    /// Automatic-cast evaluations armed by an ON order: unit, ability alias, game time of the first tick.
    autocast_ticks: Vec<(
        HandleId,
        [u8; 4],
        f64,
        Option<crate::native_game_clock::Point>,
    )>,
    /// Active timed buffs applied by positive autocast (`Bblo`/`Bfae`/`Binf`), expired in `advance_autocast`.
    timed_autocast_buffs: Vec<TimedAutocastBuff>,
    /// Active completed-unit repairs started by `Ahrp`/`Arep` autocast (`0xbb5cc0`).
    autocast_repairs: Vec<ActiveAutocastRepair>,
    order_queue: Option<order_queue::State>,
    order_registry: Option<std::sync::Arc<crate::order_registry::Registry>>,
    script_hash: Option<script_hash::Policy>,
    script_strings: Option<ScriptStringPolicy>,
    unit_ids: Option<unit_id::UnitIds>,
    inner: EnumHost,
    group_limit: Option<usize>,
    group_orders: Option<crate::group_order_rules::Rules>,
    game_type: Option<i32>,
    members: Vec<(HandleId, HandleId)>,
    config: Option<MapConfig>,
    players: Option<players::Players>,
    player_abilities: Option<player_ability::PlayerAbilityState>,
    camera: Option<camera::CameraState>,
    day_night: Option<environment::DayNightState>,
    sounds: Option<Vec<crate::label_sounds::SoundBank>>,
    label_sound_creation: Option<Vec<crate::label_sounds::SoundBank>>,
    label_sound_loader: Option<(sounds::Loader, crate::label_sounds::LoadBudget)>,
    file_sounds: Option<files::State>,
    sound_parameters: Option<crate::sound_parameters::Banks>,
    sound_parameter_loader: Option<(parameters::Loader, crate::sound_parameters::BanksBudget)>,
    sound_start_limit: Option<usize>,
    sound_duration: bool,
    sound_properties: bool,
    sound_starts: Vec<HandleId>,
    /// Game time of each sound's latest start, until it is stopped.
    sound_playing: std::collections::BTreeMap<HandleId, f64>,
    /// Executed `StopSound` requests for the audio consumer, in order.
    sound_stops: Vec<(HandleId, bool, bool)>,
    stacked_sound_limit: Option<usize>,
    stacked_sound_requests: Vec<StackedSoundRequest>,
    startup_clock: Option<clock::StartupClockState>,
    numeric: Option<crate::script_numeric::NumericPolicy>,
    native_game_clock: Option<crate::native_game_clock::State>,
    legacy_regen_clock: Option<(u64, crate::native_game_clock::Point)>,
    terrain_pathing: Option<crate::terrain_pathing::TerrainPathing>,
    cliff_overlay: Option<crate::terrain_pathing::CliffOverlay>,
    initial_blight: Option<crate::terrain_blight::InitialBlight>,
    unit_placement: Option<crate::unit_placement::Placement>,
    destructable_catalog: Option<destructables::DestructableCatalog>,
    destructable_restore: Option<destructables::RestoreLifePolicy>,
    placed_sources: std::collections::BTreeMap<HandleId, destructables::PlacedSource>,
    /// Occluder heights set by `SetDestructableOccluderHeight`, over the catalog `occH`.
    destructable_occluder: std::collections::BTreeMap<HandleId, f32>,
    destructable_animations:
        std::collections::BTreeMap<HandleId, destructables::DestructableAnimation>,
    map_music: Option<music::State>,
    play_music: Option<play_music::State>,
    sound_environments: Option<environments::State>,
    quests: Option<crate::quest_session::QuestSession>,
    game_caches: Option<game_caches::State>,
    presentation: Option<presentation::PresentationState>,
    message_layout: Option<crate::message_layout::Rules>,
    leaderboard_layout: Option<crate::leaderboard_layout::Rules>,
    no_occlusion_pass: bool,
    occlusion_enabled: Option<bool>,
    messages: Option<messages::MessageState>,
    rectangles: bool,
    world_bounds: Option<[f32; 4]>,
    regions: Option<regions::Admission>,
    camera_setups: Option<camera_setup::Admission>,
    destructables: Option<destructables::Admission>,
    units: Option<unit_creation::Admission>,
    items: Option<item_creation::Admission>,
    item_drops: Option<item_drop::ItemDrops>,
    item_queries: Option<crate::item_class_table::ItemClassTable>,
    item_sales: Option<crate::item_sales::ItemSaleTable>,
    item_use: Option<item_use::ItemUse>,
    player_scores: Option<Vec<player_score::PlayerScoreCounter>>,
    unit_explosions: Option<unit_explosion::UnitExplosions>,
    unit_food_use: Option<unit_food_use::UnitFoodUse>,
    sentinels: sentinel::Sentinels,
    cargos: Option<Box<cargo::Cargos>>,
    immolations: Option<Box<immolation::Immolations>>,
    mana_burns: Option<Box<mana_burn::ManaBurns>>,
    mass_teleports: mass_teleport::MassTeleports,
    player_removal: Option<player_removal::PlayerRemovalState>,
    localized_queries: Option<crate::script_localization::Bank>,
    game_pause: Option<Option<bool>>,
    game_exit: Option<game_exit::GameExits>,
    guards: Option<unit_guards::GuardState>,
    triggers: Option<trigger_admission::Admission>,
    filters: Option<filters::Admission>,
    conditions: Option<conditions::Admission>,
    forces: Option<forces::Admission>,
    startup_settings: Option<StartupSettings>,
    startup_version: Option<HandleId>,
    game_difficulty: Option<HandleId>,
    campaign_targeting: Option<targeting::State>,
    campaign_ai: campaign_flee::Registry,
    ai_commands: std::collections::BTreeMap<i32, std::collections::VecDeque<(i32, i32)>>,
    campaign_flee: Option<crate::campaign_flee_policy::FleePolicy>,
    campaign_new_heroes: Option<crate::campaign_new_heroes_policy::NewHeroesPolicy>,
    campaign_mode: Option<crate::campaign_mode_policy::CampaignModePolicy>,
    campaign_slow_chopping: Option<crate::campaign_slow_chopping_policy::SlowChoppingPolicy>,
    campaign_gathering: Option<crate::campaign_gathering_policy::GatheringPolicy>,
    campaign_captains: Option<crate::campaign_captain_policy::CaptainPolicy>,
    campaign_group_timed_life:
        Option<crate::campaign_group_timed_life_policy::GroupTimedLifePolicy>,
    campaign_flee_motion: campaign_flee_motion::State,
    default_difficulty: Option<HandleId>,
    campaign_menu_race: Option<Option<HandleId>>,
    campaign_menu_index: Option<i32>,
    minimap_filters_disabled: bool,
    minimap_ally_button_enabled: Option<bool>,
    minimap_creep_button_enabled: Option<bool>,
    creep_camp_filter: Option<bool>,
    ally_colors: Option<ally_colors::State>,
    stock: Option<stock::State>,
    timers: Option<timers::State>,
    random: Option<random::Random>,
    trigger_runtime: Option<trigger_runtime::State>,
    unit_range_runtime: Option<unit_ranges::State>,
    callbacks: Vec<NativeCallback>,
    synchronous_frames: Vec<SynchronousFrame>,
}
pub(super) struct SynchronousFrame {
    result: Value,
    events: std::collections::VecDeque<event_delivery::FiredEvent>,
    active: bool,
    spawn_depth: usize,
    callback_depth: usize,
    conditions: Option<SynchronousDelivery>,
}
/// A filter gates admission to the live condition traversal.
pub(super) enum SynchronousDelivery {
    Filter { trigger: HandleId },
    Conditions(trigger_runtime::ConditionEvaluation),
}
enum NativeCallback {
    Region(Box<event_delivery::RegionFilterFrame>),
    Widget(widget_enumeration::Enumeration),
    Trigger(trigger_runtime::DirectCall),
    Rectangle(unit_positions::Enumeration),
    Group(group_iteration::Iteration),
    Force(group_iteration::Iteration),
    ForceEnum(forces::ForceFilterFrame),
    BoolExpr(boolexpr_combinators::BoolExprFrame),
}
pub type TimerHost = ObjectHost;
impl ObjectHost {
    #[cfg(test)]
    pub(crate) fn test_attach_placement(&mut self, placement: crate::unit_placement::Placement) {
        self.unit_placement = Some(placement);
    }

    #[cfg(test)]
    pub(crate) fn test_attach_spatial(&mut self, owner: crate::spatial_pool::PoolOwner) {
        self.unit_placement
            .as_mut()
            .expect("admitted placement")
            .attach_spatial(owner);
    }

    #[cfg(test)]
    pub(crate) fn test_placement_cell(&self, cell: usize) -> Option<u8> {
        self.unit_placement
            .as_ref()
            .map(|placement| placement.test_cell(cell))
    }

    /// Complete authored `.doo` record retained for one placed handle.
    pub fn placed_source(&self, id: HandleId) -> Option<destructables::PlacedSource> {
        self.placed_sources.get(&id).copied()
    }

    pub fn with_script_strings(mut self, policy: ScriptStringPolicy) -> Self {
        self.script_strings = Some(policy);
        self
    }

    pub fn with_script_hash(mut self, policy: ScriptHashPolicy) -> Self {
        self.script_hash = Some(policy);
        self
    }

    pub fn with_script_numeric(mut self, policy: crate::script_numeric::NumericPolicy) -> Self {
        self.numeric = Some(policy);
        self
    }

    pub fn with_message_layout(
        mut self,
        rules: crate::message_layout::Rules,
    ) -> Result<Self, Error> {
        if self.message_layout.is_some() {
            return Err(self.inner.error(
                "message layout",
                Failure::Message("layout already admitted"),
            ));
        }
        self.message_layout = Some(rules);
        Ok(self)
    }

    pub fn with_leaderboard_layout(
        mut self,
        rules: crate::leaderboard_layout::Rules,
    ) -> Result<Self, Error> {
        if self.leaderboard_layout.is_some() {
            return Err(self.inner.error(
                "leaderboard layout",
                Failure::LeaderboardState("layout already admitted"),
            ));
        }
        self.leaderboard_layout = Some(rules);
        Ok(self)
    }
    pub fn leaderboard_layout(&self) -> Option<&crate::leaderboard_layout::Rules> {
        self.leaderboard_layout.as_ref()
    }

    pub fn message_layout(&self) -> Option<&crate::message_layout::Rules> {
        self.message_layout.as_ref()
    }

    pub fn checked(inner: EnumHost) -> Result<Self, Error> {
        for (name, parameters, result) in [
            ("CreateTimer", &[][..], "timer"),
            ("DestroyTimer", &["timer"][..], "nothing"),
        ] {
            Self::contract(&inner, name, parameters, result, false, Some("timer"))?;
        }
        Ok(Self {
            training: unit_training::State::default(),
            cheat_queries: None,
            inner,
            group_limit: None,
            group_orders: None,
            game_type: None,
            members: Vec::new(),
            config: None,
            players: None,
            player_abilities: None,
            camera: None,
            day_night: None,
            sounds: None,
            label_sound_creation: None,
            label_sound_loader: None,
            file_sounds: None,
            sound_parameters: None,
            sound_parameter_loader: None,
            sound_start_limit: None,
            sound_duration: false,
            sound_properties: false,
            sound_starts: Vec::new(),
            sound_playing: std::collections::BTreeMap::new(),
            sound_stops: Vec::new(),
            stacked_sound_limit: None,
            stacked_sound_requests: Vec::new(),
            startup_clock: None,
            numeric: None,
            native_game_clock: None,
            legacy_regen_clock: None,
            terrain_pathing: None,
            cliff_overlay: None,
            initial_blight: None,
            unit_placement: None,
            destructable_catalog: None,
            destructable_restore: None,
            placed_sources: std::collections::BTreeMap::new(),
            destructable_occluder: std::collections::BTreeMap::new(),
            destructable_animations: std::collections::BTreeMap::new(),
            map_music: None,
            play_music: None,
            sound_environments: None,
            quests: None,
            game_caches: None,
            presentation: None,
            message_layout: None,
            leaderboard_layout: None,
            no_occlusion_pass: false,
            occlusion_enabled: None,
            messages: None,
            rectangles: false,
            world_bounds: None,
            regions: None,
            camera_setups: None,
            destructables: None,
            units: None,
            order_registry: None,
            script_hash: None,
            script_strings: None,
            unit_ids: None,
            unit_activity: None,
            harvest: None,
            autocast_ticks: Vec::new(),
            timed_autocast_buffs: Vec::new(),
            autocast_repairs: Vec::new(),
            order_queue: None,
            locations: false,
            time_of_day: None,
            threads: thread::Threads::default(),
            scene: None,
            weather: None,
            doodads: None,
            camera_view: None,
            volume_groups: None,
            unit_decay: None,
            unit_vitals: None,
            unit_buffs: unit_buff::State::default(),
            placement_events_inline: [None; 8],
            placement_events: Vec::new(),
            placement_events_incomplete: false,
            divine_shield: divine_shield::State::default(),
            events: event_delivery::Delivery::default(),
            combat: None,
            combat_trace: None,
            holy_light: None,
            death_coil: None,
            chain_lightning: None,
            curses: None,
            orbs: orb::State::default(),
            auras: aura::State::default(),
            purges: purge::State::default(),
            reincarnation: reincarnation::State::default(),
            summoning: None,
            mirror_image: None,
            morph_active: Vec::new(),
            uprooted: std::collections::BTreeSet::new(),
            unrooting: std::collections::BTreeMap::new(),
            rooted_defense: std::collections::BTreeMap::new(),
            unit_loaded_in: std::collections::BTreeMap::new(),
            unit_model_scale: std::collections::BTreeMap::new(),
            hero_permanent_agility: std::collections::BTreeMap::new(),
            hero_permanent_intelligence: std::collections::BTreeMap::new(),
            morph_fault: None,
            unit_expirations: std::collections::BTreeMap::new(),
            indicators: None,
            cinematic_scene: None,
            cinematic_media: cinematic_scene::CinematicMedia::default(),
            dialogs: None,
            leaderboards: None,
            pings: Vec::new(),
            selection: None,
            active_subgroup: None,
            select_enabled: None,
            drag_select_enabled: None,
            preselect_enabled: None,
            unit_selectable: std::collections::BTreeMap::new(),
            fog_modifiers: false,
            shared_vision: None,
            native_sight: None,
            effects: false,
            timer_dialogs: false,
            items: None,
            unit_explosions: None,
            unit_food_use: None,
            sentinels: sentinel::Sentinels::default(),
            cargos: None,
            immolations: None,
            mana_burns: None,
            mass_teleports: mass_teleport::MassTeleports::default(),
            item_drops: None,
            item_queries: None,
            item_sales: None,
            item_use: None,
            player_scores: None,
            player_removal: None,
            localized_queries: None,
            game_pause: None,
            game_exit: None,
            guards: None,
            triggers: None,
            filters: None,
            conditions: None,
            forces: None,
            startup_settings: None,
            startup_version: None,
            game_difficulty: None,
            campaign_targeting: None,
            campaign_ai: campaign_flee::Registry::default(),
            ai_commands: std::collections::BTreeMap::new(),
            campaign_flee: None,
            campaign_new_heroes: None,
            campaign_mode: None,
            campaign_slow_chopping: None,
            campaign_gathering: None,
            campaign_captains: None,
            campaign_group_timed_life: None,
            campaign_flee_motion: campaign_flee_motion::State::default(),
            default_difficulty: None,
            campaign_menu_race: None,
            campaign_menu_index: None,
            minimap_filters_disabled: false,
            minimap_ally_button_enabled: None,
            minimap_creep_button_enabled: None,
            creep_camp_filter: None,
            ally_colors: None,
            stock: None,
            timers: None,
            random: None,
            trigger_runtime: None,
            unit_range_runtime: None,
            callbacks: Vec::new(),
            synchronous_frames: Vec::new(),
        })
    }
    fn checked_boolean_wrapper(&self, id: HandleId, native: &str) -> Result<(), Error> {
        let fail = |failure| self.inner.error(native, failure);
        match self.inner.entry(id).map_err(|e| fail(e.failure))? {
            Entry::Filter { .. } => self
                .filter_callback(id)
                .map(|_| ())
                .map_err(|e| fail(e.failure)),
            Entry::Condition { .. } => self
                .condition_callback(id)
                .map(|_| ())
                .map_err(|e| fail(e.failure)),
            Entry::BoolExpr { .. } => Ok(()),
            Entry::DeadBoolExpr => Err(fail(Failure::Identity)),
            _ => Err(fail(Failure::WrongFamily)),
        }
    }

    fn source_enumerand(&self, name: &str, global_name: &str, kind: &str) -> Result<i32, Error> {
        let fail = |why| self.inner.error(name, why);
        let source = &self
            .inner
            .program
            .natives()
            .get(name)
            .ok_or_else(|| fail(Failure::Signature))?
            .source;
        let mut parent = kind;
        for _ in 0..=self.inner.program.types().count() {
            if parent == "handle" {
                break;
            }
            let ty = self
                .inner
                .program
                .types()
                .find(|ty| ty.name == parent)
                .ok_or_else(|| fail(Failure::Signature))?;
            if ty.source != *source {
                return Err(fail(Failure::Source));
            }
            parent = &ty.parent;
        }
        if parent != "handle" {
            return Err(fail(Failure::Signature));
        }
        let global = self
            .inner
            .program
            .globals()
            .iter()
            .find(|g| g.name == global_name)
            .ok_or_else(|| fail(Failure::Initializer(global_name.to_owned())))?;
        if global.source != *source {
            return Err(fail(Failure::Source));
        }
        if !global.is_constant || global.array || global.ty.array || global.ty.kind.name() != kind {
            return Err(fail(Failure::Signature));
        }
        let Some(Expr::Call { callee, args, .. }) = &global.init else {
            return Err(fail(Failure::Initializer(global.name.clone())));
        };
        let (Expr::Ident(conversion, _), [arg]) = (callee.as_ref(), args.as_slice()) else {
            return Err(fail(Failure::Initializer(global.name.clone())));
        };
        let admitted = self
            .inner
            .conversions
            .get(conversion.as_str())
            .filter(|c| c.kind == kind && c.source == *source)
            .ok_or_else(|| fail(Failure::Signature))?;
        let mut work = 256;
        let value = super::integer(arg, 16, &mut work).map_err(fail)?;
        if !admitted.domain.contains(&value) {
            return Err(fail(Failure::OutsideDomain(value)));
        }
        Ok(value)
    }

    fn contract(
        inner: &EnumHost,
        name: &str,
        parameters: &[&str],
        result: &str,
        constant: bool,
        family: Option<&str>,
    ) -> Result<(), Error> {
        Self::contract_in(inner, name, parameters, result, constant, family, true)
    }
    /// Families declared directly under `handle` stay eligible when `require_agent` is false.
    fn contract_in(
        inner: &EnumHost,
        name: &str,
        parameters: &[&str],
        result: &str,
        constant: bool,
        family: Option<&str>,
        require_agent: bool,
    ) -> Result<(), Error> {
        let n = inner
            .program
            .natives()
            .get(name)
            .ok_or_else(|| inner.error(name, Failure::Signature))?;
        if n.is_constant != constant
            || inner.program.function(name).is_some()
            || n.params.len() != parameters.len()
            || n.ret.array
            || n.ret.kind.name() != result
            || n.params
                .iter()
                .zip(parameters)
                .any(|(p, expected)| p.ty.array || p.ty.kind.name() != *expected)
        {
            return Err(inner.error(name, Failure::Signature));
        }
        if let Some(family) = family
            && ((require_agent && !below(&inner.program, family, "agent"))
                || !below(&inner.program, family, "handle")
                || family == "handle"
                || inner
                    .conversions
                    .values()
                    .any(|c| below(&inner.program, family, &c.kind)))
        {
            return Err(inner.error(name, Failure::Signature));
        }
        if n.also_declared_in
            .iter()
            .any(|(source, _)| source != &n.source)
        {
            return Err(inner.error(name, Failure::Source));
        }
        Ok(())
    }
    /// Explicit total live membership bound; group identities use the existing arena limit.
    pub fn with_groups(mut self, max_members: usize) -> Result<Self, Error> {
        std::alloc::Layout::array::<(HandleId, HandleId)>(max_members)
            .map_err(|_| self.inner.error("groups", Failure::Capacity))?;
        if !below(&self.inner.program, "unit", "widget")
            || !below(&self.inner.program, "unit", "handle")
        {
            return Err(self.inner.error("groups", Failure::Signature));
        }
        for (name, parameters, result) in [
            ("CreateGroup", &[][..], "group"),
            ("DestroyGroup", &["group"][..], "nothing"),
            ("GroupClear", &["group"][..], "nothing"),
            ("FirstOfGroup", &["group"][..], "unit"),
            ("GroupAddUnit", &["group", "unit"][..], "nothing"),
            ("GroupRemoveUnit", &["group", "unit"][..], "nothing"),
        ] {
            Self::contract(&self.inner, name, parameters, result, false, Some("group"))?;
        }
        Self::contract(
            &self.inner,
            "IsUnitInGroup",
            &["unit", "group"],
            "boolean",
            true,
            Some("group"),
        )?;
        for (name, args, result, constant) in [
            ("ForGroup", &["group", "code"][..], "nothing", false),
            ("GetEnumUnit", &[][..], "unit", true),
        ] {
            if let Some(native) = self.inner.program.natives().get(name) {
                Self::contract(&self.inner, name, args, result, constant, Some("group"))?;
                if native.source
                    != self
                        .inner
                        .program
                        .natives()
                        .get("CreateGroup")
                        .expect("group admission")
                        .source
                {
                    return Err(self.inner.error(name, Failure::Source));
                }
            }
        }
        if self.members.len() > max_members {
            return Err(self
                .inner
                .error("groups", Failure::Budget("group membership")));
        }
        self.group_limit = Some(max_members);
        Ok(self)
    }
    pub fn inner(&self) -> &EnumHost {
        &self.inner
    }
    pub fn into_vm(self) -> pcx_script::OwnedVm<Self> {
        pcx_script::OwnedVm::new_owned(Arc::clone(&self.inner.program), self)
    }
    pub fn live_timers(&self) -> usize {
        self.inner
            .arena
            .iter()
            .filter(|e| matches!(e, Entry::Timer { live: true, .. }))
            .count()
    }
    pub fn live_groups(&self) -> usize {
        self.inner
            .arena
            .iter()
            .filter(|e| matches!(e, Entry::Group { live: true }))
            .count()
    }
    pub fn memberships(&self) -> usize {
        self.members.len()
    }
    fn group_index(&self, value: &Value, name: &str) -> Result<usize, Error> {
        let Value::Handle(id) = value else {
            return Err(self.inner.error(name, Failure::GroupArguments));
        };
        let at = usize::try_from(id.token() - 1)
            .map_err(|_| self.inner.error(name, Failure::Identity))?;
        match self.inner.arena.get(at) {
            Some(Entry::Group { live: true }) => Ok(at),
            Some(Entry::Group { live: false }) | None => {
                Err(self.inner.error(name, Failure::Identity))
            }
            _ => Err(self.inner.error(name, Failure::WrongFamily)),
        }
    }
    /// `None` is the null `unit` value, which JASS accepts for any unit parameter.
    fn optional_unit(&self, value: &Value, name: &str) -> Result<Option<HandleId>, Error> {
        match value {
            Value::Null => Ok(None),
            _ => self.unit(value, name).map(Some),
        }
    }
    fn unit(&self, value: &Value, name: &str) -> Result<HandleId, Error> {
        let Value::Handle(id) = value else {
            return Err(self.inner.error(name, Failure::GroupArguments));
        };
        let kind = self
            .inner
            .kind(*id)
            .map_err(|e| self.inner.error(name, e.failure))?;
        if !below(&self.inner.program, kind, "unit") {
            return Err(self.inner.error(name, Failure::WrongFamily));
        }
        Ok(*id)
    }
    fn group(&mut self, name: &str, args: &[Value], max_members: usize) -> Result<Value, Error> {
        if name == "CreateGroup" {
            if !args.is_empty() {
                return Err(self.inner.error(name, Failure::GroupArguments));
            }
            return self
                .inner
                .allocate(Entry::Group { live: true }, name)
                .map(Value::Handle);
        }
        let (group, member) = match (name, args) {
            ("IsUnitInGroup", [unit, group @ (Value::Null | Value::Handle(_))]) => {
                let Some(unit) = self.optional_unit(unit, name)? else {
                    return Ok(Value::Bool(false));
                };
                if matches!(group, Value::Null) {
                    return Ok(Value::Bool(false));
                }
                (group, Some(unit))
            }
            ("GroupAddUnit" | "GroupRemoveUnit", [group, unit]) => {
                (group, self.optional_unit(unit, name)?)
            }
            ("DestroyGroup" | "GroupClear" | "FirstOfGroup", [group]) => (group, None),
            _ => return Err(self.inner.error(name, Failure::GroupArguments)),
        };
        let at = self.group_index(group, name)?;
        let id = self.inner.id(at, name)?;
        match name {
            "DestroyGroup" | "GroupClear" => {
                self.members.retain(|(group, _)| *group != id);
                if name == "DestroyGroup" {
                    self.inner.arena[at] = Entry::Group { live: false };
                }
                Ok(Value::Null)
            }
            // shortcut: insertion order is deterministic; change it if original traces require another order.
            "FirstOfGroup" => Ok(self
                .members
                .iter()
                .find(|(group, _)| *group == id)
                .map_or(Value::Null, |(_, unit)| Value::Handle(*unit))),
            "GroupAddUnit" => {
                // A null unit is no member. The shipped TFT NightElfX06 caravan init adds
                // `udg_CaravanUnitArray[7]`, still null until a later trigger creates it.
                let Some(unit) = member else {
                    return Ok(Value::Null);
                };
                let pair = (id, unit);
                if !self.members.contains(&pair) {
                    if self.members.len() >= max_members {
                        return Err(self.inner.error(name, Failure::Budget("group membership")));
                    }
                    self.members
                        .try_reserve(1)
                        .map_err(|_| self.inner.error(name, Failure::Capacity))?;
                    self.members.push(pair);
                }
                Ok(Value::Null)
            }
            "GroupRemoveUnit" => {
                self.members
                    .retain(|pair| Some(*pair) != member.map(|unit| (id, unit)));
                Ok(Value::Null)
            }
            "IsUnitInGroup" => Ok(Value::Bool(
                member.is_some_and(|unit| self.members.contains(&(id, unit))),
            )),
            _ => Err(self.inner.error(name, Failure::Signature)),
        }
    }
    fn create(&mut self, args: &[Value]) -> Result<Value, Error> {
        if !args.is_empty() {
            return Err(self.inner.error("CreateTimer", Failure::TimerArguments));
        }
        self.inner
            .allocate(
                Entry::Timer {
                    live: true,
                    run: None,
                },
                "CreateTimer",
            )
            .map(Value::Handle)
    }
    fn destroy(&mut self, args: &[Value]) -> Result<Value, Error> {
        let [Value::Handle(id)] = args else {
            return Err(self.inner.error("DestroyTimer", Failure::TimerArguments));
        };
        let at = usize::try_from(id.token() - 1)
            .map_err(|_| self.inner.error("DestroyTimer", Failure::Identity))?;
        let failure = match self.inner.arena.get_mut(at) {
            Some(Entry::Timer { live, run }) => {
                *run = None;
                *live = false;
                self.retire_timer_delivery_identity(*id);
                return Ok(Value::Null);
            }
            None => Failure::Identity,
            _ => Failure::WrongFamily,
        };
        Err(self.inner.error("DestroyTimer", failure))
    }
}
impl ObjectHost {
    /// `CreateUnitAtLoc` is `CreateUnit` at the location's current point.
    fn create_unit_at_location(&mut self, args: &[Value]) -> Result<Value, Error> {
        let name = "CreateUnitAtLoc";
        Self::contract(
            &self.inner,
            name,
            &["player", "integer", "location", "real"],
            "unit",
            false,
            Some("unit"),
        )?;
        let natives = self.inner.program.natives();
        if natives.get(name).map(|n| &n.source) != natives.get("CreateUnit").map(|n| &n.source) {
            return Err(self.inner.error(name, Failure::Source));
        }
        let [player, id, location, face] = args else {
            return Err(self.inner.error(name, Failure::Signature));
        };
        let [x, y] = self.location_point(location, name)?;
        let forwarded = [
            player.clone(),
            id.clone(),
            Value::Real(x),
            Value::Real(y),
            face.clone(),
        ];
        pcx_script::Host::native(self, "CreateUnit", &forwarded)
            .map_err(|why| self.inner.error(name, Failure::UnitActivity(why)))
    }

    /// Enumerand of a selected constant `kind` global initialized by an admitted conversion.
    pub(super) fn source_constant_enumerand(&self, global: &str, kind: &str) -> Result<i32, Error> {
        let fail = |reason| self.inner.error(global, Failure::UnitState(reason));
        let declared = self
            .inner
            .program
            .global(global)
            .filter(|g| g.is_constant && !g.array && g.ty.kind.name() == kind)
            .ok_or_else(|| fail("missing selected constant"))?;
        let Some(Expr::Call { callee, args, .. }) = &declared.init else {
            return Err(fail("expected conversion initializer"));
        };
        let (Expr::Ident(conversion, _), [arg]) = (callee.as_ref(), args.as_slice()) else {
            return Err(fail("expected one conversion argument"));
        };
        let admitted = self
            .inner
            .conversion(conversion.as_str())
            .filter(|c| c.kind == kind)
            .ok_or_else(|| fail("conversion is not admitted"))?;
        let mut work = 4096;
        let value = crate::playercolor_host::integer(arg, 64, &mut work)
            .map_err(|failure| self.inner.error(global, failure))?;
        if !admitted.domain.contains(&value) {
            return Err(self.inner.error(global, Failure::OutsideDomain(value)));
        }
        Ok(value)
    }

    /// Whether a stored upgrade is active for a player row. The applied model
    /// is authoritative; unavailable state is a contextual refusal, never a
    /// guessed false.
    pub(crate) fn campaign_flee_upgrade_is_active(
        &self,
        number: i32,
        techid: i32,
    ) -> Result<bool, Error> {
        match self.stored_tech_level(number, techid) {
            players::TechRead::Level(level) => Ok(level > 0),
            players::TechRead::Absent => Ok(false),
            players::TechRead::Unavailable => Err(self.inner.error(
                "SetUnitsFlee",
                Failure::UnitActivity(format!(
                    "player {number} tech {techid} applied research state unavailable"
                )),
            )),
        }
    }

    /// Selected software math; absent policy leaves these natives unsupported.
    fn math_native(&self, name: &str, args: &[Value]) -> Option<Result<Value, Error>> {
        let numeric = self.numeric.as_ref()?;
        let math = numeric.math()?;
        let real = |v: &Value| v.as_real();
        let result = match (name, args) {
            ("SquareRoot", [x]) => math.square_root_native(numeric, real(x)?),
            ("Pow", [x, p]) => math.pow_native(numeric, real(x)?, real(p)?),
            ("Atan2", [y, x]) => math.arctangent2_native(numeric, real(y)?, real(x)?),
            ("Sin", [x]) => math.sine_native(real(x)?),
            ("Cos", [x]) => math.cosine_native(real(x)?),
            _ => return None,
        };
        Some(
            result
                .map(Value::Real)
                .map_err(|e| self.inner.error(name, Failure::ScriptMath(e))),
        )
    }
}
impl Host for ObjectHost {
    fn begin_script_call(
        &mut self,
        name: &str,
        args: &[Value],
    ) -> Result<Option<pcx_script::ScriptCall>, String> {
        if let Some(call) = self
            .begin_widget_call(name, args)
            .map_err(|e| e.to_string())?
        {
            return Ok(Some(call));
        }
        if let Some(call) = self
            .begin_rectangle_call(name, args)
            .map_err(|e| e.to_string())?
        {
            return Ok(Some(call));
        }
        if let Some(call) = self
            .begin_group_call(name, args)
            .map_err(|e| e.to_string())?
        {
            return Ok(Some(call));
        }
        if let Some(call) = self
            .begin_force_call(name, args)
            .map_err(|e| e.to_string())?
        {
            return Ok(Some(call));
        }
        if let Some(call) = self
            .begin_selection_call(name, args)
            .map_err(|e| e.to_string())?
        {
            return Ok(Some(call));
        }
        if let Some(call) = self
            .begin_synchronous_autocast_call(name, args)
            .map_err(|e| e.to_string())?
        {
            return Ok(Some(call));
        }
        if let Some(call) = self
            .begin_synchronous_morph_call(name, args)
            .map_err(|e| e.to_string())?
        {
            return Ok(Some(call));
        }
        if let Some(call) = self
            .begin_synchronous_mirror_call(name, args)
            .map_err(|e| e.to_string())?
        {
            return Ok(Some(call));
        }
        if let Some(call) = self
            .begin_synchronous_slow_call(name, args)
            .map_err(|e| e.to_string())?
        {
            return Ok(Some(call));
        }
        if let Some(call) = self
            .begin_synchronous_destructable_death_call(name, args)
            .map_err(|e| e.to_string())?
        {
            return Ok(Some(call));
        }
        if let Some(call) = self
            .begin_synchronous_player_state_call(name, args)
            .map_err(|e| e.to_string())?
        {
            return Ok(Some(call));
        }
        if let Some(call) = self
            .begin_synchronous_set_unit_owner_call(name, args)
            .map_err(|e| e.to_string())?
        {
            return Ok(Some(call));
        }
        if let Some(call) = self.begin_region_unit_call(name, args)? {
            return Ok(Some(call));
        }
        self.begin_trigger_call(name, args)
            .map_err(|e| e.to_string())
    }
    fn continue_script_call(&mut self, value: Value) -> Result<pcx_script::ScriptCall, String> {
        if self.synchronous_frames.last().is_some_and(|frame| {
            frame.conditions.is_some() && self.callbacks.len() == frame.callback_depth
        }) {
            return self
                .continue_synchronous_call(value)
                .map_err(|e| e.to_string());
        }
        match self.callbacks.last() {
            Some(NativeCallback::Region(_)) => self.continue_region_filter(value),
            Some(NativeCallback::Widget(_)) => self.continue_widget_call(value),
            Some(NativeCallback::Rectangle(_)) => self.continue_rectangle_call(value),
            Some(NativeCallback::Trigger(_)) => self.continue_trigger_call(value),
            Some(NativeCallback::Group(_) | NativeCallback::Force(_)) => {
                self.continue_member_call()
            }
            Some(NativeCallback::ForceEnum(_)) => self.continue_force_enum(value),
            Some(NativeCallback::BoolExpr(_)) => self.continue_boolexpr(value),
            None => return Err("no native script callback is active".into()),
        }
        .map_err(|e| e.to_string())
    }
    fn after_script_spawn(&mut self) -> Result<Option<pcx_script::ScriptCall>, String> {
        self.after_synchronous_spawn().map_err(|e| e.to_string())
    }
    fn abort_script_calls(&mut self) {
        self.abort_threads();
        self.abort_native_callbacks();
        self.abort_synchronous_delivery();
    }
    fn suspend(&mut self, name: &str, args: &[Value]) -> bool {
        self.thread_sleep_requested(name, args)
    }
    fn park_thread(&mut self) -> Result<u64, String> {
        self.park_thread_now().map_err(|e| e.to_string())
    }
    fn resume_thread(&mut self, ticket: u64) -> Result<(), String> {
        self.resume_thread_now(ticket).map_err(|e| e.to_string())
    }
    fn leave_thread(&mut self) -> Result<(), String> {
        self.leave_thread_now().map_err(|e| e.to_string())
    }
    fn string_case(&self, bytes: &[u8], upper: bool) -> Result<pcx_script::ScriptString, String> {
        self.script_strings
            .as_ref()
            .ok_or_else(|| {
                format!(
                    "{}: StringCase source policy is not admitted",
                    self.inner.source_context
                )
            })?
            .case(bytes, upper)
    }
    fn substring(
        &self,
        bytes: &[u8],
        start: i32,
        end: i32,
    ) -> Result<Option<pcx_script::ScriptString>, String> {
        self.script_strings
            .as_ref()
            .ok_or_else(|| {
                format!(
                    "{}: SubString source policy is not admitted",
                    self.inner.source_context
                )
            })?
            .substring(bytes, start, end)
    }
    fn string_hash(&self, bytes: &[u8]) -> Result<i32, String> {
        self.script_hash
            .as_ref()
            .ok_or_else(|| {
                format!(
                    "{}: StringHash source policy is not admitted",
                    self.inner.source_context
                )
            })?
            .hash(bytes)
            .map_err(|e| e.to_string())
    }
    fn real_ops(&self) -> Option<&dyn pcx_script::RealOps> {
        self.numeric.as_ref().map(|p| p as &dyn pcx_script::RealOps)
    }

    fn native(&mut self, name: &str, args: &[Value]) -> Result<Value, String> {
        self.object_native_with_strings(name, args, None)
    }
    fn native_with_strings(
        &mut self,
        name: &str,
        args: &[Value],
        strings: &pcx_script::text::NativeStringLookup<'_>,
    ) -> Result<Value, String> {
        self.object_native_with_strings(name, args, Some(strings))
    }
}

impl ObjectHost {
    #[cfg_attr(feature = "profile-cpu", tracing::instrument(skip_all, target = "pcx_cpu", name = "script.native", fields(native = name)))]
    fn object_native_with_strings(
        &mut self,
        name: &str,
        args: &[Value],
        strings: Option<&pcx_script::text::NativeStringLookup<'_>>,
    ) -> Result<Value, String> {
        let saved_static_heading = self.clear_static_heading_for_point_order(name, args);
        let result = self.dispatch_native_with_strings(name, args, strings);
        if !matches!(&result, Ok(Value::Bool(true)))
            && let Some((unit, previous)) = saved_static_heading
        {
            self.commit_native_heading_target(unit, previous);
        }
        let result = result?;
        self.observe_region_mutation(name, args, &result)
            .map_err(|e| e.to_string())?;
        Ok(result)
    }

    fn dispatch_native_with_strings(
        &mut self,
        name: &str,
        args: &[Value],
        strings: Option<&pcx_script::text::NativeStringLookup<'_>>,
    ) -> Result<Value, String> {
        self.check_static_heading_transition(name, args)
            .map_err(|e| e.to_string())?;
        self.order_queue_observe(name, args);
        if let Some(result) = self.alt_minimap_icon_native_with_strings(name, args, strings) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.doodad_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.weather_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.root_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.morph_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.mirror_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.summoning_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.shadowmeld_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.point_summon_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.unit_timed_life_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if self.combat.is_some() && matches!(name, "IsUnitEnemy" | "IsUnitAlly") {
            return match name {
                "IsUnitEnemy" => self.is_unit_enemy_native(args),
                _ => self.is_unit_ally_native(args),
            }
            .map_err(|e| e.to_string());
        }
        if self.units.is_some()
            && (name == "GetUnitDefaultAcquireRange"
                || (name == "GetUnitAcquireRange"
                    && self.inner.program.natives().get(name).is_some()))
        {
            return self.acquire_range(name, args).map_err(|e| e.to_string());
        }
        if name == "CreateBlightedGoldmine" && self.units.is_some() {
            return self
                .create_blighted_goldmine(args)
                .map_err(|e| e.to_string());
        }
        if name == "CreateUnitAtLoc" && self.locations && self.units.is_some() {
            return self
                .create_unit_at_location(args)
                .map_err(|e| e.to_string());
        }
        if let Some(result) = self.message_native(name, args, strings) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.presentation_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.ally_color_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.game_cache_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.random_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.trigger_runtime_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if name == "TriggerRegisterVariableEvent" {
            return self
                .register_variable_event(args)
                .map_err(|e| e.to_string());
        }
        if let Some(result) = self.event_response_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.unit_range_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.unit_in_range_query_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.timer_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.stacked_sound_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.sound_attachment_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.sound_properties_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.sound_duration_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.sound_parameter_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.file_sound_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.play_music_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.map_music_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.sound_environment_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.time_of_day_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.startup_clock_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.terrain_pathing_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.blight_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.sound_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.day_night_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.camera_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.player_native_with_strings(name, args, strings) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.player_ability_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.config_native(name, args, strings) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.quest_native(name, args, strings) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.camera_setup_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.rect_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.region_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.destructable_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.order_registry_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.unit_id_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.harvest_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.unit_vitals_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.cheat_query_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.volume_group_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.unit_removal_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.math_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.camera_view_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.environment_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.thread_sleep_native(name) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.timer_dialog_native(name, args, strings) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.text_tag_native(name, args, strings) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.terrain_deform_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.effect_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.location_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.illusion_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.unit_type_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.fog_modifier_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.selection_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.leaderboard_native(name, args, strings) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.dialog_native(name, args, strings) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.cinematic_scene_native(name, args, strings) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.indicator_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.inventory_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.localized_query_native(name, args, strings) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.unit_name_native(name, args, strings) {
            return result;
        }
        if let Some(result) = self.game_pause_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.player_score_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.game_exit_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.player_removal_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.guard_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.follow_target_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.construction_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.death_coil_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.combat_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.autocast_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.activity_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.training_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.group_order_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.game_type_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.unit_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.group_iteration_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.unit_position_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.unit_food_use_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.unit_explosion_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.item_drop_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.item_query_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.item_sale_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.item_use_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.item_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.widget_enumeration_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.stock_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.startup_settings_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.force_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.boolexpr_combinator_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.condition_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(result) = self.filter_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if name == "TriggerRegisterPlayerChatEvent"
            && self.retained_player_chat_events().is_ok()
            && self.inner.program.natives().get(name).is_some()
        {
            return self
                .register_player_chat_event_with_strings(args, strings)
                .map_err(|e| e.to_string());
        }
        if let Some(result) = self.trigger_native(name, args) {
            return result.map_err(|e| e.to_string());
        }
        if let Some(limit) = self.group_limit
            && matches!(
                name,
                "CreateGroup"
                    | "DestroyGroup"
                    | "GroupClear"
                    | "FirstOfGroup"
                    | "GroupAddUnit"
                    | "GroupRemoveUnit"
                    | "IsUnitInGroup"
            )
        {
            return self.group(name, args, limit).map_err(|e| e.to_string());
        }
        match name {
            "CreateTimer" => self.create(args).map_err(|e| e.to_string()),
            "DestroyTimer" => self.destroy(args).map_err(|e| e.to_string()),
            "IssueImmediateOrder" | "IssueImmediateOrderById" => {
                self.inner.native(name, args).map_err(|error| {
                    let unit = args.first().and_then(|value| match value {
                        Value::Handle(unit) => Some(*unit),
                        _ => None,
                    });
                    let record = unit.and_then(|unit| self.executed_unit(unit).ok());
                    let abilities = record.and_then(|record| record.abilities.as_ref())
                        .map(|abilities| abilities.levels().take(16).collect::<Vec<_>>());
                    let order = args.get(1).map(|order| match order {
                        Value::Str(text) => match text.as_utf8() {
                            Ok(text) => format!("{:?}", text.chars().take(128).collect::<String>()),
                            Err(_) => format!("bytes:{:02x?}", &text.as_bytes()[..text.len().min(128)]),
                        },
                        value => format!("{value:?}"),
                    });
                    format!("{error}; rejected immediate order: unit={unit:?} rawcode={:?} abilities_first16={abilities:?} order_first128={order:?} clock={:?}", record.map(|record| record.definition.rawcode), self.timer_game_time())
                })
            }
            _ => self.inner.native(name, args),
        }
    }
}

#[cfg(test)]
#[path = "timer_host_tests.rs"]
mod timer_tests;

#[path = "script_random_host.rs"]
mod random;

#[path = "group_iteration_host.rs"]
mod group_iteration;

#[cfg(test)]
#[path = "group_host_tests.rs"]
mod group_tests;

#[path = "map_config_host.rs"]
mod map_config;
pub use map_config::{MapConfig, MapConfigBudget, StartLocation, StartPriorities, StartPriority};

#[path = "player_host.rs"]
mod players;
pub use players::{
    PlayerAdmissionError, PlayerAllianceBudget, PlayerBudget, PlayerSettings,
    PlayerStateRequestBudget, ResearchObservation, TechLimitBudget,
};

#[path = "player_ability.rs"]
mod player_ability;

#[path = "camera_host.rs"]
mod camera;
pub use camera::CameraState;

#[path = "day_night_host.rs"]
mod environment;
pub use environment::DayNightState;

#[path = "sound_host.rs"]
mod sounds;
pub use sounds::{LabelSoundFlags, SoundState};

#[path = "startup_clock_host.rs"]
mod clock;
pub use clock::StartupClockState;

#[path = "terrain_pathing_host.rs"]
mod terrain_pathing;

#[path = "map_music_host.rs"]
mod music;
pub use music::thematic_rules::Rules as ThematicMusicRules;
pub use music::{MapMusicSelection, ThematicMusicRequest};

#[path = "play_music_host.rs"]
mod play_music;
pub use play_music::volume_rules::Rules as RegularMusicVolumeRules;
pub use play_music::{PlayMusicRequest, RegularMusicVolumeRequest, ThematicMusicExRequest};
pub use play_music::{
    controller::{
        Controller as RegularMusicController, Effect as RegularMusicEffect,
        Operation as RegularMusicOperation, Role as MusicRole, Voice as MusicVoice,
    },
    loop_rules::{
        BackendMode as MusicBackendMode, LoopRules as MusicLoopRules,
        Predicate as MusicLoopPredicate,
    },
    random::AudioRandom,
    regular::Command as RegularMusicCommand,
    rules::Rules as RegularMusicRules,
};

#[path = "sound_environment_host.rs"]
mod environments;

#[path = "file_sound_host.rs"]
mod files;
pub use files::FileSoundState;

#[path = "sound_parameter_host.rs"]
mod parameters;

#[path = "quest_host.rs"]
mod quests;
pub use quests::{QuestBudget, QuestEvent, QuestFlag};

#[path = "rect_host.rs"]
mod rectangles;

#[path = "sound_properties_host.rs"]
mod sound_properties;
pub use sound_properties::SoundProperties;

#[path = "stacked_sound_host.rs"]
mod stacked_sounds;
pub use stacked_sounds::{StackedSoundAction, StackedSoundRequest};

#[path = "camera_setup_host.rs"]
mod camera_setup;
pub use camera_setup::{AppliedCameraSetup, CameraDestination, CameraFieldRecord};

#[path = "destructable_host.rs"]
mod destructables;
pub use destructables::{
    AnimationCursor, DestructableAnimation, DestructableBudget, DestructableCatalog,
    DestructableCreation, DestructableOrigin, DestructableState, DestructableStats,
    DestructableVisual, PlacedDestructable, PlacedSource, RestoreLifeBinding, RestoreLifePolicy,
};

#[path = "unit_construction_host.rs"]
mod unit_construction;
#[path = "unit_host.rs"]
mod unit_creation;
#[path = "unit_technology_host.rs"]
mod unit_technology;
#[path = "unit_training_host.rs"]
mod unit_training;
pub use unit_construction::{
    BuildMenuCommand, BuildOption, BuildUnavailable, ConstructionOrder, ConstructionPreview,
    Context as ConstructionContext, Phase as ConstructionPhase, Site as ConstructionSite,
    UnitConstruction,
};
pub use unit_creation::{
    ExecutedUnit, ExecutedUnitState, HeroBudget, HeroProgress, LearnBlock, LearnableSkill,
    ResearchIcon, UnitAbilities, UnitBudget, UnitStateBudget,
};
pub use unit_training::{TrainOption, TrainUnavailable, TrainingQueueEntry};

#[path = "unit_position_host.rs"]
mod unit_positions;

#[path = "item_host.rs"]
mod item_creation;
#[path = "widget_enumeration_host.rs"]
mod widget_enumeration;
pub use item_creation::{ExecutedItem, ItemBudget, ItemCommand, ItemDrop};

#[path = "cargo_host.rs"]
mod cargo;
#[path = "immolation_host.rs"]
mod immolation;
#[path = "mana_burn_host.rs"]
mod mana_burn;
#[path = "mass_teleport_host.rs"]
mod mass_teleport;
#[path = "sentinel_host.rs"]
mod sentinel;
#[path = "unit_explosion_host.rs"]
mod unit_explosion;
#[path = "unit_food_use_host.rs"]
mod unit_food_use;

#[path = "boolexpr_combinators_host.rs"]
pub(super) mod boolexpr_combinators;
#[path = "boolexpr_destroy_host.rs"]
mod boolexpr_destroy;
#[path = "item_drop_host.rs"]
mod item_drop;

#[path = "item_query_host.rs"]
mod item_query;

#[path = "item_sale_host.rs"]
mod item_sale;
#[path = "item_use_host.rs"]
mod item_use;
pub use item_use::{UseCheck, UseCommit, UseGrant};

#[path = "trigger_host.rs"]
mod trigger_admission;
pub use trigger_admission::{
    DeathEventRegistration, GameStateEventRegistration, PlayerChatRegistration,
    PlayerEventRegistration, PlayerStateEventRegistration, PlayerUnitEventRegistration,
    TimerEventRegistration, TriggerActionRecord, TriggerBudget, TriggerConditionRegistration,
    UnitEventRegistration, UnitInRangeRegistration, UnitStateEventRegistration,
};

#[cfg(test)]
#[path = "filter_host_tests.rs"]
mod filter_tests;

#[path = "filter_host.rs"]
mod filters;
pub use filters::{FilterBudget, FilterCallback};

#[path = "region_host.rs"]
mod regions;
pub use regions::{RegionBudget, RegionEventKind, RegionEventRegistration, RegionRectRequest};

#[cfg(test)]
#[path = "condition_host_tests.rs"]
mod condition_tests;

#[path = "condition_host.rs"]
mod conditions;
pub use conditions::{ConditionBudget, ConditionCallback};

#[path = "force_host.rs"]
mod forces;
pub use forces::ForceBudget;

#[path = "startup_settings_host.rs"]
mod settings;
pub use settings::StartupSettings;

#[path = "game_cache_host.rs"]
mod game_caches;

#[path = "unit_cache_host.rs"]
mod unit_caches;

#[path = "presentation_host.rs"]
mod presentation;
pub use presentation::{CineFilter, FilterSample, PresentationState};

#[path = "stock_host.rs"]
mod stock;
pub use stock::{ShopCapacity, StockBudget};

#[path = "timer_runtime_host.rs"]
pub(super) mod timers;
pub use timers::TimerExpiry;

#[cfg(test)]
#[path = "timer_runtime_tests.rs"]
mod timer_runtime_tests;

#[path = "trigger_runtime_host.rs"]
mod trigger_runtime;
pub(crate) use trigger_runtime::ConditionEvaluation;
pub use trigger_runtime::{TriggerDelivery, TriggerRuntimeInput};

#[path = "order_registry_host.rs"]
mod order_registry;

#[path = "script_hash.rs"]
mod script_hash;
pub use script_hash::{Binding as ScriptHashBinding, Policy as ScriptHashPolicy};

#[path = "unit_id_host.rs"]
mod unit_id;
#[path = "unit_range_runtime_host.rs"]
mod unit_ranges;
pub use unit_ranges::UnitRangeEntry;
#[cfg(test)]
#[path = "editor_trigger_runtime_tests.rs"]
mod editor_trigger_runtime_tests;
#[cfg(test)]
#[path = "trigger_runtime_tests.rs"]
mod trigger_runtime_tests;

#[path = "message_host.rs"]
mod messages;
pub use messages::{MessageBudget, MessageState, TimedMessage};

#[path = "harvest_runtime.rs"]
pub(crate) mod harvest_runtime;
#[path = "smart_order.rs"]
mod smart_order;
pub use smart_order::{OrderForm, SmartRefusal, SmartTarget};
#[path = "order_queue_host.rs"]
mod order_queue;
pub use order_queue::{QueueBudget, QueueOutcome, QueueRefusal};
#[path = "unit_activity_host.rs"]
mod unit_activity;
pub use unit_activity::{AcceptedSpan, UnitActivity};

#[path = "location_host.rs"]
mod locations;

#[path = "unit_visibility_host.rs"]
mod unit_visibility;

#[path = "unit_look_at_host.rs"]
mod unit_look_at;
pub use unit_look_at::UnitLookAt;

#[path = "unit_pause_host.rs"]
mod unit_pause;

#[path = "unit_alt_icon_host.rs"]
mod unit_alt_icon;

#[path = "unit_creep_guard_host.rs"]
mod unit_creep_guard;

#[path = "unit_transport_scale_host.rs"]
mod unit_transport_scale;

#[path = "hero_button_reserve_host.rs"]
mod hero_button_reserve;

#[path = "alt_minimap_icon_host.rs"]
mod alt_minimap_icon;

#[path = "placement_events_host.rs"]
mod placement_events;

#[path = "ai_construction_host.rs"]
mod ai_construction;
pub use ai_construction::AiBuildTarget;

#[path = "unit_sleep_host.rs"]
mod unit_sleep;
pub use unit_sleep::UnitSleep;

#[path = "unit_buff_host.rs"]
pub(crate) mod unit_buff;

#[path = "divine_shield_host.rs"]
pub(crate) mod divine_shield;

#[path = "shadowmeld_host.rs"]
mod shadowmeld;

#[path = "point_summon_host.rs"]
pub(crate) mod point_summon;

#[path = "camera_view_host.rs"]
mod camera_view;

#[cfg(test)]
#[path = "state_host_tests.rs"]
mod state_host_tests;

#[path = "environment_host.rs"]
mod scene;
#[path = "weather_host.rs"]
mod weather;
pub use scene::{Environment, TerrainFog};
pub use weather::WeatherEffect;

#[path = "unit_type_host.rs"]
mod unit_types;

#[path = "fog_modifier_host.rs"]
mod fog_modifiers;
pub use fog_modifiers::FogModifier;

#[path = "vision_host.rs"]
mod vision;
pub use vision::{
    VisionCapability, VisionCell, VisionOrigin, VisionSampleStats, VisionSampler, VisionShape,
    VisionSource, VisionState, present_vision,
};

#[path = "selection_host.rs"]
mod selection;
#[path = "selection_subgroup_host.rs"]
mod subgroup_host;

#[path = "dialog_host.rs"]
mod dialogs;
pub use dialogs::{DialogBudget, DialogButton, DialogQuitRequest, DialogState, ScriptDialog};

#[path = "cinematic_scene_host.rs"]
mod cinematic_scene;
pub use cinematic_scene::{CinematicMedia, CinematicScene};

#[path = "indicator_host.rs"]
mod indicators;
pub use indicators::{Indicator, MinimapPing};

#[path = "campaign_targeting_host.rs"]
mod targeting;

#[path = "campaign_flee_host.rs"]
mod campaign_flee;
#[path = "campaign_flee_motion.rs"]
mod campaign_flee_motion;

#[path = "campaign_mode_host.rs"]
mod campaign_mode;
#[path = "campaign_new_heroes_host.rs"]
mod campaign_new_heroes;
#[path = "campaign_slow_chopping_host.rs"]
mod campaign_slow_chopping;

#[path = "campaign_gathering_host.rs"]
mod campaign_gathering;
pub use campaign_gathering::GatheringObservation;

#[path = "campaign_captain_host.rs"]
mod campaign_captains;
pub use campaign_captains::CaptainObservation;

#[path = "campaign_group_timed_life_host.rs"]
mod campaign_group_timed_life;

#[path = "campaign_ai_commands_host.rs"]
mod campaign_ai_commands;

#[path = "unit_acquire_range_host.rs"]
mod unit_acquire_range;

#[path = "blighted_goldmine_host.rs"]
mod blighted_goldmine;

#[path = "attack_ground_host.rs"]
mod attack_ground;

#[path = "combat_host.rs"]
mod combat;
pub use combat::{Combat, CombatActor, CombatTraceEvent, MissileSpeed, Relation, Weapon};

#[path = "event_delivery_host.rs"]
mod event_delivery;
pub use event_delivery::{EventSubject, FiredEvent, HeroEvent, SaleContext, SummonContext};
pub use item_sale::{PurchaseOutcome, PurchaseRefusal};

#[path = "unit_vitals_host.rs"]
mod unit_vitals;
pub use unit_vitals::Vitals;

#[path = "volume_group_host.rs"]
mod volume_groups;

#[path = "unit_removal_host.rs"]
mod unit_removal;

#[path = "thread_host.rs"]
mod thread;
pub(crate) use thread::AiCallbackBoundary;

#[path = "time_of_day_host.rs"]
mod time_of_day;

#[path = "timer_dialog_host.rs"]
mod timer_dialogs;
pub use timer_dialogs::TimerDialog;

#[path = "text_tag_host.rs"]
mod text_tags;
pub use text_tags::TextTag;

#[path = "terrain_deform_host.rs"]
mod terrain_deform;
pub use terrain_deform::TerrainDeform;

#[path = "effect_host.rs"]
mod effects;
pub use effects::UnitEffect;

#[path = "cheat_host.rs"]
mod cheat_queries;

#[path = "player_removal_host.rs"]
mod player_removal;
pub use player_removal::{PlayerRemoval, PlayerRemovalBudget, PlayerRemovalState};

#[path = "game_pause_host.rs"]
mod game_pause;
#[path = "player_score_host.rs"]
mod player_score;
pub use player_score::{PlayerScoreCounter, PlayerScoreSnapshot};
#[path = "localized_queries_host.rs"]
mod localized_queries;

#[path = "group_order_host.rs"]
mod group_orders;

#[path = "game_type_host.rs"]
mod game_type;

#[path = "spell_shield_host.rs"]
mod spell_shield;

#[path = "game_exit_host.rs"]
mod game_exit;
pub use game_exit::GameExitRequest;

#[path = "unit_guard_host.rs"]
mod unit_guards;
pub use unit_guards::{GuardBudget, GuardState, UnitGuard};

#[path = "unit_morph_host.rs"]
mod unit_morph;
pub use unit_morph::{
    Context as MorphEventContext, EventPhase as MorphEventPhase, MorphPhase, UnitHeight, UnitMorph,
};

#[path = "unit_root_host.rs"]
mod unit_root;

#[path = "unit_mirror_image_host.rs"]
mod unit_mirror_image;
pub use unit_mirror_image::{Illusion, MirrorEventContext, MirrorEventPhase};

#[path = "unit_summon_host.rs"]
mod unit_summon;

#[path = "death_coil_host.rs"]
mod death_coil;
#[path = "holy_light_host.rs"]
mod holy_light;

#[path = "chain_lightning_host.rs"]
mod chain_lightning;

#[path = "entangle_host.rs"]
mod entangle;
#[path = "unit_curse_host.rs"]
mod unit_curse;

#[path = "orb_host.rs"]
mod orb;

#[path = "aura_host.rs"]
mod aura;

#[path = "purge_host.rs"]
mod purge;

#[path = "reincarnation_host.rs"]
mod reincarnation;

#[path = "doodad_host.rs"]
mod doodads;

#[path = "ally_color_host.rs"]
mod ally_colors;

#[path = "unit_decay_host.rs"]
mod decay;
pub use decay::CorpseTiming;

#[path = "unit_revive_host.rs"]
mod revive;

#[path = "leaderboard_host.rs"]
mod leaderboards;
pub use leaderboards::{LeaderboardBudget, LeaderboardItem, LeaderboardState, ScriptLeaderboard};

#[path = "world_snapshot_host.rs"]
mod world_snapshots;
pub use world_snapshots::WorldSnapshot;

#[path = "native_coverage_host.rs"]
mod native_coverages;
pub use native_coverages::NativeCoverage;

#[path = "native_game_clock_host.rs"]
mod native_game_clock_host;

#[path = "script_string_rules.rs"]
mod script_strings;
pub use script_strings::{Binding as ScriptStringBinding, Policy as ScriptStringPolicy};
