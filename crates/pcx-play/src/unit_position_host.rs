use super::boolexpr_combinators::{BoolExpr, BoolExprStart};
use super::{Entry, Error, ExecutedUnit, Failure, NativeCallback, ObjectHost};
use crate::unit_placement::{Placement, Prepared};
use pcx_objects::editor::{FieldKind, FieldSource, SlkId};
use pcx_script::{HandleId, ScriptCall, Value};
use pcx_sim::world::{Definition, FieldValue};
use std::sync::Arc;

pub(super) struct Enumeration {
    native: &'static str,
    group: HandleId,
    candidates: Vec<HandleId>,
    next: usize,
    predicate: Arc<BoolExpr>,
    count: Option<crate::unit_placement::group_count::Cursor>,
}

impl ExecutedUnit {
    pub fn movement(&self) -> Result<crate::unit_placement::Movement, &'static str> {
        if let Some(movement) = self.morph.as_ref().and_then(super::UnitMorph::movement) {
            return Ok(movement);
        }
        crate::unit_placement::Movement::from_token(text(
            &self.definition,
            SlkId::UnitData,
            "movetp",
        )?)
    }
}

impl ObjectHost {
    #[cfg(feature = "test-fixtures")]
    pub fn diagnostic_placement(&mut self) -> Option<&mut Placement> {
        self.unit_placement.as_mut()
    }

    pub(crate) fn placement_spatial(&self) -> Option<&crate::spatial_pool::PoolOwner> {
        self.unit_placement.as_ref()?.spatial()
    }

    pub fn unit_placement_rules(&self) -> Option<&crate::unit_placement::Rules> {
        self.unit_placement.as_ref().map(Placement::rules)
    }

    /// Admit an initialization collision cache before any unit is created.
    /// This does not alias authored placements to executed identities.
    pub fn admit_unit_placement(&mut self, placement: Placement) -> Result<(), Error> {
        let fail = |detail| self.inner.error("CreateUnit", Failure::UnitState(detail));
        if self.unit_placement.is_some() || self.units.is_none() {
            return Err(fail(
                "unit catalog required, placement must be admitted once",
            ));
        }
        if self
            .inner
            .arena
            .iter()
            .any(|e| matches!(e, Entry::Unit { .. }))
        {
            return Err(fail("placement must precede executed units"));
        }
        if self
            .units
            .as_ref()
            .is_none_or(|u| u.source() != placement.source())
        {
            return Err(fail("placement and unit catalog sources differ"));
        }
        for (name, parameters, result) in [
            ("GetUnitX", &["unit"][..], "real"),
            ("GetUnitY", &["unit"][..], "real"),
            ("GetWidgetX", &["widget"][..], "real"),
            ("GetWidgetY", &["widget"][..], "real"),
            (
                "GroupEnumUnitsInRect",
                &["group", "rect", "boolexpr"][..],
                "nothing",
            ),
            (
                "GroupEnumUnitsOfPlayer",
                &["group", "player", "boolexpr"][..],
                "nothing",
            ),
            (
                "GroupEnumUnitsOfType",
                &["group", "string", "boolexpr"][..],
                "nothing",
            ),
            (
                "GroupEnumUnitsOfTypeCounted",
                &["group", "string", "boolexpr", "integer"][..],
                "nothing",
            ),
            (
                "GroupEnumUnitsInRectCounted",
                &["group", "rect", "boolexpr", "integer"][..],
                "nothing",
            ),
            (
                "GroupEnumUnitsInRangeCounted",
                &["group", "real", "real", "real", "boolexpr", "integer"][..],
                "nothing",
            ),
            (
                "GroupEnumUnitsInRangeOfLocCounted",
                &["group", "location", "real", "boolexpr", "integer"][..],
                "nothing",
            ),
            (
                "GroupEnumUnitsInRange",
                &["group", "real", "real", "real", "boolexpr"][..],
                "nothing",
            ),
            (
                "GroupEnumUnitsInRangeOfLoc",
                &["group", "location", "real", "boolexpr"][..],
                "nothing",
            ),
        ] {
            if !matches!(name, "GetUnitX" | "GetUnitY" | "GroupEnumUnitsInRect")
                && self.inner.program.natives().get(name).is_none()
            {
                continue;
            }
            Self::contract(
                &self.inner,
                name,
                parameters,
                result,
                matches!(name, "GetUnitX" | "GetUnitY"),
                None,
            )?;
            if self
                .inner
                .program
                .natives()
                .get(name)
                .expect("checked declaration")
                .source
                != self
                    .inner
                    .program
                    .natives()
                    .get("CreateUnit")
                    .expect("admitted unit declaration")
                    .source
            {
                return Err(self.inner.error(name, Failure::Source));
            }
        }
        if self.inner.program.natives().get("GetFilterUnit").is_some() {
            Self::contract(
                &self.inner,
                "GetFilterUnit",
                &[],
                "unit",
                true,
                Some("unit"),
            )?;
            if self
                .inner
                .program
                .natives()
                .get("GetFilterUnit")
                .expect("checked declaration")
                .source
                != self
                    .inner
                    .program
                    .natives()
                    .get("CreateUnit")
                    .expect("unit admission")
                    .source
            {
                return Err(self.inner.error("GetFilterUnit", Failure::Source));
            }
        }
        if self.group_limit.is_none() || !self.rectangles {
            return Err(fail("group and rectangle admission required"));
        }
        self.unit_placement = Some(placement);
        Ok(())
    }

    pub(super) fn prepare_unit_position(
        &mut self,
        record: &ExecutedUnit,
    ) -> Result<Option<Prepared>, Error> {
        let Some(placement) = &mut self.unit_placement else {
            return Ok(None);
        };
        let fail = |text| self.inner.error("CreateUnit", Failure::UnitState(text));
        let geometry = geometry(&record.definition).map_err(fail)?;
        placement
            .prepare_class(
                [record.x, record.y],
                geometry.radius,
                geometry.path,
                record.face,
                geometry.movement,
            )
            .map(|mut prepared| {
                if record.combat.as_ref().is_some_and(|combat| combat.dead) {
                    prepared.deactivate();
                }
                Some(prepared)
            })
            .map_err(|e| {
                self.inner
                    .error("CreateUnit", Failure::UnitPlacement(e.to_string()))
            })
    }

    fn rectangle_candidates(
        &self,
        group: &Value,
        rect: HandleId,
    ) -> Result<(HandleId, Vec<HandleId>), Error> {
        let name = "GroupEnumUnitsInRect";
        let group = self.inner.id(self.group_index(group, name)?, name)?;
        let [left, bottom, right, top] = self
            .rectangle_bounds(rect)
            .map_err(|e| self.inner.error(name, e.failure))?;
        let mut found = Vec::new();
        for (index, entry) in self.inner.arena.iter().enumerate() {
            if let Entry::Unit { record } = entry {
                if !record.shown {
                    continue;
                }
                let [x, y] = record.position.ok_or_else(|| {
                    self.inner
                        .error(name, Failure::UnitState("accepted unit position missing"))
                })?;
                // shortcut: centre containment and creation order; qualify native edge/order traces before widening fidelity claims.
                if left <= x && x <= right && bottom <= y && y <= top {
                    found
                        .try_reserve(1)
                        .map_err(|_| self.inner.error(name, Failure::Capacity))?;
                    found.push(self.inner.id(index, name)?);
                }
            }
        }
        Ok((group, found))
    }

    fn begin_type_count_call(
        &mut self,
        name: &str,
        args: &[Value],
        callbacks: bool,
    ) -> Result<Option<ScriptCall>, Error> {
        let (name, base, counted, arity) = match name {
            "GroupEnumUnitsOfType" => ("GroupEnumUnitsOfType", "GroupEnumUnitsOfType", false, 3),
            "GroupEnumUnitsOfTypeCounted" => (
                "GroupEnumUnitsOfTypeCounted",
                "GroupEnumUnitsOfType",
                true,
                4,
            ),
            "GroupEnumUnitsInRectCounted" => (
                "GroupEnumUnitsInRectCounted",
                "GroupEnumUnitsInRect",
                true,
                4,
            ),
            "GroupEnumUnitsInRangeCounted" => (
                "GroupEnumUnitsInRangeCounted",
                "GroupEnumUnitsInRange",
                true,
                6,
            ),
            "GroupEnumUnitsInRangeOfLocCounted" => (
                "GroupEnumUnitsInRangeOfLocCounted",
                "GroupEnumUnitsInRangeOfLoc",
                true,
                5,
            ),
            _ => return Ok(None),
        };
        if self.unit_placement.is_none() || self.inner.program.natives().get(name).is_none() {
            return Ok(None);
        }
        let result = (|| {
            if args.len() != arity {
                return Err(self.inner.error(name, Failure::Signature));
            }
            let query_args = if counted {
                &args[..args.len() - 1]
            } else {
                args
            };
            let (group, candidates) = match base {
                "GroupEnumUnitsOfType" => {
                    let rawcode = match &args[1] {
                        Value::Null => return Ok(Some(ScriptCall::Return(Value::Null))),
                        Value::Str(text) => self.unit_name_id(text)?,
                        _ => return Err(self.inner.error(name, Failure::Signature)),
                    };
                    let Some(rawcode) = rawcode else {
                        return Ok(Some(ScriptCall::Return(Value::Null)));
                    };
                    if matches!(args[0], Value::Null) {
                        return Ok(Some(ScriptCall::Return(Value::Null)));
                    }
                    let group = self.inner.id(self.group_index(&args[0], name)?, name)?;
                    let mut candidates = Vec::new();
                    for (index, entry) in self.inner.arena.iter().enumerate() {
                        // shortcut: creation-order snapshot; native all-unit traversal/mutation order remains unqualified.
                        if matches!(entry, Entry::Unit { record } if record.definition.rawcode == rawcode)
                        {
                            candidates
                                .try_reserve(1)
                                .map_err(|_| self.inner.error(name, Failure::Capacity))?;
                            candidates.push(self.inner.id(index, name)?);
                        }
                    }
                    (group, candidates)
                }
                "GroupEnumUnitsInRect" => {
                    if matches!(args[0], Value::Null) {
                        return Ok(Some(ScriptCall::Return(Value::Null)));
                    }
                    self.group_index(&args[0], name)?;
                    let rect = match &args[1] {
                        Value::Null => return Ok(Some(ScriptCall::Return(Value::Null))),
                        Value::Handle(rect) => *rect,
                        _ => return Err(self.inner.error(name, Failure::Signature)),
                    };
                    self.rectangle_candidates(&args[0], rect)?
                }
                _ => {
                    let Some(query) = self.range_candidates(base, query_args)? else {
                        return Ok(Some(ScriptCall::Return(Value::Null)));
                    };
                    query
                }
            };
            let predicate = match query_args.last() {
                Some(Value::Null) => None,
                Some(Value::Handle(filter)) if callbacks => {
                    Some(self.resolve_boolexpr(*filter, name)?)
                }
                _ => return Err(self.inner.error(name, Failure::Signature)),
            };
            let limit = if counted {
                let Some(Value::Int(count)) = args.last() else {
                    return Err(self.inner.error(name, Failure::Signature));
                };
                Some(*count)
            } else {
                None
            };
            let cursor = self
                .unit_placement
                .as_ref()
                .expect("checked placement")
                .rules()
                .group_count()
                .map_err(|e| self.inner.error(name, Failure::UnitActivity(e.to_string())))?
                .cursor(limit);
            self.begin_unit_enumeration_counted(name, group, candidates, predicate, Some(cursor))
        })();
        result.map_err(|e: Error| self.inner.error(name, e.failure))
    }

    pub(super) fn begin_rectangle_call(
        &mut self,
        name: &str,
        args: &[Value],
    ) -> Result<Option<ScriptCall>, Error> {
        if let Some(call) = self.begin_type_count_call(name, args, true)? {
            return Ok(Some(call));
        }
        let name = match name {
            "GroupEnumUnitsInRect" => "GroupEnumUnitsInRect",
            "GroupEnumUnitsOfPlayer" => "GroupEnumUnitsOfPlayer",
            "GroupEnumUnitsInRange" => "GroupEnumUnitsInRange",
            "GroupEnumUnitsInRangeOfLoc" => "GroupEnumUnitsInRangeOfLoc",
            _ => return Ok(None),
        };
        if self.unit_placement.is_none() || self.inner.program.natives().get(name).is_none() {
            return Ok(None);
        }
        if matches!(name, "GroupEnumUnitsInRange" | "GroupEnumUnitsInRangeOfLoc") {
            let Some((group, candidates)) = self.range_candidates(name, args)? else {
                return Ok(Some(ScriptCall::Return(Value::Null)));
            };
            let predicate = match args.last() {
                Some(Value::Null) => None,
                Some(Value::Handle(filter)) => Some(self.resolve_boolexpr(*filter, name)?),
                _ => return Err(self.inner.error(name, Failure::Signature)),
            };
            return self.begin_unit_enumeration(name, group, candidates, predicate);
        }
        if matches!(args, [_, _, Value::Null]) {
            return Ok(None);
        }
        let [group, Value::Handle(subject), Value::Handle(filter)] = args else {
            return Err(self.inner.error(
                name,
                Failure::UnitState("group, query handle and boolean expression required"),
            ));
        };
        let predicate = self.resolve_boolexpr(*filter, name)?;
        let (group, candidates) = if name == "GroupEnumUnitsOfPlayer" {
            self.player_candidates(group, *subject)?
        } else {
            self.rectangle_candidates(group, *subject)?
        };
        self.begin_unit_enumeration(name, group, candidates, Some(predicate))
    }

    fn range_candidates(
        &self,
        name: &'static str,
        args: &[Value],
    ) -> Result<Option<(HandleId, Vec<HandleId>)>, Error> {
        let fail = |detail| self.inner.error(name, Failure::UnitActivity(detail));
        let (group, center, radius) = match (name, args) {
            ("GroupEnumUnitsInRange", [group, x, y, radius, _]) => {
                let [Some(x), Some(y)] = [x, y].map(Value::as_real) else {
                    return Err(self.inner.error(name, Failure::Signature));
                };
                (group, [x, y], radius)
            }
            ("GroupEnumUnitsInRangeOfLoc", [_, Value::Null, _, _]) => return Ok(None),
            ("GroupEnumUnitsInRangeOfLoc", [group, location, radius, _]) => {
                if let Value::Handle(location) = location
                    && matches!(
                        self.inner.entry(*location)?,
                        Entry::Location { point: None }
                    )
                {
                    return Ok(None);
                }
                (group, self.location_point(location, name)?, radius)
            }
            _ => return Err(self.inner.error(name, Failure::Signature)),
        };
        if matches!(group, Value::Null) {
            return Ok(None);
        }
        let group = self.inner.id(self.group_index(group, name)?, name)?;
        let radius = radius
            .as_real()
            .ok_or_else(|| self.inner.error(name, Failure::Signature))?;
        let placement = self
            .unit_placement
            .as_ref()
            .expect("placement admission checked");
        let rules = placement
            .rules()
            .group_range()
            .map_err(|e| fail(e.to_string()))?;
        let query = rules
            .prepare(center, radius, placement.world_bounds()[0])
            .map_err(fail)?;
        let mut found = Vec::new();
        for (unit, record) in self.executed_units() {
            if !record.shown {
                continue;
            }
            let position = record
                .position
                .ok_or_else(|| fail("accepted unit position missing".into()))?;
            if query.contains(position).map_err(fail)? {
                // Locust changes spatial eligibility; its native entry-bit mapping is not qualified.
                if record
                    .abilities
                    .as_ref()
                    .is_some_and(|a| a.level(*b"Aloc") > 0)
                {
                    return Err(fail("Locust group-range eligibility is unqualified".into()));
                }
                found
                    .try_reserve(1)
                    .map_err(|_| self.inner.error(name, Failure::Capacity))?;
                found.push(unit);
            }
        }
        // shortcut: creation-order snapshot, replace after native spatial order and callback mutation are qualified.
        Ok(Some((group, found)))
    }

    fn player_candidates(
        &self,
        group: &Value,
        player: HandleId,
    ) -> Result<(HandleId, Vec<HandleId>), Error> {
        let name = "GroupEnumUnitsOfPlayer";
        let group = self.inner.id(self.group_index(group, name)?, name)?;
        self.player_settings(player)
            .map_err(|e| self.inner.error(name, e.failure))?;
        let mut candidates = Vec::new();
        for (index, entry) in self.inner.arena.iter().enumerate() {
            // shortcut: snapshot extant units in creation order; qualify native mutation/order traces before changing this policy.
            if matches!(entry, Entry::Unit { record } if record.owner == player) {
                candidates
                    .try_reserve(1)
                    .map_err(|_| self.inner.error(name, Failure::Capacity))?;
                candidates.push(self.inner.id(index, name)?);
            }
        }
        Ok((group, candidates))
    }

    /// Replace `group` with `candidates` that pass `predicate`, in order. Without a
    /// predicate every candidate joins immediately.
    pub(super) fn begin_unit_enumeration(
        &mut self,
        name: &'static str,
        group: HandleId,
        candidates: Vec<HandleId>,
        predicate: Option<Arc<BoolExpr>>,
    ) -> Result<Option<ScriptCall>, Error> {
        self.begin_unit_enumeration_counted(name, group, candidates, predicate, None)
    }

    fn begin_unit_enumeration_counted(
        &mut self,
        name: &'static str,
        group: HandleId,
        mut candidates: Vec<HandleId>,
        predicate: Option<Arc<BoolExpr>>,
        count: Option<crate::unit_placement::group_count::Cursor>,
    ) -> Result<Option<ScriptCall>, Error> {
        if count.is_some_and(|c| c.full()) {
            candidates.clear();
        } else if predicate.is_none()
            && let Some(mut cursor) = count
        {
            let length = candidates
                .iter()
                .take_while(|_| {
                    if cursor.full() {
                        return false;
                    }
                    cursor.insert();
                    true
                })
                .count();
            candidates.truncate(length);
        }
        let Some(predicate) = predicate.filter(|_| !candidates.is_empty()) else {
            let retained = self.members.iter().filter(|(g, _)| *g != group).count();
            if candidates.len() > self.group_limit.unwrap_or(0).saturating_sub(retained) {
                return Err(self.inner.error(name, Failure::Budget("group membership")));
            }
            self.members
                .try_reserve(candidates.len())
                .map_err(|_| self.inner.error(name, Failure::Capacity))?;
            self.members.retain(|(g, _)| *g != group);
            self.members
                .extend(candidates.into_iter().map(|unit| (group, unit)));
            return Ok(Some(ScriptCall::Return(Value::Null)));
        };
        if self.callbacks.len() >= pcx_script::eval::MAX_CALL_DEPTH as usize {
            return Err(self
                .inner
                .error(name, Failure::Budget("nested native callbacks")));
        }
        self.callbacks
            .try_reserve(1)
            .map_err(|_| self.inner.error(name, Failure::Capacity))?;
        self.members.retain(|(g, _)| *g != group);
        // shortcut: new births during a predicate join the next query; qualify mutable spatial iteration before extending it.
        self.callbacks.push(NativeCallback::Rectangle(Enumeration {
            native: name,
            group,
            candidates,
            next: 0,
            predicate,
            count,
        }));
        self.advance_rectangle_call().map(Some)
    }

    fn advance_rectangle_call(&mut self) -> Result<ScriptCall, Error> {
        loop {
            let (name, group, candidate, predicate) = match self.callbacks.last_mut() {
                Some(NativeCallback::Rectangle(frame)) => {
                    if frame.next >= frame.candidates.len()
                        || frame.count.is_some_and(|count| count.full())
                    {
                        self.callbacks.pop();
                        return Ok(ScriptCall::Return(Value::Null));
                    }
                    frame.next += 1;
                    (
                        frame.native,
                        frame.group,
                        frame.candidates[frame.next - 1],
                        Arc::clone(&frame.predicate),
                    )
                }
                _ => {
                    return Err(self.inner.error(
                        "unit enumeration",
                        Failure::UnitState("no active unit predicate"),
                    ));
                }
            };
            match self.start_boolexpr(&predicate, name)? {
                BoolExprStart::Call(function) => return Ok(ScriptCall::Call(function)),
                BoolExprStart::Immediate(accepted) => {
                    let inserted = accepted && !self.members.contains(&(group, candidate));
                    if inserted {
                        if self.members.len() >= self.group_limit.unwrap_or(0) {
                            return Err(self
                                .inner
                                .error(name, Failure::Budget("group membership")));
                        }
                        self.members
                            .try_reserve(1)
                            .map_err(|_| self.inner.error(name, Failure::Capacity))?;
                        self.members.push((group, candidate));
                    }
                    let Some(NativeCallback::Rectangle(frame)) = self.callbacks.last_mut() else {
                        unreachable!("active rectangle predicate");
                    };
                    if inserted && let Some(count) = &mut frame.count {
                        count.insert();
                    }
                }
            }
        }
    }

    pub(super) fn continue_rectangle_call(&mut self, value: Value) -> Result<ScriptCall, Error> {
        let name = match self.callbacks.last() {
            Some(NativeCallback::Rectangle(frame)) => frame.native,
            _ => "unit enumeration",
        };
        let Value::Bool(accepted) = value else {
            return Err(self
                .inner
                .error(name, Failure::UnitState("predicate did not return boolean")));
        };
        let Some(NativeCallback::Rectangle(frame)) = self.callbacks.last() else {
            return Err(self
                .inner
                .error(name, Failure::UnitState("no active unit predicate")));
        };
        let group = frame.group;
        let candidate = frame.candidates[frame.next - 1];
        match self.inner.entry(group)? {
            Entry::Group { live: true } => {}
            _ => return Err(self.inner.error(name, Failure::Identity)),
        }
        let inserted = accepted && !self.members.contains(&(group, candidate));
        if inserted {
            if self.members.len() >= self.group_limit.unwrap_or(0) {
                return Err(self.inner.error(name, Failure::Budget("group membership")));
            }
            self.members
                .try_reserve(1)
                .map_err(|_| self.inner.error(name, Failure::Capacity))?;
            self.members.push((group, candidate));
        }
        let Some(NativeCallback::Rectangle(frame)) = self.callbacks.last_mut() else {
            unreachable!("active rectangle predicate");
        };
        if inserted && let Some(count) = &mut frame.count {
            count.insert();
        }
        if frame.next < frame.candidates.len() && !frame.count.is_some_and(|count| count.full()) {
            return self.advance_rectangle_call();
        }
        self.callbacks.pop();
        Ok(ScriptCall::Return(Value::Null))
    }

    pub(super) fn unit_position_native(
        &mut self,
        name: &str,
        args: &[Value],
    ) -> Option<Result<Value, Error>> {
        self.unit_placement.as_ref()?;
        match self.begin_type_count_call(name, args, false) {
            Ok(Some(ScriptCall::Return(value))) => return Some(Ok(value)),
            Err(error) => return Some(Err(error)),
            Ok(Some(ScriptCall::Call(_) | ScriptCall::Spawn(_))) => {
                unreachable!("direct enumeration has no predicate")
            }
            Ok(None) => {}
        }
        if name == "GetFilterUnit" {
            self.inner.program.natives().get(name)?;
            return Some(if args.is_empty() {
                Ok(self
                    .callbacks
                    .iter()
                    .rev()
                    .find_map(|frame| match frame {
                        NativeCallback::Region(frame) => frame
                            .active
                            .as_ref()
                            .and_then(|event| event.subject.unit)
                            .map(Value::Handle),
                        NativeCallback::Rectangle(frame) => {
                            Some(Value::Handle(frame.candidates[frame.next - 1]))
                        }
                        _ => None,
                    })
                    .or_else(|| self.range_filter_unit().map(Value::Handle))
                    .or_else(|| self.events.subject.unit.map(Value::Handle))
                    .unwrap_or(Value::Null))
            } else {
                Err(self
                    .inner
                    .error(name, Failure::UnitState("no arguments expected")))
            });
        }
        if !matches!(
            name,
            "GetUnitX"
                | "GetUnitY"
                | "GetWidgetX"
                | "GetWidgetY"
                | "GroupEnumUnitsInRect"
                | "GroupEnumUnitsOfPlayer"
                | "GroupEnumUnitsInRange"
                | "GroupEnumUnitsInRangeOfLoc"
        ) {
            return None;
        }
        self.inner.program.natives().get(name)?;
        Some((|| {
            if matches!(name, "GroupEnumUnitsInRange" | "GroupEnumUnitsInRangeOfLoc") {
                if !matches!(args.last(), Some(Value::Null)) {
                    return Err(self.inner.error(
                        name,
                        Failure::UnitState(
                            "filtered unit enumeration requires the owned VM callback path",
                        ),
                    ));
                }
                let name = if name == "GroupEnumUnitsInRange" {
                    "GroupEnumUnitsInRange"
                } else {
                    "GroupEnumUnitsInRangeOfLoc"
                };
                if let Some((group, candidates)) = self.range_candidates(name, args)? {
                    self.begin_unit_enumeration(name, group, candidates, None)?;
                }
                return Ok(Value::Null);
            }
            let fail = |detail| self.inner.error(name, Failure::UnitState(detail));
            if matches!(name, "GetWidgetX" | "GetWidgetY") {
                let id = match args {
                    [Value::Handle(id)] => *id,
                    // Exe 0x497e20 / 0x497e60 return the untouched static float (0.0) when
                    // the handle resolves to no widget object (0x483ba0), including null.
                    [Value::Null] => return Ok(Value::Real(0.0)),
                    _ => return Err(fail("one widget required")),
                };
                let axis = usize::from(name == "GetWidgetY");
                let coord = match self
                    .inner
                    .entry(id)
                    .map_err(|e| self.inner.error(name, e.failure))?
                {
                    Entry::Unit { record } => {
                        let stored = record
                            .position
                            .ok_or_else(|| fail("accepted unit position missing"))?;
                        let position = self
                            .timer_game_time()
                            .and_then(|now| self.extrapolated_unit_position(id, now))
                            .unwrap_or(stored);
                        position[axis]
                    }
                    Entry::RemovedUnit { location, .. } => {
                        let now = self.timer_game_time();
                        match location {
                            Some((at, point)) if now == Some(*at) => point[axis],
                            _ => 0.0,
                        }
                    }
                    Entry::Destructable { creation, .. } => [creation.x, creation.y][axis],
                    Entry::RemovedDestructable => 0.0,
                    Entry::Item { record } => [record.x, record.y][axis],
                    Entry::RemovedItem => 0.0,
                    _ => return Err(self.inner.error(name, Failure::WrongFamily)),
                };
                return Ok(Value::Real(coord));
            }
            if matches!(name, "GetUnitX" | "GetUnitY") {
                let id = match args {
                    [Value::Handle(id)] => *id,
                    // Exe 0x497d70 / 0x497db0 read the untouched static float when the
                    // handle is not a unit, including a null unit.
                    [Value::Null] => return Ok(Value::Real(0.0)),
                    _ => return Err(fail("one executed unit required")),
                };
                // A removed unit answers its removal-time point during the removal tick, as
                // `GetUnitLoc` does (client probes: docs/re-notes/post-escape-getunitloc.md).
                // Later it answers 0.0: exe 0x497d70 (GetUnitX) and 0x497db0 (GetUnitY) return
                // the never-written static float at 0x112d88c (bss) when the handle resolves to
                // no unit object. That a removed handle resolves to none after the removal tick
                // is an inference. The shipped Human05 conversion conditions ask for the
                // coordinates of a unit an earlier trigger of the same event already replaced.
                if let Ok(Entry::RemovedUnit { location, .. }) = self.inner.entry(id) {
                    let now = self.timer_game_time();
                    return Ok(Value::Real(match location {
                        Some((at, point)) if now == Some(*at) => {
                            point[usize::from(name == "GetUnitY")]
                        }
                        _ => 0.0,
                    }));
                }
                let stored = self
                    .executed_unit(id)
                    .map_err(|e| self.inner.error(name, e.failure))?
                    .position
                    .ok_or_else(|| fail("accepted unit position missing"))?;
                // Exe 0x497d70 / 0x497db0 -> 0x7fcc50 -> 0x7fe810 -> 0x8ae7c0 + 0x613110
                // extrapolate pos + vel * dt within the physics step period.
                let position = self
                    .timer_game_time()
                    .and_then(|now| self.extrapolated_unit_position(id, now))
                    .unwrap_or(stored);
                return Ok(Value::Real(position[usize::from(name == "GetUnitY")]));
            }
            let [group, Value::Handle(subject), Value::Null] = args else {
                return Err(fail(
                    "filtered unit enumeration requires the owned VM callback path",
                ));
            };
            let (group, found) = if name == "GroupEnumUnitsOfPlayer" {
                self.player_candidates(group, *subject)?
            } else {
                self.rectangle_candidates(group, *subject)?
            };
            let retained = self.members.iter().filter(|(g, _)| *g != group).count();
            if found.len() > self.group_limit.unwrap_or(0).saturating_sub(retained) {
                return Err(self.inner.error(name, Failure::Budget("group membership")));
            }
            self.members
                .try_reserve(found.len())
                .map_err(|_| self.inner.error(name, Failure::Capacity))?;
            self.members.retain(|(g, _)| *g != group);
            self.members
                .extend(found.into_iter().map(|unit| (group, unit)));
            Ok(Value::Null)
        })())
    }
}

pub(super) fn field<'a>(
    definition: &'a Definition,
    slk: SlkId,
    column: &str,
    kinds: &[FieldKind],
) -> Result<&'a FieldValue, &'static str> {
    let mut found = definition.fields.iter().filter(|(id, f)| f.metadata.as_ref().is_some_and(|m|
        m.fourcc == **id && m.from == SlkId::UnitMetaData && m.index == -1
        && kinds.contains(&m.kind)
        && matches!(&m.source, FieldSource::Column { slk: s, column: c } if *s == slk && c == column)));
    let (_, value) = found.next().ok_or("missing placement catalog field")?;
    if found.next().is_some() {
        return Err("ambiguous placement catalog field");
    }
    value
        .value
        .as_ref()
        .map_err(|_| "unsupported placement catalog field")
}

pub(super) fn text<'a>(
    definition: &'a Definition,
    slk: SlkId,
    column: &str,
) -> Result<&'a str, &'static str> {
    match field(definition, slk, column, &[FieldKind::Token])? {
        FieldValue::Cell(value) => Ok(value),
        FieldValue::Override(pcx_objects::Value::Str(value)) => {
            std::str::from_utf8(value).map_err(|_| "non-UTF8 placement field")
        }
        _ => Err("text placement field required"),
    }
}

pub(super) struct Geometry<'a> {
    pub radius: Option<f32>,
    pub path: &'a str,
    pub movement: crate::unit_placement::Movement,
}

pub(super) fn geometry(definition: &Definition) -> Result<Geometry<'_>, &'static str> {
    let movement = text(definition, SlkId::UnitData, "movetp")?;
    let path = text(definition, SlkId::UnitData, "pathTex")?;
    let class = crate::unit_placement::Movement::from_token(movement)?;
    let radius = match movement {
        "_" | "none" | "" => None,
        "foot" | "horse" | "hover" | "fly" | "float" | "amph" => {
            let value = field(
                definition,
                SlkId::UnitBalance,
                "collision",
                &[FieldKind::Real, FieldKind::Unreal],
            )?;
            let radius = match value {
                FieldValue::Cell(value) => value.parse::<f32>().ok(),
                FieldValue::Override(
                    pcx_objects::Value::Real(value) | pcx_objects::Value::Unreal(value),
                ) => Some(*value),
                _ => None,
            }
            .filter(|v| v.is_finite() && *v >= 0.0)
            .ok_or("finite collision radius required")?;
            Some(radius)
        }
        _ => return Err("movement type is outside admitted creation placement"),
    };
    Ok(Geometry {
        radius,
        path,
        movement: class,
    })
}
