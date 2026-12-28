//! Canonical logical/visual heading state on the source physics request.
use super::*;
use crate::{native_game_clock::Point, script_random::real, unit_activity::heading};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Heading {
    pub(crate) state: heading::visual::State,
    /// Native `CPoPos+0x80/+0x84` linear velocity vector updated by `0x8b01c0`.
    pub(crate) velocity: [f32; 2],
    pub(crate) speed: f32,
    pub(crate) window: f32,
    pub(crate) selector: usize,
    pub(crate) target: Option<Target>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Target {
    Unit(HandleId),
    Attack(HandleId),
    Static(heading::timed::Target),
}

#[derive(Clone, Copy)]
pub(crate) struct Properties {
    speed: f32,
    window: f32,
    selector: usize,
}

impl Heading {
    pub(super) fn properties(self) -> Properties {
        Properties {
            speed: self.speed,
            window: self.window,
            selector: self.selector,
        }
    }
    pub(super) fn set_properties(&mut self, properties: Properties) {
        self.speed = properties.speed;
        self.window = properties.window;
        self.selector = properties.selector;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Phase {
    Ready,
    VisualPending { at: Point },
}

#[derive(Clone, Debug)]
pub(crate) struct Request {
    pub(crate) period: u32,
    pub(crate) next: Point,
    /// Game time stamped by the last completed `0x8bc740` physics step (`0x8ae800`).
    pub(crate) last_stamp: Option<f64>,
    pub(crate) phase: Phase,
    pub(crate) fault: Option<String>,
}

impl ObjectHost {
    fn heading_error(&self, message: impl Into<String>) -> Error {
        self.inner
            .error("unit heading", Failure::UnitActivity(message.into()))
    }

    pub(crate) fn prepare_unit_heading(
        &self,
        definition: &Definition,
        face: f32,
    ) -> Result<Option<Heading>, Error> {
        let Some(rules) = self
            .unit_activity
            .as_ref()
            .and_then(|s| s.rules.heading_rules())
        else {
            return Ok(None);
        };
        let profile = rules
            .profile
            .as_ref()
            .ok_or_else(|| self.heading_error("heading profile source missing"))?;
        let numeric = self
            .numeric
            .as_ref()
            .ok_or_else(|| self.heading_error("heading numeric source missing"))?;
        let cell = |name: &str| -> Result<f32, Error> {
            let mut fields = matching_columns(definition, SlkId::UnitData, name);
            let (_, field) = fields
                .next()
                .ok_or_else(|| self.heading_error(format!("missing UnitData/{name}")))?;
            if fields.next().is_some() {
                return Err(self.heading_error(format!("ambiguous UnitData/{name}")));
            }
            let value = match field
                .value
                .as_ref()
                .map_err(|e| self.heading_error(format!("UnitData/{name}: {e:?}")))?
            {
                FieldValue::Cell(text) => profile
                    .authored(numeric, text)
                    .map_err(|e| self.heading_error(e))?,
                FieldValue::Override(pcx_objects::Value::Int(value)) => f32::from_bits(
                    real::from_i32(*value as i32).map_err(|e| self.heading_error(e.to_string()))?,
                ),
                FieldValue::Override(
                    pcx_objects::Value::Real(value) | pcx_objects::Value::Unreal(value),
                ) => *value,
                _ => return Err(self.heading_error(format!("unsupported UnitData/{name}"))),
            };
            if !value.is_finite() || value < profile.zero {
                return Err(
                    self.heading_error(format!("nonnegative finite UnitData/{name} required"))
                );
            }
            Ok(value)
        };
        let speed = cell(&profile.turn_column)?;
        let window = cell(&profile.window_column)?;
        let selector = cell(&profile.selector_column)?;
        // Native CreateUnit (0x48ee47..0x48ee53) performs no sign/range check on `face`;
        // it converts deg -> rad via soft_mul(face, 0x10db0f8) and passes it to 0x8aead0
        // (`rules.normalize`), with CUnit::Init (0x66f087) passing snap=1 so visual +0xc8
        // starts equal to normalized logical +0x8c.
        if selector.fract() != profile.zero || selector > u8::MAX as f32 || !face.is_finite() {
            return Err(self.heading_error("heading selector or initial angle is unqualified"));
        }
        let logical = rules
            .normalize(
                numeric,
                profile.radians(face).map_err(|e| self.heading_error(e))?,
            )
            .map_err(|e| self.heading_error(e.to_string()))?;
        if speed >= rules.full_turn
            || profile.radians(window).map_err(|e| self.heading_error(e))? >= rules.full_turn
        {
            return Err(self
                .heading_error("multi-revolution property setter normalization is not qualified"));
        }
        let speed = rules
            .normalize(numeric, speed)
            .map_err(|e| self.heading_error(e.to_string()))?
            .max(profile.minimum_turn);
        let window = rules
            .normalize(
                numeric,
                profile.radians(window).map_err(|e| self.heading_error(e))?,
            )
            .map_err(|e| self.heading_error(e.to_string()))?;
        let selector = (selector as u32 & profile.selector_mask) as usize;
        if rules
            .visual
            .as_ref()
            .is_none_or(|v| selector >= v.curves.len())
        {
            return Err(self.heading_error("heading orientation selector is not admitted"));
        }
        Ok(Some(Heading {
            state: heading::visual::State {
                logical,
                angle: logical,
                velocity: profile.zero,
            },
            velocity: [profile.zero, profile.zero],
            speed,
            window,
            selector,
            target: None,
        }))
    }

    /// Prepare before a caller changes animation, resources, position or swing state.
    pub(crate) fn prepare_native_unit_facing(
        &self,
        unit: HandleId,
        face: f32,
    ) -> Result<Option<Heading>, Error> {
        if !self.native_clock_driving() {
            return Ok(None);
        }
        let Some(mut current) = self
            .executed_unit(unit)?
            .activity
            .as_ref()
            .and_then(|a| a.heading)
        else {
            return Ok(None);
        };
        let rules = self
            .unit_activity
            .as_ref()
            .and_then(|s| s.rules.heading_rules())
            .ok_or_else(|| self.heading_error("heading source missing"))?;
        let profile = rules
            .profile
            .as_ref()
            .ok_or_else(|| self.heading_error("heading profile missing"))?;
        if !face.is_finite() {
            return Err(self.heading_error("finite script heading required"));
        }
        let numeric = self
            .numeric
            .as_ref()
            .ok_or_else(|| self.heading_error("heading numeric source missing"))?;
        current.state.logical = rules
            .normalize(
                numeric,
                profile.radians(face).map_err(|e| self.heading_error(e))?,
            )
            .map_err(|e| self.heading_error(e.to_string()))?;
        Ok(Some(current))
    }

    /// Update a heading's logical angle in degrees without snapping visual orientation (`snap=0`,
    /// matching `0x7fe7c0(&rad, 0)` used by `CAbilityRoot` attach `0xb8f470`).
    pub(crate) fn apply_native_logical_heading(
        &self,
        heading: &mut Heading,
        degrees: f32,
    ) -> Result<(), String> {
        let rules = self
            .unit_activity
            .as_ref()
            .and_then(|s| s.rules.heading_rules())
            .ok_or("heading source missing")?;
        let profile = rules.profile.as_ref().ok_or("heading profile missing")?;
        if !degrees.is_finite() {
            return Err("finite logical heading required".into());
        }
        let numeric = self
            .numeric
            .as_ref()
            .ok_or("heading numeric source missing")?;
        heading.state.logical = rules
            .normalize(numeric, profile.radians(degrees)?)
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub(super) fn prepare_native_timed_facing(
        &self,
        unit: HandleId,
        face: f32,
        duration: f32,
    ) -> Result<Heading, Error> {
        let record = self.executed_unit(unit)?;
        let mut heading = record
            .activity
            .as_ref()
            .and_then(|a| a.heading)
            .ok_or_else(|| self.heading_error("timed heading state missing"))?;
        let rules = self
            .unit_activity
            .as_ref()
            .and_then(|s| s.rules.heading_rules())
            .ok_or_else(|| self.heading_error("timed heading rules missing"))?;
        let profile = rules
            .profile
            .as_ref()
            .ok_or_else(|| self.heading_error("timed heading profile missing"))?;
        let timed = rules
            .timed
            .as_ref()
            .ok_or_else(|| self.heading_error("timed heading controller source missing"))?;
        let numeric = self
            .numeric
            .as_ref()
            .ok_or_else(|| self.heading_error("timed heading numeric source missing"))?;
        let position = record
            .position
            .ok_or_else(|| self.heading_error("timed heading position missing"))?;
        let angle = profile.radians(face).map_err(|e| self.heading_error(e))?;
        let Some(target) = timed
            .prepare(
                rules,
                numeric,
                position,
                heading.state.angle,
                angle,
                duration,
            )
            .map_err(|e| self.heading_error(e))?
        else {
            return Ok(heading);
        };
        let activity = record.activity.as_ref().expect("timed activity");
        let current_order = self.current_unit_order(unit)?;
        // Native SetUnitFacingTimed (0x4ab450..0x4ab594 -> 0x800140) performs zero
        // unit-state refusals (no acquire-range, weapon, hidden, movable, paused, dead,
        // order, combat, captain, harvest, morph, construction, or training checks): it
        // computes `delta / duration` and installs a facing task on `[unit+0x26c]`.
        // Skip storing a stale Target::Static only when another host subsystem currently
        // owns the heading slot or would trip `begin_native_physics` /
        // `require_no_static_heading` (e.g. moving, turning, active order, combat,
        // harvest, morph, construction, training, or curse relation).
        let active_owner = activity.motion.is_some()
            || activity.turn.is_some()
            || activity.follow.is_some()
            || activity.patrol.is_some()
            || current_order != 0
            || self.harvest_owns_unit(unit)
            || self.curse_has_form_relation(unit)
            || record.morph.is_some()
            || record.construction.is_some()
            || record.admitted_order.is_some_and(|(_, active)| active)
            || !self.queued_orders(unit).is_empty()
            || self.producer_has_training(unit)
            || self.autocast_has_curse_phase(unit)
            || record.combat.as_ref().is_some_and(|combat| {
                combat.target.is_some()
                    || combat.attack_destination.is_some()
                    || combat.ground_target.is_some()
                    || combat.swing.is_some()
            });
        if active_owner {
            return Ok(heading);
        }
        heading.target = Some(Target::Static(target));
        Ok(heading)
    }

    pub(crate) fn require_no_static_heading(
        &self,
        unit: HandleId,
        name: &str,
    ) -> Result<(), Error> {
        if self.native_clock_driving()
            && self
                .executed_unit(unit)
                .ok()
                .and_then(|r| r.activity.as_ref())
                .and_then(|a| a.heading)
                .is_some_and(|h| matches!(h.target, Some(Target::Static(_))))
        {
            return Err(self.inner.error(
                name,
                Failure::UnitActivity(
                    "transition during a static timed-facing relation is not qualified".into(),
                ),
            ));
        }
        Ok(())
    }

    /// Native `0x800140` writes the static timed-facing target into the same
    /// heading slot (`[unit+0x26c]`) that movement/point-order steering
    /// (`0x8b00a3`) overwrites. Clear `Target::Static` before dispatching a
    /// well-formed `IssuePointOrder*` (and let the caller restore `previous` if
    /// the order does not return `Ok(Bool(true))`).
    pub(crate) fn clear_static_heading_for_point_order(
        &mut self,
        name: &str,
        args: &[Value],
    ) -> Option<(HandleId, Heading)> {
        self.clear_static_heading_for_point_order_inner(name, args, self.native_clock_driving())
    }

    fn clear_static_heading_for_point_order_inner(
        &mut self,
        name: &str,
        args: &[Value],
        clock_driving: bool,
    ) -> Option<(HandleId, Heading)> {
        if !matches!(
            name,
            "IssuePointOrder"
                | "IssuePointOrderById"
                | "IssuePointOrderLoc"
                | "IssuePointOrderByIdLoc"
        ) || self.inner.program.natives().get(name).is_none()
            || !clock_driving
        {
            return None;
        }
        let Some(Value::Handle(unit)) = args.first() else {
            return None;
        };
        let unit = *unit;
        let order_shape_ok = match args.get(1) {
            Some(Value::Int(_)) => name.contains("ById"),
            Some(Value::Str(_)) => !name.contains("ById"),
            _ => false,
        };
        let point_ok = if name.ends_with("Loc") {
            args.len() == 3 && self.location_point(&args[2], name).is_ok()
        } else {
            matches!(args, [_, _, Value::Real(x), Value::Real(y)] if x.is_finite() && y.is_finite())
        };
        if !order_shape_ok || !point_ok {
            return None;
        }
        if let Ok(Entry::Unit { record }) = self.inner.entry_mut(unit)
            && let Some(heading) = record.activity.as_mut().and_then(|a| a.heading.as_mut())
            && matches!(heading.target, Some(Target::Static(_)))
        {
            let previous = *heading;
            heading.target = None;
            Some((unit, previous))
        } else {
            None
        }
    }

    #[cfg(test)]
    pub(crate) fn test_static_heading_point_order_roundtrip(&mut self, unit: HandleId) {
        let static_heading = Heading {
            state: heading::visual::State {
                logical: 0.0,
                angle: 0.0,
                velocity: 0.0,
            },
            velocity: [0.0, 0.0],
            speed: 1.0,
            window: 0.25,
            selector: 0,
            target: Some(Target::Static(heading::timed::Target {
                point: [16.01, 16.0],
                speed: 1.0,
            })),
        };
        self.commit_native_heading_target(unit, static_heading);
        let has_static = |h: &Self| {
            h.executed_unit(unit)
                .ok()
                .and_then(|r| r.activity.as_ref())
                .and_then(|a| a.heading)
                .is_some_and(|hd| matches!(hd.target, Some(Target::Static(_))))
        };
        assert!(has_static(self));
        // Malformed point order leaves Target::Static untouched.
        assert!(
            self.clear_static_heading_for_point_order_inner(
                "IssuePointOrder",
                &[
                    Value::Handle(unit),
                    Value::Str("move".into()),
                    Value::Real(f32::NAN),
                    Value::Real(16.0),
                ],
                true,
            )
            .is_none()
        );
        assert!(has_static(self));
        // Well-formed IssuePointOrder clears Target::Static and is not refused.
        assert!(
            self.check_static_heading_transition(
                "IssuePointOrder",
                &[
                    Value::Handle(unit),
                    Value::Str("move".into()),
                    Value::Real(48.0),
                    Value::Real(16.0),
                ],
            )
            .is_ok()
        );
        let saved = self
            .clear_static_heading_for_point_order_inner(
                "IssuePointOrder",
                &[
                    Value::Handle(unit),
                    Value::Str("move".into()),
                    Value::Real(48.0),
                    Value::Real(16.0),
                ],
                true,
            )
            .expect("saved static heading");
        assert!(!has_static(self));
        // Restoring after a rejected/false order reinstates Target::Static.
        self.commit_native_heading_target(saved.0, saved.1);
        assert!(has_static(self));
    }

    pub(crate) fn check_static_heading_transition(
        &self,
        name: &str,
        args: &[Value],
    ) -> Result<(), Error> {
        if self.inner.program.natives().get(name).is_none() {
            return Ok(());
        }
        let Some(Value::Handle(unit)) = args.first() else {
            return Ok(());
        };
        let Ok(record) = self.executed_unit(*unit) else {
            return Ok(());
        };
        if !self.native_clock_driving()
            || record
                .activity
                .as_ref()
                .and_then(|a| a.heading)
                .is_none_or(|h| !matches!(h.target, Some(Target::Static(_))))
        {
            return Ok(());
        }
        let order_shape = |value: Option<&Value>| match value {
            Some(Value::Int(_)) => name.contains("ById"),
            Some(Value::Str(_)) => !name.contains("ById"),
            _ => false,
        };
        let guarded = match name {
            "IssueImmediateOrder" | "IssueImmediateOrderById" => {
                let order = match args.get(1) {
                    Some(Value::Str(order)) if name == "IssueImmediateOrder" => {
                        self.order_registry.as_ref().and_then(|r| r.id(order))
                    }
                    Some(Value::Int(order)) if name == "IssueImmediateOrderById" => Some(*order),
                    _ => None,
                };
                args.len() == 2
                    && match args.get(1) {
                        Some(Value::Str(_)) if name == "IssueImmediateOrder" => order.is_some(),
                        Some(Value::Int(value)) if name == "IssueImmediateOrderById" => *value != 0,
                        _ => false,
                    }
                    && order != self.activity_stop_order()
            }
            "IssuePointOrder"
            | "IssuePointOrderById"
            | "IssuePointOrderLoc"
            | "IssuePointOrderByIdLoc" => false,
            "IssueBuildOrder" | "IssueBuildOrderById" => {
                order_shape(args.get(1))
                    && if name.ends_with("Loc") {
                        args.len() == 3 && self.location_point(&args[2], name).is_ok()
                    } else {
                        matches!(args, [_, _, Value::Real(x), Value::Real(y)] if x.is_finite() && y.is_finite())
                    }
            }
            "IssueTargetOrder" | "IssueTargetOrderById" => {
                order_shape(args.get(1))
                    && matches!(args,
                [_, _, Value::Handle(target)] if matches!(self.inner.entry(*target), Ok(Entry::Unit { .. } | Entry::Destructable { .. } | Entry::Item { .. })))
            }
            "SetUnitAcquireRange" => {
                matches!(args, [_, Value::Real(range)] if range.is_finite() && record.acquire_range != Some(*range))
            }
            "PauseUnit" => matches!(args, [_, Value::Bool(true)]),
            "ShowUnit" => record.shown && matches!(args, [_, Value::Bool(false)]),
            "SetUnitOwner" => {
                matches!(args, [_, Value::Handle(owner), Value::Bool(_)] if *owner != record.owner && matches!(self.inner.entry(*owner), Ok(Entry::Player { .. })))
            }
            "SetUnitPathing" => {
                matches!(args, [_, Value::Bool(on)] if record.activity.as_ref().is_some_and(|a| a.pathing_off == *on))
            }
            "SetUnitPosition" => match args {
                [_, Value::Real(x), Value::Real(y)] if x.is_finite() && y.is_finite() => {
                    record.position != Some([*x, *y])
                }
                _ => false,
            },
            "SetUnitPositionLoc" => (args.len() == 2)
                .then_some(args.get(1))
                .flatten()
                .and_then(|v| self.location_point(v, name).ok())
                .is_some_and(|p| record.position != Some(p)),
            _ => false,
        };
        if guarded {
            self.require_no_static_heading(*unit, name)?;
        }
        Ok(())
    }

    pub(crate) fn prepare_native_unit_look_at(
        &self,
        unit: HandleId,
        from: [f32; 2],
        to: [f32; 2],
    ) -> Result<Option<Heading>, Error> {
        if !self.native_clock_driving() {
            return Ok(None);
        }
        self.require_no_static_heading(unit, "attack facing")?;
        let Some(mut current) = self
            .executed_unit(unit)?
            .activity
            .as_ref()
            .and_then(|a| a.heading)
        else {
            return Ok(None);
        };
        let rules = self
            .unit_activity
            .as_ref()
            .and_then(|s| s.rules.heading_rules())
            .ok_or_else(|| self.heading_error("heading source missing"))?;
        let profile = rules
            .profile
            .as_ref()
            .ok_or_else(|| self.heading_error("heading profile missing"))?;
        let numeric = self
            .numeric
            .as_ref()
            .ok_or_else(|| self.heading_error("heading numeric source missing"))?;
        let vector = [
            f32::from_bits(
                real::sub(to[0].to_bits(), from[0].to_bits())
                    .map_err(|e| self.heading_error(e.to_string()))?,
            ),
            f32::from_bits(
                real::sub(to[1].to_bits(), from[1].to_bits())
                    .map_err(|e| self.heading_error(e.to_string()))?,
            ),
        ];
        current.state.logical = rules
            .normalize(
                numeric,
                profile
                    .direction
                    .angle(numeric, vector, rules.full_turn, profile.zero)
                    .map_err(|e| self.heading_error(e))?,
            )
            .map_err(|e| self.heading_error(e.to_string()))?;
        Ok(Some(current))
    }

    pub(crate) fn commit_native_unit_facing(
        record: &mut super::super::ExecutedUnit,
        face: f32,
        heading: Option<Heading>,
    ) {
        if let Some(heading) = heading {
            record
                .activity
                .as_mut()
                .expect("prepared heading activity")
                .heading = Some(heading);
        } else {
            record.face = face;
        }
    }

    pub(crate) fn clear_unit_heading_target(&mut self, unit: HandleId) {
        if let Ok(Entry::Unit { record }) = self.inner.entry_mut(unit)
            && let Some(heading) = record.activity.as_mut().and_then(|a| a.heading.as_mut())
        {
            heading.target = None;
        }
    }

    /// Steers a unit for a guard release (`0xab6a50`) or guard return-home order,
    /// clearing any active static timed-facing relation like explicit `Stop` without
    /// tripping the internal steering guard, and restoring the prior heading state if
    /// steering fails.
    pub(crate) fn steer_canceling_static_heading(
        &mut self,
        unit: HandleId,
        destination: Option<[f32; 2]>,
        name: &str,
    ) -> Result<bool, Error> {
        let saved = if let Ok(Entry::Unit { record }) = self.inner.entry_mut(unit)
            && let Some(heading) = record.activity.as_mut().and_then(|a| a.heading.as_mut())
            && matches!(heading.target, Some(Target::Static(_)))
        {
            let previous = *heading;
            heading.target = None;
            Some(previous)
        } else {
            None
        };
        let result = self.steer_unit(unit, destination, name);
        if result.is_err()
            && let Some(previous) = saved
        {
            self.commit_native_heading_target(unit, previous);
        }
        result
    }

    pub(crate) fn prepare_native_heading_target(
        &self,
        unit: HandleId,
        target: HandleId,
    ) -> Result<Option<(Heading, bool)>, Error> {
        if !self.native_clock_driving() {
            return Ok(None);
        }
        self.require_no_static_heading(unit, "spell facing")?;
        let record = self.executed_unit(unit)?;
        let Some(mut heading) = record.activity.as_ref().and_then(|a| a.heading) else {
            return Ok(None);
        };
        if record.activity.as_ref().is_some_and(|a| a.turn.is_some()) {
            return Err(
                self.heading_error("spell facing during a script timed turn is not qualified")
            );
        }
        let from = record
            .position
            .ok_or_else(|| self.heading_error("heading source position missing"))?;
        let to = self
            .executed_unit(target)?
            .position
            .ok_or_else(|| self.heading_error("heading target position missing"))?;
        let rules = self
            .unit_activity
            .as_ref()
            .and_then(|s| s.rules.heading_rules())
            .ok_or_else(|| self.heading_error("heading rules missing"))?;
        let profile = rules
            .profile
            .as_ref()
            .ok_or_else(|| self.heading_error("heading profile missing"))?;
        let numeric = self
            .numeric
            .as_ref()
            .ok_or_else(|| self.heading_error("heading numeric source missing"))?;
        let vector = [
            f32::from_bits(
                real::sub(to[0].to_bits(), from[0].to_bits())
                    .map_err(|e| self.heading_error(e.to_string()))?,
            ),
            f32::from_bits(
                real::sub(to[1].to_bits(), from[1].to_bits())
                    .map_err(|e| self.heading_error(e.to_string()))?,
            ),
        ];
        let ready = if profile
            .direction
            .coincident(vector)
            .map_err(|e| self.heading_error(e))?
        {
            true
        } else {
            let goal = profile
                .direction
                .angle(numeric, vector, rules.full_turn, profile.zero)
                .map_err(|e| self.heading_error(e))?;
            rules
                .cast_ready(heading.state.logical, goal)
                .map_err(|e| self.heading_error(e.to_string()))?
        };
        heading.target = (!ready).then_some(Target::Unit(target));
        Ok(Some((heading, ready)))
    }

    /// Native `CAbilityAttack` facing gate (`0xb1d929` -> `0x7ff310` -> `0x8bbaa0` / `0xb21a20`).
    /// Tests logical facing against `half_angle` (`Misc/AttackHalfAngle`); if outside the cone,
    /// schedules stationary turning (`Target::Attack`) without snapping logical facing.
    pub(crate) fn prepare_native_attack_facing(
        &self,
        unit: HandleId,
        target: HandleId,
        half_angle: f32,
    ) -> Result<Option<(Heading, bool)>, Error> {
        if !self.native_clock_driving() {
            return Ok(None);
        }
        self.require_no_static_heading(unit, "attack facing")?;
        let record = self.executed_unit(unit)?;
        let Some(mut heading) = record.activity.as_ref().and_then(|a| a.heading) else {
            return Ok(None);
        };
        if record.activity.as_ref().is_some_and(|a| a.turn.is_some()) {
            return Err(
                self.heading_error("attack facing during a script timed turn is not qualified")
            );
        }
        let from = record
            .position
            .ok_or_else(|| self.heading_error("heading source position missing"))?;
        let to = self
            .executed_unit(target)?
            .position
            .ok_or_else(|| self.heading_error("heading target position missing"))?;
        let rules = self
            .unit_activity
            .as_ref()
            .and_then(|s| s.rules.heading_rules())
            .ok_or_else(|| self.heading_error("heading rules missing"))?;
        let profile = rules
            .profile
            .as_ref()
            .ok_or_else(|| self.heading_error("heading profile missing"))?;
        let numeric = self
            .numeric
            .as_ref()
            .ok_or_else(|| self.heading_error("heading numeric source missing"))?;
        let vector = [
            f32::from_bits(
                real::sub(to[0].to_bits(), from[0].to_bits())
                    .map_err(|e| self.heading_error(e.to_string()))?,
            ),
            f32::from_bits(
                real::sub(to[1].to_bits(), from[1].to_bits())
                    .map_err(|e| self.heading_error(e.to_string()))?,
            ),
        ];
        let ready = if profile
            .direction
            .coincident(vector)
            .map_err(|e| self.heading_error(e))?
        {
            true
        } else {
            let goal = profile
                .direction
                .angle(numeric, vector, rules.full_turn, profile.zero)
                .map_err(|e| self.heading_error(e))?;
            rules
                .facing_within(heading.state.logical, goal, half_angle)
                .map_err(|e| self.heading_error(e.to_string()))?
        };
        heading.target = if ready {
            match heading.target {
                Some(Target::Attack(_)) => None,
                other => other,
            }
        } else {
            Some(Target::Attack(target))
        };
        Ok(Some((heading, ready)))
    }

    pub(crate) fn commit_native_heading_target(&mut self, unit: HandleId, prepared: Heading) {
        let Entry::Unit { record } = self.inner.entry_mut(unit).expect("prepared heading unit")
        else {
            unreachable!("prepared heading unit")
        };
        record
            .activity
            .as_mut()
            .expect("prepared heading activity")
            .heading = Some(prepared);
    }

    pub(crate) fn native_heading_waiting(&self, unit: HandleId) -> bool {
        self.native_clock_driving()
            && self
                .executed_unit(unit)
                .ok()
                .and_then(|r| r.activity.as_ref())
                .and_then(|a| a.heading)
                .is_some_and(|h| matches!(h.target, Some(Target::Unit(_))))
    }

    /// True when the native physics frame owns velocity-integrated walking (`0x8b0b90` + `0x8b01c0`).
    pub(crate) fn native_walking_active(&self) -> bool {
        self.native_clock_driving()
            && self
                .unit_activity
                .as_ref()
                .is_some_and(|s| s.physics.is_some())
            && self
                .unit_activity
                .as_ref()
                .and_then(|s| s.rules.heading_rules())
                .is_some_and(|r| r.timed.is_some())
    }

    pub(crate) fn native_unit_facing(&self, unit: HandleId) -> Result<Option<f32>, Error> {
        if !self.native_clock_driving() {
            return Ok(None);
        }
        let record = self.executed_unit(unit)?;
        let Some(heading) = record.activity.as_ref().and_then(|a| a.heading) else {
            return Ok(None);
        };
        let profile = self
            .unit_activity
            .as_ref()
            .and_then(|s| s.rules.heading_rules())
            .and_then(|r| r.profile.as_ref())
            .ok_or_else(|| self.heading_error("heading profile missing"))?;
        profile
            .degrees(heading.state.angle)
            .map(Some)
            .map_err(|e| self.heading_error(e))
    }

    /// Match native `CreateUnit`/`SetUnitFacing` (`0x48ee47` -> `0x8aead0`) and `GetUnitFacing`
    /// (`0x4976a5`) `deg -> rad -> normalize -> deg` soft-float round-trip when the heading
    /// profile and numeric policy are admitted, even when the legacy clock is not driving
    /// `0x8b0900`.
    pub(crate) fn round_trip_unit_facing(&self, face: f32) -> Result<f32, Error> {
        let Some(rules) = self
            .unit_activity
            .as_ref()
            .and_then(|s| s.rules.heading_rules())
        else {
            return Ok(face);
        };
        let (Some(profile), Some(numeric)) = (rules.profile.as_ref(), self.numeric.as_ref()) else {
            return Ok(face);
        };
        if !face.is_finite() {
            return Ok(face);
        }
        let rad = rules
            .normalize(
                numeric,
                profile.radians(face).map_err(|e| self.heading_error(e))?,
            )
            .map_err(|e| self.heading_error(e.to_string()))?;
        profile.degrees(rad).map_err(|e| self.heading_error(e))
    }

    /// Native `0x613110` sub-frame extrapolated unit position (`pos + vel * dt`) using the
    /// soft-float velocity vector updated by `0x8b01c0` and the last physics step stamp
    /// (`0x8ae800`). Returns the accepted position unchanged when native walking is inactive,
    /// velocity is zero, no physics step has stamped yet, or `dt` is outside `(0, period]`.
    pub fn extrapolated_unit_position(&self, unit: HandleId, now: f64) -> Option<[f32; 2]> {
        let record = self.executed_unit(unit).ok()?;
        let pos = record.position?;
        if !self.native_walking_active() {
            return Some(pos);
        }
        let heading = record.activity.as_ref()?.heading?;
        if heading.velocity == [0.0, 0.0] {
            return Some(pos);
        }
        let last = self.unit_activity.as_ref()?.physics.as_ref()?.last_stamp?;
        let period = self.unit_activity.as_ref()?.rules.heading_rules()?.period;
        let dt = (now - last) as f32;
        if !dt.is_finite() || dt <= 0.0 || dt > period {
            return Some(pos);
        }
        let dt_bits = real::from_f32(dt).ok()?;
        let mut out = pos;
        for (p, v) in out.iter_mut().zip(heading.velocity) {
            let disp = real::mul(real::from_f32(v).ok()?, dt_bits).ok()?;
            *p = f32::from_bits(real::add(real::from_f32(*p).ok()?, disp).ok()?);
        }
        Some(out)
    }

    pub(crate) fn prepare_native_physics_admission(&self) -> Result<Option<Request>, Error> {
        let Some(heading) = self
            .unit_activity
            .as_ref()
            .and_then(|s| s.rules.heading_rules())
        else {
            return Ok(None);
        };
        let clock = self
            .native_game_clock
            .as_ref()
            .ok_or_else(|| self.heading_error("physics source clock missing"))?;
        if self
            .unit_activity
            .as_ref()
            .is_some_and(|s| s.physics.is_some())
        {
            return Err(self.heading_error("physics request already admitted"));
        }
        let period = clock
            .rules()
            .simple_period(heading.period)
            .map_err(|e| self.heading_error(e))?;
        let next = clock
            .rules()
            .periodic_deadline(clock.completed_point(), period)
            .map_err(|e| self.heading_error(e))?;
        Ok(Some(Request {
            period,
            next,
            last_stamp: None,
            phase: Phase::Ready,
            fault: None,
        }))
    }

    pub(crate) fn commit_native_physics_admission(&mut self, request: Option<Request>) {
        if let Some(state) = &mut self.unit_activity {
            state.physics = request;
        }
    }

    pub(crate) fn prepare_native_physics_rebase(
        &self,
        work: &mut usize,
    ) -> Result<Option<Request>, Error> {
        let Some(request) = self.unit_activity.as_ref().and_then(|s| s.physics.as_ref()) else {
            return Ok(None);
        };
        if request.phase != Phase::Ready || request.fault.is_some() {
            return Err(
                self.heading_error("physics request cannot rebase in a pending or failed phase")
            );
        }
        *work = work
            .checked_sub(1)
            .ok_or_else(|| self.heading_error("physics rebase work exhausted"))?;
        let clock = self.native_game_clock.as_ref().expect("physics clock");
        if request.next.cycle != clock.point().cycle
            || !f32::from_bits(request.next.local).is_normal()
            || real::below_or_equal(request.next.local, clock.rules().simple.cycle.to_bits())
        {
            return Err(self.heading_error("physics rebase requires an undelivered future request"));
        }
        let mut prepared = request.clone();
        prepared.next = clock
            .rules()
            .rebase(request.next)
            .map_err(|e| self.heading_error(e))?;
        Ok(Some(prepared))
    }

    pub(crate) fn next_native_physics_boundary(
        &self,
        until: Point,
    ) -> Result<Option<Point>, Error> {
        if !self.native_clock_driving() {
            return Ok(None);
        }
        let Some(request) = self.unit_activity.as_ref().and_then(|s| s.physics.as_ref()) else {
            return Ok(None);
        };
        if let Some(fault) = &request.fault {
            return Err(self.heading_error(fault.clone()));
        }
        if request.phase != Phase::Ready {
            return Err(self.heading_error("physics visual phase is still pending"));
        }
        let local = f32::from_bits(request.next.local);
        if request.next.cycle != until.cycle || !local.is_normal() || local.is_sign_negative() {
            return Err(self.heading_error("physics queue point differs"));
        }
        Ok(real::below_or_equal(request.next.local, until.local).then_some(request.next))
    }

    pub(crate) fn pending_native_physics(&self) -> Option<Point> {
        match self.unit_activity.as_ref()?.physics.as_ref()?.phase {
            Phase::VisualPending { at } => Some(at),
            Phase::Ready => None,
        }
    }

    pub(crate) fn check_native_physics_fault(&self) -> Result<(), Error> {
        if let Some(fault) = self
            .unit_activity
            .as_ref()
            .and_then(|s| s.physics.as_ref())
            .and_then(|request| request.fault.as_ref())
        {
            return Err(self.heading_error(fault.clone()));
        }
        Ok(())
    }

    pub(crate) fn region_motion_is_interpolated(&self) -> bool {
        self.native_clock_driving()
            && self
                .unit_activity
                .as_ref()
                .is_some_and(|state| state.physics.is_some())
            && self.pending_native_physics().is_none()
    }

    pub(crate) fn native_physics_seconds(&self, point: Point) -> f64 {
        self.native_game_clock
            .as_ref()
            .expect("physics source clock")
            .rules()
            .seconds(point)
    }

    pub(crate) fn fail_native_physics(&mut self, message: String) {
        if let Some(request) = self.unit_activity.as_mut().and_then(|s| s.physics.as_mut())
            && matches!(request.phase, Phase::VisualPending { .. })
        {
            request.fault = Some(message);
        }
    }

    fn physics_fault(&mut self, error: &Error) {
        if let Some(request) = self.unit_activity.as_mut().and_then(|s| s.physics.as_mut()) {
            request.fault = Some(error.to_string());
        }
    }

    /// Run the deferred route-start A* check once when the order-time straight-segment
    /// shortcut bypassed `[pathfinder+0xcd]`. Uses `activity.route_work` (matching
    /// `unit_activity_host.rs` order-time searches) so one long open-map route cannot
    /// drain the shared physics step budget (`step_work`).
    fn probe_route_start_blocked(
        &self,
        unit: HandleId,
        from: [f32; 2],
        next_motion: &mut Motion,
        radius: f32,
        rules: &heading::Rules,
        step_work: usize,
    ) {
        if step_work == 0 {
            return;
        }
        let Some(placement) = self.unit_placement.as_ref() else {
            return;
        };
        let mut search_work = self
            .unit_activity
            .as_ref()
            .map_or(step_work, |state| state.route_work);
        let astar_costs = Some(crate::unit_placement::AstarCosts {
            cardinal: rules.astar_cardinal_cost,
            diagonal: rules.astar_diagonal_cost,
            scale: rules.astar_heuristic_scale,
        });
        match placement.route_search_with_blocked(
            unit,
            from,
            next_motion.goal,
            radius,
            0.0,
            astar_costs,
            &mut search_work,
        ) {
            Ok((crate::unit_placement::RouteOutcome::Reached(path), saw_blocked))
                if saw_blocked && path.len() > 1 =>
            {
                next_motion.path = path;
                next_motion.saw_blocked = Some(true);
            }
            Ok(_) | Err(_) => {
                next_motion.saw_blocked = Some(false);
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn test_probe_route_start_blocked(
        &self,
        unit: HandleId,
        from: [f32; 2],
        goal: [f32; 2],
        radius: f32,
        rules: &heading::Rules,
        step_work: usize,
    ) -> (Option<bool>, Vec<[f32; 2]>) {
        let mut motion = Motion {
            goal,
            reach: 0.0,
            path: vec![goal],
            budget_partial: false,
            saw_blocked: None,
            wait_ticks: 0,
            next: 0,
            base: from,
            prefix: 0.,
            last_distance: 0.,
            started: 0.,
        };
        self.probe_route_start_blocked(unit, from, &mut motion, radius, rules, step_work);
        (motion.saw_blocked, motion.path)
    }

    /// Walk forward along the remaining path to the farthest clear waypoint
    /// (stopping before the first blocked segment or when the lookahead budget
    /// is exhausted). Uses `activity.route_work` (matching
    /// `probe_route_start_blocked`) so a long multi-waypoint lookahead cannot
    /// exhaust the shared physics step budget (`step_work`).
    fn advance_route_segment(
        &self,
        unit: HandleId,
        from: [f32; 2],
        next_motion: &mut Motion,
        radius: f32,
        step_work: usize,
    ) -> Result<(), Error> {
        if step_work == 0 {
            return Ok(());
        }
        let Some(placement) = self.unit_placement.as_ref() else {
            return Ok(());
        };
        let mut lookahead_work = self
            .unit_activity
            .as_ref()
            .map_or(step_work, |state| state.route_work);
        while next_motion.next + 1 < next_motion.path.len() {
            let candidate = next_motion.path[next_motion.next + 1];
            match placement.segment_clear_for_route(
                unit,
                from,
                candidate,
                radius,
                true,
                &mut lookahead_work,
            ) {
                Ok(true) => {
                    next_motion.base = next_motion.path[next_motion.next];
                    next_motion.next += 1;
                }
                Ok(false) => break,
                Err(e) if e.work_exhausted() => break,
                Err(e) => return Err(self.heading_error(e.to_string())),
            }
        }
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn test_advance_route_segment(
        &self,
        unit: HandleId,
        from: [f32; 2],
        path: Vec<[f32; 2]>,
        radius: f32,
        step_work: usize,
    ) -> Result<usize, Error> {
        let goal = *path.last().expect("non-empty path");
        let mut motion = Motion {
            goal,
            reach: 0.0,
            path,
            budget_partial: false,
            saw_blocked: Some(false),
            wait_ticks: 0,
            next: 0,
            base: from,
            prefix: 0.,
            last_distance: 0.,
            started: 0.,
        };
        self.advance_route_segment(unit, from, &mut motion, radius, step_work)?;
        Ok(motion.next)
    }

    pub(crate) fn begin_native_physics(
        &mut self,
        at: Point,
        work: &mut usize,
    ) -> Result<(), Error> {
        if self.next_native_physics_boundary(at)? != Some(at) {
            return Err(self.heading_error("physics request is not due"));
        }
        let now = self
            .native_game_clock
            .as_ref()
            .expect("physics clock")
            .rules()
            .seconds(at);
        self.validate_timer_target(now)?;
        self.begin_native_queue_callback(at)?;
        self.unit_activity
            .as_mut()
            .expect("physics activity")
            .physics
            .as_mut()
            .expect("physics request")
            .phase = Phase::VisualPending { at };
        let result = (|| {
            self.set_timer_game_time(now)?;
            self.advance_unit_activity_mandatory(now, work)?;
            self.flush_region_motion_positions(work)?;
            let mut updates = Vec::new();
            let mut walk_updates = Vec::new();
            let walking_active = self.native_walking_active();
            // Native `0x8ac327..0x8ac378` sets `0x40000000` on every active unit in
            // the movement group before running `0x8aa740`, and `0x8bcb6d` sets
            // `0x20000000` while speed > 0; `[pathfinder+0xce] == 0` skips both.
            let mut group_units = Vec::new();
            if walking_active && self.unit_placement.is_some() {
                for (unit, record) in self.executed_units() {
                    let Some(activity) = record.activity.as_ref() else {
                        continue;
                    };
                    let Some(heading) = activity.heading else {
                        continue;
                    };
                    let in_group = heading.target.is_none()
                        && record.paused_since.is_none()
                        && !activity.held
                        && activity.motion.is_some()
                        && activity.speed().is_some_and(|s| s > 0.0);
                    let moving = in_group || heading.velocity != [0.0, 0.0];
                    if moving {
                        group_units
                            .try_reserve(1)
                            .map_err(|_| self.heading_error("physics group storage"))?;
                        group_units.push(unit);
                    }
                }
                if let Some(placement) = self.unit_placement.as_mut() {
                    for &unit in &group_units {
                        placement.set_unit_moving(unit, true);
                    }
                }
            }
            for (unit, record) in self.executed_units() {
                *work = work
                    .checked_sub(1)
                    .ok_or_else(|| self.heading_error("physics logical work exhausted"))?;
                let Some(mut heading) = record.activity.as_ref().and_then(|a| a.heading) else {
                    continue;
                };
                if walking_active && heading.target.is_none() {
                    if record.paused_since.is_some()
                        || record
                            .activity
                            .as_ref()
                            .is_none_or(|a| a.held || a.motion.is_none())
                    {
                        if heading.velocity != [0.0, 0.0] {
                            heading.velocity = [0.0, 0.0];
                            updates
                                .try_reserve(1)
                                .map_err(|_| self.heading_error("physics logical storage"))?;
                            updates.push((unit, heading, false));
                        }
                        continue;
                    }
                    let activity = record.activity.as_ref().expect("walking activity");
                    let motion = activity.motion.as_ref().expect("walking motion");
                    let Some(speed) = activity.speed().filter(|&s| s > 0.0) else {
                        if heading.velocity != [0.0, 0.0] {
                            heading.velocity = [0.0, 0.0];
                            updates
                                .try_reserve(1)
                                .map_err(|_| self.heading_error("physics logical storage"))?;
                            updates.push((unit, heading, false));
                        }
                        continue;
                    };
                    let Some(from) = record.position else {
                        continue;
                    };
                    if motion.next >= motion.path.len() {
                        heading.velocity = [0.0, 0.0];
                        walk_updates
                            .try_reserve(1)
                            .map_err(|_| self.heading_error("physics walking storage"))?;
                        walk_updates.push((unit, heading, None, None, true));
                        continue;
                    }
                    let rules = self
                        .unit_activity
                        .as_ref()
                        .and_then(|s| s.rules.heading_rules())
                        .expect("physics heading rules");
                    let numeric = self
                        .numeric
                        .as_ref()
                        .ok_or_else(|| self.heading_error("heading numeric source missing"))?;
                    let profile = rules
                        .profile
                        .as_ref()
                        .ok_or_else(|| self.heading_error("heading profile source missing"))?;
                    let cell_size = self.unit_placement.as_ref().map(|p| p.rules().cell_size());
                    let mut next_motion = motion.clone();
                    // Native `0x8aa89a..0x8aa8d0` extrapolates `pos + vel * dt` (`0x613110`) and
                    // passes it into `0x8afee0` for both `0x8a5760` (`0x8a5948` waypoint check)
                    // and `0x8b0057..0x8b0073` steering delta.
                    let dt_bits = real::from_f32(rules.period)
                        .map_err(|e| self.heading_error(e.to_string()))?;
                    let extrap_pos = [
                        f32::from_bits(
                            real::add(
                                real::from_f32(from[0])
                                    .map_err(|e| self.heading_error(e.to_string()))?,
                                real::mul(
                                    real::from_f32(heading.velocity[0])
                                        .map_err(|e| self.heading_error(e.to_string()))?,
                                    dt_bits,
                                )
                                .map_err(|e| self.heading_error(e.to_string()))?,
                            )
                            .map_err(|e| self.heading_error(e.to_string()))?,
                        ),
                        f32::from_bits(
                            real::add(
                                real::from_f32(from[1])
                                    .map_err(|e| self.heading_error(e.to_string()))?,
                                real::mul(
                                    real::from_f32(heading.velocity[1])
                                        .map_err(|e| self.heading_error(e.to_string()))?,
                                    dt_bits,
                                )
                                .map_err(|e| self.heading_error(e.to_string()))?,
                            )
                            .map_err(|e| self.heading_error(e.to_string()))?,
                        ),
                    ];
                    // Native `0x8b0022` calls `0x8a5760 -> 0x8a57e0` before `0x8b00a3` steering:
                    // pop any waypoint already within `waypoint_radius_cells * cell_size`
                    // (`0x10db0a4` = 0.49f cells, 15.68u on 32u cells) prior to computing goal.
                    let mut advanced = false;
                    if let Some(cs) = cell_size {
                        while next_motion.next + 1 < next_motion.path.len()
                            && rules
                                .waypoint_reached(
                                    numeric,
                                    extrap_pos,
                                    next_motion.path[next_motion.next],
                                    cs,
                                )
                                .map_err(|e| self.heading_error(e.to_string()))?
                        {
                            next_motion.base = next_motion.path[next_motion.next];
                            next_motion.next += 1;
                            advanced = true;
                        }
                    }
                    // Native `0x8a599f -> 0x8a5c10 -> 0x8a7ac0` resets segment selection when a
                    // route starts or a waypoint is popped, walking forward along the remaining
                    // path to the farthest clear waypoint (stopping before the first blocked
                    // segment). This keeps the final waypoint intact so `reach > 0.0` approaches
                    // still walk all the way into `goal_rem <= reach`.
                    // When the straight-segment shortcut bypassed A* (`saw_blocked.is_none()`),
                    // run A* once at route start so open frontiers that brush a blocked cell
                    // still preserve `wp1` (matching native `0x8bd560` -> `0x8a6e39..0x8a6e56`,
                    // e.g. Undead02 `hkni@p1[52]` -> `(-1008, 3088)`).
                    if next_motion.saw_blocked.is_none()
                        && next_motion.next == 0
                        && next_motion.base == from
                        && next_motion.reach == 0.0
                        && next_motion.path.len() == 1
                        && !record.activity.as_ref().is_some_and(|a| a.pathing_off)
                        && *work > 0
                    {
                        let radius = record
                            .collision_radius
                            .map_err(|e| self.heading_error(e.to_string()))?;
                        self.probe_route_start_blocked(
                            unit,
                            from,
                            &mut next_motion,
                            radius,
                            rules,
                            *work,
                        );
                    }
                    // Native `0x8a6e39..0x8a6e56` starts at `wp1` (`path.len - 2`) when
                    // `0x8bd560` hit any blocked cell (`[pathfinder+0xcd] != 0`, set by
                    // `0x8bdce4`/`0x8bdcf3`/`0x8be05a`/`0x8be404`), and only skips straight to
                    // `path[0]` at route start when `[pathfinder+0xcd] == 0`.
                    let needs_segment_pick = advanced
                        || (next_motion.saw_blocked != Some(true)
                            && next_motion.next == 0
                            && next_motion.base == from);
                    if needs_segment_pick && next_motion.next + 1 < next_motion.path.len() {
                        let radius = record
                            .collision_radius
                            .map_err(|e| self.heading_error(e.to_string()))?;
                        self.advance_route_segment(unit, from, &mut next_motion, radius, *work)?;
                    }
                    let target = next_motion.path[next_motion.next];
                    let is_last = next_motion.next + 1 == next_motion.path.len();
                    let at_last_waypoint = match cell_size {
                        Some(cs) if is_last && next_motion.reach <= 0.0 => rules
                            .waypoint_reached(numeric, extrap_pos, target, cs)
                            .map_err(|e| self.heading_error(e.to_string()))?,
                        _ => false,
                    };
                    let dx = f32::from_bits(
                        real::sub(target[0].to_bits(), extrap_pos[0].to_bits())
                            .map_err(|e| self.heading_error(e.to_string()))?,
                    );
                    let dy = f32::from_bits(
                        real::sub(target[1].to_bits(), extrap_pos[1].to_bits())
                            .map_err(|e| self.heading_error(e.to_string()))?,
                    );
                    let goal = rules
                        .normalize(
                            numeric,
                            profile
                                .direction
                                .angle(numeric, [dx, dy], rules.full_turn, profile.zero)
                                .map_err(|e| self.heading_error(e))?,
                        )
                        .map_err(|e| self.heading_error(e.to_string()))?;
                    let (next_kin, _) = rules
                        .walking_advance(
                            numeric,
                            heading::WalkKinematics {
                                pos: from,
                                vel: heading.velocity,
                                logical: heading.state.logical,
                            },
                            heading::WalkTurn {
                                logical: heading.state.logical,
                                goal,
                                turn_rate: heading.speed,
                                prop_window: heading.window,
                                base_speed: speed,
                                speed_delta: profile.zero,
                                force_stop: at_last_waypoint,
                            },
                            rules.period,
                        )
                        .map_err(|e| self.heading_error(e))?;
                    heading.state.logical = next_kin.logical;
                    heading.velocity = next_kin.vel;
                    let step_len = speed * rules.period;
                    let rem = (f64::from(target[0]) - f64::from(next_kin.pos[0]))
                        .hypot(f64::from(target[1]) - f64::from(next_kin.pos[1]));
                    // `route_outcome(..., reach)` already terminates `motion.path` at the
                    // approach point (`reach` away from `motion.goal`), so comparing `rem` to
                    // `motion.reach` double-counts `reach` and teleports arriving units. Compare
                    // `motion.reach` against `motion.goal` instead (also covers `pathing_off`).
                    let goal_rem = (f64::from(next_motion.goal[0]) - f64::from(next_kin.pos[0]))
                        .hypot(f64::from(next_motion.goal[1]) - f64::from(next_kin.pos[1]));
                    let at_fallback_wp = (cell_size.is_none() || next_motion.reach > 0.0)
                        && rem <= f64::from(step_len);
                    let at_goal_reach = is_last
                        && next_motion.reach > 0.0
                        && goal_rem <= f64::from(next_motion.reach);
                    let reached = at_last_waypoint || at_fallback_wp || at_goal_reach;
                    // Native `0x8a57e0` never snaps position onto zero-reach waypoints/goals;
                    // reach-bounded approaches still land on their approach point so harvest
                    // and interaction checks never strand a unit outside `reach`.
                    let next_pos = if at_fallback_wp && is_last {
                        target
                    } else {
                        next_kin.pos
                    };
                    let mut finished = false;
                    if reached {
                        if is_last {
                            heading.velocity = [0.0, 0.0];
                            finished = true;
                        } else {
                            next_motion.next += 1;
                            next_motion.base = target;
                        }
                    }
                    walk_updates
                        .try_reserve(1)
                        .map_err(|_| self.heading_error("physics walking storage"))?;
                    walk_updates.push((
                        unit,
                        heading,
                        Some((from, next_pos)),
                        (!finished).then_some(next_motion),
                        finished,
                    ));
                    continue;
                }
                let Some(target) = heading.target else {
                    continue;
                };
                if record.paused_since.is_some() {
                    continue;
                }
                if record
                    .activity
                    .as_ref()
                    .is_some_and(|a| a.turn.is_some() || a.motion.is_some())
                {
                    return Err(self.heading_error(
                        "stationary heading overlaps an unqualified movement or script timed turn",
                    ));
                }
                let (target_position, speed, spell) = match target {
                    Target::Unit(target) => (
                        self.executed_unit(target).ok().and_then(|t| t.position),
                        heading.speed,
                        true,
                    ),
                    Target::Attack(target) => (
                        self.executed_unit(target).ok().and_then(|t| t.position),
                        heading.speed,
                        false,
                    ),
                    Target::Static(target) => (Some(target.point), target.speed, false),
                };
                let Some(to) = target_position else {
                    heading.target = None;
                    updates
                        .try_reserve(1)
                        .map_err(|_| self.heading_error("physics logical storage"))?;
                    updates.push((unit, heading, spell));
                    continue;
                };
                let from = record
                    .position
                    .ok_or_else(|| self.heading_error("heading caster position missing"))?;
                let rules = self
                    .unit_activity
                    .as_ref()
                    .and_then(|s| s.rules.heading_rules())
                    .expect("physics heading rules");
                let numeric = self
                    .numeric
                    .as_ref()
                    .ok_or_else(|| self.heading_error("heading numeric source missing"))?;
                let profile = rules
                    .profile
                    .as_ref()
                    .ok_or_else(|| self.heading_error("heading profile source missing"))?;
                let x = f32::from_bits(
                    real::sub(to[0].to_bits(), from[0].to_bits())
                        .map_err(|e| self.heading_error(e.to_string()))?,
                );
                let y = f32::from_bits(
                    real::sub(to[1].to_bits(), from[1].to_bits())
                        .map_err(|e| self.heading_error(e.to_string()))?,
                );
                let goal = rules
                    .normalize(
                        numeric,
                        profile
                            .direction
                            .angle(numeric, [x, y], rules.full_turn, profile.zero)
                            .map_err(|e| self.heading_error(e))?,
                    )
                    .map_err(|e| self.heading_error(e.to_string()))?;
                let step = rules
                    .stationary_step(numeric, heading.state.logical, goal, speed)
                    .map_err(|e| self.heading_error(e))?;
                heading.state.logical = step.logical;
                if step.arrived {
                    heading.target = None;
                }
                updates
                    .try_reserve(1)
                    .map_err(|_| self.heading_error("physics logical storage"))?;
                updates.push((unit, heading, spell && step.arrived));
            }
            for (unit, mut heading, step, next_motion, finished) in walk_updates {
                let mut moved_to = None;
                let mut blocked = false;
                if let Some((from, to)) = step
                    && to != from
                {
                    let (free, radius) = {
                        let record = self.executed_unit(unit)?;
                        (
                            record.activity.as_ref().is_some_and(|a| a.pathing_off),
                            record
                                .collision_radius
                                .map_err(|e| self.heading_error(e.to_string()))?,
                        )
                    };
                    if free {
                        moved_to = Some((from, to));
                    } else if let Some(prepared) = self
                        .unit_placement
                        .as_ref()
                        .and_then(|p| p.prepare_motion(unit, to, radius).ok().flatten())
                    {
                        self.unit_placement
                            .as_mut()
                            .expect("placement")
                            .commit(unit, prepared);
                        moved_to = Some((from, to));
                    } else {
                        heading.velocity = [0.0, 0.0];
                        blocked = true;
                    }
                }
                let goal = if finished {
                    self.executed_unit(unit)?
                        .activity
                        .as_ref()
                        .and_then(|a| a.motion.as_ref())
                        .map(|m| m.goal)
                } else {
                    None
                };
                {
                    let Entry::Unit { record } = self.inner.entry_mut(unit)? else {
                        unreachable!("prepared walking unit")
                    };
                    if let Some((_, to)) = moved_to {
                        record.position = Some(to);
                    }
                    let activity = record.activity.as_mut().expect("prepared activity");
                    activity.heading = Some(heading);
                    if !blocked {
                        activity.motion = next_motion.map(|mut m| {
                            m.wait_ticks = 0;
                            m
                        });
                    }
                    if finished
                        && !blocked
                        && let Some(animation) = &mut record.animation
                    {
                        let _ = animation.select_engine("stand", now, None);
                    }
                }
                if let Some((from, to)) = moved_to {
                    self.capture_region_motion(unit, from, to, work)?;
                }
                if finished && !blocked {
                    let pending =
                        self.next_patrol_motion(unit, now, goal.map(|g| (g, true)), work)?;
                    if let Entry::Unit { record } = self.inner.entry_mut(unit)? {
                        record.activity.as_mut().expect("prepared activity").motion = pending;
                    }
                } else if blocked
                    && self.unit_placement.is_some()
                    && let Some((from, _)) = step
                    && *work > 0
                {
                    // Native `0x8a59c0 -> 0x8a71a0` replans on the live occupancy grid when a
                    // dynamic obstacle blocks the next step. Keep the existing motion if no
                    // detour currently exists so crowded workers wait and retry once clear.
                    let current = match self.inner.entry_mut(unit)? {
                        Entry::Unit { record } => {
                            record.activity.as_mut().and_then(|a| a.motion.take())
                        }
                        _ => None,
                    };
                    if let Some(mut motion) = current {
                        let heading_rules = self
                            .unit_activity
                            .as_ref()
                            .and_then(|s| s.rules.heading_rules())
                            .map(|r| {
                                (
                                    r.period,
                                    r.replan_cooldown_ticks,
                                    r.block_wait_dist_sq,
                                    r.block_wait_solo_ticks,
                                    r.block_wait_crowd_base_ticks,
                                    r.block_wait_crowd_span,
                                )
                            });
                        // Native `0x8a71a0` -> `0x8a86c0`: hold still for `solo_ticks` (2) when
                        // within `block_wait_dist_sq` (144.0f @ `0x410760`), else draw
                        // `base + rng(span)` (`{7, 8}` @ `0x8a871c..0x8a8737`) before replanning.
                        let waiting = if let Some((
                            _,
                            _,
                            block_wait_dist_sq,
                            block_wait_solo_ticks,
                            block_wait_crowd_base_ticks,
                            block_wait_crowd_span,
                        )) = heading_rules
                        {
                            if motion.wait_ticks == 0 {
                                let wp = motion.path.get(motion.next).copied().unwrap_or(from);
                                let dx = f64::from(wp[0]) - f64::from(from[0]);
                                let dy = f64::from(wp[1]) - f64::from(from[1]);
                                let dist_sq = dx * dx + dy * dy;
                                motion.wait_ticks = if dist_sq <= f64::from(block_wait_dist_sq) {
                                    block_wait_solo_ticks
                                } else if self.random.is_some() {
                                    let low = block_wait_crowd_base_ticks as i32;
                                    let high = low + block_wait_crowd_span as i32 - 1;
                                    self.draw_random_integer(low, high, "unit heading")? as u32
                                } else {
                                    block_wait_crowd_base_ticks
                                };
                            }
                            if motion.wait_ticks > 1 {
                                motion.wait_ticks -= 1;
                                true
                            } else {
                                motion.wait_ticks = 0;
                                false
                            }
                        } else {
                            false
                        };
                        let cooldown = heading_rules
                            .map(|(period, ticks, ..)| f64::from(period) * f64::from(ticks));
                        // Throttle retries to match `0x8a6d0b`'s decoded tick cooldown when the
                        // unit has already replanned in place without advancing off `motion.base`.
                        let throttled = waiting
                            || (motion.base == from
                                && motion.next == 0
                                && cooldown.is_some_and(|cd| now - motion.started < cd));
                        let replanned = if throttled {
                            Ok(false)
                        } else {
                            let mut search_work = *work;
                            let r = self.replan_blocked(
                                unit,
                                from,
                                &mut motion,
                                now,
                                &mut search_work,
                                true,
                            );
                            *work = search_work;
                            r
                        };
                        if let Entry::Unit { record } = self.inner.entry_mut(unit)? {
                            record.activity.as_mut().expect("prepared activity").motion =
                                Some(motion);
                        }
                        replanned?;
                    }
                }
            }
            for &(unit, heading, _) in &updates {
                let Entry::Unit { record } = self.inner.entry_mut(unit)? else {
                    unreachable!("prepared heading unit")
                };
                record.activity.as_mut().expect("prepared activity").heading = Some(heading);
            }
            // shortcut: canonical arena order breaks equal-frame ties until native cluster order is qualified.
            for (unit, _, arrived) in updates {
                if arrived {
                    self.resume_slow_heading(unit, now)?;
                }
            }
            // Clear group flag `0x40000000` (`0x8ac378`) while keeping `0x20000000`
            // (`0x8bcb6d`/`0x8bcb15`) synchronized with nonzero velocity.
            if !group_units.is_empty() {
                let mut states = Vec::new();
                for &unit in &group_units {
                    let moving = self.executed_unit(unit).ok().is_some_and(|r| {
                        r.activity
                            .as_ref()
                            .and_then(|a| a.heading)
                            .is_some_and(|h| h.velocity != [0.0, 0.0])
                    });
                    states
                        .try_reserve(1)
                        .map_err(|_| self.heading_error("physics group sync storage"))?;
                    states.push((unit, moving));
                }
                if let Some(placement) = self.unit_placement.as_mut() {
                    for (unit, moving) in states {
                        placement.set_unit_moving(unit, moving);
                    }
                }
            }
            if let Some(request) = self.unit_activity.as_mut().and_then(|s| s.physics.as_mut()) {
                request.last_stamp = Some(now);
            }
            Ok(())
        })();
        if let Err(error) = &result {
            self.physics_fault(error);
        }
        result
    }

    pub(crate) fn finish_native_physics(
        &mut self,
        at: Point,
        work: &mut usize,
    ) -> Result<(), Error> {
        let request = self
            .unit_activity
            .as_ref()
            .and_then(|s| s.physics.as_ref())
            .ok_or_else(|| self.heading_error("physics request missing"))?;
        if let Some(error) = &request.fault {
            return Err(self.heading_error(error.clone()));
        }
        if request.phase != (Phase::VisualPending { at }) || self.native_game_point() != Some(at) {
            return Err(self.heading_error("physics visual continuation differs"));
        }
        let next = self
            .native_game_clock
            .as_ref()
            .expect("physics clock")
            .rules()
            .periodic_deadline(at, request.period)
            .map_err(|e| self.heading_error(e))?;
        let result = (|| {
            let rules = self
                .unit_activity
                .as_ref()
                .and_then(|s| s.rules.heading_rules())
                .expect("physics heading source");
            let numeric = self
                .numeric
                .as_ref()
                .ok_or_else(|| self.heading_error("heading numeric source missing"))?;
            let visual = rules
                .visual
                .as_ref()
                .ok_or_else(|| self.heading_error("heading visual source missing"))?;
            let profile = rules
                .profile
                .as_ref()
                .ok_or_else(|| self.heading_error("heading profile source missing"))?;
            let mut updates = Vec::new();
            for (unit, record) in self.executed_units() {
                *work = work
                    .checked_sub(1)
                    .ok_or_else(|| self.heading_error("physics visual work exhausted"))?;
                let Some(mut heading) = record.activity.as_ref().and_then(|a| a.heading) else {
                    continue;
                };
                if record.activity.as_ref().is_some_and(|a| a.turn.is_some()) {
                    return Err(self.heading_error(
                        "native orientation during script timed turn is not qualified",
                    ));
                }
                heading.state = visual
                    .step(rules, numeric, heading.state, heading.selector)
                    .map_err(|e| self.heading_error(e))?;
                let face = profile
                    .degrees(heading.state.angle)
                    .map_err(|e| self.heading_error(e))?;
                updates
                    .try_reserve(1)
                    .map_err(|_| self.heading_error("physics visual storage"))?;
                updates.push((unit, heading, face));
            }
            for (unit, heading, face) in updates {
                let Entry::Unit { record } = self.inner.entry_mut(unit)? else {
                    unreachable!("prepared heading unit")
                };
                record
                    .activity
                    .as_mut()
                    .expect("prepared heading activity")
                    .heading = Some(heading);
                record.face = face;
            }
            let request = self
                .unit_activity
                .as_mut()
                .expect("physics activity")
                .physics
                .as_mut()
                .expect("physics request");
            request.next = next;
            request.phase = Phase::Ready;
            self.end_native_queue_callback()
        })();
        if let Err(error) = &result {
            self.physics_fault(error);
        }
        result
    }
}

#[cfg(test)]
fn timed_facing_refusal_message(unit: HandleId, rawcode: [u8; 4], reasons: &[&str]) -> String {
    let rawcode = String::from_utf8_lossy(&rawcode);
    format!(
        "timed facing requires a qualified stationary unit with a supported default weapon or no weapon and no active order (unit {unit:?}, rawcode {rawcode}, failing: {})",
        reasons.join(", ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn activity() -> UnitActivity {
        UnitActivity {
            held: false,
            movable: true,
            move_speed: MoveSpeed::new(Some(173.), None),
            motion: None,
            patrol: None,
            follow: None,
            turn: None,
            heading: Some(Heading {
                state: heading::visual::State {
                    logical: 1.3,
                    angle: 0.7,
                    velocity: -0.125,
                },
                velocity: [0.0, 0.0],
                speed: 0.4,
                window: 0.3,
                selector: 5,
                target: Some(Target::Unit(HandleId::new(
                    std::num::NonZeroU64::new(47).unwrap(),
                ))),
            }),
            pathing_off: false,
            rally: None,
        }
    }

    #[test]
    fn form_heading_profile_preserves_dynamic_state_and_restores_properties() {
        let mut original = activity();
        let before = original.clone();
        let retained = original.form_profile();
        let mut form = activity();
        form.movable = false;
        form.move_speed = MoveSpeed::new(Some(89.), None);
        let replacement = form.heading.as_mut().unwrap();
        replacement.speed = 0.2;
        replacement.window = 0.8;
        replacement.selector = 2;
        replacement.state.logical = 4.5;
        replacement.target = None;
        original.validate_form_profile(&form).unwrap();
        original.replace_form_profile(&form);
        let heading = original.heading.unwrap();
        assert_eq!(heading.state, before.heading.unwrap().state);
        assert_eq!(heading.target, before.heading.unwrap().target);
        assert_eq!(
            (heading.speed, heading.window, heading.selector),
            (0.2, 0.8, 2)
        );
        assert!(!original.movable);
        original.restore_form_profile(retained);
        assert_eq!(original, before);
        let mut missing = form.clone();
        missing.heading = None;
        assert!(original.validate_form_profile(&missing).is_err());
        assert!(missing.validate_form_profile(&original).is_err());
        assert_eq!(original, before);
    }

    #[test]
    fn timed_facing_refusal_identifies_unit_rawcode_and_failing_clauses() {
        let unit = HandleId::new(std::num::NonZeroU64::new(42).unwrap());
        let message =
            timed_facing_refusal_message(unit, *b"ugho", &["acquire_range_override", "paused"]);
        assert!(message.starts_with(
            "timed facing requires a qualified stationary unit with a supported default weapon or no weapon and no active order"
        ));
        assert!(message.contains(&format!("unit {unit:?}")), "{message}");
        assert!(message.contains("rawcode ugho"), "{message}");
        assert!(
            message.contains("failing: acquire_range_override, paused"),
            "{message}"
        );
    }
}
