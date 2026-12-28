use super::{Entry, Error, Failure, ObjectHost, below};
use crate::map_admission::ParsedMapContext;
use crate::neutral_player::{
    BJ_MAX_PLAYER_SLOTS_NATIVE_NAME, NeutralError, RuleProblem, SelectedMapNeutralHost,
    VerifiedNeutralRule,
};
use pcx_script::{HandleId, Value};
use std::sync::Arc;

use super::trigger_admission::PlayerStateChange;

#[derive(Clone, Copy, Debug)]
pub struct PlayerBudget {
    pub max_slots: usize,
    /// Aggregate retained name bytes, not a native name length or peak-heap bound.
    pub name_bytes: usize,
}
#[derive(Debug, thiserror::Error)]
pub enum PlayerAdmissionError {
    #[error(transparent)]
    Source(#[from] NeutralError),
    #[error(transparent)]
    Contract(#[from] Error),
}
/// Explicit player setup and caller-qualified slot state; no implicit lobby defaults.
#[derive(Debug)]
pub struct PlayerSettings {
    pub identity: HandleId,
    pub number: i32,
    pub team: Option<i32>,
    pub start_location: Option<i32>,
    /// Whether a force-start command has been executed for this player.
    pub start_is_forced: bool,
    pub color: Option<HandleId>,
    pub race_preference: Option<HandleId>,
    /// Native `[player+0x2bc]` bitmask (`0x4a9720` preserves bit `0x40`).
    pub(crate) race_pref_bits: Option<i32>,
    pub race_selectable: Option<bool>,
    pub controller: Option<HandleId>,
    /// Caller-qualified current slot state; absence is unset, not empty.
    pub slot_state: Option<HandleId>,
    pub name: Option<pcx_script::ScriptString>,
    pub on_score_screen: Option<bool>,
    /// Executed `SetPlayerTechMaxAllowed` pairs. Absence is unset, not a default limit.
    pub tech_max: Vec<(i32, i32)>,
    /// Executed `SetPlayerTechResearched` pairs. Absence is unset, not level 0.
    pub tech_researched: Vec<(i32, i32)>,
    /// Applied upgrade counters in the opt-in fresh-game model; raw requests stay above.
    pub research_levels: Vec<(i32, i32)>,
    /// Executed directed `(other player, alliance setting, value)` assignments.
    /// Absence is unset; `false` is an explicit assignment, never a mirrored default.
    pub alliances: Vec<(HandleId, HandleId, bool)>,
    /// Last executed `SetPlayerState` request for each symbolic setting.
    /// These signed inputs are not effective resource balances or fabricated defaults.
    pub state_requests: Vec<(HandleId, i32)>,
    /// Assigned, source-clamped XP factor. None is unknown initial player state.
    pub experience_handicap: Option<f32>,
    /// Assigned, source-clamped health factor. None means the reset default is not admitted.
    pub health_handicap: Option<f32>,
}
/// Caller bound on stored `(player, techid)` records. Not a native or build limit.
#[derive(Clone, Copy, Debug)]
pub struct TechLimitBudget {
    pub max_records: usize,
}
/// A research level from the admitted model or an explicit setter record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TechRead {
    /// Player rows were not admitted, or research was not admitted.
    Unavailable,
    /// The player row or the tech pair is unset.
    Absent,
    /// The applied counter, or the executed `setToLevel` in record-only mode.
    Level(i32),
}
/// Caller bound on distinct directed alliance assignments across all player rows.
#[derive(Clone, Copy, Debug)]
pub struct PlayerAllianceBudget {
    pub max_records: usize,
}
/// Aggregate caller bound on distinct player-state request pairs.
#[derive(Clone, Copy, Debug)]
pub struct PlayerStateRequestBudget {
    pub max_records: usize,
}
struct RecordLimits {
    max_records: usize,
    records: usize,
}
pub(super) struct Players {
    source: SelectedMapNeutralHost<()>,
    slots: usize,
    budget: PlayerBudget,
    tech: Option<RecordLimits>,
    research: Option<RecordLimits>,
    alliance: Option<RecordLimits>,
    initial_alliances: Option<Box<StartupAlliances>>,
    state_requests: Option<RecordLimits>,
    resources: Option<Resources>,
    experience_handicap: Option<crate::player_handicap::Rules>,
    health_handicap: Option<crate::player_handicap::HealthRules>,
    slot_states: Option<Vec<(i32, HandleId)>>,
    controllers: Option<controllers::Controllers>,
    current_research: Option<Vec<ResearchObservation>>,
    upgrade_research: Option<current_research::UpgradeResearch>,
    local_player: Option<i32>,
    rows: Vec<PlayerSettings>,
    default_colors: Option<Vec<HandleId>>,
}
struct Resources {
    rules: crate::player_resources::Rules,
    // Gold, lumber, food used, food supplied, food ceiling, gold and lumber gathered.
    states: [i32; 7],
    hero_tokens: Option<i32>,
    values: Vec<(i32, i32, i32)>,
}
struct StartupAlliances {
    rules: crate::player_alliance_rules::Rules,
    slots: usize,
    values: Vec<bool>,
    /// `ALLIANCE_HELP_RESPONSE` startup matrix (`0x47ce82` self, `0x51bfc0` same allied force).
    help_response: Option<Vec<bool>>,
}
const RESOURCE_GLOBALS: [&str; 7] = [
    "PLAYER_STATE_RESOURCE_GOLD",
    "PLAYER_STATE_RESOURCE_LUMBER",
    "PLAYER_STATE_RESOURCE_FOOD_USED",
    "PLAYER_STATE_RESOURCE_FOOD_CAP",
    "PLAYER_STATE_FOOD_CAP_CEILING",
    "PLAYER_STATE_GOLD_GATHERED",
    "PLAYER_STATE_LUMBER_GATHERED",
];
const GET_PLAYER_STATE: &str = "GetPlayerState";
const SET_PLAYER_STATE: &str = "SetPlayerState";
const CONVERT_PLAYER_STATE: &str = "ConvertPlayerState";
const PLAYER_STATE_KIND: &str = "playerstate";
#[derive(Clone, Copy)]
enum VisibilityQueryKind {
    Coord,
    Location,
    Unit,
}

const VISIBILITY_QUERY_CONTRACTS: [(&str, &[&str], VisibilityQueryKind, super::VisionState); 10] = [
    (
        "IsVisibleToPlayer",
        &["real", "real", "player"],
        VisibilityQueryKind::Coord,
        super::VisionState::Visible,
    ),
    (
        "IsLocationVisibleToPlayer",
        &["location", "player"],
        VisibilityQueryKind::Location,
        super::VisionState::Visible,
    ),
    (
        "IsFoggedToPlayer",
        &["real", "real", "player"],
        VisibilityQueryKind::Coord,
        super::VisionState::Fogged,
    ),
    (
        "IsLocationFoggedToPlayer",
        &["location", "player"],
        VisibilityQueryKind::Location,
        super::VisionState::Fogged,
    ),
    (
        "IsMaskedToPlayer",
        &["real", "real", "player"],
        VisibilityQueryKind::Coord,
        super::VisionState::Masked,
    ),
    (
        "IsLocationMaskedToPlayer",
        &["location", "player"],
        VisibilityQueryKind::Location,
        super::VisionState::Masked,
    ),
    (
        "IsUnitVisible",
        &["unit", "player"],
        VisibilityQueryKind::Unit,
        super::VisionState::Visible,
    ),
    (
        "IsUnitInvisible",
        &["unit", "player"],
        VisibilityQueryKind::Unit,
        super::VisionState::Visible,
    ),
    (
        "IsUnitFogged",
        &["unit", "player"],
        VisibilityQueryKind::Unit,
        super::VisionState::Fogged,
    ),
    (
        "IsUnitMasked",
        &["unit", "player"],
        VisibilityQueryKind::Unit,
        super::VisionState::Masked,
    ),
];

const SET_ALLIANCE: &str = "SetPlayerAlliance";
const GET_ALLIANCE: &str = "GetPlayerAlliance";
const CONVERT_ALLIANCE: &str = "ConvertAllianceType";
const ALLIANCE_KIND: &str = "alliancetype";
const CONTRACTS: &[(&str, &[&str], &str, bool)] = &[
    ("Player", &["integer"], "player", true),
    ("GetPlayerId", &["player"], "integer", true),
    ("SetPlayerTeam", &["player", "integer"], "nothing", false),
    ("GetPlayerTeam", &["player"], "integer", false),
    (
        "SetPlayerStartLocation",
        &["player", "integer"],
        "nothing",
        false,
    ),
    (
        "ForcePlayerStartLocation",
        &["player", "integer"],
        "nothing",
        false,
    ),
    ("GetPlayerStartLocation", &["player"], "integer", false),
    (
        "SetPlayerColor",
        &["player", "playercolor"],
        "nothing",
        false,
    ),
    ("GetPlayerColor", &["player"], "playercolor", false),
    (
        "SetPlayerRacePreference",
        &["player", "racepreference"],
        "nothing",
        false,
    ),
    (
        "SetPlayerRaceSelectable",
        &["player", "boolean"],
        "nothing",
        false,
    ),
    ("GetPlayerSelectable", &["player"], "boolean", false),
    (
        "SetPlayerController",
        &["player", "mapcontrol"],
        "nothing",
        false,
    ),
    ("GetPlayerController", &["player"], "mapcontrol", false),
    ("SetPlayerName", &["player", "string"], "nothing", false),
    ("GetPlayerName", &["player"], "string", false),
    (
        "SetPlayerOnScoreScreen",
        &["player", "boolean"],
        "nothing",
        false,
    ),
];
impl ObjectHost {
    pub(crate) fn player_client_sha256(&self) -> Option<[u8; 32]> {
        self.players.as_ref().map(|p| p.source.client_sha256())
    }

    /// Fresh roster only: preserve config assignments and supply defaults to later lazy players.
    pub fn admit_default_player_colors(
        &mut self,
        rules: &crate::player_default_colors::Rules,
    ) -> Result<(), Error> {
        let name = "GetPlayerColor";
        let fail = |why| self.inner.error(name, Failure::PlayerState(why));
        let players = self
            .players
            .as_ref()
            .ok_or_else(|| fail("players are not admitted"))?;
        if players.default_colors.is_some() || players.source.client_sha256() != rules.image_sha256
        {
            return Err(fail(
                "fresh player-color source differs or was already admitted",
            ));
        }
        let slots = i32::try_from(players.slots).map_err(|_| fail("player slot domain"))?;
        let map_word = players.source.map_header_word();
        let source = &self
            .inner
            .program
            .natives()
            .get(name)
            .ok_or_else(|| fail("color getter is not admitted"))?
            .source;
        if self
            .inner
            .conversions
            .get("ConvertPlayerColor")
            .is_none_or(|c| c.kind != "playercolor" || &c.source != source)
        {
            return Err(fail("color conversion source differs"));
        }
        let mut missing = Vec::new();
        let mut colors = Vec::new();
        missing
            .try_reserve_exact(players.slots)
            .map_err(|_| self.inner.error(name, Failure::Capacity))?;
        colors
            .try_reserve_exact(players.slots)
            .map_err(|_| self.inner.error(name, Failure::Capacity))?;
        for number in 0..slots {
            let enumerand = rules
                .color(map_word, number)
                .ok_or_else(|| fail("player color overflow"))?;
            let at = self.inner.arena.iter().position(|entry| matches!(entry, Entry::Symbolic { kind, enumerand: value } if kind == "playercolor" && *value == enumerand));
            let index = at.unwrap_or_else(|| {
                let index = self.inner.arena.len() + missing.len();
                missing.push(enumerand);
                index
            });
            colors.push(self.inner.id(index, name)?);
        }
        self.inner.reserve_handles(missing.len(), name)?;
        for enumerand in missing {
            self.inner
                .allocate(
                    Entry::Symbolic {
                        kind: "playercolor".into(),
                        enumerand,
                    },
                    name,
                )
                .expect("reserved color identity");
        }
        // Neutral slots have native color identities beyond the named common.j palette.
        self.inner
            .conversions
            .get_mut("ConvertPlayerColor")
            .expect("checked")
            .domain
            .extend(
                (0..slots).map(|number| rules.color(map_word, number).expect("preflighted color")),
            );
        let players = self.players.as_mut().expect("checked");
        for row in &mut players.rows {
            row.color.get_or_insert(colors[row.number as usize]);
        }
        players.default_colors = Some(colors);
        Ok(())
    }

    pub fn with_players(
        mut self,
        context: Arc<ParsedMapContext>,
        slot_rule: Arc<VerifiedNeutralRule>,
        budget: PlayerBudget,
    ) -> Result<Self, PlayerAdmissionError> {
        if self.players.is_some() {
            return Err(self
                .inner
                .error("Player", Failure::PlayerState("already admitted"))
                .into());
        }
        if slot_rule.native_name != BJ_MAX_PLAYER_SLOTS_NATIVE_NAME {
            return Err(NeutralError::Rule(RuleProblem::Binding).into());
        }
        if !Arc::ptr_eq(&self.inner.program, &context.scripts.shared_program()) {
            return Err(self
                .inner
                .error(
                    "Player",
                    Failure::PlayerState("Program differs from admitted map"),
                )
                .into());
        }
        let source = SelectedMapNeutralHost::try_new(context, slot_rule, ())?;
        let slots = usize::try_from(source.selected_result()).map_err(|_| {
            self.inner
                .error("Player", Failure::PlayerState("negative source slot count"))
        })?;
        if slots > budget.max_slots {
            return Err(self
                .inner
                .error("Player", Failure::Budget("player slots"))
                .into());
        }
        std::alloc::Layout::array::<PlayerSettings>(slots)
            .and_then(|_| std::alloc::Layout::array::<u8>(budget.name_bytes))
            .map_err(|_| self.inner.error("Player", Failure::Capacity))?;
        for &(name, parameters, result, constant) in CONTRACTS {
            Self::contract(
                &self.inner,
                name,
                parameters,
                result,
                constant,
                Some("player"),
            )?;
        }
        if let Some(native) = self.inner.program.natives().get("IsPlayerRacePrefSet") {
            let player = self
                .inner
                .program
                .natives()
                .get("Player")
                .ok_or_else(|| self.inner.error("IsPlayerRacePrefSet", Failure::Signature))?;
            Self::contract(
                &self.inner,
                "IsPlayerRacePrefSet",
                &["player", "racepreference"],
                "boolean",
                false,
                Some("player"),
            )?;
            if native.source != player.source {
                return Err(self
                    .inner
                    .error("IsPlayerRacePrefSet", Failure::Source)
                    .into());
            }
        }
        for (name, parameters, _, _) in VISIBILITY_QUERY_CONTRACTS {
            if let Some(native) = self.inner.program.natives().get(name) {
                let player = self
                    .inner
                    .program
                    .natives()
                    .get("Player")
                    .ok_or_else(|| self.inner.error(name, Failure::Signature))?;
                Self::contract(
                    &self.inner,
                    name,
                    parameters,
                    "boolean",
                    true,
                    Some("player"),
                )?;
                if native.source != player.source {
                    return Err(self.inner.error(name, Failure::Source).into());
                }
            }
        }
        self.players = Some(Players {
            source,
            slots,
            budget,
            tech: None,
            research: None,
            alliance: None,
            initial_alliances: None,
            state_requests: None,
            resources: None,
            experience_handicap: None,
            health_handicap: None,
            slot_states: None,
            controllers: None,
            current_research: None,
            upgrade_research: None,
            local_player: None,
            rows: Vec::new(),
            default_colors: None,
        });
        Ok(self)
    }
    /// Admit the declared tech-max setter and getter on the existing player rows.
    ///
    /// Records store the executed signed `techid` and `maximum` for that player
    /// identity. They are not rawcodes, categories, or build enforcement. An
    /// unset getter refuses until a source or default policy exists. A new key
    /// is refused at the caller record bound before allocation; replacing an
    /// existing key does not allocate. Argument-shape refusals are this
    /// recreation's contract checks, not a claim about native exceptional inputs.
    pub fn with_player_tech_limits(mut self, budget: TechLimitBudget) -> Result<Self, Error> {
        let fail = |reason| self.inner.error("SetPlayerTechMaxAllowed", reason);
        match self.players.as_ref() {
            None => return Err(fail(Failure::PlayerState("not admitted"))),
            Some(players) if players.tech.is_some() => {
                return Err(fail(Failure::PlayerState("tech limits already admitted")));
            }
            Some(_) => {}
        }
        std::alloc::Layout::array::<(i32, i32)>(budget.max_records)
            .map_err(|_| fail(Failure::Capacity))?;
        for &(name, parameters, result, constant) in TECH_CONTRACTS {
            Self::contract(
                &self.inner,
                name,
                parameters,
                result,
                constant,
                Some("player"),
            )?;
        }
        let players = self
            .players
            .as_mut()
            .ok_or_else(|| fail(Failure::PlayerState("not admitted")))?;
        players.tech = Some(RecordLimits {
            max_records: budget.max_records,
            records: 0,
        });
        Ok(self)
    }
    /// Admit `SetPlayerTechResearched` on the existing player rows.
    ///
    /// Each record stores one executed signed `(techid, setToLevel)` pair for
    /// that player identity. The pair is written together: a refused new key
    /// leaves the row unchanged. Replacing an existing key updates the level in
    /// place and does not allocate. The integers are not rawcodes, categories,
    /// clamps, or upgrade effects. Current research answers require separate
    /// explicit admission. Fresh upgrade counters can additionally serve
    /// `GetPlayerTechCount`; record-only admission leaves it unsupported. An absent
    /// raw pair is not level 0. Argument-shape refusals are this recreation's contract
    /// checks, not a claim about native exceptional inputs.
    pub fn with_player_tech_researched(mut self, budget: TechLimitBudget) -> Result<Self, Error> {
        let fail = |reason| self.inner.error("SetPlayerTechResearched", reason);
        match self.players.as_ref() {
            None => return Err(fail(Failure::PlayerState("not admitted"))),
            Some(players) if players.research.is_some() => {
                return Err(fail(Failure::PlayerState("tech research already admitted")));
            }
            Some(_) => {}
        }
        std::alloc::Layout::array::<(i32, i32)>(budget.max_records)
            .map_err(|_| fail(Failure::Capacity))?;
        for &(name, parameters, result, constant) in RESEARCH_CONTRACTS {
            Self::contract(
                &self.inner,
                name,
                parameters,
                result,
                constant,
                Some("player"),
            )?;
        }
        let players = self
            .players
            .as_mut()
            .ok_or_else(|| fail(Failure::PlayerState("not admitted")))?;
        players.research = Some(RecordLimits {
            max_records: budget.max_records,
            records: 0,
        });
        Ok(self)
    }
    /// Admit executed alliance assignments on the existing shared player identities.
    ///
    /// The symbolic setting comes from the selected `ConvertAllianceType` domain
    /// and the same declaration source as `Player`. Records are directed: no
    /// reverse assignment, self restriction or team/default relationship is inferred.
    /// Updating a retained key does not allocate. New keys respect the aggregate
    /// caller bound before allocation. This does not enforce alliance gameplay.
    /// `GetPlayerAlliance` stays unsupported until startup alliances are admitted;
    /// once admitted, it reads explicit overrides first, then admitted startup
    /// defaults (`ALLIANCE_PASSIVE` and self `ALLIANCE_SHARED_CONTROL`). Other
    /// un-admitted alliance kinds return `false` unless explicitly written.
    pub fn with_player_alliances(mut self, budget: PlayerAllianceBudget) -> Result<Self, Error> {
        let fail = |reason| self.inner.error(SET_ALLIANCE, reason);
        let players = self
            .players
            .as_ref()
            .ok_or_else(|| fail(Failure::PlayerState("not admitted")))?;
        if players.alliance.is_some() {
            return Err(fail(Failure::PlayerState("alliances already admitted")));
        }
        Self::contract(
            &self.inner,
            SET_ALLIANCE,
            &["player", "player", ALLIANCE_KIND, "boolean"],
            "nothing",
            false,
            Some("player"),
        )?;
        Self::contract(
            &self.inner,
            CONVERT_ALLIANCE,
            &["integer"],
            ALLIANCE_KIND,
            true,
            None,
        )?;
        let player = self
            .inner
            .program
            .natives()
            .get("Player")
            .ok_or_else(|| fail(Failure::Signature))?;
        for name in [SET_ALLIANCE, CONVERT_ALLIANCE] {
            let native = self
                .inner
                .program
                .natives()
                .get(name)
                .ok_or_else(|| fail(Failure::Signature))?;
            if native.source != player.source {
                return Err(fail(Failure::Source));
            }
        }
        for name in ["IsPlayerAlly", "IsPlayerEnemy"] {
            if let Some(native) = self.inner.program.natives().get(name) {
                Self::contract(
                    &self.inner,
                    name,
                    &["player", "player"],
                    "boolean",
                    true,
                    Some("player"),
                )?;
                if native.source != player.source {
                    return Err(self.inner.error(name, Failure::Source));
                }
            }
        }
        if let Some(native) = self.inner.program.natives().get(GET_ALLIANCE) {
            Self::contract(
                &self.inner,
                GET_ALLIANCE,
                &["player", "player", ALLIANCE_KIND],
                "boolean",
                true,
                Some("player"),
            )?;
            if native.source != player.source {
                return Err(self.inner.error(GET_ALLIANCE, Failure::Source));
            }
        }
        let conversion = self
            .inner
            .conversions
            .get(CONVERT_ALLIANCE)
            .ok_or_else(|| fail(Failure::Signature))?;
        if conversion.source != player.source {
            return Err(fail(Failure::Source));
        }
        if conversion.kind != ALLIANCE_KIND || !below(&self.inner.program, ALLIANCE_KIND, "handle")
        {
            return Err(fail(Failure::Signature));
        }
        if conversion.domain.is_empty() {
            return Err(fail(Failure::EmptyDomain));
        }
        std::alloc::Layout::array::<(HandleId, HandleId, bool)>(budget.max_records)
            .map_err(|_| fail(Failure::Capacity))?;
        self.players
            .as_mut()
            .ok_or_else(|| fail(Failure::PlayerState("not admitted")))?
            .alliance = Some(RecordLimits {
            max_records: budget.max_records,
            records: 0,
        });
        Ok(self)
    }
    pub(crate) fn admit_startup_alliances(
        &mut self,
        context: &Arc<ParsedMapContext>,
        rules: crate::player_alliance_rules::Rules,
        controllers: &[(i32, HandleId)],
    ) -> Result<(), Error> {
        let fail = |reason| self.inner.error(SET_ALLIANCE, Failure::PlayerState(reason));
        let players = self
            .players
            .as_ref()
            .ok_or_else(|| fail("players not admitted"))?;
        if !Arc::ptr_eq(players.source.context(), context) {
            return Err(fail("startup alliance context differs"));
        }
        if players.initial_alliances.is_some() || controllers.len() != players.slots {
            return Err(fail(
                "startup alliance controller domain differs or already admitted",
            ));
        }
        let mut codes = Vec::new();
        codes
            .try_reserve_exact(controllers.len())
            .map_err(|_| self.inner.error(SET_ALLIANCE, Failure::Capacity))?;
        for (index, (number, control)) in controllers.iter().enumerate() {
            if usize::try_from(*number).ok() != Some(index) {
                return Err(fail("startup alliance controllers are not in slot order"));
            }
            codes.push(
                self.inner
                    .symbolic_value(*control, "mapcontrol")
                    .map_err(|e| self.inner.error(SET_ALLIANCE, e.failure))?,
            );
        }
        let size = codes
            .len()
            .checked_mul(codes.len())
            .ok_or_else(|| self.inner.error(SET_ALLIANCE, Failure::Capacity))?;
        let mut values = Vec::new();
        values
            .try_reserve_exact(size)
            .map_err(|_| self.inner.error(SET_ALLIANCE, Failure::Capacity))?;
        for a in &codes {
            for b in &codes {
                values.push(rules.allied(*a, *b));
            }
        }
        let slots = codes.len();
        self.players
            .as_mut()
            .ok_or_else(|| fail("players not admitted"))?
            .initial_alliances = Some(Box::new(StartupAlliances {
            rules,
            slots,
            values,
            help_response: None,
        }));
        Ok(())
    }

    /// Initializes the native `ALLIANCE_HELP_RESPONSE` (`0x47ce82`, `0x51bfc0`) startup matrix
    /// from the post-`config` team assignments and `war3map.w3i` force flags.
    #[inline(never)]
    pub(crate) fn admit_startup_help_responses(
        &mut self,
        context: &Arc<ParsedMapContext>,
        normal_slots: usize,
    ) -> Result<(), Error> {
        let fail = |reason| self.inner.error(SET_ALLIANCE, Failure::PlayerState(reason));
        let players = self
            .players
            .as_ref()
            .ok_or_else(|| fail("players not admitted"))?;
        if !Arc::ptr_eq(players.source.context(), context) {
            return Err(fail("startup alliance context differs"));
        }
        let initial = players
            .initial_alliances
            .as_ref()
            .ok_or_else(|| fail("startup alliances not admitted"))?;
        if initial.help_response.is_some() {
            return Err(fail("startup help-response alliances already admitted"));
        }
        if normal_slots > initial.slots {
            return Err(fail("startup help-response slot domain differs"));
        }
        let info = &context.world.info;
        // `Warcraft III.exe` 1.29.2.9231: `0x51c5c2` tests `w3i.flags & 0x40` (`USE_CUSTOM_FORCES`);
        // `0x51c6f5` tests `force[team].flags & 0x1` (`FORCE_ALLIED`) for normal players `< 0x18`.
        let custom_forces = (info.flags & 0x40) != 0;
        let forces = info.forces();
        let slots = initial.slots;
        let mut teams = Vec::new();
        teams
            .try_reserve_exact(slots)
            .map_err(|_| self.inner.error(SET_ALLIANCE, Failure::Capacity))?;
        teams.resize(slots, None);
        for row in &players.rows {
            if let Ok(index) = usize::try_from(row.number)
                && let Some(slot) = teams.get_mut(index)
            {
                *slot = row.team;
            }
        }
        let size = slots
            .checked_mul(slots)
            .ok_or_else(|| self.inner.error(SET_ALLIANCE, Failure::Capacity))?;
        let mut matrix = Vec::new();
        matrix
            .try_reserve_exact(size)
            .map_err(|_| self.inner.error(SET_ALLIANCE, Failure::Capacity))?;
        for (a, team_a) in teams.iter().enumerate() {
            for (b, team_b) in teams.iter().enumerate() {
                let enabled = if a == b {
                    true
                } else if a < normal_slots && b < normal_slots {
                    match (team_a, team_b) {
                        (Some(ta), Some(tb)) if ta == tb && *ta >= 0 => {
                            !custom_forces
                                || usize::try_from(*ta)
                                    .ok()
                                    .and_then(|idx| forces.get(idx))
                                    .is_some_and(|force| (force.flags & 0x1) != 0)
                        }
                        _ => false,
                    }
                } else {
                    false
                };
                matrix.push(enabled);
            }
        }
        self.players
            .as_mut()
            .ok_or_else(|| fail("players not admitted"))?
            .initial_alliances
            .as_mut()
            .ok_or_else(|| fail("startup alliances not admitted"))?
            .help_response = Some(matrix);
        Ok(())
    }

    pub(crate) fn initial_help_response(
        &self,
        caster: &PlayerSettings,
        victim: &PlayerSettings,
    ) -> Option<bool> {
        let initial = self.players.as_ref()?.initial_alliances.as_ref()?;
        let matrix = initial.help_response.as_ref()?;
        let (Ok(a), Ok(b)) = (
            usize::try_from(caster.number),
            usize::try_from(victim.number),
        ) else {
            return None;
        };
        (a < initial.slots && b < initial.slots).then(|| matrix[a * initial.slots + b])
    }

    pub(crate) fn initial_alliance_kind(&self) -> Option<i32> {
        self.players
            .as_ref()
            .and_then(|p| p.initial_alliances.as_ref())
            .map(|initial| i32::from(initial.rules.kind))
    }

    pub(crate) fn effective_alliance(
        &self,
        a: &PlayerSettings,
        b: &PlayerSettings,
        kind: i32,
    ) -> bool {
        if let Some((_, _, value)) = a.alliances.iter().find(|(other, setting, _)| {
            *other == b.identity
                && self
                    .inner
                    .symbolic_value(*setting, ALLIANCE_KIND)
                    .is_ok_and(|v| v == kind)
        }) {
            return *value;
        }
        let Some(initial) = self
            .players
            .as_ref()
            .and_then(|p| p.initial_alliances.as_ref())
        else {
            return false;
        };
        let (Ok(a), Ok(b)) = (usize::try_from(a.number), usize::try_from(b.number)) else {
            return false;
        };
        if kind == i32::from(initial.rules.shared_control_kind) {
            return a < initial.slots && a == b;
        }
        if kind != i32::from(initial.rules.kind) {
            return false;
        }
        a < initial.slots && b < initial.slots && initial.values[a * initial.slots + b]
    }

    pub(crate) fn diagnostic_shared_control(
        &self,
        owner: HandleId,
        viewer: HandleId,
    ) -> Result<bool, &'static str> {
        let initial = self
            .players
            .as_ref()
            .and_then(|players| players.initial_alliances.as_ref())
            .ok_or("startup shared control is not admitted")?;
        let owner = self
            .player_settings(owner)
            .map_err(|_| "unit owner is absent")?;
        let viewer = self
            .player_settings(viewer)
            .map_err(|_| "query player is absent")?;
        Ok(self.effective_alliance(owner, viewer, i32::from(initial.rules.shared_control_kind)))
    }

    /// `IsPlayerRacePrefSet` (`0x499650` in `Warcraft III.exe` 1.29.2.9231):
    /// null player returns `false`; otherwise tests `(stored & pref & !0x40) != 0`.
    fn is_player_race_pref_set(&self, args: &[Value]) -> Result<Value, Error> {
        let name = "IsPlayerRacePrefSet";
        let fail = |reason| self.inner.error(name, reason);
        let [player, pref] = args else {
            return Err(fail(Failure::PlayerArguments));
        };
        let (player, pref) = match (player, pref) {
            (Value::Null, Value::Handle(_)) | (Value::Null, Value::Null) => {
                return Ok(Value::Bool(false));
            }
            (Value::Handle(player), Value::Handle(pref)) => (*player, *pref),
            _ => return Err(fail(Failure::PlayerArguments)),
        };
        let pref_bits = self
            .inner
            .symbolic_value(pref, "racepreference")
            .map_err(|e| fail(e.failure))?;
        let settings = self.player_settings(player).map_err(|e| fail(e.failure))?;
        let stored = settings
            .race_pref_bits
            .ok_or_else(|| fail(Failure::PlayerState("race preference is unset")))?;
        Ok(Value::Bool((stored & pref_bits & !0x40) != 0))
    }

    /// `IsPlayerAlly` (`0x499510`) and `IsPlayerEnemy` (`0x499580`) in
    /// `Warcraft III.exe` 1.29.2.9231: either player null returns `false`;
    /// otherwise reads `source`'s `ALLIANCE_PASSIVE` bit toward `other`
    /// (negated for `IsPlayerEnemy`).
    /// `GetPlayerAlliance` (`0x4944c0` in `Warcraft III.exe` 1.29.2.9231):
    /// null `sourcePlayer` or `otherPlayer` returns `false`; otherwise reads
    /// `sourcePlayer`'s directed alliance bit toward `otherPlayer` (explicit
    /// `SetPlayerAlliance` override first, then admitted startup defaults).
    fn get_player_alliance(&self, args: &[Value]) -> Result<Value, Error> {
        let fail = |reason| self.inner.error(GET_ALLIANCE, reason);
        let [source, other, setting] = args else {
            return Err(fail(Failure::PlayerArguments));
        };
        let (source, other, setting) = match (source, other, setting) {
            (Value::Null, Value::Null | Value::Handle(_), Value::Null | Value::Handle(_))
            | (Value::Handle(_), Value::Null, Value::Null | Value::Handle(_)) => {
                return Ok(Value::Bool(false));
            }
            (Value::Handle(source), Value::Handle(other), Value::Handle(setting)) => {
                (*source, *other, *setting)
            }
            _ => return Err(fail(Failure::PlayerArguments)),
        };
        let enumerand = self
            .inner
            .symbolic_value(setting, ALLIANCE_KIND)
            .map_err(|e| fail(e.failure))?;
        if !self
            .inner
            .conversions
            .get(CONVERT_ALLIANCE)
            .is_some_and(|conversion| conversion.domain.contains(&enumerand))
        {
            return Err(fail(Failure::OutsideDomain(enumerand)));
        }
        let source = self.player_settings(source).map_err(|e| fail(e.failure))?;
        let other = self.player_settings(other).map_err(|e| fail(e.failure))?;
        Ok(Value::Bool(
            self.effective_alliance(source, other, enumerand),
        ))
    }

    fn is_player_ally_or_enemy(
        &self,
        name: &'static str,
        enemy: bool,
        args: &[Value],
    ) -> Result<Value, Error> {
        let fail = |reason| self.inner.error(name, reason);
        let [source, other] = args else {
            return Err(fail(Failure::PlayerArguments));
        };
        let (source, other) = match (source, other) {
            (Value::Null, Value::Null | Value::Handle(_)) | (Value::Handle(_), Value::Null) => {
                return Ok(Value::Bool(false));
            }
            (Value::Handle(source), Value::Handle(other)) => (*source, *other),
            _ => return Err(fail(Failure::PlayerArguments)),
        };
        let kind = self
            .initial_alliance_kind()
            .ok_or_else(|| fail(Failure::PlayerState("startup alliances are not admitted")))?;
        let source = self.player_settings(source).map_err(|e| fail(e.failure))?;
        let other = self.player_settings(other).map_err(|e| fail(e.failure))?;
        let allied = self.effective_alliance(source, other, kind);
        Ok(Value::Bool(if enemy { !allied } else { allied }))
    }

    /// `Is{,Location}{Visible,Fogged,Masked}ToPlayer` (`0x49a4a0`, `0x4992d0`,
    /// `0x498f90`, `0x499200`, `0x4993c0`, `0x499290`) and
    /// `IsUnit{Visible,Invisible,Fogged,Masked}` (`0x49a3e0`, `0x499f50`,
    /// `0x499a50`, `0x49a000`) in `Warcraft III.exe` 1.29.2.9231: null location,
    /// null/removed unit, or null player returns `false`; otherwise clamps
    /// `(x, y)` to the admitted world bounds (`0x7f4a60`, `0x480cc0`) and
    /// classifies the cell using the fog/mask presentation table (`0x4775e0`).
    /// For `IsUnitVisible` / `IsUnitInvisible`, per-unit `UnitShareVision`
    /// grants (`0x66d2d7..0x66d2ef`) count as visible immediately; `IsUnitInvisible`
    /// negates the result after the null/removed checks (`0x499f8c`).
    fn player_visibility_query(
        &self,
        name: &'static str,
        kind: VisibilityQueryKind,
        expected: super::VisionState,
        args: &[Value],
    ) -> Result<Value, Error> {
        let fail = |reason| self.inner.error(name, reason);
        let mut unit_shared_viewer = false;
        let (point, player_arg) = match kind {
            VisibilityQueryKind::Location => {
                let [loc, player] = args else {
                    return Err(fail(Failure::Signature));
                };
                if *loc == Value::Null {
                    return Ok(Value::Bool(false));
                }
                (self.location_point(loc, name)?, player)
            }
            VisibilityQueryKind::Unit => {
                let [unit, player] = args else {
                    return Err(fail(Failure::Signature));
                };
                let unit_id = match unit {
                    Value::Null => return Ok(Value::Bool(false)),
                    Value::Handle(id) => *id,
                    _ => return Err(fail(Failure::Signature)),
                };
                let position = match self.inner.entry(unit_id).map_err(|e| fail(e.failure))? {
                    Entry::Unit { record } => {
                        if let Value::Handle(viewer) = player {
                            unit_shared_viewer = record.vision_viewers.contains(viewer);
                        }
                        let stored = record.position.ok_or_else(|| {
                            fail(Failure::UnitActivity(
                                "accepted unit position required".into(),
                            ))
                        })?;
                        self.timer_game_time()
                            .and_then(|now| self.extrapolated_unit_position(unit_id, now))
                            .unwrap_or(stored)
                    }
                    Entry::RemovedUnit { .. } => return Ok(Value::Bool(false)),
                    _ => return Err(fail(Failure::WrongFamily)),
                };
                (position, player)
            }
            VisibilityQueryKind::Coord => {
                let [x, y, player] = args else {
                    return Err(fail(Failure::Signature));
                };
                let (Some(x), Some(y)) = (x.as_real(), y.as_real()) else {
                    return Err(fail(Failure::Signature));
                };
                if !x.is_finite() || !y.is_finite() {
                    return Err(fail(Failure::UnitActivity(
                        "finite visibility coordinates required".into(),
                    )));
                }
                ([x, y], player)
            }
        };
        let player = match player_arg {
            Value::Null => return Ok(Value::Bool(false)),
            Value::Handle(id) => *id,
            _ => return Err(fail(Failure::Signature)),
        };
        self.player_settings(player).map_err(|e| fail(e.failure))?;
        if unit_shared_viewer && matches!(name, "IsUnitVisible" | "IsUnitInvisible") {
            return Ok(Value::Bool(name == "IsUnitVisible"));
        }
        let (fog, mask) = match self.vision_capability() {
            super::VisionCapability::Ready { fog, mask } => (fog, mask),
            super::VisionCapability::Unavailable(reason) => {
                return Err(fail(Failure::UnitActivity(reason.into())));
            }
            super::VisionCapability::Unadmitted => {
                return Err(fail(Failure::UnitActivity(
                    "shared vision is not admitted".into(),
                )));
            }
        };
        let bounds = self.vision_world_bounds().ok_or_else(|| {
            fail(Failure::UnitActivity(
                "shared vision world bounds are unavailable".into(),
            ))
        })?;
        if !(bounds[0][0] <= bounds[1][0] && bounds[0][1] <= bounds[1][1]) {
            return Err(fail(Failure::UnitActivity(
                "shared vision world bounds are invalid".into(),
            )));
        }
        let clamped = [
            point[0].clamp(bounds[0][0], bounds[1][0]),
            point[1].clamp(bounds[0][1], bounds[1][1]),
        ];
        let state = self
            .vision_presented(player, clamped, fog, mask)
            .map_err(|e| fail(e.failure))?
            .ok_or_else(|| {
                fail(Failure::UnitActivity(
                    "visibility point outside admitted extent".into(),
                ))
            })?;
        let matched = state == expected;
        Ok(Value::Bool(if name == "IsUnitInvisible" {
            !matched
        } else {
            matched
        }))
    }

    fn set_player_alliance(&mut self, args: &[Value]) -> Result<Value, Error> {
        let fail = |reason| self.inner.error(SET_ALLIANCE, reason);
        let [source, target, Value::Handle(setting), Value::Bool(value)] = args else {
            return Err(fail(Failure::PlayerArguments));
        };
        let source = self.optional_player_index(source, SET_ALLIANCE)?;
        let target = self.optional_player_index(target, SET_ALLIANCE)?;
        let enumerand = self
            .inner
            .symbolic_value(*setting, ALLIANCE_KIND)
            .map_err(|e| fail(e.failure))?;
        if !self
            .inner
            .conversions
            .get(CONVERT_ALLIANCE)
            .is_some_and(|conversion| conversion.domain.contains(&enumerand))
        {
            return Err(fail(Failure::OutsideDomain(enumerand)));
        }
        let players = self
            .players
            .as_mut()
            .ok_or_else(|| fail(Failure::PlayerState("not admitted")))?;
        let limits = players
            .alliance
            .as_mut()
            .ok_or_else(|| fail(Failure::PlayerState("alliances not admitted")))?;
        // A null player has no row to hold the directed assignment. The original
        // runs shipped scripts that pass one (UndeadX07c `udg_AP3_Nerubians`, never
        // assigned), so this is a no-op, not a refusal. Its native effect is unverified.
        let (Some(source), Some(target)) = (source, target) else {
            return Ok(Value::Null);
        };
        let target = players.rows[target].identity;
        let assignments = &mut players.rows[source].alliances;
        if let Some(stored) = assignments
            .iter_mut()
            .find(|(other, kind, _)| *other == target && *kind == *setting)
        {
            stored.2 = *value;
            return Ok(Value::Null);
        }
        if limits.records >= limits.max_records {
            return Err(fail(Failure::Budget("player alliance assignments")));
        }
        assignments
            .try_reserve(1)
            .map_err(|_| fail(Failure::Capacity))?;
        assignments.push((target, *setting, *value));
        limits.records += 1;
        Ok(Value::Null)
    }
    /// Retain executed state requests on the existing shared player identities.
    ///
    /// The selected `ConvertPlayerState` domain and setter share `Player`'s
    /// declaration source. A new pair respects the aggregate caller bound before
    /// allocation; updates reuse a retained pair. Signed inputs, including zero,
    /// stay distinct from absent requests. Resource limits, clamps, effective
    /// balances and `GetPlayerState` are not inferred from these requests.
    pub fn with_player_state_requests(
        mut self,
        budget: PlayerStateRequestBudget,
    ) -> Result<Self, Error> {
        let fail = |reason| self.inner.error(SET_PLAYER_STATE, reason);
        let players = self
            .players
            .as_ref()
            .ok_or_else(|| fail(Failure::PlayerState("not admitted")))?;
        if players.state_requests.is_some() {
            return Err(fail(Failure::PlayerState(
                "state requests already admitted",
            )));
        }
        Self::contract(
            &self.inner,
            SET_PLAYER_STATE,
            &["player", PLAYER_STATE_KIND, "integer"],
            "nothing",
            false,
            Some("player"),
        )?;
        Self::contract(
            &self.inner,
            CONVERT_PLAYER_STATE,
            &["integer"],
            PLAYER_STATE_KIND,
            true,
            None,
        )?;
        let player = self
            .inner
            .program
            .natives()
            .get("Player")
            .ok_or_else(|| fail(Failure::Signature))?;
        for name in [SET_PLAYER_STATE, CONVERT_PLAYER_STATE] {
            let native = self
                .inner
                .program
                .natives()
                .get(name)
                .ok_or_else(|| fail(Failure::Signature))?;
            if native.source != player.source {
                return Err(fail(Failure::Source));
            }
        }
        let conversion = self
            .inner
            .conversions
            .get(CONVERT_PLAYER_STATE)
            .ok_or_else(|| fail(Failure::Signature))?;
        if conversion.source != player.source {
            return Err(fail(Failure::Source));
        }
        if conversion.kind != PLAYER_STATE_KIND
            || !below(&self.inner.program, PLAYER_STATE_KIND, "handle")
        {
            return Err(fail(Failure::Signature));
        }
        if conversion.domain.is_empty() {
            return Err(fail(Failure::EmptyDomain));
        }
        std::alloc::Layout::array::<(HandleId, i32)>(budget.max_records)
            .map_err(|_| fail(Failure::Capacity))?;
        let players = self
            .players
            .as_mut()
            .ok_or_else(|| fail(Failure::PlayerState("not admitted")))?;
        players.state_requests = Some(RecordLimits {
            max_records: budget.max_records,
            records: 0,
        });
        Ok(self)
    }
    pub(super) fn request_player_state(&mut self, args: &[Value]) -> Result<Value, Error> {
        let fail = |reason| self.inner.error(SET_PLAYER_STATE, reason);
        let [player, Value::Handle(setting), Value::Int(value)] = args else {
            return Err(fail(Failure::PlayerArguments));
        };
        let at = self.player_index(player, SET_PLAYER_STATE)?;
        let enumerand = self
            .inner
            .symbolic_value(*setting, PLAYER_STATE_KIND)
            .map_err(|e| fail(e.failure))?;
        if !self
            .inner
            .conversions
            .get(CONVERT_PLAYER_STATE)
            .is_some_and(|conversion| conversion.domain.contains(&enumerand))
        {
            return Err(fail(Failure::OutsideDomain(enumerand)));
        }
        let assignment = self.resource_assignment(at, enumerand, *value)?;
        let effective = assignment.map(|(stored, _)| stored);
        let player_handle = self
            .players
            .as_ref()
            .ok_or_else(|| fail(Failure::PlayerState("not admitted")))?
            .rows[at]
            .identity;
        let stored = {
            let players = self
                .players
                .as_mut()
                .ok_or_else(|| fail(Failure::PlayerState("not admitted")))?;
            let limits = players
                .state_requests
                .as_mut()
                .ok_or_else(|| fail(Failure::PlayerState("state requests not admitted")))?;
            let requests = &mut players.rows[at].state_requests;
            let stored = requests.iter().position(|(state, _)| *state == *setting);
            if stored.is_none() {
                if limits.records >= limits.max_records {
                    return Err(fail(Failure::Budget("player-state requests")));
                }
                requests
                    .try_reserve(1)
                    .map_err(|_| fail(Failure::Capacity))?;
            }
            stored
        };
        if effective.is_some() {
            let players = self
                .players
                .as_mut()
                .ok_or_else(|| fail(Failure::PlayerState("not admitted")))?;
            let number = players.rows[at].number;
            let resources = players.resources.as_mut().expect("prepared resources");
            if !resources
                .values
                .iter()
                .any(|(p, s, _)| *p == number && *s == enumerand)
            {
                resources
                    .values
                    .try_reserve(1)
                    .map_err(|_| fail(Failure::Capacity))?;
            }
        }
        let change: Option<PlayerStateChange> = match assignment {
            Some((_, visible)) => {
                self.prepare_player_state_change(player_handle, enumerand, visible)?
            }
            None => None,
        };
        let players = self.players.as_mut().ok_or_else(|| {
            self.inner
                .error(SET_PLAYER_STATE, Failure::PlayerState("not admitted"))
        })?;
        if let Some(value) = effective {
            let number = players.rows[at].number;
            let resources = players.resources.as_mut().expect("prepared resources");
            if let Some(row) = resources
                .values
                .iter_mut()
                .find(|(p, s, _)| *p == number && *s == enumerand)
            {
                row.2 = value;
            } else {
                resources.values.push((number, enumerand, value));
            }
        }
        let limits = players.state_requests.as_mut().ok_or_else(|| {
            self.inner.error(
                SET_PLAYER_STATE,
                Failure::PlayerState("state requests not admitted"),
            )
        })?;
        let requests = &mut players.rows[at].state_requests;
        if let Some(index) = stored {
            requests[index].1 = *value;
        } else {
            requests.push((*setting, *value));
            limits.records += 1;
        }
        if let Some(change) = change {
            self.commit_player_state_change(change);
        }
        Ok(Value::Null)
    }
    pub(super) fn admitted_construction_rules(
        &self,
    ) -> Result<&crate::construction_rules::Rules, Error> {
        let fail = |why: String| self.inner.error("construction", Failure::UnitActivity(why));
        self.players
            .as_ref()
            .and_then(|p| p.resources.as_ref())
            .ok_or_else(|| fail("construction resources not admitted".into()))?
            .rules
            .construction_rules()
            .map_err(|e| fail(e.into()))
    }
    /// Admit selected initial resource counters and assignment limits before any request.
    pub fn with_player_resources(
        mut self,
        rules: crate::player_resources::Rules,
    ) -> Result<Self, Error> {
        let fail = |s| self.inner.error(GET_PLAYER_STATE, Failure::PlayerState(s));
        let players = self
            .players
            .as_ref()
            .ok_or_else(|| fail("players not admitted"))?;
        if players.state_requests.is_none()
            || players.resources.is_some()
            || players.rows.iter().any(|p| !p.state_requests.is_empty())
        {
            return Err(fail("admit resources once before assignments"));
        }
        Self::contract(
            &self.inner,
            GET_PLAYER_STATE,
            &["player", "playerstate"],
            "integer",
            true,
            Some("player"),
        )?;
        let source = &self
            .inner
            .program
            .natives()
            .get("Player")
            .expect("admitted players")
            .source;
        if self
            .inner
            .program
            .natives()
            .get(GET_PLAYER_STATE)
            .is_none_or(|n| &n.source != source)
        {
            return Err(self.inner.error(GET_PLAYER_STATE, Failure::Source));
        }
        let mut states = [0; 7];
        for (state, name) in states.iter_mut().zip(RESOURCE_GLOBALS) {
            *state = self.source_constant_enumerand(name, "playerstate")?;
        }
        let hero_tokens = self
            .inner
            .program
            .globals()
            .iter()
            .any(|global| global.name == "PLAYER_STATE_RESOURCE_HERO_TOKENS")
            .then(|| {
                self.source_constant_enumerand("PLAYER_STATE_RESOURCE_HERO_TOKENS", "playerstate")
            })
            .transpose()?;
        if states
            .iter()
            .any(|s| *s < 0 || *s >= rules.initialized_states)
            || states[0..2] != rules.money_states
            || states[5..7] != rules.gathered_states
            || hero_tokens.is_some_and(|state| {
                state < 0 || state >= rules.initialized_states || states.contains(&state)
            })
            || rules
                .unit_cost
                .as_ref()
                .is_ok_and(|policy| hero_tokens.is_some_and(|state| policy.hero_state != state))
            || states
                .iter()
                .enumerate()
                .any(|(i, v)| states[..i].contains(v))
        {
            return Err(fail("resource constants do not match selected source"));
        }
        self.players.as_mut().expect("players").resources = Some(Resources {
            rules,
            states,
            hero_tokens,
            values: Vec::new(),
        });
        Ok(self)
    }
    pub(super) fn unit_food_amount(
        &self,
        definition: &pcx_sim::world::Definition,
        column: &str,
    ) -> Result<i32, String> {
        let marker = self
            .players
            .as_ref()
            .and_then(|p| p.resources.as_ref())
            .map(|r| r.rules.food_marker_default);
        crate::player_unit_cost::amount_with_marker(definition, column, marker)
    }

    #[cfg(test)]
    pub(crate) fn test_live_food(&self, owner: HandleId, column: &str) -> Result<i32, Error> {
        self.live_food(owner, column)
    }

    pub(super) fn live_food(&self, owner: HandleId, column: &str) -> Result<i32, Error> {
        self.executed_units()
            .filter(|(id, u)| {
                u.owner == owner
                    && (column != "fused" || !self.unit_food_disabled(*id))
                    && u.illusion.is_none()
                    && u.construction.is_none()
                    && u.combat.as_ref().is_none_or(|c| !c.dead)
                    && u.vitals.is_none_or(|v| v.life > 0.0)
            })
            .try_fold(
                if column == "fused" {
                    self.pending_training_food(owner)?
                } else {
                    0
                },
                |total, (id, u)| {
                    let pending = self
                        .pending_upgrade_food_kind(id, column)
                        .map(|kind| self.resolve_form_definition(kind))
                        .transpose()?;
                    let definition = pending.as_ref().unwrap_or(&u.definition);
                    let value = self.unit_food_amount(definition, column).map_err(|s| {
                        self.inner.error(GET_PLAYER_STATE, Failure::UnitActivity(s))
                    })?;
                    total.checked_add(value).ok_or_else(|| {
                        self.inner
                            .error(GET_PLAYER_STATE, Failure::PlayerState("unit food overflow"))
                    })
                },
            )
    }
    /// Returns the stored assignment and the effective value that `GetPlayerState` observes.
    fn resource_assignment(
        &self,
        at: usize,
        state: i32,
        value: i32,
    ) -> Result<Option<(i32, i32)>, Error> {
        let Some(players) = &self.players else {
            return Ok(None);
        };
        let Some(resources) = &players.resources else {
            return Ok(None);
        };
        let index = resources
            .states
            .iter()
            .position(|s| *s == state)
            .or_else(|| (resources.hero_tokens == Some(state)).then_some(7));
        let Some(index) = index else {
            return Ok(None);
        };
        let live = if matches!(index, 2 | 3) {
            Some(self.live_food(
                players.rows[at].identity,
                if index == 2 { "fused" } else { "fmade" },
            )?)
        } else {
            None
        };
        let stored = match index {
            0 | 1 => resources.rules.money(value),
            2 | 3 => value
                .checked_sub(live.expect("food has live total"))
                .ok_or_else(|| {
                    self.inner.error(
                        SET_PLAYER_STATE,
                        Failure::PlayerState("food assignment overflow"),
                    )
                })?,
            5 | 6 => resources.rules.gathered(value),
            _ => value,
        };
        let visible = match live {
            Some(live) => stored.checked_add(live).ok_or_else(|| {
                self.inner.error(
                    SET_PLAYER_STATE,
                    Failure::PlayerState("effective food overflow"),
                )
            })?,
            None => stored,
        };
        Ok(Some((stored, visible)))
    }
    fn resource_value(&self, at: usize, state: i32) -> Result<Option<i32>, Error> {
        let players = self.players.as_ref().expect("admitted players");
        let Some(resources) = &players.resources else {
            return Ok(None);
        };
        let index = resources
            .states
            .iter()
            .position(|s| *s == state)
            .or_else(|| (resources.hero_tokens == Some(state)).then_some(7));
        let Some(index) = index else {
            return Ok(None);
        };
        let player = &players.rows[at];
        let assigned = resources
            .values
            .iter()
            .find(|(p, s, _)| *p == player.number && *s == state)
            .map(|(_, _, v)| *v);
        let value = if let Some(value) = assigned {
            value
        } else if index == 4 {
            let version = self
                .startup_version
                .map(|id| self.inner.symbolic_value(id, "version"))
                .transpose()
                .map_err(|e| self.inner.error(GET_PLAYER_STATE, e.failure))?;
            resources.rules.food_ceiling(version).ok_or_else(|| {
                self.inner.error(
                    GET_PLAYER_STATE,
                    Failure::PlayerState("food ceiling requires the selected startup version"),
                )
            })?
        } else if index < 2 {
            resources.rules.initial / resources.rules.money_scale
        } else if matches!(index, 5 | 6) {
            resources.rules.gathered_value(resources.rules.initial)
        } else {
            resources.rules.initial
        };
        let value = if matches!(index, 2 | 3) {
            value
                .checked_add(
                    self.live_food(player.identity, if index == 2 { "fused" } else { "fmade" })?,
                )
                .ok_or_else(|| {
                    self.inner.error(
                        GET_PLAYER_STATE,
                        Failure::PlayerState("effective food overflow"),
                    )
                })?
        } else {
            value
        };
        if index == 3 {
            let ceiling = self
                .resource_value(at, resources.states[4])?
                .expect("ceiling");
            Ok(Some(value.min(ceiling)))
        } else {
            Ok(Some(value))
        }
    }
    /// Effective source resource counters for the selected owned player; absent admission stays unknown.
    pub fn player_resource_value(
        &self,
        player: HandleId,
        source_global: &str,
    ) -> Result<Option<i32>, Error> {
        let at = self.player_index(&Value::Handle(player), GET_PLAYER_STATE)?;
        if !RESOURCE_GLOBALS.contains(&source_global)
            && source_global != "PLAYER_STATE_RESOURCE_HERO_TOKENS"
        {
            return Err(self.inner.error(
                GET_PLAYER_STATE,
                Failure::PlayerState("unsupported resource setting"),
            ));
        }
        let state = self.source_constant_enumerand(source_global, "playerstate")?;
        self.resource_value(at, state)
    }
    /// Read catalog quantities without creating a unit or player identity.
    pub(crate) fn ai_unit_amount(
        &self,
        player: HandleId,
        rawcode: i32,
        column: &str,
    ) -> Result<i32, Error> {
        let name = match column {
            "goldcost" => "GetUnitGoldCost",
            "lumbercost" => "GetUnitWoodCost",
            "bldtm" => "GetUnitBuildTime",
            _ => {
                return Err(self.inner.error(
                    "campaign unit query",
                    Failure::PlayerState("unknown unit quantity column"),
                ));
            }
        };
        let fail = |why| self.inner.error(name, Failure::PlayerState(why));
        let at = self.player_index(&Value::Handle(player), name)?;
        let resources = self
            .players
            .as_ref()
            .and_then(|p| p.resources.as_ref())
            .ok_or_else(|| fail("player resources not admitted"))?;
        let policy = resources
            .rules
            .unit_cost
            .as_ref()
            .map_err(|_| fail("selected unit cost policy unsupported"))?;
        if column != "bldtm" {
            let tokens = self
                .resource_value(
                    at,
                    resources
                        .hero_tokens
                        .ok_or_else(|| fail("hero token source state missing"))?,
                )?
                .ok_or_else(|| fail("hero tokens not admitted"))?;
            if policy.zero_cost(rawcode, tokens) {
                return Ok(0);
            }
        }
        let requested = rawcode.to_be_bytes();
        let definition = match self
            .unit_catalog()
            .map_err(|e| self.inner.error(name, e.failure))?
            .resolve(requested)
        {
            Ok(value) => value,
            Err(
                pcx_sim::world::ResolutionProblem::MissingRawcode(_)
                | pcx_sim::world::ResolutionProblem::InvalidRawcode,
            ) => return Ok(0),
            Err(problem) => {
                return Err(self.inner.error(
                    name,
                    Failure::UnitCatalog {
                        requested,
                        problem: Box::new(problem),
                    },
                ));
            }
        };
        if definition.rawcode != requested {
            return Err(fail("unit quantity catalog resolved another rawcode"));
        }
        if column == "bldtm" && policy.is_hero(rawcode) {
            // shortcut: owned hero timing needs revival state; add its source-derived formula when revival is supported.
            if self
                .executed_units()
                .any(|(_, unit)| unit.owner == player && unit.definition.rawcode == requested)
            {
                return Err(fail(
                    "owned hero revival build-time context is not admitted",
                ));
            }
            return Ok(0);
        }
        crate::player_unit_cost::amount(&definition, column)
            .map_err(|_| fail("unit quantity definition unsupported"))
    }
    /// Effective value of one admitted player state, used by state-change events.
    pub fn player_state_value(
        &self,
        player: HandleId,
        state: HandleId,
    ) -> Result<Option<i32>, Error> {
        let at = self.player_index(&Value::Handle(player), "GetEventPlayerState")?;
        let state = self
            .inner
            .symbolic_value(state, PLAYER_STATE_KIND)
            .map_err(|e| self.inner.error("GetEventPlayerState", e.failure))?;
        self.resource_value(at, state)
    }
    /// Source-selected upkeep localization binding for an effective participant.
    /// Observer/watch-target presentation is not projected by this API.
    pub fn player_upkeep_label(
        &self,
        player: HandleId,
    ) -> Result<Option<crate::player_resources::UpkeepLabel>, String> {
        let at = self
            .player_index(&Value::Handle(player), GET_PLAYER_STATE)
            .map_err(|e| e.to_string())?;
        let Some(resources) = self.players.as_ref().and_then(|p| p.resources.as_ref()) else {
            return Ok(None);
        };
        if let Some(state) = resources.rules.upkeep_food_state()
            && resources.states[2] != state
        {
            return Err("upkeep food state disagrees with selected source enum".into());
        }
        let Some(food) = self
            .resource_value(at, resources.states[2])
            .map_err(|e| e.to_string())?
        else {
            return Ok(None);
        };
        let version = self
            .startup_version
            .map(|id| self.inner.symbolic_value(id, "version"))
            .transpose()
            .map_err(|e| e.to_string())?;
        resources.rules.upkeep_label(food, version).map(Some)
    }
    fn get_player_state(&self, args: &[Value]) -> Result<Value, Error> {
        let [player, Value::Handle(setting)] = args else {
            return Err(self.inner.error(GET_PLAYER_STATE, Failure::PlayerArguments));
        };
        let at = self.player_index(player, GET_PLAYER_STATE)?;
        let state = self
            .inner
            .symbolic_value(*setting, PLAYER_STATE_KIND)
            .map_err(|e| self.inner.error(GET_PLAYER_STATE, e.failure))?;
        self.resource_value(at, state)?
            .map(Value::Int)
            .ok_or_else(|| {
                self.inner.error(
                    GET_PLAYER_STATE,
                    Failure::PlayerState("effective player state is unsupported"),
                )
            })
    }
    pub fn player_slots(&self) -> Option<usize> {
        self.players.as_ref().map(|p| p.slots)
    }
    /// Existing `Player` identity for a source slot, if that call has already run.
    pub(super) fn materialized_player_ids(&self) -> Vec<HandleId> {
        self.players
            .as_ref()
            .map(|players| players.rows.iter().map(|row| row.identity).collect())
            .unwrap_or_default()
    }

    pub fn player_identity(&self, number: i32) -> Option<HandleId> {
        self.players.as_ref().and_then(|players| {
            players
                .rows
                .iter()
                .find(|row| row.number == number)
                .map(|row| row.identity)
        })
    }
    pub fn player_context(&self) -> Option<&Arc<ParsedMapContext>> {
        self.players.as_ref().map(|p| p.source.context())
    }
    /// Select this client's source slot without changing participation or controller setup.
    /// The normal `Player` path creates its canonical identity lazily on the first query.
    pub fn admit_local_player(
        &mut self,
        context: &Arc<ParsedMapContext>,
        number: i32,
    ) -> Result<(), Error> {
        let name = "GetLocalPlayer";
        let fail = |reason| self.inner.error(name, reason);
        if self
            .player_context()
            .is_none_or(|selected| !Arc::ptr_eq(selected, context))
        {
            return Err(fail(Failure::PlayerState(
                "local player map context is not admitted",
            )));
        }
        Self::contract(&self.inner, name, &[], "player", true, Some("player"))?;
        let natives = self.inner.program.natives();
        let source = &natives
            .get("Player")
            .ok_or_else(|| fail(Failure::Signature))?
            .source;
        if &natives.get(name).expect("checked contract").source != source {
            return Err(fail(Failure::Source));
        }
        let mut kind = "player";
        for _ in 0..=self.inner.program.types().count() {
            if kind == "handle" {
                break;
            }
            let ty = self
                .inner
                .program
                .types()
                .find(|ty| ty.name == kind)
                .ok_or_else(|| fail(Failure::Signature))?;
            if &ty.source != source {
                return Err(fail(Failure::Source));
            }
            kind = &ty.parent;
        }
        if kind != "handle" {
            return Err(fail(Failure::Signature));
        }
        if usize::try_from(number)
            .ok()
            .is_none_or(|n| n >= self.players.as_ref().expect("checked context").slots)
        {
            return Err(fail(Failure::OutsideDomain(number)));
        }
        self.players.as_mut().expect("checked context").local_player = Some(number);
        Ok(())
    }
    pub fn local_player_number(&self) -> Option<i32> {
        self.players.as_ref()?.local_player
    }
    pub fn local_player_settings(&self) -> Option<&PlayerSettings> {
        let players = self.players.as_ref()?;
        players
            .rows
            .iter()
            .find(|row| Some(row.number) == players.local_player)
    }
    /// Constant `racepreference` global whose value the local player's executed
    /// `SetPlayerRacePreference` holds, or None while either is unset.
    pub fn local_race_preference_constant(&self) -> Result<Option<String>, Error> {
        const KIND: &str = "racepreference";
        let Some(id) = self
            .local_player_settings()
            .and_then(|row| row.race_preference)
        else {
            return Ok(None);
        };
        let value = self.inner.symbolic_value(id, KIND)?;
        let names: Vec<&str> = self
            .inner
            .program
            .globals()
            .iter()
            .filter(|g| g.is_constant && !g.array && g.ty.kind.name() == KIND)
            .map(|g| g.name.as_str())
            .filter(|name| self.source_constant_enumerand(name, KIND).ok() == Some(value))
            .collect();
        match names.as_slice() {
            [name] => Ok(Some((*name).to_string())),
            _ => Err(self.inner.error(
                "SetPlayerRacePreference",
                Failure::UnitState("race preference is not one selected constant"),
            )),
        }
    }
    pub fn player_settings(&self, identity: HandleId) -> Result<&PlayerSettings, Error> {
        let at = self.player_index(&Value::Handle(identity), "players")?;
        self.players
            .as_ref()
            .and_then(|p| p.rows.get(at))
            .ok_or_else(|| self.inner.error("players", Failure::Identity))
    }
    /// Applied upgrade level, or retained setter level without a fresh model.
    ///
    /// An admitted fresh upgrade has the model's initial level when unset.
    /// [`TechRead::Absent`] is an unset player or record-only pair, not level 0.
    /// [`TechRead::Unavailable`] means player rows or research admission are
    /// absent. This does not implement `specificonly`.
    pub(super) fn stored_tech_level(&self, number: i32, techid: i32) -> TechRead {
        let Some(players) = &self.players else {
            return TechRead::Unavailable;
        };
        if players.research.is_none() {
            return TechRead::Unavailable;
        }
        let Some(row) = players.rows.iter().find(|row| row.number == number) else {
            return TechRead::Absent;
        };
        if let Some(model) = &players.upgrade_research {
            if !model.active || model.rules.maximum(techid).is_none() {
                return TechRead::Unavailable;
            }
            return TechRead::Level(
                row.research_levels
                    .iter()
                    .find(|(id, _)| *id == techid)
                    .map_or(model.rules.initial, |(_, level)| *level),
            );
        }
        match row
            .tech_researched
            .iter()
            .find(|(stored, _)| *stored == techid)
        {
            Some((_, level)) => TechRead::Level(*level),
            None => TechRead::Absent,
        }
    }
    pub fn start_location_occupied(&self, index: i32) -> Result<bool, Error> {
        let players = self.players.as_ref().ok_or_else(|| {
            self.inner
                .error("players", Failure::PlayerState("not admitted"))
        })?;
        if !self
            .config
            .as_ref()
            .is_some_and(|c| c.start_locations.iter().any(|p| p.index == index))
        {
            return Err(self.inner.error(
                "players",
                Failure::PlayerState("start location is undefined"),
            ));
        }
        Ok(players
            .rows
            .iter()
            .any(|row| row.start_is_forced && row.start_location == Some(index)))
    }
    /// `None` is the null `player` value, which JASS accepts for any player parameter.
    fn optional_player_index(&self, value: &Value, name: &str) -> Result<Option<usize>, Error> {
        match value {
            Value::Null => Ok(None),
            _ => self.player_index(value, name).map(Some),
        }
    }
    fn player_index(&self, value: &Value, name: &str) -> Result<usize, Error> {
        let Value::Handle(id) = value else {
            return Err(self.inner.error(name, Failure::PlayerArguments));
        };
        let number = match self
            .inner
            .entry(*id)
            .map_err(|e| self.inner.error(name, e.failure))?
        {
            Entry::Player { number } => *number,
            _ => return Err(self.inner.error(name, Failure::WrongFamily)),
        };
        self.players
            .as_ref()
            .and_then(|p| {
                p.rows
                    .iter()
                    .position(|row| row.number == number && row.identity == *id)
            })
            .ok_or_else(|| self.inner.error(name, Failure::Identity))
    }
    /// Update the effective current slot without retiring the player's identity,
    /// controller or the other explicit startup participation entries.
    pub(super) fn mark_removed_player_slot(
        &mut self,
        player: HandleId,
        left: HandleId,
    ) -> Result<(), Error> {
        let at = self.player_index(&Value::Handle(player), "RemovePlayer")?;
        let fail = |failure| self.inner.error("RemovePlayer", failure);
        let players = self.players.as_mut().expect("validated player row");
        let number = players.rows[at].number;
        let slot = players
            .slot_states
            .as_mut()
            .and_then(|states| states.iter_mut().find(|(n, _)| *n == number))
            .ok_or_else(|| {
                fail(Failure::PlayerState(
                    "current player slot snapshot is not admitted",
                ))
            })?;
        slot.1 = left;
        players.rows[at].slot_state = Some(left);
        Ok(())
    }
    pub(super) fn player_native(
        &mut self,
        name: &str,
        args: &[Value],
    ) -> Option<Result<Value, Error>> {
        self.player_native_with_strings(name, args, None)
    }
    pub(super) fn player_native_with_strings(
        &mut self,
        name: &str,
        args: &[Value],
        strings: Option<&pcx_script::text::NativeStringLookup<'_>>,
    ) -> Option<Result<Value, Error>> {
        let players = self.players.as_ref()?;
        if name == "GetLocalPlayer" {
            let number = players.local_player?;
            return Some(if args.is_empty() {
                self.apply_player_with_strings("Player", &[Value::Int(number)], strings)
                    .map_err(|error| self.inner.error(name, error.failure))
            } else {
                Err(self.inner.error(name, Failure::PlayerArguments))
            });
        }
        if matches!(name, "SetPlayerHandicapXP" | "GetPlayerHandicapXP") {
            players.experience_handicap.as_ref()?;
            return Some(self.experience_handicap_native(name, args));
        }
        if matches!(name, "SetPlayerHandicap" | "GetPlayerHandicap") {
            players.health_handicap.as_ref()?;
            return Some(self.health_handicap_native(name, args));
        }
        if name == GET_PLAYER_STATE {
            players.resources.as_ref()?;
            return Some(self.get_player_state(args));
        }
        if name == SET_PLAYER_STATE {
            players.state_requests.as_ref()?;
            return Some(self.request_player_state(args));
        }
        if name == SET_ALLIANCE {
            players.alliance.as_ref()?;
            return Some(self.set_player_alliance(args));
        }
        if name == GET_ALLIANCE
            && players.alliance.is_some()
            && self.inner.program.natives().get(name).is_some()
            && self.initial_alliance_kind().is_some()
        {
            return Some(self.get_player_alliance(args));
        }
        if matches!(name, "IsPlayerAlly" | "IsPlayerEnemy")
            && players.alliance.is_some()
            && self.inner.program.natives().get(name).is_some()
            && self.initial_alliance_kind().is_some()
        {
            let (static_name, enemy) = if name == "IsPlayerEnemy" {
                ("IsPlayerEnemy", true)
            } else {
                ("IsPlayerAlly", false)
            };
            return Some(self.is_player_ally_or_enemy(static_name, enemy, args));
        }
        if name == "IsPlayerRacePrefSet" && self.inner.program.natives().get(name).is_some() {
            return Some(self.is_player_race_pref_set(args));
        }
        if let Some(&(static_name, _, kind, expected)) = VISIBILITY_QUERY_CONTRACTS
            .iter()
            .find(|&&(entry, ..)| entry == name)
            && self.inner.program.natives().get(name).is_some()
        {
            return Some(self.player_visibility_query(static_name, kind, expected, args));
        }
        if name == "GetPlayerSlotState" {
            players.slot_states.as_ref()?;
            return Some(self.apply_player_with_strings(name, args, strings));
        }
        if name == "GetPlayerTechResearched" {
            if players.current_research.is_none() && players.upgrade_research.is_none() {
                return None;
            }
            return Some(self.current_research_query(name, args));
        }
        if name == "GetPlayerTechCount" {
            if !players.upgrade_research.as_ref()?.count_admitted {
                return None;
            }
            return Some(self.current_research_query(name, args));
        }
        let tech = TECH_CONTRACTS.iter().any(|c| c.0 == name);
        let research = RESEARCH_CONTRACTS.iter().any(|c| c.0 == name);
        if tech {
            players.tech.as_ref()?;
        } else if research {
            players.research.as_ref()?;
        } else if !CONTRACTS.iter().any(|c| c.0 == name) {
            return None;
        }
        if research && players.upgrade_research.is_some() {
            return Some(self.set_researched_with_effects(args));
        }
        Some(self.apply_player_with_strings(name, args, strings))
    }
    fn apply_player(&mut self, name: &str, args: &[Value]) -> Result<Value, Error> {
        self.apply_player_with_strings(name, args, None)
    }
    fn apply_player_with_strings(
        &mut self,
        name: &str,
        args: &[Value],
        strings: Option<&pcx_script::text::NativeStringLookup<'_>>,
    ) -> Result<Value, Error> {
        if name == "Player" {
            let [Value::Int(number)] = args else {
                return Err(self.inner.error(name, Failure::PlayerArguments));
            };
            let fail = |reason| self.inner.error(name, reason);
            let players = self
                .players
                .as_mut()
                .ok_or_else(|| fail(Failure::PlayerState("not admitted")))?;
            if usize::try_from(*number)
                .ok()
                .is_none_or(|n| n >= players.slots)
            {
                return Err(fail(Failure::OutsideDomain(*number)));
            }
            if let Some(row) = players.rows.iter().find(|row| row.number == *number) {
                return Ok(Value::Handle(row.identity));
            }
            players
                .rows
                .try_reserve(1)
                .map_err(|_| fail(Failure::Capacity))?;
            let id = self
                .inner
                .allocate(Entry::Player { number: *number }, name)?;
            players.rows.push(PlayerSettings {
                identity: id,
                number: *number,
                team: None,
                start_location: None,
                start_is_forced: false,
                color: players
                    .default_colors
                    .as_ref()
                    .map(|colors| colors[*number as usize]),
                race_preference: None,
                race_pref_bits: None,
                race_selectable: None,
                controller: None,
                slot_state: players.slot_states.as_ref().and_then(|states| {
                    states
                        .iter()
                        .find(|(n, _)| n == number)
                        .map(|(_, state)| *state)
                }),
                name: None,
                on_score_screen: None,
                tech_max: Vec::new(),
                tech_researched: Vec::new(),
                research_levels: Vec::new(),
                alliances: Vec::new(),
                state_requests: Vec::new(),
                experience_handicap: players
                    .experience_handicap
                    .as_ref()
                    .map(|rules| rules.initial_result()),
                health_handicap: players
                    .health_handicap
                    .as_ref()
                    .map(|rules| rules.null_result()),
            });
            return Ok(Value::Handle(id));
        }
        let Some(player) = args.first() else {
            return Err(self.inner.error(name, Failure::PlayerArguments));
        };
        let at = self.player_index(player, name)?;
        let fail = |reason| self.inner.error(name, reason);
        let players = self
            .players
            .as_mut()
            .ok_or_else(|| fail(Failure::PlayerState("not admitted")))?;
        match (name, &args[1..]) {
            ("GetPlayerId", []) => Ok(Value::Int(players.rows[at].number)),
            ("SetPlayerTeam", [Value::Int(team)]) => {
                if *team < 0 {
                    return Err(fail(Failure::PlayerState("negative team index")));
                }
                players.rows[at].team = Some(*team);
                Ok(Value::Null)
            }
            ("SetPlayerStartLocation" | "ForcePlayerStartLocation", [Value::Int(index)]) => {
                if !self
                    .config
                    .as_ref()
                    .is_some_and(|c| c.start_locations.iter().any(|p| p.index == *index))
                {
                    return Err(fail(Failure::PlayerState("start location is undefined")));
                }
                players.rows[at].start_location = Some(*index);
                if name == "ForcePlayerStartLocation" {
                    players.rows[at].start_is_forced = true;
                }
                Ok(Value::Null)
            }
            (
                "SetPlayerColor" | "SetPlayerRacePreference" | "SetPlayerController",
                [Value::Handle(id)],
            ) => {
                let kind = match name {
                    "SetPlayerColor" => "playercolor",
                    "SetPlayerRacePreference" => "racepreference",
                    _ => "mapcontrol",
                };
                let val = self
                    .inner
                    .symbolic_value(*id, kind)
                    .map_err(|e| fail(e.failure))?;
                match name {
                    "SetPlayerColor" => players.rows[at].color = Some(*id),
                    "SetPlayerRacePreference" => {
                        // Native `0x4a9720`: keep previous bit `0x40`, replace all others.
                        let stored = match players.rows[at].race_pref_bits {
                            Some(old) => ((old ^ val) & 0x40) ^ val,
                            None => val,
                        };
                        players.rows[at].race_preference = Some(*id);
                        players.rows[at].race_pref_bits = Some(stored);
                    }
                    _ => {
                        players.rows[at].controller = Some(*id);
                        self.invalidate_force_enumeration();
                        self.invalidate_startup_player_slots();
                        self.invalidate_startup_controllers();
                    }
                }
                Ok(Value::Null)
            }
            ("SetPlayerRaceSelectable" | "SetPlayerOnScoreScreen", [Value::Bool(value)]) => {
                if name == "SetPlayerRaceSelectable" {
                    players.rows[at].race_selectable = Some(*value);
                } else {
                    players.rows[at].on_score_screen = Some(*value);
                }
                Ok(Value::Null)
            }
            ("SetPlayerName", [Value::Str(text)]) => {
                let text = pcx_script::text::native_map_bytes(text.as_bytes(), strings)
                    .map_err(|why| self.inner.error(name, Failure::ScriptString(why)))?;
                players
                    .rows
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| *i != at)
                    .try_fold(text.len(), |sum, (_, row)| {
                        sum.checked_add(row.name.as_ref().map_or(0, pcx_script::ScriptString::len))
                    })
                    .filter(|&bytes| bytes <= players.budget.name_bytes)
                    .ok_or_else(|| fail(Failure::Budget("player names")))?;
                let mut copy = Vec::new();
                copy.try_reserve_exact(text.len())
                    .map_err(|_| fail(Failure::Capacity))?;
                copy.extend_from_slice(&text);
                players.rows[at].name = Some(copy.into());
                Ok(Value::Null)
            }
            ("GetPlayerTeam", []) => players.rows[at]
                .team
                .map(Value::Int)
                .ok_or_else(|| fail(Failure::PlayerState("team is unset"))),
            ("GetPlayerStartLocation", []) => players.rows[at]
                .start_location
                .map(Value::Int)
                .ok_or_else(|| fail(Failure::PlayerState("start location is unset"))),
            ("GetPlayerColor", []) => players.rows[at]
                .color
                .map(Value::Handle)
                .ok_or_else(|| fail(Failure::PlayerState("color is unset"))),
            ("GetPlayerSelectable", []) => players.rows[at]
                .race_selectable
                .map(Value::Bool)
                .ok_or_else(|| fail(Failure::PlayerState("selectability is unset"))),
            ("GetPlayerSlotState", []) => players.rows[at]
                .slot_state
                .map(Value::Handle)
                .ok_or_else(|| fail(Failure::PlayerState("slot state is unset"))),
            ("GetPlayerController", []) => {
                if let Some(input) = &players.controllers {
                    input
                        .get(players.rows[at].number)
                        .map(Value::Handle)
                        .map_err(fail)
                } else {
                    players.rows[at]
                        .controller
                        .map(Value::Handle)
                        .ok_or_else(|| fail(Failure::PlayerState("controller is unset")))
                }
            }
            ("GetPlayerName", []) => players.rows[at]
                .name
                .as_ref()
                .map(|s| Value::Str(s.clone()))
                .ok_or_else(|| fail(Failure::PlayerState("name is unset"))),
            ("SetPlayerTechMaxAllowed", [Value::Int(techid), Value::Int(maximum)]) => {
                if let Some(limit) = players.rows[at]
                    .tech_max
                    .iter_mut()
                    .find(|(id, _)| *id == *techid)
                {
                    limit.1 = *maximum;
                    return Ok(Value::Null);
                }
                let (records, max_records) = match players.tech.as_ref() {
                    Some(tech) => (tech.records, tech.max_records),
                    None => {
                        return Err(fail(Failure::PlayerState("tech limits are not admitted")));
                    }
                };
                if records >= max_records {
                    return Err(fail(Failure::Budget("player tech limits")));
                }
                players.rows[at]
                    .tech_max
                    .try_reserve(1)
                    .map_err(|_| fail(Failure::Capacity))?;
                players.rows[at].tech_max.push((*techid, *maximum));
                let tech = players
                    .tech
                    .as_mut()
                    .ok_or_else(|| fail(Failure::PlayerState("tech limits are not admitted")))?;
                tech.records += 1;
                Ok(Value::Null)
            }
            ("GetPlayerTechMaxAllowed", [Value::Int(techid)]) => players.rows[at]
                .tech_max
                .iter()
                .find(|(id, _)| *id == *techid)
                .map(|(_, maximum)| Value::Int(*maximum))
                .ok_or_else(|| fail(Failure::PlayerState("tech max is unset"))),
            ("SetPlayerTechResearched", [Value::Int(techid), Value::Int(level)]) => {
                let applied = if let Some(model) = &players.upgrade_research {
                    if !model.active {
                        return Err(fail(Failure::PlayerState(
                            "upgrade research is invalidated",
                        )));
                    }
                    let current = players.rows[at]
                        .research_levels
                        .iter()
                        .find(|(id, _)| id == techid)
                        .map_or(model.rules.initial, |(_, level)| *level);
                    // An id with no upgrade row keeps only its requested level in the stored list:
                    // the shipped Human05 sets `'Rump'`, which no selected table defines.
                    model.rules.target(*techid, current, *level)
                } else {
                    None
                };
                let stored = players.rows[at]
                    .tech_researched
                    .iter()
                    .position(|(id, _)| id == techid);
                let effective = players.rows[at]
                    .research_levels
                    .iter()
                    .position(|(id, _)| id == techid);
                if stored.is_none() {
                    let (records, max_records) = match players.research.as_ref() {
                        Some(research) => (research.records, research.max_records),
                        None => {
                            return Err(fail(Failure::PlayerState(
                                "tech research is not admitted",
                            )));
                        }
                    };
                    if effective.is_none() && records >= max_records {
                        return Err(fail(Failure::Budget("player tech research")));
                    }
                    players.rows[at]
                        .tech_researched
                        .try_reserve(1)
                        .map_err(|_| fail(Failure::Capacity))?;
                    if applied.is_some() && effective.is_none() {
                        players.rows[at]
                            .research_levels
                            .try_reserve(1)
                            .map_err(|_| fail(Failure::Capacity))?;
                    }
                }
                if let Some(stored) = stored {
                    players.rows[at].tech_researched[stored].1 = *level;
                } else {
                    players.rows[at].tech_researched.push((*techid, *level));
                    if effective.is_none() {
                        let research = players.research.as_mut().ok_or_else(|| {
                            fail(Failure::PlayerState("tech research is not admitted"))
                        })?;
                        research.records += 1;
                    }
                }
                if let Some(applied) = applied {
                    if let Some(effective) = effective {
                        players.rows[at].research_levels[effective].1 = applied;
                    } else {
                        players.rows[at].research_levels.push((*techid, applied));
                    }
                }
                let number = players.rows[at].number;
                if let Some(entries) = players.current_research.as_mut() {
                    entries.retain(|entry| entry.player_number != number);
                }
                Ok(Value::Null)
            }
            _ => Err(fail(Failure::PlayerArguments)),
        }
    }
}

const TECH_CONTRACTS: &[(&str, &[&str], &str, bool)] = &[
    (
        "SetPlayerTechMaxAllowed",
        &["player", "integer", "integer"],
        "nothing",
        true,
    ),
    (
        "GetPlayerTechMaxAllowed",
        &["player", "integer"],
        "integer",
        true,
    ),
];

const RESEARCH_CONTRACTS: &[(&str, &[&str], &str, bool)] = &[(
    "SetPlayerTechResearched",
    &["player", "integer", "integer"],
    "nothing",
    true,
)];

#[path = "player_slots_host.rs"]
mod slots;

#[path = "player_controllers_host.rs"]
mod controllers;

#[path = "player_current_research_host.rs"]
mod current_research;

#[path = "unit_upgrade_effects_host.rs"]
mod upgrade_effects;
pub use current_research::ResearchObservation;

#[path = "player_handicap_host.rs"]
mod handicap;

impl ObjectHost {
    /// Gold of an admitted player, or `None` when resource state is not admitted.
    pub(crate) fn owner_gold(&self, player: HandleId) -> Result<Option<i32>, Error> {
        self.player_resource_value(player, "PLAYER_STATE_RESOURCE_GOLD")
    }

    /// Reads and reserves a gold debit without writing it. The row for the owner is found or its
    /// capacity reserved here, and any qualifying player-state change is prepared, so the write
    /// itself only fails if that prepared state change can no longer be committed.
    ///
    /// `pending` events queued alongside the change share one combined reservation;
    /// reserving them separately would only guarantee space for the larger group.
    pub(crate) fn prepare_gold_debit_reserving(
        &mut self,
        player: HandleId,
        price: i32,
        pending: usize,
    ) -> Result<Option<GoldDebit>, Error> {
        let fail = |reason| {
            self.inner
                .error(GET_PLAYER_STATE, Failure::PlayerState(reason))
        };
        if price < 0 {
            return Err(fail("negative gold price"));
        }
        let at = self.player_index(&Value::Handle(player), GET_PLAYER_STATE)?;
        let state = self.source_constant_enumerand("PLAYER_STATE_RESOURCE_GOLD", "playerstate")?;
        let current = self
            .resource_value(at, state)?
            .ok_or_else(|| fail("gold not admitted"))?;
        let next = current
            .checked_sub(price)
            .ok_or_else(|| fail("gold debit overflow"))?;
        if next < 0 {
            return Ok(None);
        }
        let players = self.players.as_mut().ok_or_else(|| fail("not admitted"))?;
        let number = players.rows[at].number;
        let resources = players
            .resources
            .as_mut()
            .ok_or_else(|| fail("resources not admitted"))?;
        let index = resources
            .values
            .iter()
            .position(|(p, s, _)| *p == number && *s == state);
        if index.is_none() {
            resources
                .values
                .try_reserve(1)
                .map_err(|_| fail("resource row capacity"))?;
        }
        let change = self.prepare_player_state_change_reserving(player, state, next, pending)?;
        Ok(Some(GoldDebit {
            number,
            state,
            index,
            next,
            change,
        }))
    }

    /// Writes a prepared debit and commits the reserved player-state change.
    /// All fallible work happened while preparing, so this write cannot fail.
    pub(crate) fn apply_gold_debit(&mut self, debit: GoldDebit) {
        let players = self
            .players
            .as_mut()
            .expect("prepared debit implies admitted players");
        let resources = players
            .resources
            .as_mut()
            .expect("prepared debit implies admitted resources");
        match debit.index {
            Some(index) => resources.values[index].2 = debit.next,
            None => resources
                .values
                .push((debit.number, debit.state, debit.next)),
        }
        if let Some(change) = debit.change {
            self.commit_player_state_change(change);
        }
    }
}

const GET_PLAYER_STATE_FOR_CREDIT: &str = "GetPlayerState";

impl ObjectHost {
    /// Reads and reserves the lumber bank and gathered counter credit without
    /// writing either. Both rows and any qualifying player-state events are
    /// prepared before the caller mutates tree or carry state, so the commit
    /// cannot fail after those writes.
    pub(crate) fn prepare_lumber_credit_reserving(
        &mut self,
        player: HandleId,
        amount: i32,
        pending: usize,
    ) -> Result<ResourceCredit, Error> {
        self.prepare_harvest_credit_reserving(player, amount, pending, false)
    }

    pub(crate) fn prepare_gold_credit_reserving(
        &mut self,
        player: HandleId,
        amount: i32,
        pending: usize,
    ) -> Result<ResourceCredit, Error> {
        self.prepare_harvest_credit_reserving(player, amount, pending, true)
    }

    fn prepare_harvest_credit_reserving(
        &mut self,
        player: HandleId,
        amount: i32,
        pending: usize,
        gold: bool,
    ) -> Result<ResourceCredit, Error> {
        let fail = |reason| {
            self.inner
                .error(GET_PLAYER_STATE_FOR_CREDIT, Failure::PlayerState(reason))
        };
        if amount <= 0 {
            return Err(fail("harvest credit must be positive"));
        }
        let at = self.player_index(&Value::Handle(player), GET_PLAYER_STATE_FOR_CREDIT)?;
        let (bank_name, gathered_name) = if gold {
            ("PLAYER_STATE_RESOURCE_GOLD", "PLAYER_STATE_GOLD_GATHERED")
        } else {
            (
                "PLAYER_STATE_RESOURCE_LUMBER",
                "PLAYER_STATE_LUMBER_GATHERED",
            )
        };
        let bank_state = self.source_constant_enumerand(bank_name, "playerstate")?;
        let gathered_state = self.source_constant_enumerand(gathered_name, "playerstate")?;
        let bank_current = self
            .resource_value(at, bank_state)?
            .ok_or_else(|| fail("harvest bank not admitted"))?;
        let gathered_current = self
            .resource_value(at, gathered_state)?
            .ok_or_else(|| fail("gathered harvest counter not admitted"))?;
        let bank_visible = bank_current
            .checked_add(amount)
            .ok_or_else(|| fail("harvest credit overflow"))?;
        let gathered_visible = gathered_current
            .checked_add(amount)
            .ok_or_else(|| fail("gathered harvest counter overflow"))?;
        let (bank_next, bank_visible) = self
            .resource_assignment(at, bank_state, bank_visible)?
            .ok_or_else(|| fail("harvest bank not admitted"))?;
        let (gathered_next, gathered_visible) = self
            .resource_assignment(at, gathered_state, gathered_visible)?
            .ok_or_else(|| fail("gathered harvest counter not admitted"))?;
        let players = self.players.as_ref().ok_or_else(|| fail("not admitted"))?;
        let resources = players
            .resources
            .as_ref()
            .ok_or_else(|| fail("resources not admitted"))?;
        let number = players.rows[at].number;
        let missing = [bank_state, gathered_state]
            .iter()
            .filter(|state| {
                !resources
                    .values
                    .iter()
                    .any(|(owner, stored, _)| *owner == number && stored == *state)
            })
            .count();
        if missing > 0 {
            let players = self.players.as_mut().ok_or_else(|| fail("not admitted"))?;
            players
                .resources
                .as_mut()
                .expect("resources admitted")
                .values
                .try_reserve(missing)
                .map_err(|_| fail("resource row capacity"))?;
        }
        let changes = self.prepare_player_state_changes_reserving(
            player,
            [
                (bank_state, bank_visible),
                (gathered_state, gathered_visible),
            ],
            pending,
        )?;
        let players = self
            .players
            .as_ref()
            .expect("prepared credit implies players");
        let resources = players
            .resources
            .as_ref()
            .expect("prepared credit implies resources");
        let row = |state| {
            (
                number,
                state,
                resources
                    .values
                    .iter()
                    .position(|(owner, stored, _)| *owner == number && *stored == state),
            )
        };
        let (bank_number, bank_state, bank_index) = row(bank_state);
        let (gathered_number, gathered_state, gathered_index) = row(gathered_state);
        Ok(ResourceCredit {
            rows: [
                ResourceRow {
                    number: bank_number,
                    state: bank_state,
                    index: bank_index,
                    next: bank_next,
                },
                ResourceRow {
                    number: gathered_number,
                    state: gathered_state,
                    index: gathered_index,
                    next: gathered_next,
                },
            ],
            changes,
        })
    }

    /// Writes a prepared harvest credit and commits the reserved events.
    pub(crate) fn apply_resource_credit(&mut self, credit: ResourceCredit) {
        let players = self
            .players
            .as_mut()
            .expect("prepared credit implies admitted players");
        let resources = players
            .resources
            .as_mut()
            .expect("prepared credit implies admitted resources");
        for row in credit.rows {
            match row.index {
                Some(index) => resources.values[index].2 = row.next,
                None => resources.values.push((row.number, row.state, row.next)),
            }
        }
        for change in credit.changes.into_iter().flatten() {
            self.commit_player_state_change(change);
        }
    }
}

/// A harvest bank and gathered-counter credit with prepared rows and events.
#[derive(Debug)]
pub(crate) struct ResourceCredit {
    rows: [ResourceRow; 2],
    changes: [Option<PlayerStateChange>; 2],
}

#[derive(Debug, Clone, Copy)]
struct ResourceRow {
    number: i32,
    state: i32,
    index: Option<usize>,
    next: i32,
}

/// A gold debit that has been checked and whose row is ready.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GoldDebit {
    number: i32,
    state: i32,
    index: Option<usize>,
    next: i32,
    change: Option<PlayerStateChange>,
}

pub(super) struct TrainingDebit {
    resources: ResourceCredit,
    food: Option<PlayerStateChange>,
}

impl TrainingDebit {
    pub(super) fn changes(&self) -> [Option<&PlayerStateChange>; 3] {
        [
            self.resources.changes[0].as_ref(),
            self.resources.changes[1].as_ref(),
            self.food.as_ref(),
        ]
    }
}

impl ObjectHost {
    #[cfg(test)]
    pub(crate) fn construction_test_horizon(&mut self, value: i32) {
        let mut rules = self.admitted_construction_rules().unwrap().clone();
        rules.assistant_reconfigure_horizon = value;
        let resources = self.players.as_mut().unwrap().resources.as_mut().unwrap();
        resources.rules = resources.rules.clone().with_construction_rules(Ok(rules));
    }
    #[cfg(test)]
    pub(crate) fn construction_test_new_resource_projection(&mut self, owner: HandleId) {
        let prior = self
            .prepare_training_change(owner, [9, 9], 0, 0)
            .unwrap()
            .unwrap();
        assert!(prior.resources.rows.iter().all(|row| row.index.is_none()));
        let debit = self
            .prepare_construction_debit_after(owner, [3, 3], Some(&prior))
            .unwrap()
            .unwrap();
        self.commit_training_debit(prior);
        self.apply_resource_credit(debit);
    }

    pub(super) fn construction_debit_bank(
        &self,
        owner: HandleId,
        prior: Option<&TrainingDebit>,
    ) -> Result<[i32; 2], Error> {
        let at = self.player_index(&Value::Handle(owner), "construction resources")?;
        let number = self.players.as_ref().expect("checked players").rows[at].number;
        let mut bank = [0; 2];
        for (i, name) in ["PLAYER_STATE_RESOURCE_GOLD", "PLAYER_STATE_RESOURCE_LUMBER"]
            .into_iter()
            .enumerate()
        {
            let state = self.source_constant_enumerand(name, "playerstate")?;
            bank[i] = prior
                .and_then(|prior| {
                    prior
                        .resources
                        .rows
                        .iter()
                        .find(|row| row.number == number && row.state == state)
                        .map(|row| row.next)
                })
                .or(self.resource_value(at, state)?)
                .ok_or_else(|| {
                    self.inner.error(
                        "construction resources",
                        Failure::PlayerState("assistant resources not admitted"),
                    )
                })?;
        }
        Ok(bank)
    }

    /// Prepare against the preceding refund, which must commit before this credit
    /// without an intervening money mutation. Food belongs to that earlier plan.
    pub(super) fn prepare_construction_debit_after(
        &mut self,
        owner: HandleId,
        charges: [i32; 2],
        prior: Option<&TrainingDebit>,
    ) -> Result<Option<ResourceCredit>, Error> {
        let fail = |why| {
            self.inner
                .error("construction resources", Failure::PlayerState(why))
        };
        let at = self.player_index(&Value::Handle(owner), "construction resources")?;
        let number = self.players.as_ref().expect("checked players").rows[at].number;
        let bank = self.construction_debit_bank(owner, prior)?;
        let [gold, wood] = ["PLAYER_STATE_RESOURCE_GOLD", "PLAYER_STATE_RESOURCE_LUMBER"]
            .map(|name| self.source_constant_enumerand(name, "playerstate"));
        let states = [gold?, wood?];
        let resources = self
            .players
            .as_ref()
            .and_then(|p| p.resources.as_ref())
            .ok_or_else(|| fail("resources not admitted"))?;
        let mut rows = [ResourceRow {
            number,
            state: states[0],
            index: None,
            next: 0,
        }; 2];
        for i in 0..2 {
            if charges[i] < 0 {
                return Err(fail("negative construction debit"));
            }
            let next = bank[i]
                .checked_sub(charges[i])
                .ok_or_else(|| fail("construction debit overflow"))?;
            if next < 0 {
                return Ok(None);
            }
            let index = resources
                .values
                .iter()
                .position(|(p, s, _)| *p == number && *s == states[i]);
            let projected = prior.and_then(|prior| {
                prior
                    .resources
                    .rows
                    .iter()
                    .enumerate()
                    .find(|(_, row)| row.number == number && row.state == states[i])
                    .map(|(slot, row)| {
                        row.index.unwrap_or(
                            resources.values.len()
                                + prior.resources.rows[..slot]
                                    .iter()
                                    .filter(|r| r.index.is_none())
                                    .count(),
                        )
                    })
            });
            rows[i] = ResourceRow {
                number,
                state: states[i],
                index: index.or(projected),
                next: resources.rules.money(next),
            };
        }
        let reserve = rows.iter().filter(|row| row.index.is_none()).count()
            + prior.map_or(0, |prior| {
                prior
                    .resources
                    .rows
                    .iter()
                    .filter(|row| row.index.is_none())
                    .count()
            });
        self.players
            .as_mut()
            .expect("checked players")
            .resources
            .as_mut()
            .expect("checked resources")
            .values
            .try_reserve(reserve)
            .map_err(|_| {
                self.inner
                    .error("construction resources", Failure::Capacity)
            })?;
        let changes = prior.map(TrainingDebit::changes).unwrap_or([None; 3]);
        let pending = changes
            .iter()
            .flatten()
            .map(|change| change.event_count())
            .sum();
        let changes = self.prepare_player_state_changes_after_reserving(
            owner,
            [(states[0], rows[0].next), (states[1], rows[1].next)],
            pending,
            &changes,
        )?;
        Ok(Some(ResourceCredit { rows, changes }))
    }

    pub(super) fn training_limit_allows(&self, owner: HandleId, kind: i32) -> Result<bool, Error> {
        let at = self.player_index(&Value::Handle(owner), "FillGuardPosts")?;
        let maximum = self.players.as_ref().expect("admitted player").rows[at]
            .tech_max
            .iter()
            .find(|(id, _)| *id == kind)
            .map(|(_, maximum)| *maximum);
        let Some(maximum) = maximum else {
            return Ok(true);
        };
        if maximum < 0 {
            return Err(self.inner.error(
                "FillGuardPosts",
                Failure::PlayerState("negative production limit is not admitted"),
            ));
        }
        let count = self
            .ai_player_unit_type_count(Some(owner), kind)?
            .checked_add(self.pending_construction_count(owner, kind)?)
            .ok_or_else(|| {
                self.inner.error(
                    "production limit",
                    Failure::PlayerState("production count overflow"),
                )
            })?;
        Ok(count < maximum)
    }

    pub(super) fn require_ordinary_training(&self, kind: i32) -> Result<(), Error> {
        let fail = |why| {
            self.inner
                .error("training queue", Failure::UnitActivity(why))
        };
        let rules = &self
            .players
            .as_ref()
            .and_then(|p| p.resources.as_ref())
            .ok_or_else(|| fail("training resources not admitted".into()))?
            .rules;
        let policy = rules.unit_cost.as_ref().map_err(|why| fail(why.clone()))?;
        if policy.is_hero(kind) {
            return Err(fail(
                "hero training and token transitions are not admitted".into(),
            ));
        }
        Ok(())
    }

    pub(super) fn admitted_ai_production_max(&self) -> Result<i32, Error> {
        let fail = |why: String| self.inner.error("SetProduce", Failure::UnitActivity(why));
        let rules = &self
            .players
            .as_ref()
            .and_then(|p| p.resources.as_ref())
            .ok_or_else(|| fail("AI production resources are not admitted".into()))?
            .rules;
        let training = rules.training_rules().map_err(|e| fail(e.into()))?;
        let production = training
            .ai_production
            .as_ref()
            .map_err(|e| fail(e.clone()))?;
        if production.image_sha256 != rules.image_sha256 || production.maximum_quantity < 1 {
            return Err(fail(
                "AI production source or quantity bound differs".into(),
            ));
        }
        Ok(production.maximum_quantity)
    }

    pub(super) fn training_queue_slots(&self) -> Result<usize, Error> {
        let fail = |why| {
            self.inner
                .error("IssueImmediateOrderById", Failure::UnitActivity(why))
        };
        let rules = &self
            .players
            .as_ref()
            .and_then(|p| p.resources.as_ref())
            .ok_or_else(|| fail("training resources are not admitted".into()))?
            .rules;
        let training = rules.training_rules().map_err(|e| fail(e.into()))?;
        if training.image_sha256 != rules.image_sha256
            || training.queue_slots == 0
            || training.queue_slots > u32::BITS as usize
        {
            return Err(fail("training source or queue bound differs".into()));
        }
        Ok(training.queue_slots)
    }

    #[cfg(test)]
    pub(crate) fn training_health_fixture(
        &mut self,
        health: crate::player_handicap::HealthRules,
        numeric: crate::script_numeric::NumericPolicy,
    ) {
        let image = *numeric.image_sha256();
        assert_eq!(health.image_sha256(), &image);
        let players = self.players.as_mut().expect("fixture players");
        let resources = &mut players.resources.as_mut().expect("fixture resources").rules;
        resources.image_sha256 = image;
        let training = resources.training.as_mut().expect("fixture training");
        training.image_sha256 = image;
        training
            .ai_production
            .as_mut()
            .expect("fixture production")
            .image_sha256 = image;
        players.health_handicap = Some(health);
        self.numeric = Some(numeric);
    }

    pub(super) fn training_refund(
        &self,
        cost: i32,
        kind: crate::training_rules::RefundKind,
    ) -> Result<i32, Error> {
        self.training_queue_slots()?;
        let rules = &self
            .players
            .as_ref()
            .expect("checked")
            .resources
            .as_ref()
            .expect("checked")
            .rules;
        let numeric = self.numeric.as_ref().ok_or_else(|| {
            self.inner.error(
                "training refund",
                Failure::UnitActivity("source numeric rules are not admitted".into()),
            )
        })?;
        let training = rules.training_rules().expect("checked");
        let refund = training.refund_for(numeric, cost, kind);
        refund.map_err(|why| {
            self.inner
                .error("training refund", Failure::UnitActivity(why))
        })
    }

    pub(super) fn structure_upgrade_policy(
        &self,
    ) -> Result<crate::training_rules::UpgradePolicy, Error> {
        self.training_queue_slots()?;
        self.players
            .as_ref()
            .expect("checked")
            .resources
            .as_ref()
            .expect("checked")
            .rules
            .training_rules()
            .expect("checked")
            .upgrade_policy()
            .map_err(|why| self.inner.error("SetProduce", Failure::UnitActivity(why)))
    }

    pub(super) fn structure_upgrade_costs(
        &self,
        original: &pcx_sim::world::Definition,
        target: [i32; 2],
    ) -> Result<[i32; 2], Error> {
        self.training_queue_slots()?;
        let fail = |why| self.inner.error("SetProduce", Failure::UnitActivity(why));
        let rules = self
            .players
            .as_ref()
            .expect("checked")
            .resources
            .as_ref()
            .expect("checked")
            .rules
            .training_rules()
            .expect("checked");
        let original = if rules.upgrade_policy().map_err(fail)?.relative_cost {
            None
        } else {
            let [gold, lumber] = ["goldcost", "lumbercost"].map(|column| {
                crate::player_unit_cost::amount(original, column).map_err(|why| {
                    fail(format!(
                        "upgrade source {:?} {column}: {why}",
                        original.rawcode
                    ))
                })
            });
            Some([gold?, lumber?])
        };
        rules.upgrade_costs(original, target).map_err(fail)
    }

    pub(super) fn prepare_training_debit(
        &mut self,
        owner: HandleId,
        gold: i32,
        lumber: i32,
        food: i32,
        pending: usize,
    ) -> Result<Option<TrainingDebit>, Error> {
        let fail = |why| {
            self.inner
                .error("FillGuardPosts", Failure::PlayerState(why))
        };
        if gold < 0 || lumber < 0 || food < 0 {
            return Err(fail("negative training cost"));
        }
        self.prepare_training_change(owner, [-gold, -lumber], food, pending)
    }

    pub(super) fn prepare_structure_upgrade_payment(
        &mut self,
        owner: HandleId,
        amounts: [i32; 2],
        refund: bool,
        pending: usize,
    ) -> Result<Option<TrainingDebit>, Error> {
        self.training_queue_slots()?;
        let fail = |why| {
            self.inner
                .error("upgrade resources", Failure::PlayerState(why))
        };
        let rules = &self
            .players
            .as_ref()
            .expect("admitted")
            .resources
            .as_ref()
            .expect("admitted")
            .rules;
        if rules.money_scale <= 0 || rules.money_maximum < 0 {
            return Err(fail("upgrade money bounds not admitted"));
        }
        let mut money = [0; 2];
        for (index, name) in ["PLAYER_STATE_RESOURCE_GOLD", "PLAYER_STATE_RESOURCE_LUMBER"]
            .into_iter()
            .enumerate()
        {
            let current = self
                .player_resource_value(owner, name)?
                .ok_or_else(|| fail("upgrade bank not admitted"))?;
            if !refund && current < amounts[index] {
                return Ok(None);
            }
            let delta = if refund {
                amounts[index]
            } else {
                amounts[index]
                    .checked_neg()
                    .ok_or_else(|| fail("upgrade debit overflow"))?
            };
            let next = current
                .checked_add(delta)
                .ok_or_else(|| fail("upgrade bank overflow"))?;
            next.checked_mul(rules.money_scale)
                .ok_or_else(|| fail("upgrade scaled bank overflow"))?;
            money[index] = rules
                .money(next)
                .checked_sub(current)
                .ok_or_else(|| fail("upgrade bank change overflow"))?;
        }
        self.prepare_training_change(owner, money, 0, pending)
    }

    #[cfg(test)]
    pub(crate) fn training_policy_fixture(&mut self, mut training: crate::training_rules::Rules) {
        let resources = self.players.as_mut().unwrap().resources.as_mut().unwrap();
        training.image_sha256 = resources.rules.image_sha256;
        training.ai_production = resources
            .rules
            .training
            .as_ref()
            .unwrap()
            .ai_production
            .clone();
        resources.rules.training = Ok(training);
    }

    #[cfg(test)]
    pub(crate) fn training_owner_health_fixture(&mut self, owner: HandleId, value: f32) {
        let index = self.player_index(&Value::Handle(owner), "fixture").unwrap();
        self.players.as_mut().unwrap().rows[index].health_handicap = Some(value);
    }

    #[cfg(test)]
    pub(crate) fn training_unadmitted_liveness_fixture(&mut self, unit: HandleId) {
        let Entry::Unit { record } = self.inner.entry_mut(unit).unwrap() else {
            panic!("unit")
        };
        record.vitals = None;
        record.combat = None;
    }

    #[cfg(test)]
    pub(crate) fn training_pool_bonus_fixture(&mut self, unit: HandleId, life: f32, mana: f32) {
        let Entry::Unit { record } = self.inner.entry_mut(unit).unwrap() else {
            panic!("unit")
        };
        let pools = record.vitals.as_mut().unwrap();
        pools.max_life += life;
        pools.max_mana += mana;
    }

    #[cfg(test)]
    pub(crate) fn training_clear_numeric_fixture(&mut self) {
        self.numeric = None;
    }

    #[cfg(test)]
    pub(crate) fn training_money_fixture(&mut self, scale: i32, maximum: i32) {
        let rules = &mut self
            .players
            .as_mut()
            .unwrap()
            .resources
            .as_mut()
            .unwrap()
            .rules;
        rules.money_scale = scale;
        rules.money_maximum = maximum;
    }

    pub(super) fn prepare_training_change(
        &mut self,
        owner: HandleId,
        money: [i32; 2],
        food: i32,
        pending: usize,
    ) -> Result<Option<TrainingDebit>, Error> {
        let fail = |why| {
            self.inner
                .error("training resources", Failure::PlayerState(why))
        };
        let at = self.player_index(&Value::Handle(owner), "FillGuardPosts")?;
        let states = [
            "PLAYER_STATE_RESOURCE_GOLD",
            "PLAYER_STATE_RESOURCE_LUMBER",
            "PLAYER_STATE_RESOURCE_FOOD_USED",
        ]
        .map(|name| self.source_constant_enumerand(name, "playerstate"));
        let [gold_state, lumber_state, food_state] = states;
        let states = [gold_state?, lumber_state?, food_state?];
        let mut current = [0; 3];
        for (value, state) in current.iter_mut().zip(states) {
            *value = self
                .resource_value(at, state)?
                .ok_or_else(|| fail("training resources not admitted"))?;
        }
        let cap = self
            .player_resource_value(owner, "PLAYER_STATE_RESOURCE_FOOD_CAP")?
            .ok_or_else(|| fail("food capacity not admitted"))?;
        let used = current[2]
            .checked_add(food)
            .ok_or_else(|| fail("training food overflow"))?;
        let gold = current[0]
            .checked_add(money[0])
            .ok_or_else(|| fail("training gold overflow"))?;
        let lumber = current[1]
            .checked_add(money[1])
            .ok_or_else(|| fail("training lumber overflow"))?;
        if gold < 0 || lumber < 0 || used < 0 || (food > 0 && used > cap) {
            return Ok(None);
        }
        let resources = self
            .players
            .as_ref()
            .and_then(|p| p.resources.as_ref())
            .ok_or_else(|| fail("resources not admitted"))?;
        let next = [
            resources.rules.money(gold),
            resources.rules.money(lumber),
            used,
        ];
        let number = self.players.as_ref().expect("players").rows[at].number;
        let row = |index: usize| ResourceRow {
            number,
            state: states[index],
            next: next[index],
            index: resources
                .values
                .iter()
                .position(|(p, s, _)| *p == number && *s == states[index]),
        };
        let rows = [row(0), row(1)];
        let missing = rows.iter().filter(|r| r.index.is_none()).count();
        self.players
            .as_mut()
            .expect("players")
            .resources
            .as_mut()
            .expect("resources")
            .values
            .try_reserve(missing)
            .map_err(|_| fail("training resource capacity"))?;
        let [gold_change, lumber_change, food_change] = self
            .prepare_player_state_changes_reserving(
                owner,
                [
                    (states[0], next[0]),
                    (states[1], next[1]),
                    (states[2], next[2]),
                ],
                pending,
            )?;
        Ok(Some(TrainingDebit {
            resources: ResourceCredit {
                rows,
                changes: [gold_change, lumber_change],
            },
            food: food_change,
        }))
    }

    pub(super) fn commit_training_debit(&mut self, debit: TrainingDebit) {
        self.apply_resource_credit(debit.resources);
        if let Some(change) = debit.food {
            self.commit_player_state_change(change);
        }
    }
}
