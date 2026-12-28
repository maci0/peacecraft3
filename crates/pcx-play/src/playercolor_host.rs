//! Explicit symbolic contracts and object identities share one session-owned arena.
use pcx_script::ast::{Expr, Literal, TypeKind};
use pcx_script::natives::Native;
use pcx_script::resolve::Program;
use pcx_script::span::Span;
use pcx_script::value::FunctionId;
use pcx_script::{HandleId, Host, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU64;
use std::sync::Arc;
pub const NATIVE: &str = "ConvertPlayerColor";

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Failure {
    #[error("script string source: {0}")]
    ScriptString(String),
    #[error("script random admission or arguments: {0}")]
    RandomSetup(&'static str),
    #[error("script random: {0}")]
    RandomState(#[source] crate::script_random::state::StateError),
    #[error("missing or incompatible native/type declaration")]
    Signature,
    #[error("multiple declaration sources require qualification")]
    Source,
    #[error("unsupported authored initializer {0}")]
    Initializer(String),
    #[error("no source-authored enumerands")]
    EmptyDomain,
    #[error("expected exactly one integer argument")]
    Arguments,
    #[error("arguments do not match the timer native declaration")]
    TimerArguments,
    #[error("timer runtime: {0}")]
    TimerState(&'static str),
    #[error("arguments do not match the group native declaration")]
    GroupArguments,
    #[error("group iteration: {0}")]
    GroupState(&'static str),
    #[error("arguments do not match the map configuration native declaration")]
    ConfigArguments,
    #[error("map configuration: {0}")]
    ConfigState(&'static str),
    #[error("arguments do not match the player native declaration")]
    PlayerArguments,
    #[error("player setup: {0}")]
    PlayerState(&'static str),
    #[error("camera setup: {0}")]
    CameraState(&'static str),
    #[error("camera setup object: {0}")]
    CameraSetupObject(&'static str),
    #[error("startup settings: {0}")]
    SettingsState(&'static str),
    #[error("game cache: {0}")]
    GameCache(String),
    #[error("campaign progress: {0}")]
    CampaignProgress(String),
    #[error("campaign presentation: {0}")]
    Presentation(&'static str),
    #[error("script text messages: {0}")]
    Message(&'static str),
    #[error("startup clock: {0}")]
    ClockState(&'static str),
    #[error("native game clock: {0}")]
    GameClock(String),
    #[error("terrain pathing: {0}")]
    TerrainPathing(&'static str),
    #[error("map music selection: {0}")]
    MusicState(&'static str),
    #[error("day/night setup: {0}")]
    DayNightState(&'static str),
    #[error("day/night model is not admitted: {0}")]
    MissingDayNightModel(String),
    #[error("sound setup: {0}")]
    SoundState(&'static str),
    #[error("sound parameter profile {0} is unsupported by the full numeric query")]
    UnsupportedSoundParameterProfile(crate::sound_parameters::Profile),
    #[error("sound label is not admitted: {0}")]
    MissingSoundLabel(String),
    #[error("sound file is not admitted: {0}")]
    MissingSoundFile(String),
    #[error(
        "sound file {0} is absent from every mounted layer; its audio cannot be decoded or measured"
    )]
    AbsentSoundFile(String),
    #[error("sound file source: {0}")]
    SoundSource(String),
    #[error("enumerand {0} is outside this native's admitted source domain")]
    OutsideDomain(i32),
    #[error("unsupported closed integer expression: {0}")]
    Expression(String),
    #[error("{0} policy exceeded")]
    Budget(&'static str),
    #[error("script math: {0}")]
    ScriptMath(crate::script_random::real::MathError),
    #[error("invalid or reserved handle type {0}")]
    Type(String),
    #[error("unknown handle identity")]
    Identity,
    #[error("handle identifies another family")]
    WrongFamily,
    #[error("arguments do not match the quest native declaration")]
    QuestArguments,
    #[error("script dialog: {0}")]
    DialogState(&'static str),
    #[error("script leaderboard: {0}")]
    LeaderboardState(&'static str),
    #[error("quest state: {0}")]
    QuestState(&'static str),
    #[error("rectangle state: {0}")]
    RectState(&'static str),
    #[error("weather: {0}")]
    Weather(&'static str),
    #[error("fog modifier: {0}")]
    FogModifier(String),
    #[error("placed doodad: {0}")]
    Doodad(String),
    #[error("region requests: {0}")]
    RegionState(&'static str),
    #[error("destructable creation: {0}")]
    DestructableState(&'static str),
    #[error("destructable source: {0}")]
    DestructableSource(String),
    #[error("unit creation: {0}")]
    UnitState(&'static str),
    #[error("hero skills: {0}")]
    HeroSkills(String),
    #[error("unit animation: {0}")]
    UnitAnimation(String),
    #[error("unit placement: {0}")]
    UnitPlacement(String),
    #[error("unit activity: {0}")]
    UnitActivity(String),
    #[error("item creation: {0}")]
    ItemState(&'static str),
    #[error("item use: {0}")]
    ItemUse(String),
    #[error("player score: {0}")]
    PlayerScore(String),
    #[error("item catalog {requested:?}: {problem:?}")]
    ItemCatalog {
        requested: [u8; 4],
        problem: Box<pcx_sim::world::ResolutionProblem>,
    },
    #[error("stock configuration: {0}")]
    StockState(&'static str),
    #[error("unit catalog {requested:?}: {problem:?}")]
    UnitCatalog {
        requested: [u8; 4],
        problem: Box<pcx_sim::world::ResolutionProblem>,
    },
    #[error("trigger admission: {0}")]
    TriggerState(&'static str),
    #[error("filter wrapper: {0}")]
    FilterState(&'static str),
    #[error("condition wrapper: {0}")]
    ConditionState(&'static str),
    #[error("force container: {0}")]
    ForceState(&'static str),
    #[error("host identity capacity or allocation exceeded")]
    Capacity,
}
#[derive(Debug, thiserror::Error)]
#[error(
    "{source_context}: {native} at {declaration_source}:{declaration_span:?}, initializer {initializer:?}: {failure}"
)]
pub struct Error {
    pub source_context: String,
    pub native: String,
    pub declaration_source: String,
    pub declaration_span: Span,
    pub initializer: Option<Box<(String, Span)>>,
    pub failure: Failure,
}
fn error(context: &str, name: &str, native: Option<&Native>, failure: Failure) -> Error {
    Error {
        source_context: context.into(),
        native: name.into(),
        declaration_source: native.map_or_else(String::new, |n| n.source.clone()),
        declaration_span: native.map_or(Span::EMPTY, |n| n.span),
        initializer: None,
        failure,
    }
}
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub max_handles: usize,
    /// Supplied-name visits (including duplicates) plus per-contract global visits.
    pub admission_steps: usize,
    pub expression_depth: usize,
    /// Aggregate evaluated AST nodes across all selected source declarations.
    pub expression_work: usize,
}
#[derive(Debug)]
pub struct Conversion {
    pub name: String,
    pub kind: String,
    pub source: String,
    pub span: Span,
    pub domain: BTreeSet<i32>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RemovedUnitTechnology {
    Inactive,
    Completed,
    PendingUpgrade([u8; 4]),
}

#[derive(Debug)]
enum Entry {
    Weather {
        id: [u8; 4],
        bounds: [f32; 4],
        enabled: bool,
        live: bool,
    },
    Location {
        point: Option<[f32; 2]>,
    },
    GameCache {
        filename: String,
        live: bool,
    },
    Force {
        members: Vec<HandleId>,
        live: bool,
    },
    Symbolic {
        kind: String,
        enumerand: i32,
    },
    Object(String),
    Timer {
        live: bool,
        run: Option<objects::timers::Run>,
    },
    Group {
        live: bool,
    },
    Player {
        number: i32,
    },
    Sound {
        resource: usize,
        creation_flags: Option<objects::LabelSoundFlags>,
        properties: objects::SoundProperties,
        parameters: Option<crate::sound_parameters::ParameterKey>,
        duration: Option<i32>,
        fade_in_rate: i32,
        fade_out_rate: i32,
    },
    FileSound {
        binding: crate::file_sounds::FileSoundBinding,
        properties: objects::SoundProperties,
        parameters: Option<crate::sound_parameters::ParameterKey>,
        duration: Option<i32>,
        looping: bool,
        is_3d: bool,
        stop_when_out_of_range: bool,
        fade_in_rate: i32,
        fade_out_rate: i32,
        eax_setting: String,
    },
    Leaderboard {
        live: bool,
    },
    Dialog {
        live: bool,
    },
    DialogButton {
        dialog: HandleId,
        live: bool,
    },
    RegisteredDialogEvent {
        trigger: HandleId,
        dialog: HandleId,
        button: Option<HandleId>,
    },
    Quest {
        live: bool,
    },
    QuestItem {
        live: bool,
    },
    Rect {
        bounds: Option<[f32; 4]>,
    },
    Region {
        additions: Vec<objects::RegionRectRequest>,
    },
    /// A region after `RemoveRegion`; its call-time bounds stay retained for
    /// registration history while membership and new additions refuse.
    RemovedRegion {
        #[allow(dead_code)]
        additions: Vec<objects::RegionRectRequest>,
    },
    RegisteredRegionEvent(objects::RegionEventRegistration),
    CameraSetup {
        fields: Vec<objects::CameraFieldRecord>,
        destination: Option<objects::CameraDestination>,
    },
    Destructable {
        creation: objects::DestructableCreation,
        state: objects::DestructableState,
    },
    Unit {
        record: UnitRecord,
    },
    /// A unit after `RemoveUnit`; its handle stays allocated.
    RemovedUnit {
        owner: HandleId,
        kind: [u8; 4],
        technology: Option<RemovedUnitTechnology>,
        location: Option<(f64, [f32; 2])>,
        /// Game time the removal ran, when a clock was available.
        removed_at: Option<f64>,
        /// Captured constructor/executed amount. `None` means the unit was not
        /// in the `buffType=resource` family, not an authored zero.
        resource_amount: Option<i32>,
        birth: UnitBirth,
    },
    RemovedItem,
    RemovedDestructable,
    /// `None` after `DestroyFogModifier`.
    FogModifier(Option<objects::FogModifier>),
    Item {
        record: objects::ExecutedItem,
    },
    Effect {
        model: String,
        unit: HandleId,
        attach_point: String,
        live: bool,
        /// Game time the effect ends on its own, when its model finishes. `None` runs until destroyed.
        expires_at: Option<f64>,
    },
    /// `None` after `DestroyTimerDialog`.
    TimerDialog(Option<objects::TimerDialog>),
    /// `None` after `DestroyTextTag`.
    TextTag(Option<objects::TextTag>),
    /// `TerrainDeformCrater` handle; `None` if later released.
    TerrainDeform(Option<objects::TerrainDeform>),
    /// Effect created at a copied location point; later moves of the location do not follow.
    PointEffect {
        model: String,
        point: [f32; 2],
        live: bool,
    },
    /// Trigger identity, with no enabled default unless a runtime input supplies it.
    Trigger {
        enabled: Option<bool>,
        eval_count: i32,
        exec_count: i32,
        wait_on_sleeps: bool,
    },
    DeadTrigger,
    DeadBoolExpr,
    DeadTriggerCondition,
    DeadTriggerAction,
    RegisteredTimedEvent {
        trigger: HandleId,
        run: objects::timers::Run,
    },
    /// One `event` handle for a loaded `TriggerRegisterUnitEvent` call.
    RegisteredUnitEvent {
        trigger: HandleId,
        unit: HandleId,
        unitevent: HandleId,
        enumerand: i32,
    },
    RegisteredPlayerUnitEvent(objects::PlayerUnitEventRegistration),
    RegisteredPlayerEvent(objects::PlayerEventRegistration),
    RegisteredPlayerChat(objects::PlayerChatRegistration),
    RegisteredGameEvent {
        trigger: HandleId,
        gameevent: HandleId,
        enumerand: i32,
    },
    RegisteredDeathEvent(objects::DeathEventRegistration),
    RegisteredUnitInRange(objects::UnitInRangeRegistration),
    TriggerCondition(objects::TriggerConditionRegistration),
    /// One retained timer-expiry subscription; no clock or pending firing.
    RegisteredTimerEvent {
        trigger: HandleId,
        timer: HandleId,
    },
    /// One source-bound player-state subscription, with its last observed value.
    RegisteredPlayerStateEvent(objects::PlayerStateEventRegistration),
    /// One source-bound unit-state subscription, with its last observed value.
    RegisteredUnitStateEvent(objects::UnitStateEventRegistration),
    /// One source-bound game-state subscription; no evaluated comparison.
    RegisteredGameStateEvent {
        trigger: HandleId,
        state: HandleId,
        limitop: HandleId,
        limit: f32,
    },
    /// A real or integer global watched by `TriggerRegisterVariableEvent`.
    /// `last` is absent until the first sample, which does not fire.
    RegisteredVariableEvent {
        trigger: HandleId,
        name: String,
        limitop_value: i32,
        limit: f64,
        last: Option<f64>,
    },
    /// One loaded `Filter` callback; its body is not entered during wrapping.
    Filter {
        function: FunctionId,
    },
    /// One loaded `Condition` callback; its body is not entered during wrapping.
    Condition {
        function: FunctionId,
    },
    /// One composite `And`/`Or`/`Not` `boolexpr` node; operands are snapshotted.
    BoolExpr {
        expr: std::sync::Arc<objects::boolexpr_combinators::BoolExpr>,
        depth: u16,
    },
    /// One `triggeraction` handle. The callback is not run at registration.
    TriggerAction {
        trigger: HandleId,
        function: FunctionId,
    },
}
/// Creation state captured when a unit is committed to the arena.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UnitBirth {
    pub game_time: Option<f64>,
    pub position: Option<[f32; 2]>,
}

#[derive(Debug)]
struct UnitRecord {
    unit: Box<objects::ExecutedUnit>,
    birth: UnitBirth,
}

impl std::ops::Deref for UnitRecord {
    type Target = objects::ExecutedUnit;

    fn deref(&self) -> &Self::Target {
        &self.unit
    }
}

impl std::ops::DerefMut for UnitRecord {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.unit
    }
}

pub struct EnumHost {
    program: Arc<Program>,
    source_context: String,
    conversions: BTreeMap<String, Conversion>,
    arena: Vec<Entry>,
    /// Arena positions that hold a unit or an item. An entry never becomes a unit or an item
    /// after it is allocated, so these cover every live one in arena order.
    unit_slots: Vec<usize>,
    item_slots: Vec<usize>,
    /// Arena positions that hold a fog modifier, destroyed or not, in creation order.
    fog_slots: Vec<usize>,
    /// Arena positions that hold a timer or a registered timed event.
    timer_slots: Vec<usize>,
    /// Arena positions that hold a registered region event.
    region_event_slots: Vec<usize>,
    /// Counts mutable accesses to unit records and unit allocations. A superset of every change
    /// to a unit's position, definition, owner, visibility and vitals.
    unit_revision: u64,
    max_handles: usize,
}
pub type ColorHost = EnumHost;
fn below<'a>(program: &'a Program, mut name: &'a str, ancestor: &str) -> bool {
    for _ in 0..=program.types().count() {
        if name == ancestor {
            return true;
        }
        let Some(ty) = program.types().find(|ty| ty.name == name) else {
            return false;
        };
        name = &ty.parent;
    }
    false
}
fn integer(expr: &Expr, depth: usize, work: &mut usize) -> Result<i32, Failure> {
    let child_depth = depth
        .checked_sub(1)
        .ok_or(Failure::Budget("expression depth"))?;
    *work = work
        .checked_sub(1)
        .ok_or(Failure::Budget("expression work"))?;
    let value = match expr {
        Expr::Literal(Literal::Int(value), _) => return Ok(Value::wrap32(value.value)),
        Expr::Group(inner, _) => return integer(inner, child_depth, work),
        Expr::Unary { op, operand, .. } => {
            pcx_script::value::unary(*op, &Value::Int(integer(operand, child_depth, work)?))
                .map_err(|e| Failure::Expression(e.message()))?
        }
        Expr::Binary { op, lhs, rhs, .. } => pcx_script::value::binary(
            *op,
            &Value::Int(integer(lhs, child_depth, work)?),
            &Value::Int(integer(rhs, child_depth, work)?),
        )
        .map_err(|e| Failure::Expression(e.message()))?,
        _ => {
            return Err(Failure::Expression(
                "literal arithmetic only; identifiers and calls are not evaluated".into(),
            ));
        }
    };
    value
        .as_int()
        .ok_or(Failure::Expression("integer result required".into()))
}
impl EnumHost {
    /// Color-only compatibility: depth64 is a project safety policy, never game data.
    /// Source spans bound the work available to this compatibility entry point.
    pub fn checked(
        program: Arc<Program>,
        context: &str,
        max_handles: usize,
    ) -> Result<Self, Error> {
        let native = program.natives().get(NATIVE);
        if native.is_none_or(|n| n.ret.kind.name() != "playercolor") {
            return Err(error(context, NATIVE, native, Failure::Signature));
        }
        let admission_steps = program
            .globals()
            .len()
            .checked_add(1)
            .ok_or_else(|| error(context, NATIVE, native, Failure::Capacity))?;
        let work = program
            .globals()
            .iter()
            .filter_map(|g| g.init.as_ref())
            .try_fold(0usize, |sum, e| {
                sum.checked_add(usize::try_from(e.span().end.checked_sub(e.span().start)?).ok()?)
            })
            .ok_or_else(|| {
                error(
                    context,
                    NATIVE,
                    program.natives().get(NATIVE),
                    Failure::Capacity,
                )
            })?;
        Self::checked_selected(
            program,
            context,
            &[NATIVE],
            Limits {
                max_handles,
                admission_steps,
                expression_depth: 64,
                expression_work: work,
            },
        )
    }
    /// Native names are explicit caller-selected symbolic contracts, never inferred from signature shape.
    /// The Program producer must enforce MapScripts-equivalent unique, non-reserved
    /// source labels before resolution; collapsed labels cannot be authenticated here.
    pub fn checked_selected(
        program: Arc<Program>,
        context: &str,
        names: &[&str],
        limits: Limits,
    ) -> Result<Self, Error> {
        let mut conversions = BTreeMap::new();
        let mut admission_steps = limits.admission_steps;
        for name in names {
            admission_steps = admission_steps.checked_sub(1).ok_or_else(|| {
                error(
                    context,
                    name,
                    program.natives().get(name),
                    Failure::Budget("admission steps"),
                )
            })?;
            if conversions.contains_key(*name) {
                continue;
            }
            let native = program.natives().get(name);
            let fail = |failure| error(context, name, native, failure);
            let n = native.ok_or_else(|| fail(Failure::Signature))?;
            let [parameter] = n.params.as_slice() else {
                return Err(fail(Failure::Signature));
            };
            if !n.is_constant
                || program.function(name).is_some()
                || parameter.ty.kind != TypeKind::Integer
                || parameter.ty.array
                || n.ret.array
                || !matches!(n.ret.kind, TypeKind::Named(_))
                || !below(&program, n.ret.kind.name(), "handle")
            {
                return Err(fail(Failure::Signature));
            }
            if n.also_declared_in
                .iter()
                .any(|(source, _)| source != &n.source)
            {
                return Err(fail(Failure::Source));
            }
            conversions.insert(
                (*name).into(),
                Conversion {
                    name: (*name).into(),
                    kind: n.ret.kind.name().into(),
                    source: n.source.clone(),
                    span: n.span,
                    domain: BTreeSet::new(),
                },
            );
        }
        let mut work = limits.expression_work;
        for conversion in conversions.values_mut() {
            let native = program.natives().get(&conversion.name);
            let fail = |failure| error(context, &conversion.name, native, failure);
            for global in program.globals() {
                admission_steps = admission_steps
                    .checked_sub(1)
                    .ok_or_else(|| fail(Failure::Budget("admission steps")))?;
                if global.source != conversion.source || global.ty.kind.name() != conversion.kind {
                    continue;
                }
                let invalid = |failure| {
                    let mut e = fail(failure);
                    e.initializer = Some(Box::new((global.name.clone(), global.span)));
                    e
                };
                if !global.is_constant || global.array || global.ty.array {
                    return Err(invalid(Failure::Initializer(global.name.clone())));
                }
                let Some(Expr::Call { callee, args, .. }) = &global.init else {
                    return Err(invalid(Failure::Initializer(global.name.clone())));
                };
                let Expr::Ident(name, _) = callee.as_ref() else {
                    return Err(invalid(Failure::Initializer(global.name.clone())));
                };
                // Other named contracts do not widen this native's domain or install themselves.
                if name.as_str() != conversion.name {
                    continue;
                }
                let [arg] = args.as_slice() else {
                    return Err(invalid(Failure::Initializer(global.name.clone())));
                };
                let value = integer(arg, limits.expression_depth, &mut work).map_err(invalid)?;
                if !conversion.domain.contains(&value)
                    && conversion.domain.len() >= limits.max_handles
                {
                    return Err(fail(Failure::Capacity));
                }
                conversion.domain.insert(value);
            }
            if conversion.domain.is_empty() {
                return Err(fail(Failure::EmptyDomain));
            }
        }
        let mut identities = BTreeSet::new();
        for c in conversions.values() {
            for value in &c.domain {
                let key = (&c.kind, *value);
                if !identities.contains(&key) && identities.len() >= limits.max_handles {
                    return Err(error(
                        context,
                        &c.name,
                        program.natives().get(&c.name),
                        Failure::Capacity,
                    ));
                }
                identities.insert(key);
            }
        }
        Ok(Self {
            program,
            source_context: context.into(),
            conversions,
            arena: Vec::new(),
            unit_slots: Vec::new(),
            item_slots: Vec::new(),
            fog_slots: Vec::new(),
            timer_slots: Vec::new(),
            region_event_slots: Vec::new(),
            unit_revision: 0,
            max_handles: limits.max_handles,
        })
    }
    fn error(&self, name: &str, failure: Failure) -> Error {
        error(
            &self.source_context,
            name,
            self.program.natives().get(name),
            failure,
        )
    }
    pub fn into_vm(self) -> pcx_script::OwnedVm<Self> {
        pcx_script::OwnedVm::new_owned(Arc::clone(&self.program), self)
    }
    pub fn conversions(&self) -> impl Iterator<Item = &Conversion> {
        self.conversions.values()
    }
    pub fn conversion(&self, name: &str) -> Option<&Conversion> {
        self.conversions.get(name)
    }
    pub fn domain(&self) -> impl Iterator<Item = i32> + '_ {
        self.conversions
            .get(NATIVE)
            .filter(|c| c.kind == "playercolor")
            .into_iter()
            .flat_map(|c| c.domain.iter().copied())
    }
    /// Total identities issued, including destroyed objects whose tokens cannot be reused.
    pub fn handles(&self) -> usize {
        self.arena.len()
    }
    fn id(&self, index: usize, name: &str) -> Result<HandleId, Error> {
        u64::try_from(index)
            .ok()
            .and_then(|v| v.checked_add(1))
            .and_then(NonZeroU64::new)
            .map(HandleId::new)
            .ok_or_else(|| self.error(name, Failure::Capacity))
    }
    /// Reserve `count` arena slots without issuing identities, for atomic
    /// multi-object admission.
    pub(crate) fn reserve_handles(&mut self, count: usize, name: &str) -> Result<(), Error> {
        let remaining = self
            .max_handles
            .checked_sub(self.arena.len())
            .ok_or_else(|| self.error(name, Failure::Capacity))?;
        if count > remaining {
            return Err(self.error(name, Failure::Capacity));
        }
        self.arena
            .try_reserve(count)
            .map_err(|_| self.error(name, Failure::Capacity))
    }
    fn allocate(&mut self, entry: Entry, name: &str) -> Result<HandleId, Error> {
        if self.arena.len() >= self.max_handles {
            return Err(self.error(name, Failure::Capacity));
        }
        let id = self.id(self.arena.len(), name)?;
        self.arena
            .try_reserve(1)
            .map_err(|_| self.error(name, Failure::Capacity))?;
        let at = self.arena.len();
        match entry {
            Entry::Unit { .. } => {
                self.unit_revision += 1;
                self.unit_slots
                    .try_reserve(1)
                    .map_err(|_| self.error(name, Failure::Capacity))?;
                self.unit_slots.push(at);
            }
            Entry::Item { .. } => {
                self.item_slots
                    .try_reserve(1)
                    .map_err(|_| self.error(name, Failure::Capacity))?;
                self.item_slots.push(at);
            }
            Entry::FogModifier(_) => {
                self.fog_slots
                    .try_reserve(1)
                    .map_err(|_| self.error(name, Failure::Capacity))?;
                self.fog_slots.push(at);
            }
            Entry::Timer { .. } | Entry::RegisteredTimedEvent { .. } => {
                self.timer_slots
                    .try_reserve(1)
                    .map_err(|_| self.error(name, Failure::Capacity))?;
                self.timer_slots.push(at);
            }
            Entry::RegisteredRegionEvent(_) => {
                self.region_event_slots
                    .try_reserve(1)
                    .map_err(|_| self.error(name, Failure::Capacity))?;
                self.region_event_slots.push(at);
            }
            _ => {}
        }
        self.arena.push(entry);
        Ok(id)
    }
    pub fn reserve_identity(&mut self, kind: &str) -> Result<HandleId, Error> {
        if !below(&self.program, kind, "handle")
            || self
                .conversions
                .values()
                .any(|c| below(&self.program, kind, &c.kind))
        {
            return Err(self.error("arena", Failure::Type(kind.into())));
        }
        self.allocate(Entry::Object(kind.into()), "arena")
    }
    fn entry(&self, id: HandleId) -> Result<&Entry, Error> {
        usize::try_from(id.token() - 1)
            .ok()
            .and_then(|i| self.arena.get(i))
            .ok_or_else(|| self.error("arena", Failure::Identity))
    }
    /// The unit record behind `id`, without building an error for other handles.
    fn unit_record(&self, id: HandleId) -> Option<&objects::ExecutedUnit> {
        match self.arena.get(usize::try_from(id.token() - 1).ok()?)? {
            Entry::Unit { record } => Some(record),
            _ => None,
        }
    }
    fn entry_mut(&mut self, id: HandleId) -> Result<&mut Entry, Error> {
        let index =
            usize::try_from(id.token() - 1).map_err(|_| self.error("arena", Failure::Identity))?;
        if index >= self.arena.len() {
            return Err(self.error("arena", Failure::Identity));
        }
        if matches!(self.arena[index], Entry::Unit { .. }) {
            self.unit_revision += 1;
        }
        Ok(&mut self.arena[index])
    }
    pub fn kind(&self, id: HandleId) -> Result<&str, Error> {
        Ok(match self.entry(id)? {
            Entry::Location { point: Some(_) } => "location",
            Entry::Location { point: None } => return Err(self.error("arena", Failure::Identity)),
            Entry::GameCache { live: true, .. } => "gamecache",
            Entry::GameCache { live: false, .. } => {
                return Err(self.error("arena", Failure::Identity));
            }
            Entry::Symbolic { kind, .. } | Entry::Object(kind) => kind,
            Entry::Timer { live: true, .. } => "timer",
            Entry::Group { live: true } => "group",
            Entry::Player { .. } => "player",
            Entry::Sound { .. } | Entry::FileSound { .. } => "sound",
            Entry::Timer { live: false, .. } | Entry::Group { live: false } => {
                return Err(self.error("arena", Failure::Identity));
            }
            Entry::Leaderboard { live: true } => "leaderboard",
            Entry::Leaderboard { live: false } => {
                return Err(self.error("arena", Failure::Identity));
            }
            Entry::Dialog { live: true } => "dialog",
            Entry::DialogButton { live: true, .. } => "button",
            Entry::Dialog { live: false } | Entry::DialogButton { live: false, .. } => {
                return Err(self.error("arena", Failure::Identity));
            }
            Entry::Quest { live: true } => "quest",
            Entry::QuestItem { live: true } => "questitem",
            Entry::Quest { live: false } | Entry::QuestItem { live: false } => {
                return Err(self.error("arena", Failure::Identity));
            }
            Entry::Rect { bounds: Some(_) } => "rect",
            Entry::Region { .. } => "region",
            Entry::RemovedRegion { .. } => {
                return Err(self.error("arena", Failure::Identity));
            }
            Entry::Rect { bounds: None } => {
                return Err(self.error("arena", Failure::Identity));
            }
            Entry::CameraSetup { .. } => "camerasetup",
            Entry::Destructable { .. } | Entry::RemovedDestructable => "destructable",
            Entry::Item { .. } | Entry::RemovedItem => "item",
            Entry::Effect { live: true, .. } => "effect",
            Entry::Weather { live: true, .. } => "weathereffect",
            Entry::Weather { live: false, .. } => {
                return Err(self.error("arena", Failure::Identity));
            }
            Entry::PointEffect { live: true, .. } => "effect",
            Entry::TimerDialog(Some(_)) => "timerdialog",
            Entry::TimerDialog(None) => return Err(self.error("arena", Failure::Identity)),
            Entry::TextTag(Some(_)) => "texttag",
            Entry::TextTag(None) => return Err(self.error("arena", Failure::Identity)),
            Entry::TerrainDeform(Some(_)) => "terraindeformation",
            Entry::TerrainDeform(None) => return Err(self.error("arena", Failure::Identity)),
            Entry::Effect { live: false, .. } | Entry::PointEffect { live: false, .. } => {
                return Err(self.error("arena", Failure::Identity));
            }
            Entry::Unit { .. } | Entry::RemovedUnit { .. } => "unit",
            Entry::FogModifier(Some(_)) => "fogmodifier",
            Entry::FogModifier(None) => return Err(self.error("arena", Failure::Identity)),
            Entry::Trigger { .. } | Entry::DeadTrigger => "trigger",
            Entry::DeadBoolExpr => return Err(self.error("arena", Failure::Identity)),
            Entry::RegisteredDialogEvent { .. }
            | Entry::RegisteredUnitEvent { .. }
            | Entry::RegisteredPlayerUnitEvent(_)
            | Entry::RegisteredPlayerEvent(_)
            | Entry::RegisteredPlayerChat(_)
            | Entry::RegisteredGameEvent { .. }
            | Entry::RegisteredDeathEvent(_)
            | Entry::RegisteredUnitInRange(_)
            | Entry::RegisteredRegionEvent(_)
            | Entry::RegisteredTimedEvent { .. }
            | Entry::RegisteredTimerEvent { .. }
            | Entry::RegisteredPlayerStateEvent(_)
            | Entry::RegisteredUnitStateEvent(_)
            | Entry::RegisteredGameStateEvent { .. }
            | Entry::RegisteredVariableEvent { .. } => "event",
            Entry::TriggerAction { .. } | Entry::DeadTriggerAction => "triggeraction",
            Entry::TriggerCondition(_) | Entry::DeadTriggerCondition => "triggercondition",
            Entry::Force { live: true, .. } => self
                .program
                .natives()
                .get("CreateForce")
                .ok_or_else(|| self.error("CreateForce", Failure::Signature))?
                .ret
                .kind
                .name(),
            Entry::Force { live: false, .. } => return Err(self.error("arena", Failure::Identity)),
            Entry::Filter { .. } => self
                .program
                .natives()
                .get("Filter")
                .ok_or_else(|| self.error("Filter", Failure::Signature))?
                .ret
                .kind
                .name(),
            Entry::Condition { .. } => self
                .program
                .natives()
                .get("Condition")
                .ok_or_else(|| self.error("Condition", Failure::Signature))?
                .ret
                .kind
                .name(),
            Entry::BoolExpr { .. } => "boolexpr",
        })
    }
    pub fn symbolic_value(&self, id: HandleId, kind: &str) -> Result<i32, Error> {
        match self.entry(id)? {
            Entry::Symbolic {
                kind: actual,
                enumerand,
            } if actual == kind => Ok(*enumerand),
            _ => Err(self.error("arena", Failure::WrongFamily)),
        }
    }
    pub fn player_color(&self, id: HandleId) -> Result<i32, Error> {
        let c = self
            .conversions
            .get(NATIVE)
            .filter(|c| c.kind == "playercolor")
            .ok_or_else(|| self.error(NATIVE, Failure::Signature))?;
        self.symbolic_value(id, &c.kind)
    }
    pub fn convert(&mut self, args: &[Value]) -> Result<Value, Error> {
        if self
            .conversions
            .get(NATIVE)
            .is_none_or(|c| c.kind != "playercolor")
        {
            return Err(self.error(NATIVE, Failure::Signature));
        }
        self.convert_for(NATIVE, args)
    }
    pub fn convert_for(&mut self, name: &str, args: &[Value]) -> Result<Value, Error> {
        let c = self
            .conversions
            .get(name)
            .ok_or_else(|| self.error(name, Failure::Signature))?;
        let [Value::Int(value)] = args else {
            return Err(self.error(name, Failure::Arguments));
        };
        if !c.domain.contains(value) {
            return Err(self.error(name, Failure::OutsideDomain(*value)));
        }
        if let Some(index) = self.arena.iter().position(
            |e| matches!(e,Entry::Symbolic {kind,enumerand} if kind==&c.kind && enumerand==value),
        ) {
            return self.id(index, name).map(Value::Handle);
        }
        let kind = c.kind.clone();
        self.allocate(
            Entry::Symbolic {
                kind,
                enumerand: *value,
            },
            name,
        )
        .map(Value::Handle)
    }

    /// Return an existing symbolic handle for `(kind, enumerand)`, or allocate one
    /// without requiring `enumerand` to appear in `Convert*` global initializers.
    pub(crate) fn symbolic_handle(
        &mut self,
        kind: &str,
        enumerand: i32,
        name: &str,
    ) -> Result<Value, Error> {
        if let Some(index) = self.arena.iter().position(|e| {
            matches!(
                e,
                Entry::Symbolic {
                    kind: actual,
                    enumerand: existing,
                } if actual == kind && *existing == enumerand
            )
        }) {
            return self.id(index, name).map(Value::Handle);
        }
        self.allocate(
            Entry::Symbolic {
                kind: kind.into(),
                enumerand,
            },
            name,
        )
        .map(Value::Handle)
    }
}
impl Host for EnumHost {
    fn native(&mut self, name: &str, args: &[Value]) -> Result<Value, String> {
        if self.conversions.contains_key(name) {
            self.convert_for(name, args).map_err(|e| e.to_string())
        } else {
            Err(format!(
                "{}: native `{name}` is unsupported by this host",
                self.source_context
            ))
        }
    }
}

#[cfg(test)]
#[path = "playercolor_host_tests.rs"]
mod tests;

#[path = "object_host.rs"]
mod objects;
pub(crate) use objects::AiCallbackBoundary;
pub(crate) use objects::harvest_runtime;
#[cfg(test)]
pub(crate) use objects::point_summon::PointSummonKind;
#[cfg(test)]
pub(crate) use objects::unit_buff::{ActiveBuff, BuffTraits, MAX_BUFFS_PER_UNIT};
pub use objects::{
    AcceptedSpan, AiBuildTarget, AppliedCameraSetup, CameraDestination, CameraFieldRecord,
    CameraState, CineFilter, ConditionBudget, ConditionCallback, DayNightState,
    DeathEventRegistration, DestructableBudget, DestructableCatalog, DestructableCreation,
    DestructableOrigin, DestructableStats, DestructableVisual, Environment, ExecutedItem,
    ExecutedUnit, ExecutedUnitState, FileSoundState, FilterBudget, FilterCallback, FilterSample,
    ForceBudget, GameStateEventRegistration, GuardBudget, GuardState, HeroBudget, HeroProgress,
    Illusion, ItemBudget, LabelSoundFlags, LearnBlock, LearnableSkill, MapConfig, MapConfigBudget,
    MapMusicSelection, MessageBudget, MessageState, MirrorEventContext, MirrorEventPhase,
    MorphEventContext, MorphEventPhase, MorphPhase, ObjectHost, PlayMusicRequest,
    PlayerAdmissionError, PlayerAllianceBudget, PlayerBudget, PlayerEventRegistration,
    PlayerRemoval, PlayerRemovalBudget, PlayerRemovalState, PlayerScoreCounter,
    PlayerScoreSnapshot, PlayerSettings, PlayerStateRequestBudget, PlayerUnitEventRegistration,
    PresentationState, QuestBudget, QuestEvent, QuestFlag, RegionBudget, RegionEventKind,
    RegionEventRegistration, RegionRectRequest, RegularMusicVolumeRequest, RegularMusicVolumeRules,
    ResearchIcon, ResearchObservation, RestoreLifeBinding, RestoreLifePolicy, ShopCapacity,
    SoundProperties, SoundState, StackedSoundAction, StackedSoundRequest, StartLocation,
    StartPriorities, StartPriority, StartupClockState, StartupSettings, StockBudget,
    TechLimitBudget, TerrainDeform, TerrainFog, TextTag, ThematicMusicExRequest,
    ThematicMusicRequest, ThematicMusicRules, TimedMessage, TimerEventRegistration, TimerExpiry,
    TimerHost, TriggerActionRecord, TriggerBudget, TriggerConditionRegistration, TriggerDelivery,
    TriggerRuntimeInput, UnitAbilities, UnitActivity, UnitBudget, UnitEffect,
    UnitEventRegistration, UnitGuard, UnitInRangeRegistration, UnitLookAt, UnitMorph,
    UnitRangeEntry, UnitSleep, UnitStateBudget, WeatherEffect,
};
pub use objects::{
    AnimationCursor, CaptainObservation, CinematicMedia, CinematicScene, Combat, CombatActor,
    CombatTraceEvent, DestructableAnimation, DestructableState, DialogBudget, DialogButton,
    DialogQuitRequest, DialogState, EventSubject, FiredEvent, FogModifier, GameExitRequest,
    GatheringObservation, HeroEvent, Indicator, MinimapPing, MissileSpeed, PlacedDestructable,
    PlacedSource, PurchaseOutcome, PurchaseRefusal, Relation, ScriptDialog, SummonContext,
    VisionCapability, VisionCell, VisionOrigin, VisionSampleStats, VisionSampler, VisionShape,
    VisionSource, VisionState, Vitals, Weapon, present_vision,
};
pub use objects::{
    BuildMenuCommand, BuildOption, BuildUnavailable, ConstructionContext, ConstructionOrder,
    ConstructionPhase, ConstructionPreview, ConstructionSite, TrainOption, TrainUnavailable,
    TrainingQueueEntry, UnitConstruction,
};
pub use objects::{ItemCommand, ItemDrop};
pub use objects::{OrderForm, QueueBudget, QueueOutcome, QueueRefusal, SmartRefusal, SmartTarget};
pub use objects::{ScriptHashBinding, ScriptHashPolicy};
pub use objects::{UseCheck, UseCommit, UseGrant};

pub use objects::{LeaderboardBudget, LeaderboardItem, LeaderboardState, ScriptLeaderboard};

pub use objects::CorpseTiming;
pub use objects::{NativeCoverage, WorldSnapshot};

pub use objects::{ScriptStringBinding, ScriptStringPolicy};

pub use objects::{
    AudioRandom, MusicBackendMode, MusicLoopPredicate, MusicLoopRules, MusicRole, MusicVoice,
    RegularMusicCommand, RegularMusicController, RegularMusicEffect, RegularMusicOperation,
    RegularMusicRules,
};

pub(crate) use objects::ConditionEvaluation;
