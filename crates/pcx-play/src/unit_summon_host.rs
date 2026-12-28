//! Water Elemental uses the selected ability row and the ordinary unit factory.
use super::{Entry, Error, Failure, ObjectHost};
use pcx_objects::editor::{FieldKind, SlkId};
use pcx_script::{HandleId, Value};
use std::collections::BTreeMap;

pub(super) const ABILITY: [u8; 4] = *b"AHwe";
/// Night Elf Priestess of the Moon Scout (`CAbilityScout` subclasses
/// `CAbilityWaterElemental` and shares summon loop `0xba69a0..0xba6abd` in
/// Legacy `Warcraft III.exe` 1.29.2.9231; recast replacement inside
/// `0x470870`/`0x68ab70` is unverified and omitted rather than guessed).
pub(super) const SCOUT: [u8; 4] = *b"AEst";
const NATIVE: &str = "IssueImmediateOrder";

pub(super) struct State {
    order: i32,
    scout_order: Option<i32>,
    pub(super) ready: BTreeMap<HandleId, f64>,
    pub(super) scout_ready: BTreeMap<HandleId, f64>,
    pending: BTreeMap<HandleId, ([u8; 4], f64)>,
    animations: BTreeMap<HandleId, (usize, f64)>,
}

impl State {
    fn order_for(&self, ability: [u8; 4]) -> i32 {
        if ability == SCOUT {
            self.scout_order.expect("scout admitted")
        } else {
            self.order
        }
    }

    pub(super) fn ready_for(&self, ability: [u8; 4]) -> &BTreeMap<HandleId, f64> {
        if ability == SCOUT {
            &self.scout_ready
        } else {
            &self.ready
        }
    }

    pub(super) fn ready_for_mut(&mut self, ability: [u8; 4]) -> &mut BTreeMap<HandleId, f64> {
        if ability == SCOUT {
            &mut self.scout_ready
        } else {
            &mut self.ready
        }
    }
}

struct Spell {
    cost: f32,
    area: f32,
    cooldown: f64,
    duration: f64,
    count: usize,
    unit: [u8; 4],
}

impl ObjectHost {
    pub(super) fn unit_timed_life_native(
        &mut self,
        name: &str,
        args: &[Value],
    ) -> Option<Result<Value, Error>> {
        if name != "UnitApplyTimedLife"
            || self.campaign_group_timed_life.is_none()
            || self.inner.program.natives().get(name).is_none()
        {
            return None;
        }
        Some((|| {
            let [Value::Handle(unit), Value::Int(key), Value::Real(duration)] = args else {
                return Err(self.inner.error(name, Failure::Signature));
            };
            self.apply_qualified_timed_life(*unit, key.to_be_bytes(), *duration)?;
            Ok(Value::Null)
        })())
    }

    fn summon_error(&self, detail: impl Into<String>) -> Error {
        self.inner
            .error(NATIVE, Failure::UnitActivity(detail.into()))
    }

    pub fn admit_water_elemental(&mut self) -> Result<(), Error> {
        if self.summoning.is_some() || self.combat.is_none() || !self.has_hero_skills() {
            return Err(
                self.summon_error("summoning requires combat and hero skills, admitted once")
            );
        }
        let source = &self
            .inner
            .program
            .natives()
            .get("CreateUnit")
            .expect("admitted units")
            .source;
        for name in ["GetSummoningUnit", "GetSummonedUnit"] {
            if let Some(native) = self.inner.program.natives().get(name) {
                Self::contract_in(&self.inner, name, &[], "unit", true, Some("unit"), false)?;
                if native.source != *source {
                    return Err(self.inner.error(name, Failure::Source));
                }
            }
        }
        let name = self
            .hero_ability_profile(ABILITY, "Order")
            .map_err(|e| self.summon_error(e))?;
        let order = self
            .order_registry
            .as_ref()
            .and_then(|r| r.id(&name))
            .filter(|id| *id != -1)
            .ok_or_else(|| {
                self.summon_error(format!("summoning order {name:?} is not registered"))
            })?;
        let scout_order = self
            .hero_ability_profile(SCOUT, "Order")
            .ok()
            .and_then(|scout_name| {
                self.order_registry
                    .as_ref()
                    .and_then(|r| r.id(&scout_name))
                    .filter(|id| *id != -1 && *id != order)
            });
        self.summoning = Some(State {
            order,
            scout_order,
            ready: BTreeMap::new(),
            scout_ready: BTreeMap::new(),
            pending: BTreeMap::new(),
            animations: BTreeMap::new(),
        });
        Ok(())
    }

    pub(super) fn summon_ability_admitted(&self, ability: [u8; 4]) -> bool {
        let Some(state) = &self.summoning else {
            return false;
        };
        ability == ABILITY || (ability == SCOUT && state.scout_order.is_some())
    }

    /// The learned ability's source hotkey and registered immediate order.
    pub fn water_elemental_command(
        &self,
        unit: HandleId,
    ) -> Result<Option<super::holy_light::Command>, Error> {
        let Some(state) = &self.summoning else {
            return Ok(None);
        };
        if self.summon_spell(unit, ABILITY)?.is_none() {
            return Ok(None);
        }
        let hotkey = self
            .hero_ability_profile(ABILITY, "Hotkey")
            .map_err(|e| self.summon_error(e))?;
        match hotkey.as_bytes() {
            [letter] if letter.is_ascii_alphabetic() => Ok(Some(super::holy_light::Command {
                ability: ABILITY,
                hotkey: char::from(letter.to_ascii_uppercase()),
                order: state.order,
            })),
            _ => Err(self.summon_error(format!("summoning Hotkey {hotkey:?} is not one letter"))),
        }
    }

    /// Current source-ranked cost and live cooldown; target/creation checks remain separate.
    pub fn water_elemental_readiness(
        &self,
        unit: HandleId,
    ) -> Result<Option<crate::ability_profile::Readiness>, Error> {
        let Some(state) = self.summoning.as_ref() else {
            return Ok(None);
        };
        let Some(spell) = self.summon_spell(unit, ABILITY)? else {
            return Ok(None);
        };
        let now = self
            .timer_game_time()
            .ok_or_else(|| self.summon_error("clock missing"))?;
        Ok(Some(Self::ability_readiness_at(
            self.executed_unit(unit)?,
            spell.cost,
            state.ready.get(&unit).copied(),
            now,
        )))
    }

    fn track_summon_animation(&mut self, unit: HandleId) -> Result<(), Error> {
        let Some(animation) = self.executed_unit(unit)?.animation.as_ref() else {
            return Ok(());
        };
        let Some(index) = animation.sequence else {
            return Ok(());
        };
        let started = animation.started;
        self.summoning
            .as_mut()
            .expect("admitted")
            .animations
            .insert(unit, (index, started));
        Ok(())
    }

    fn finish_summon_animations(&mut self, now: f64) -> Result<(), Error> {
        let mut due = Vec::new();
        for (&unit, &(index, started)) in &self.summoning.as_ref().expect("admitted").animations {
            let finished = match self.inner.entry(unit)? {
                Entry::Unit { record } => match record.animation.as_ref() {
                    Some(animation)
                        if animation.sequence == Some(index) && animation.started == started =>
                    {
                        animation
                            .interval_finished(now)
                            .map_err(|e| self.summon_error(e))?
                    }
                    _ => true,
                },
                _ => true,
            };
            if finished {
                due.push((unit, index, started));
            }
        }
        for (unit, index, started) in due {
            if let Entry::Unit { record } = self.inner.entry_mut(unit)?
                && let Some(animation) = &mut record.animation
                && animation.sequence == Some(index)
                && animation.started == started
            {
                animation
                    .select_engine("stand", now, None)
                    .map_err(|e| self.summon_error(e))?;
            }
            self.summoning
                .as_mut()
                .expect("admitted")
                .animations
                .remove(&unit);
        }
        Ok(())
    }

    fn summon_spell(&self, caster: HandleId, ability: [u8; 4]) -> Result<Option<Spell>, Error> {
        let Some(unit) = self.live(caster) else {
            return Ok(None);
        };
        if !self.unit_ability_available(caster, ability)? {
            return Ok(None);
        }
        let rank = unit
            .abilities
            .as_ref()
            .map_or(0, |abilities| abilities.level(ability));
        if rank <= 0 {
            return Ok(None);
        }
        let levels = self
            .hero_ability_number(ability, "levels")
            .map_err(|e| self.summon_error(e))?;
        if rank > levels {
            return Err(self.summon_error("summoning rank exceeds selected ability levels"));
        }
        let text = |stem, kind| {
            self.hero_ability_level_cell(ability, stem, rank, kind)
                .map_err(|e| self.summon_error(e))
        };
        let number = |stem, kind| -> Result<f64, Error> {
            let value = text(stem, kind)?
                .parse::<f32>()
                .map_err(|_| self.summon_error(format!("invalid summoning {stem}{rank}")))?;
            if !value.is_finite() || value < 0. {
                return Err(self.summon_error(format!(
                    "summoning {stem}{rank} must be finite and nonnegative"
                )));
            }
            Ok(f64::from(value))
        };
        let rawcode = text("UnitID", FieldKind::Token)?;
        let unit = rawcode
            .as_bytes()
            .try_into()
            .map_err(|_| self.summon_error("summoning UnitID must be a four-byte rawcode"))?;
        let count = text("DataA", FieldKind::Int)?
            .parse::<usize>()
            .map_err(|_| self.summon_error("invalid summoned unit count"))?;
        let cost = number("Cost", FieldKind::Int)? as f32;
        let duration = number("Dur", FieldKind::Unreal)?;
        if count == 0 || duration <= 0. || !cost.is_finite() {
            return Err(
                self.summon_error("summoning requires positive count and lifetime and finite cost")
            );
        }
        Ok(Some(Spell {
            cost,
            area: number("Area", FieldKind::Unreal)? as f32,
            cooldown: f64::from(self.ability_cooldown_duration(caster, ability, rank)?),
            duration,
            count,
            unit,
        }))
    }

    pub(super) fn cancel_summon_cast(&mut self, caster: HandleId) {
        if let Some(state) = &mut self.summoning {
            state.pending.remove(&caster);
        }
    }

    pub(super) fn resume_summon_cast(&mut self, caster: HandleId, elapsed: f64) {
        if let Some((_, due)) = self
            .summoning
            .as_mut()
            .and_then(|s| s.pending.get_mut(&caster))
        {
            *due += elapsed;
        }
    }

    pub(super) fn summoning_native(
        &mut self,
        name: &str,
        args: &[Value],
    ) -> Option<Result<Value, Error>> {
        if !matches!(name, "IssueImmediateOrder" | "IssueImmediateOrderById") {
            return None;
        }
        let state = self.summoning.as_ref()?;
        let [unit, order] = args else { return None };
        let order = match (name, order) {
            ("IssueImmediateOrder", Value::Str(text)) => self.order_registry.as_ref()?.id(text)?,
            ("IssueImmediateOrderById", Value::Int(id)) => *id,
            _ => return None,
        };
        let ability = if order == state.order {
            ABILITY
        } else if state.scout_order == Some(order) {
            SCOUT
        } else {
            return None;
        };
        Some((|| {
            let caster = match unit {
                Value::Null => return Ok(Value::Bool(false)),
                Value::Handle(id) => *id,
                _ => return Err(self.summon_error("caster must be a unit")),
            };
            if matches!(self.inner.entry(caster)?, Entry::RemovedUnit { .. }) {
                return Ok(Value::Bool(false));
            }
            let Some(spell) = self.summon_spell(caster, ability)? else {
                return Ok(Value::Bool(false));
            };
            let now = self
                .timer_game_time()
                .ok_or_else(|| self.summon_error("summoning requires game time"))?;
            let record = self.executed_unit(caster)?;
            if !Self::ability_readiness_at(
                record,
                spell.cost,
                self.summoning
                    .as_ref()
                    .and_then(|s| s.ready_for(ability).get(&caster).copied()),
                now,
            )
            .ready()
            {
                return Ok(Value::Bool(false));
            }
            self.check_unit_creation_capacity(spell.count)?;
            let cell = super::combat::column(&record.definition, SlkId::UnitWeapons, "castpt")
                .map_err(|e| self.summon_error(e))?
                .ok_or_else(|| self.summon_error("caster cast point is absent"))?;
            let delay = super::combat::number(cell, "castpt")
                .map_err(|e| self.summon_error(e))?
                .map(f64::from)
                .ok_or_else(|| self.summon_error("caster cast point is absent"))?;
            if !delay.is_finite() || delay < 0. || !(now + delay).is_finite() {
                return Err(self.summon_error("caster cast point is nonfinite or negative"));
            }
            let mut animation = record
                .animation
                .clone()
                .filter(|animation| animation.has_sequence("spell"));
            if let Some(animation) = &mut animation {
                animation
                    .select_engine("spell", now, None)
                    .map_err(|e| self.summon_error(e))?;
            }
            self.steer_unit(caster, None, NATIVE)?;
            self.unit_ordered(caster);
            self.cancel_inventory_order(caster);
            self.clear_combat_target(caster);
            if let Entry::Unit { record } = self.inner.entry_mut(caster)?
                && animation.is_some()
            {
                record.animation = animation;
            }
            if self
                .executed_unit(caster)?
                .animation
                .as_ref()
                .is_some_and(|a| a.has_sequence("spell"))
            {
                self.track_summon_animation(caster)?;
            }
            self.summoning
                .as_mut()
                .expect("admitted")
                .pending
                .insert(caster, (ability, now + delay));
            Ok(Value::Bool(true))
        })())
    }

    pub(super) fn summon_current_order(&self, caster: HandleId) -> Option<i32> {
        let state = self.summoning.as_ref()?;
        state
            .pending
            .get(&caster)
            .map(|(ability, _)| state.order_for(*ability))
    }

    #[cfg(test)]
    pub(crate) fn test_schedule_unit_expiration(&mut self, unit: HandleId, due: f64) {
        self.unit_expirations.insert(unit, due);
    }

    pub(crate) fn advance_unit_expirations(&mut self, now: f64) -> Result<(), Error> {
        let expired: Vec<_> = self
            .unit_expirations
            .iter()
            .filter(|(_, due)| **due <= now)
            .map(|(unit, _)| *unit)
            .collect();
        for unit in expired {
            self.kill_unit(unit, None)?;
            self.unit_expirations.remove(&unit);
        }
        Ok(())
    }

    pub(super) fn advance_summoning(&mut self, now: f64) -> Result<(), Error> {
        if self.summoning.is_none() {
            return Ok(());
        }
        self.finish_summon_animations(now)?;
        let due: Vec<_> = self
            .summoning
            .as_ref()
            .expect("admitted")
            .pending
            .iter()
            .filter(|(_, (_, due))| *due <= now)
            .map(|(caster, (ability, _))| (*caster, *ability))
            .collect();
        for (caster, ability) in due {
            let Some(record) = self.live(caster) else {
                self.cancel_summon_cast(caster);
                continue;
            };
            if record.paused_since.is_some() {
                continue;
            }
            let Some(spell) = self.summon_spell(caster, ability)? else {
                self.cancel_summon_cast(caster);
                continue;
            };
            let record = self.executed_unit(caster)?;
            if record.vitals.is_none_or(|v| v.mana < spell.cost) {
                self.cancel_summon_cast(caster);
                continue;
            }
            let (owner, face, position) = (
                record.owner,
                record.face,
                record
                    .position
                    .ok_or_else(|| self.summon_error("caster position is absent"))?,
            );
            let (sin, cos) = face.to_radians().sin_cos();
            let origin = [
                position[0] + spell.area * cos,
                position[1] + spell.area * sin,
            ];
            if !origin.into_iter().all(f32::is_finite) {
                return Err(self.summon_error("summoning placement is nonfinite"));
            }
            self.check_unit_creation_capacity(spell.count)?;
            if !(now + spell.duration).is_finite() || !(now + spell.cooldown).is_finite() {
                return Err(self.summon_error("summoning time overflow"));
            }
            let mut spawned = Vec::new();
            spawned
                .try_reserve_exact(spell.count)
                .map_err(|_| self.summon_error("summoning allocation failed"))?;
            for _ in 0..spell.count {
                // shortcut: qualify native collision adjustment of this source-derived request before claiming placement parity.
                let Value::Handle(unit) = self.create_summoned_unit(&[
                    Value::Handle(owner),
                    Value::Int(i32::from_be_bytes(spell.unit)),
                    Value::Real(origin[0]),
                    Value::Real(origin[1]),
                    Value::Real(face),
                ])?
                else {
                    return Err(self.summon_error("unit factory returned no summoned unit"));
                };
                if let Entry::Unit { record } = self.inner.entry_mut(unit)?
                    && let Some(animation) = &mut record.animation
                    && animation.has_sequence("birth")
                {
                    animation
                        .select_engine("birth", now, None)
                        .map_err(|e| self.summon_error(e))?;
                    self.track_summon_animation(unit)?;
                }
                spawned.push(unit);
            }
            if let Entry::Unit { record } = self.inner.entry_mut(caster)?
                && let Some(vitals) = &mut record.vitals
            {
                vitals.mana -= spell.cost;
            }
            {
                let state = self.summoning.as_mut().expect("admitted");
                state.pending.remove(&caster);
                state
                    .ready_for_mut(ability)
                    .insert(caster, now + spell.cooldown);
            }
            for &unit in &spawned {
                self.unit_expirations.insert(unit, now + spell.duration);
            }
            self.queue_spell_effect(caster, None)?;
            for unit in spawned {
                self.queue_ability_event(
                    caster,
                    "EVENT_UNIT_SUMMON",
                    "EVENT_PLAYER_UNIT_SUMMON",
                    super::EventSubject {
                        unit: Some(caster),
                        summon: Some(super::event_delivery::SummonContext {
                            summoner: caster,
                            summoned: unit,
                        }),
                        ..Default::default()
                    },
                )?;
            }
        }
        Ok(())
    }
}
