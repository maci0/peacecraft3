//! Explicit force memberships on the existing session arena.
use super::super::{Entry, Error, Failure, below};
use super::boolexpr_combinators::{BoolExpr, BoolExprStart};
use super::group_iteration::Iteration;
use super::{NativeCallback, ObjectHost};
use crate::map_admission::ParsedMapContext;
use pcx_script::{HandleId, ScriptCall, Value};
use std::sync::Arc;

const FOR_FORCE: &str = "ForForce";
const ENUM_PLAYER: &str = "GetEnumPlayer";
const FILTER_PLAYER: &str = "GetFilterPlayer";
const ENUM_PLAYERS: &str = "ForceEnumPlayers";
const ENUM_PLAYERS_COUNTED: &str = "ForceEnumPlayersCounted";
const ENUM_ALLIES: &str = "ForceEnumAllies";
const ENUM_ENEMIES: &str = "ForceEnumEnemies";
const REMOVE_PLAYER: &str = "ForceRemovePlayer";
const CLEAR: &str = "ForceClear";
const DESTROY: &str = "DestroyForce";
const UNIT_IN_FORCE: &str = "IsUnitInForce";
/// Native `CForce::EnumPlayersCore` (`0x501b56`: `cmp edi, 0x18`) iterates slots `0..24`.
const MAX_ENUM_PLAYER_SLOTS: i32 = 24;

#[derive(Clone, Copy, Debug)]
enum ForceEnumMode {
    All,
    Allies(HandleId),
    Enemies(HandleId),
}

pub(super) struct ForceFilterFrame {
    native: &'static str,
    force: HandleId,
    candidates: Vec<HandleId>,
    next: usize,
    predicate: Arc<BoolExpr>,
    mode: ForceEnumMode,
    limit: u32,
    inserted: u32,
}
/// Caller limits independent of the shared identity cap.
#[derive(Clone, Copy, Debug)]
pub struct ForceBudget {
    pub max_records: usize,
    /// Aggregate distinct memberships across all retained forces; also bounds
    /// the separately retained startup participation input.
    pub max_memberships: usize,
}
pub(super) struct Admission {
    budget: ForceBudget,
    records: usize,
    memberships: usize,
    startup_players: Option<Vec<HandleId>>,
}
impl ObjectHost {
    /// Admit loaded force creation and explicit player insertion.
    ///
    /// Requires admitted players and the same selected declaration source as
    /// `Player` and `CreateTimer`. Forces start with no explicit members and live
    /// until Host/session drop. Enumeration requires separate participation admission;
    /// callbacks and destruction refuse.
    pub fn with_forces(mut self, budget: ForceBudget) -> Result<Self, Error> {
        let fail = |reason| self.inner.error("CreateForce", reason);
        if self.forces.is_some() {
            return Err(fail(Failure::ForceState("already admitted")));
        }
        if self.players.is_none() {
            return Err(fail(Failure::ForceState("players are not admitted")));
        }
        std::alloc::Layout::array::<Vec<HandleId>>(budget.max_records)
            .and_then(|_| std::alloc::Layout::array::<HandleId>(budget.max_memberships))
            .map_err(|_| fail(Failure::Capacity))?;
        let source = &self
            .inner
            .program
            .natives()
            .get("CreateTimer")
            .ok_or_else(|| fail(Failure::Signature))?
            .source;
        let player = self
            .inner
            .program
            .natives()
            .get("Player")
            .ok_or_else(|| fail(Failure::Signature))?;
        if &player.source != source {
            return Err(fail(Failure::Source));
        }
        for (name, params, result) in [
            ("CreateForce", &[][..], "force"),
            ("ForceAddPlayer", &["force", "player"][..], "nothing"),
        ] {
            Self::contract(&self.inner, name, params, result, false, Some("force"))?;
            let native = self
                .inner
                .program
                .natives()
                .get(name)
                .ok_or_else(|| fail(Failure::Signature))?;
            if &native.source != source {
                return Err(self.inner.error(name, Failure::Source));
            }
        }
        for (name, params, result, constant, family) in [
            (
                FOR_FORCE,
                &["force", "code"][..],
                "nothing",
                false,
                Some("force"),
            ),
            (ENUM_PLAYER, &[][..], "player", true, None),
            (FILTER_PLAYER, &[][..], "player", true, None),
            (
                ENUM_PLAYERS_COUNTED,
                &["force", "boolexpr", "integer"][..],
                "nothing",
                false,
                Some("force"),
            ),
            (
                ENUM_ALLIES,
                &["force", "player", "boolexpr"][..],
                "nothing",
                false,
                Some("force"),
            ),
            (
                ENUM_ENEMIES,
                &["force", "player", "boolexpr"][..],
                "nothing",
                false,
                Some("force"),
            ),
            (
                REMOVE_PLAYER,
                &["force", "player"][..],
                "nothing",
                false,
                Some("force"),
            ),
            (CLEAR, &["force"][..], "nothing", false, Some("force")),
            (DESTROY, &["force"][..], "nothing", false, Some("force")),
        ] {
            if self.inner.program.natives().get(name).is_none() {
                continue;
            }
            Self::contract(&self.inner, name, params, result, constant, family)?;
            if self
                .inner
                .program
                .natives()
                .get(name)
                .ok_or_else(|| fail(Failure::Signature))?
                .source
                != *source
            {
                return Err(self.inner.error(name, Failure::Source));
            }
        }
        for query in ["IsPlayerInForce", UNIT_IN_FORCE] {
            if self.inner.program.natives().get(query).is_some()
                || self.inner.program.natives().ambiguous(query).is_some()
            {
                let first = if query == UNIT_IN_FORCE {
                    "unit"
                } else {
                    "player"
                };
                Self::contract(
                    &self.inner,
                    query,
                    &[first, "force"],
                    "boolean",
                    true,
                    Some("force"),
                )?;
                if self
                    .inner
                    .program
                    .natives()
                    .get(query)
                    .expect("checked query")
                    .source
                    != *source
                {
                    return Err(self.inner.error(query, Failure::Source));
                }
            }
        }
        let mut kind = self
            .inner
            .program
            .natives()
            .get("CreateForce")
            .ok_or_else(|| fail(Failure::Signature))?
            .ret
            .kind
            .name();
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
        self.forces = Some(Admission {
            budget,
            records: 0,
            memberships: 0,
            startup_players: None,
        });
        Ok(self)
    }
    /// Admit caller-qualified startup participation for null-filter enumeration.
    ///
    /// Exact context identity binds these existing player tokens to this Host's
    /// map; it does not establish capture provenance or lobby eligibility. The
    /// caller must qualify the current set and invalidate it on external
    /// participation changes. Accepted controller writes invalidate automatically.
    /// Successful re-admission replaces the snapshot; failure preserves it.
    /// No controller defaults, candidate discovery or predicate execution occur.
    pub fn admit_startup_force_players(
        &mut self,
        context: &Arc<ParsedMapContext>,
        players: &[HandleId],
    ) -> Result<(), Error> {
        let name = "ForceEnumPlayers";
        let fail = |reason| self.inner.error(name, reason);
        let admission = self
            .forces
            .as_ref()
            .ok_or_else(|| fail(Failure::ForceState("forces are not admitted")))?;
        if self
            .player_context()
            .is_none_or(|selected| !Arc::ptr_eq(selected, context))
        {
            return Err(fail(Failure::ForceState(
                "participation map context differs",
            )));
        }
        Self::contract(
            &self.inner,
            name,
            &["force", "boolexpr"],
            "nothing",
            false,
            Some("force"),
        )?;
        let native = self
            .inner
            .program
            .natives()
            .get(name)
            .ok_or_else(|| fail(Failure::Signature))?;
        let create = self
            .inner
            .program
            .natives()
            .get("CreateForce")
            .ok_or_else(|| fail(Failure::Signature))?;
        if native.source != create.source {
            return Err(fail(Failure::Source));
        }
        let mut kind = "boolexpr";
        if !below(&self.inner.program, kind, "agent") {
            return Err(fail(Failure::Signature));
        }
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
            if ty.source != native.source {
                return Err(fail(Failure::Source));
            }
            kind = &ty.parent;
        }
        if kind != "handle" {
            return Err(fail(Failure::Signature));
        }
        if players.len() > admission.budget.max_memberships {
            return Err(fail(Failure::Budget("force participation")));
        }
        for (at, player) in players.iter().enumerate() {
            self.player_settings(*player).map_err(|e| fail(e.failure))?;
            if players[..at].contains(player) {
                return Err(fail(Failure::ForceState("duplicate participant")));
            }
        }
        let mut selected = Vec::new();
        selected
            .try_reserve_exact(players.len())
            .map_err(|_| fail(Failure::Capacity))?;
        selected.extend_from_slice(players);
        self.forces
            .as_mut()
            .expect("checked force admission")
            .startup_players = Some(selected);
        Ok(())
    }
    /// Retained force memberships stay intact; further enumeration needs fresh input.
    /// Call on external departures, lobby changes or other participation changes.
    pub fn invalidate_force_enumeration(&mut self) {
        if let Some(admission) = self.forces.as_mut() {
            admission.startup_players = None;
        }
    }
    /// Inspect actual explicit memberships; a reserved same-kind token refuses.
    pub fn force_members(&self, id: HandleId) -> Result<&[HandleId], Error> {
        if self.forces.is_none() {
            return Err(self
                .inner
                .error("CreateForce", Failure::ForceState("not admitted")));
        }
        match self
            .inner
            .entry(id)
            .map_err(|e| self.inner.error("CreateForce", e.failure))?
        {
            Entry::Force {
                members,
                live: true,
            } => Ok(members),
            Entry::Force { live: false, .. } => {
                Err(self.inner.error("CreateForce", Failure::Identity))
            }
            _ => Err(self.inner.error("CreateForce", Failure::WrongFamily)),
        }
    }
    pub(super) fn force_native(
        &mut self,
        name: &str,
        args: &[Value],
    ) -> Option<Result<Value, Error>> {
        self.forces.as_ref()?;
        match name {
            "CreateForce" => Some(self.create_force(args)),
            "ForceAddPlayer" => Some(self.force_add_player(args)),
            REMOVE_PLAYER if self.inner.program.natives().get(name).is_some() => {
                Some(self.force_remove_player(args))
            }
            CLEAR if self.inner.program.natives().get(name).is_some() => {
                Some(self.force_clear(args))
            }
            DESTROY if self.inner.program.natives().get(name).is_some() => {
                Some(self.destroy_force(args))
            }
            "IsPlayerInForce" if self.inner.program.natives().get(name).is_some() => {
                Some(self.is_player_in_force(args))
            }
            UNIT_IN_FORCE
                if self.units.is_some() && self.inner.program.natives().get(name).is_some() =>
            {
                Some(self.is_unit_in_force(args))
            }
            ENUM_PLAYERS if self.forces.as_ref()?.startup_players.is_some() => {
                Some(self.force_enum_players(args))
            }
            ENUM_PLAYERS_COUNTED
                if self.inner.program.natives().get(name).is_some()
                    && self.forces.as_ref()?.startup_players.is_some() =>
            {
                Some(self.force_enum_players_counted(args))
            }
            ENUM_ALLIES
                if self.inner.program.natives().get(name).is_some()
                    && self.forces.as_ref()?.startup_players.is_some() =>
            {
                Some(self.force_enum_null_only(ENUM_ALLIES, args))
            }
            ENUM_ENEMIES
                if self.inner.program.natives().get(name).is_some()
                    && self.forces.as_ref()?.startup_players.is_some() =>
            {
                Some(self.force_enum_null_only(ENUM_ENEMIES, args))
            }
            ENUM_PLAYER => Some(self.enum_player(args)),
            FILTER_PLAYER if self.inner.program.natives().get(name).is_some() => {
                Some(self.filter_player(args))
            }
            _ => None,
        }
    }

    /// `ForForce` runs its callback once per explicit member, over a snapshot taken
    /// at the call. Members are visited in insertion order, the same policy as
    /// `ForGroup`; the native visit order is not established.
    pub(super) fn begin_force_call(
        &mut self,
        name: &str,
        args: &[Value],
    ) -> Result<Option<ScriptCall>, Error> {
        if self.forces.is_none() || self.inner.program.natives().get(name).is_none() {
            return Ok(None);
        }
        let enum_name = match name {
            ENUM_PLAYERS => Some(ENUM_PLAYERS),
            ENUM_PLAYERS_COUNTED => Some(ENUM_PLAYERS_COUNTED),
            ENUM_ALLIES => Some(ENUM_ALLIES),
            ENUM_ENEMIES => Some(ENUM_ENEMIES),
            _ => None,
        };
        if let Some(enum_name) = enum_name {
            if self
                .forces
                .as_ref()
                .is_none_or(|f| f.startup_players.is_none())
            {
                return Ok(None);
            }
            return self.begin_force_enum_call(enum_name, args);
        }
        if name != FOR_FORCE {
            return Ok(None);
        }
        let [Value::Handle(force), Value::Code(function)] = args else {
            return Err(self
                .inner
                .error(name, Failure::ForceState("expected force and callback")));
        };
        let callback = self
            .inner
            .program
            .functions()
            .get(function.index())
            .ok_or_else(|| {
                self.inner.error(
                    name,
                    Failure::ForceState("callback is not a loaded function"),
                )
            })?;
        if !callback.params.is_empty()
            || callback.ret.array
            || callback.ret.kind.name() != "nothing"
        {
            return Err(self.inner.error(
                name,
                Failure::ForceState("callback takes nothing returns nothing"),
            ));
        }
        let members = self
            .force_members(*force)
            .map_err(|e| self.inner.error(name, e.failure))?;
        if members.is_empty() {
            return Ok(Some(ScriptCall::Return(Value::Null)));
        }
        if self.callbacks.len() >= pcx_script::eval::MAX_CALL_DEPTH as usize {
            return Err(self
                .inner
                .error(name, Failure::Budget("nested native callbacks")));
        }
        let mut snapshot = Vec::new();
        snapshot
            .try_reserve_exact(members.len())
            .map_err(|_| self.inner.error(name, Failure::Capacity))?;
        snapshot.extend_from_slice(members);
        self.callbacks
            .try_reserve(1)
            .map_err(|_| self.inner.error(name, Failure::Capacity))?;
        self.callbacks.push(NativeCallback::Force(Iteration {
            members: snapshot,
            next: 1,
            function: *function,
        }));
        Ok(Some(ScriptCall::Call(*function)))
    }

    /// The current member of the innermost running `ForForce`, or null outside one.
    fn enum_player(&self, args: &[Value]) -> Result<Value, Error> {
        if !args.is_empty() {
            return Err(self
                .inner
                .error(ENUM_PLAYER, Failure::ForceState("expected no arguments")));
        }
        Ok(self
            .callbacks
            .iter()
            .rev()
            .find_map(|frame| match frame {
                NativeCallback::Force(frame) => Some(Value::Handle(frame.members[frame.next - 1])),
                _ => None,
            })
            .unwrap_or(Value::Null))
    }
    /// The current candidate of the innermost running `ForceEnum*` filter (`0x4924d0`),
    /// or null outside one.
    fn filter_player(&self, args: &[Value]) -> Result<Value, Error> {
        if !args.is_empty() {
            return Err(self
                .inner
                .error(FILTER_PLAYER, Failure::ForceState("expected no arguments")));
        }
        Ok(self
            .callbacks
            .iter()
            .rev()
            .find_map(|frame| match frame {
                NativeCallback::ForceEnum(frame) => {
                    Some(Value::Handle(frame.candidates[frame.next - 1]))
                }
                _ => None,
            })
            .unwrap_or(Value::Null))
    }
    fn resolve_force_filter(
        &self,
        name: &'static str,
        filter: &Value,
    ) -> Result<Option<Arc<BoolExpr>>, Error> {
        match filter {
            Value::Null => Ok(None),
            Value::Handle(id) => self.resolve_boolexpr(*id, name).map(Some),
            _ => Err(self
                .inner
                .error(name, Failure::ForceState("expected boolexpr or null"))),
        }
    }
    fn force_enum_candidates(&self, name: &'static str) -> Result<Vec<HandleId>, Error> {
        let admission = self
            .forces
            .as_ref()
            .ok_or_else(|| self.inner.error(name, Failure::ForceState("not admitted")))?;
        let selected = admission.startup_players.as_ref().ok_or_else(|| {
            self.inner
                .error(name, Failure::ForceState("participation is not admitted"))
        })?;
        let mut candidates = Vec::new();
        for &player in selected {
            let settings = self
                .player_settings(player)
                .map_err(|e| self.inner.error(name, e.failure))?;
            if (0..MAX_ENUM_PLAYER_SLOTS).contains(&settings.number) {
                candidates
                    .try_reserve(1)
                    .map_err(|_| self.inner.error(name, Failure::Capacity))?;
                candidates.push(player);
            }
        }
        Ok(candidates)
    }
    fn force_alliance_match(
        &self,
        name: &'static str,
        mode: ForceEnumMode,
        candidate: HandleId,
    ) -> Result<bool, Error> {
        let reference = match mode {
            ForceEnumMode::All => return Ok(true),
            ForceEnumMode::Allies(reference) | ForceEnumMode::Enemies(reference) => reference,
        };
        let kind = self.initial_alliance_kind().ok_or_else(|| {
            self.inner.error(
                name,
                Failure::ForceState("startup alliances are not admitted"),
            )
        })?;
        let cand_settings = self
            .player_settings(candidate)
            .map_err(|e| self.inner.error(name, e.failure))?;
        let ref_settings = self
            .player_settings(reference)
            .map_err(|e| self.inner.error(name, e.failure))?;
        // Native `0x501af0`/`0x501b0d` calls `0x478da0(candidate, reference)` (PASSIVE bit).
        let allied = self.effective_alliance(cand_settings, ref_settings, kind);
        Ok(match mode {
            ForceEnumMode::Allies(_) => allied,
            ForceEnumMode::Enemies(_) => !allied,
            ForceEnumMode::All => true,
        })
    }
    fn clear_force_for_enum(&mut self, name: &'static str, force: HandleId) -> Result<(), Error> {
        let at = usize::try_from(force.token() - 1)
            .map_err(|_| self.inner.error(name, Failure::Identity))?;
        let Entry::Force {
            members,
            live: true,
        } = &mut self.inner.arena[at]
        else {
            return Err(self.inner.error(name, Failure::WrongFamily));
        };
        let removed = members.len();
        members.clear();
        if removed > 0 {
            self.forces
                .as_mut()
                .expect("checked force admission")
                .memberships -= removed;
        }
        Ok(())
    }
    fn push_force_enum_member(
        &mut self,
        name: &'static str,
        force: HandleId,
        player: HandleId,
    ) -> Result<bool, Error> {
        let existing = self
            .force_members(force)
            .map_err(|e| self.inner.error(name, e.failure))?;
        if existing.contains(&player) {
            return Ok(false);
        }
        let admission = self
            .forces
            .as_ref()
            .ok_or_else(|| self.inner.error(name, Failure::ForceState("not admitted")))?;
        if admission.memberships >= admission.budget.max_memberships {
            return Err(self.inner.error(name, Failure::Budget("force memberships")));
        }
        let at = usize::try_from(force.token() - 1)
            .map_err(|_| self.inner.error(name, Failure::Identity))?;
        let Entry::Force {
            members,
            live: true,
        } = &mut self.inner.arena[at]
        else {
            return Err(self.inner.error(name, Failure::WrongFamily));
        };
        if members.try_reserve(1).is_err() {
            return Err(self.inner.error(name, Failure::Capacity));
        }
        members.push(player);
        self.forces
            .as_mut()
            .expect("checked force admission")
            .memberships += 1;
        Ok(true)
    }
    fn parse_force_enum_args(
        &self,
        name: &'static str,
        args: &[Value],
    ) -> Result<Option<(HandleId, ForceEnumMode, u32, Value)>, Error> {
        match (name, args) {
            (ENUM_PLAYERS, [Value::Null, _]) => Ok(None),
            (ENUM_PLAYERS, [Value::Handle(force), filter]) => {
                self.force_members(*force)
                    .map_err(|e| self.inner.error(name, e.failure))?;
                Ok(Some((*force, ForceEnumMode::All, u32::MAX, filter.clone())))
            }
            (ENUM_PLAYERS_COUNTED, [Value::Null, _, Value::Int(_)]) => Ok(None),
            (ENUM_PLAYERS_COUNTED, [Value::Handle(force), filter, Value::Int(count)]) => {
                self.force_members(*force)
                    .map_err(|e| self.inner.error(name, e.failure))?;
                // Native `0x501a7a` compares count against countLimit unsigned (`jae break`).
                Ok(Some((
                    *force,
                    ForceEnumMode::All,
                    *count as u32,
                    filter.clone(),
                )))
            }
            (ENUM_ALLIES | ENUM_ENEMIES, [Value::Null, Value::Null | Value::Handle(_), _])
            | (ENUM_ALLIES | ENUM_ENEMIES, [Value::Handle(_), Value::Null, _]) => Ok(None),
            (ENUM_ALLIES | ENUM_ENEMIES, [Value::Handle(force), Value::Handle(player), filter]) => {
                self.force_members(*force)
                    .map_err(|e| self.inner.error(name, e.failure))?;
                self.player_settings(*player)
                    .map_err(|e| self.inner.error(name, e.failure))?;
                if self.initial_alliance_kind().is_none() {
                    return Err(self.inner.error(
                        name,
                        Failure::ForceState("startup alliances are not admitted"),
                    ));
                }
                let mode = if name == ENUM_ALLIES {
                    ForceEnumMode::Allies(*player)
                } else {
                    ForceEnumMode::Enemies(*player)
                };
                Ok(Some((*force, mode, u32::MAX, filter.clone())))
            }
            _ => Err(self
                .inner
                .error(name, Failure::ForceState("expected force enum arguments"))),
        }
    }
    fn begin_force_enum_call(
        &mut self,
        name: &'static str,
        args: &[Value],
    ) -> Result<Option<ScriptCall>, Error> {
        let Some((force, mode, limit, filter)) = self.parse_force_enum_args(name, args)? else {
            return Ok(Some(ScriptCall::Return(Value::Null)));
        };
        let predicate = self.resolve_force_filter(name, &filter)?;
        let Some(predicate) = predicate else {
            self.run_force_enum_null_filter(name, force, mode, limit)?;
            return Ok(Some(ScriptCall::Return(Value::Null)));
        };
        let candidates = self.force_enum_candidates(name)?;
        if self.callbacks.len() >= pcx_script::eval::MAX_CALL_DEPTH as usize {
            return Err(self
                .inner
                .error(name, Failure::Budget("nested native callbacks")));
        }
        self.clear_force_for_enum(name, force)?;
        if candidates.is_empty() || limit == 0 {
            return Ok(Some(ScriptCall::Return(Value::Null)));
        }
        self.callbacks
            .try_reserve(1)
            .map_err(|_| self.inner.error(name, Failure::Capacity))?;
        self.callbacks
            .push(NativeCallback::ForceEnum(ForceFilterFrame {
                native: name,
                force,
                candidates,
                next: 0,
                predicate,
                mode,
                limit,
                inserted: 0,
            }));
        self.advance_force_enum().map(Some)
    }
    fn advance_force_enum(&mut self) -> Result<ScriptCall, Error> {
        loop {
            let (name, force, candidate, mode, limit, predicate) = match self.callbacks.last_mut() {
                Some(NativeCallback::ForceEnum(frame)) => {
                    if frame.next >= frame.candidates.len() || frame.inserted >= frame.limit {
                        self.callbacks.pop();
                        return Ok(ScriptCall::Return(Value::Null));
                    }
                    frame.next += 1;
                    (
                        frame.native,
                        frame.force,
                        frame.candidates[frame.next - 1],
                        frame.mode,
                        frame.limit,
                        Arc::clone(&frame.predicate),
                    )
                }
                _ => {
                    return Err(self
                        .inner
                        .error(ENUM_PLAYERS, Failure::ForceState("no active force filter")));
                }
            };
            match self.start_boolexpr(&predicate, name)? {
                BoolExprStart::Call(function) => return Ok(ScriptCall::Call(function)),
                BoolExprStart::Immediate(accepted) => {
                    let alliance_ok = self.force_alliance_match(name, mode, candidate)?;
                    let inserted = if accepted && alliance_ok {
                        self.push_force_enum_member(name, force, candidate)?
                    } else {
                        false
                    };
                    let Some(NativeCallback::ForceEnum(frame)) = self.callbacks.last_mut() else {
                        unreachable!("active force filter frame");
                    };
                    if inserted {
                        frame.inserted = frame.inserted.saturating_add(1);
                    }
                    if frame.inserted >= limit {
                        self.callbacks.pop();
                        return Ok(ScriptCall::Return(Value::Null));
                    }
                }
            }
        }
    }
    pub(super) fn continue_force_enum(&mut self, value: Value) -> Result<ScriptCall, Error> {
        let (name, force, candidate, mode, limit) = match self.callbacks.last() {
            Some(NativeCallback::ForceEnum(frame)) => (
                frame.native,
                frame.force,
                frame.candidates[frame.next - 1],
                frame.mode,
                frame.limit,
            ),
            _ => {
                return Err(self
                    .inner
                    .error(ENUM_PLAYERS, Failure::ForceState("no active force filter")));
            }
        };
        let Value::Bool(accepted) = value else {
            return Err(self.inner.error(
                name,
                Failure::ForceState("predicate did not return boolean"),
            ));
        };
        self.force_members(force)
            .map_err(|e| self.inner.error(name, e.failure))?;
        // Native `0x501ade..0x501b26` evaluates the alliance test after the filter callback.
        let alliance_ok = self.force_alliance_match(name, mode, candidate)?;
        let inserted = if accepted && alliance_ok {
            self.push_force_enum_member(name, force, candidate)?
        } else {
            false
        };
        let Some(NativeCallback::ForceEnum(frame)) = self.callbacks.last_mut() else {
            unreachable!("active force filter frame");
        };
        if inserted {
            frame.inserted = frame.inserted.saturating_add(1);
        }
        if frame.next < frame.candidates.len() && frame.inserted < limit {
            return self.advance_force_enum();
        }
        self.callbacks.pop();
        Ok(ScriptCall::Return(Value::Null))
    }
    fn run_force_enum_null_filter(
        &mut self,
        name: &'static str,
        force: HandleId,
        mode: ForceEnumMode,
        limit: u32,
    ) -> Result<(), Error> {
        let candidates = self.force_enum_candidates(name)?;
        let mut selected = Vec::new();
        for candidate in candidates {
            if (selected.len() as u32) >= limit {
                break;
            }
            if self.force_alliance_match(name, mode, candidate)? {
                selected
                    .try_reserve(1)
                    .map_err(|_| self.inner.error(name, Failure::Capacity))?;
                selected.push(candidate);
            }
        }
        let old = self
            .force_members(force)
            .map_err(|e| self.inner.error(name, e.failure))?
            .len();
        let admission = self
            .forces
            .as_ref()
            .ok_or_else(|| self.inner.error(name, Failure::ForceState("not admitted")))?;
        let total = admission
            .memberships
            .checked_sub(old)
            .and_then(|count| count.checked_add(selected.len()))
            .filter(|count| *count <= admission.budget.max_memberships)
            .ok_or_else(|| self.inner.error(name, Failure::Budget("force memberships")))?;
        let at = usize::try_from(force.token() - 1)
            .map_err(|_| self.inner.error(name, Failure::Identity))?;
        let Entry::Force {
            members,
            live: true,
        } = &mut self.inner.arena[at]
        else {
            return Err(self.inner.error(name, Failure::WrongFamily));
        };
        if members
            .try_reserve(selected.len().saturating_sub(members.len()))
            .is_err()
        {
            return Err(self.inner.error(name, Failure::Capacity));
        }
        members.clear();
        members.extend_from_slice(&selected);
        self.forces
            .as_mut()
            .expect("checked force admission")
            .memberships = total;
        Ok(())
    }
    fn is_player_in_force(&self, args: &[Value]) -> Result<Value, Error> {
        let name = "IsPlayerInForce";
        let [Value::Handle(player), Value::Handle(force)] = args else {
            return Err(self.inner.error(
                name,
                Failure::ForceState("expected player and force identities"),
            ));
        };
        self.player_settings(*player)
            .map_err(|e| self.inner.error(name, e.failure))?;
        let members = self
            .force_members(*force)
            .map_err(|e| self.inner.error(name, e.failure))?;
        Ok(Value::Bool(members.contains(player)))
    }
    /// `IsUnitInForce`: null unit, removed unit, or null force returns `false`;
    /// otherwise reports whether the unit's current owner is a member of `force`.
    fn is_unit_in_force(&self, args: &[Value]) -> Result<Value, Error> {
        let [unit, force] = args else {
            return Err(self.inner.error(
                UNIT_IN_FORCE,
                Failure::ForceState("expected unit and force identities"),
            ));
        };
        let (unit, force) = match (unit, force) {
            (Value::Null, Value::Null | Value::Handle(_)) | (Value::Handle(_), Value::Null) => {
                return Ok(Value::Bool(false));
            }
            (Value::Handle(unit), Value::Handle(force)) => (*unit, *force),
            _ => {
                return Err(self.inner.error(
                    UNIT_IN_FORCE,
                    Failure::ForceState("expected unit and force identities"),
                ));
            }
        };
        let owner = match self
            .inner
            .entry(unit)
            .map_err(|e| self.inner.error(UNIT_IN_FORCE, e.failure))?
        {
            Entry::Unit { record } => record.owner,
            Entry::RemovedUnit { .. } => return Ok(Value::Bool(false)),
            _ => return Err(self.inner.error(UNIT_IN_FORCE, Failure::WrongFamily)),
        };
        let members = self
            .force_members(force)
            .map_err(|e| self.inner.error(UNIT_IN_FORCE, e.failure))?;
        Ok(Value::Bool(members.contains(&owner)))
    }
    fn force_enum_players(&mut self, args: &[Value]) -> Result<Value, Error> {
        let Some((force, mode, limit, filter)) = self.parse_force_enum_args(ENUM_PLAYERS, args)?
        else {
            return Ok(Value::Null);
        };
        if !matches!(filter, Value::Null) {
            return Err(self.inner.error(
                ENUM_PLAYERS,
                Failure::ForceState("non-null filters are unsupported"),
            ));
        }
        self.run_force_enum_null_filter(ENUM_PLAYERS, force, mode, limit)?;
        Ok(Value::Null)
    }
    fn force_enum_players_counted(&mut self, args: &[Value]) -> Result<Value, Error> {
        let Some((force, mode, limit, filter)) =
            self.parse_force_enum_args(ENUM_PLAYERS_COUNTED, args)?
        else {
            return Ok(Value::Null);
        };
        if !matches!(filter, Value::Null) {
            return Err(self.inner.error(
                ENUM_PLAYERS_COUNTED,
                Failure::ForceState("non-null filters are unsupported"),
            ));
        }
        self.run_force_enum_null_filter(ENUM_PLAYERS_COUNTED, force, mode, limit)?;
        Ok(Value::Null)
    }
    fn force_enum_null_only(&mut self, name: &'static str, args: &[Value]) -> Result<Value, Error> {
        let Some((force, mode, limit, filter)) = self.parse_force_enum_args(name, args)? else {
            return Ok(Value::Null);
        };
        if !matches!(filter, Value::Null) {
            return Err(self.inner.error(
                name,
                Failure::ForceState("non-null filters are unsupported"),
            ));
        }
        self.run_force_enum_null_filter(name, force, mode, limit)?;
        Ok(Value::Null)
    }
    fn create_force(&mut self, args: &[Value]) -> Result<Value, Error> {
        let name = "CreateForce";
        if !args.is_empty() {
            return Err(self
                .inner
                .error(name, Failure::ForceState("expected no arguments")));
        }
        let admission = self
            .forces
            .as_mut()
            .ok_or_else(|| self.inner.error(name, Failure::ForceState("not admitted")))?;
        if admission.records >= admission.budget.max_records {
            return Err(self.inner.error(name, Failure::Budget("force records")));
        }
        let id = self.inner.allocate(
            Entry::Force {
                members: Vec::new(),
                live: true,
            },
            name,
        )?;
        admission.records += 1;
        Ok(Value::Handle(id))
    }
    fn force_add_player(&mut self, args: &[Value]) -> Result<Value, Error> {
        let name = "ForceAddPlayer";
        let [Value::Handle(force), Value::Handle(player)] = args else {
            return Err(self.inner.error(
                name,
                Failure::ForceState("expected force and player identities"),
            ));
        };
        let members = self
            .force_members(*force)
            .map_err(|e| self.inner.error(name, e.failure))?;
        self.player_settings(*player)
            .map_err(|e| self.inner.error(name, e.failure))?;
        // shortcut: duplicate adds are idempotent; revisit if native duplicate-input traces differ.
        if members.contains(player) {
            return Ok(Value::Null);
        }
        let admission = self
            .forces
            .as_mut()
            .ok_or_else(|| self.inner.error(name, Failure::ForceState("not admitted")))?;
        if admission.memberships >= admission.budget.max_memberships {
            return Err(self.inner.error(name, Failure::Budget("force memberships")));
        }
        let at = usize::try_from(force.token() - 1)
            .map_err(|_| self.inner.error(name, Failure::Identity))?;
        let Entry::Force {
            members,
            live: true,
        } = &mut self.inner.arena[at]
        else {
            return Err(self.inner.error(name, Failure::WrongFamily));
        };
        if members.try_reserve(1).is_err() {
            return Err(self.inner.error(name, Failure::Capacity));
        }
        members.push(*player);
        admission.memberships += 1;
        Ok(Value::Null)
    }
    /// `ForceRemovePlayer` (`Warcraft III.exe` 1.29.2.9231 `0x4908f0`):
    /// null force or null player is a no-op; removes an existing membership
    /// preserving order and releases its membership budget slot.
    fn force_remove_player(&mut self, args: &[Value]) -> Result<Value, Error> {
        let [force, player] = args else {
            return Err(self.inner.error(
                REMOVE_PLAYER,
                Failure::ForceState("expected force and player identities"),
            ));
        };
        let force = match force {
            Value::Null => match player {
                Value::Null | Value::Handle(_) => return Ok(Value::Null),
                _ => {
                    return Err(self.inner.error(
                        REMOVE_PLAYER,
                        Failure::ForceState("expected force and player identities"),
                    ));
                }
            },
            Value::Handle(id) => *id,
            _ => {
                return Err(self.inner.error(
                    REMOVE_PLAYER,
                    Failure::ForceState("expected force and player identities"),
                ));
            }
        };
        self.force_members(force)
            .map_err(|e| self.inner.error(REMOVE_PLAYER, e.failure))?;
        let player = match player {
            Value::Null => return Ok(Value::Null),
            Value::Handle(id) => *id,
            _ => {
                return Err(self.inner.error(
                    REMOVE_PLAYER,
                    Failure::ForceState("expected force and player identities"),
                ));
            }
        };
        self.player_settings(player)
            .map_err(|e| self.inner.error(REMOVE_PLAYER, e.failure))?;
        let at = usize::try_from(force.token() - 1)
            .map_err(|_| self.inner.error(REMOVE_PLAYER, Failure::Identity))?;
        let Entry::Force {
            members,
            live: true,
        } = &mut self.inner.arena[at]
        else {
            return Err(self.inner.error(REMOVE_PLAYER, Failure::WrongFamily));
        };
        let before = members.len();
        members.retain(|member| *member != player);
        let removed = before - members.len();
        if removed > 0 {
            let admission = self.forces.as_mut().expect("checked force admission");
            admission.memberships -= removed;
        }
        Ok(Value::Null)
    }
    /// `ForceClear` (`Warcraft III.exe` 1.29.2.9231 `0x4907a0`):
    /// null is a no-op; clears all explicit memberships and releases their budget slots.
    fn force_clear(&mut self, args: &[Value]) -> Result<Value, Error> {
        let [force] = args else {
            return Err(self
                .inner
                .error(CLEAR, Failure::ForceState("expected force identity")));
        };
        let force = match force {
            Value::Null => return Ok(Value::Null),
            Value::Handle(id) => *id,
            _ => {
                return Err(self
                    .inner
                    .error(CLEAR, Failure::ForceState("expected force identity")));
            }
        };
        self.force_members(force)
            .map_err(|e| self.inner.error(CLEAR, e.failure))?;
        let at = usize::try_from(force.token() - 1)
            .map_err(|_| self.inner.error(CLEAR, Failure::Identity))?;
        let Entry::Force {
            members,
            live: true,
        } = &mut self.inner.arena[at]
        else {
            return Err(self.inner.error(CLEAR, Failure::WrongFamily));
        };
        let removed = members.len();
        members.clear();
        if removed > 0 {
            let admission = self.forces.as_mut().expect("checked force admission");
            admission.memberships -= removed;
        }
        Ok(Value::Null)
    }
    /// `DestroyForce` (`Warcraft III.exe` 1.29.2.9231 `0x48f420`):
    /// null is a no-op; clears memberships, releases membership budget slots,
    /// and revokes the force identity without recycling its arena handle.
    fn destroy_force(&mut self, args: &[Value]) -> Result<Value, Error> {
        let [force] = args else {
            return Err(self
                .inner
                .error(DESTROY, Failure::ForceState("expected force identity")));
        };
        let force = match force {
            Value::Null => return Ok(Value::Null),
            Value::Handle(id) => *id,
            _ => {
                return Err(self
                    .inner
                    .error(DESTROY, Failure::ForceState("expected force identity")));
            }
        };
        self.force_members(force)
            .map_err(|e| self.inner.error(DESTROY, e.failure))?;
        let at = usize::try_from(force.token() - 1)
            .map_err(|_| self.inner.error(DESTROY, Failure::Identity))?;
        let Entry::Force { members, live } = &mut self.inner.arena[at] else {
            return Err(self.inner.error(DESTROY, Failure::WrongFamily));
        };
        let removed = members.len();
        members.clear();
        *live = false;
        if removed > 0 {
            let admission = self.forces.as_mut().expect("checked force admission");
            admission.memberships -= removed;
        }
        Ok(Value::Null)
    }
}
