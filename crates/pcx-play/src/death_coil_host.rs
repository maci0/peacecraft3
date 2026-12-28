//! Death Coil (`AUdc`): mirror of Holy Light (`AHhb`), healing an allied undead unit or
//! dealing `DataA / 2` damage to an enemy living unit.
//!
//! Per learned rank, `levels`, `Cost`, `Cool`, `Rng`, `DataA` and `targs` come from
//! `Units\AbilityData.slk`. The order string comes from the row's `Order` profile, and
//! `DataA / 2` is admitted only when each `UberTip` names `"half damage"`.
//!
//! Ally, enemy, undead, mechanical and ancient classes use the explicit player alliance
//! table and the `UnitBalance` `type` list. Cast range is measured between unit positions
//! with no collision radii (matching `holy_light_host.rs`).
//!
//! Not implemented: the spell's armor and attack type (damage bypasses target armor),
//! homing missile travel delay (`CMissileDeathCoil` / `Missilespeed=1100` — effect applies
//! immediately once in range), and `Missileart`/`Specialart` rendering.
use super::{Entry, Error, Failure, ObjectHost, Value, combat, holy_light};
use pcx_objects::editor::FieldKind;
use pcx_script::HandleId;
use std::collections::BTreeMap;

/// The Death Coil row (`War3.mpq`/`War3x.mpq`), matching `HOLY_LIGHT_ROW`.
const ABILITY: [u8; 4] = crate::map_startup_host::DEATH_COIL_ROW;
const ORDER: &str = "IssueTargetOrder";
const ORDER_BY_ID: &str = "IssueTargetOrderById";
const CAST_SEQUENCE: &str = "spell";
const HALF_DAMAGE_TEXT: &str = "half damage";
const HALF: f32 = 2.0;

pub(super) struct Rules {
    order: i32,
    living_divisor: f32,
    pub(super) ready_at: BTreeMap<HandleId, f64>,
    pending: BTreeMap<HandleId, HandleId>,
}

struct Spell {
    cost: f32,
    cooldown: f64,
    range: f32,
    amount: f32,
    living_divisor: f32,
    filter: holy_light::Filter,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Effect {
    Heal(f32),
    Damage(f32),
}

impl ObjectHost {
    fn death_coil_error(&self, reason: String) -> Error {
        self.inner.error(ORDER, Failure::HeroSkills(reason))
    }

    /// Admit Death Coil (`AUdc`). Requires combat and hero skills, admitted once.
    pub fn admit_death_coil(&mut self) -> Result<(), Error> {
        if self.death_coil.is_some() || self.combat.is_none() || !self.has_hero_skills() {
            return Err(self.death_coil_error(
                "death coil needs combat and hero skills, admitted once".into(),
            ));
        }
        let name = self
            .hero_ability_profile(ABILITY, "Order")
            .map_err(|e| self.death_coil_error(e))?;
        let order = self
            .order_registry
            .as_ref()
            .and_then(|r| r.id(&name))
            .filter(|id| *id != -1)
            .ok_or_else(|| self.death_coil_error(format!("order {name} is not registered")))?;
        let tips = self
            .hero_ability_profiles(ABILITY, "UberTip")
            .map_err(|e| self.death_coil_error(e))?;
        if tips.is_empty() || !tips.iter().all(|tip| tip.contains(HALF_DAMAGE_TEXT)) {
            return Err(self.death_coil_error(format!("UberTip does not state {HALF_DAMAGE_TEXT}")));
        }
        self.death_coil = Some(Rules {
            order,
            living_divisor: HALF,
            ready_at: BTreeMap::new(),
            pending: BTreeMap::new(),
        });
        Ok(())
    }

    /// Drops a pending walking cast when its caster dies, is removed, or takes another order.
    pub(super) fn forget_death_coil_cast(&mut self, caster: HandleId) {
        if let Some(rules) = &mut self.death_coil {
            rules.pending.remove(&caster);
        }
    }

    /// Intercepts `IssueTargetOrder` / `IssueTargetOrderById` for the admitted `AUdc` order.
    pub(super) fn death_coil_native(
        &mut self,
        name: &str,
        args: &[Value],
    ) -> Option<Result<Value, Error>> {
        let death_coil_order = self.death_coil.as_ref()?.order;
        if !matches!(name, ORDER | ORDER_BY_ID) {
            return None;
        }
        self.inner.program.natives().get(name)?;
        let [unit, order_arg, target] = args else {
            return None;
        };
        let order = match (name, order_arg) {
            (ORDER, Value::Str(s)) => self.order_registry.as_ref().and_then(|r| r.id(s)),
            (ORDER_BY_ID, Value::Int(id)) => Some(*id),
            _ => return None,
        };
        if order != Some(death_coil_order) {
            return None;
        }
        let (Value::Handle(unit), Value::Handle(target)) = (unit, target) else {
            return Some(Ok(Value::Bool(false)));
        };
        Some(self.order_death_coil(*unit, *target).map(Value::Bool))
    }

    fn death_coil_spell(&self, caster: HandleId) -> Result<Option<Spell>, Error> {
        let Some(unit) = self.live(caster) else {
            return Ok(None);
        };
        if !self.unit_ability_available(caster, ABILITY)? {
            return Ok(None);
        }
        let Some(abilities) = unit.abilities.as_ref() else {
            return Ok(None);
        };
        let rank = abilities.level(ABILITY);
        if rank <= 0 {
            return Ok(None);
        }
        let levels = self
            .hero_ability_number(ABILITY, "levels")
            .map_err(|e| self.death_coil_error(e))?;
        if rank > levels {
            return Err(self.death_coil_error(format!("rank {rank} outside {levels} levels")));
        }
        let number = |stem: &str, kind| {
            let raw = self
                .hero_ability_level_cell(ABILITY, stem, rank, kind)
                .map_err(|e| self.death_coil_error(e))?;
            let value = if kind == FieldKind::Int {
                raw.parse::<i32>()
                    .map(|value| value as f32)
                    .map_err(|e| e.to_string())
            } else {
                raw.parse::<f32>().map_err(|e| e.to_string())
            }
            .map_err(|detail| self.death_coil_error(format!("invalid {stem}{rank}: {detail}")))?;
            if !value.is_finite() || value < 0.0 {
                return Err(
                    self.death_coil_error(format!("{stem}{rank} must be finite and nonnegative"))
                );
            }
            Ok(value)
        };
        let targs = self
            .hero_ability_level_cell(ABILITY, "targs", rank, FieldKind::Token)
            .map_err(|e| self.death_coil_error(e))?;
        Ok(Some(Spell {
            cost: number("Cost", FieldKind::Int)?,
            cooldown: f64::from(self.ability_cooldown_duration(caster, ABILITY, rank)?),
            range: number("Rng", FieldKind::Unreal)?,
            amount: number("DataA", FieldKind::Real)?,
            living_divisor: self.death_coil.as_ref().map_or(HALF, |r| r.living_divisor),
            filter: holy_light::target_filter(&targs).map_err(|e| self.death_coil_error(e))?,
        }))
    }

    /// Mirror of `AHhb`: allies must be undead (healed for `DataA`); enemies must be
    /// living (and non-mechanical when `organic` is set), taking `DataA / 2`.
    fn death_coil_effect(
        &self,
        caster: HandleId,
        target: HandleId,
        spell: &Spell,
    ) -> Result<Option<Effect>, Error> {
        if self.live(target).is_none() || (spell.filter.notself && caster == target) {
            return Ok(None);
        }
        let undead = self.unit_has_class(target, "undead")?;
        if spell.filter.nonancient && self.unit_has_class(target, "ancient")? {
            return Ok(None);
        }
        if self.is_ally(caster, target) {
            return Ok(undead.then_some(Effect::Heal(spell.amount)));
        }
        if !self.is_enemy(caster, target) {
            return Ok(None);
        }
        let mechanical = self.unit_has_class(target, "mechanical")?;
        if spell.filter.organic && (undead || mechanical) {
            return Ok(None);
        }
        Ok(Some(Effect::Damage(spell.amount / spell.living_divisor)))
    }

    fn death_coil_unready(&self, caster: HandleId, spell: &Spell, now: f64) -> bool {
        let Some(rules) = self.death_coil.as_ref() else {
            return true;
        };
        let Some(unit) = self.live(caster) else {
            return true;
        };
        !Self::ability_readiness_at(unit, spell.cost, rules.ready_at.get(&caster).copied(), now)
            .ready()
    }

    pub(super) fn order_death_coil(
        &mut self,
        caster: HandleId,
        target: HandleId,
    ) -> Result<bool, Error> {
        if self.live(caster).is_none_or(|u| u.paused_since.is_some()) {
            return Ok(false);
        }
        let now = self
            .timer_game_time()
            .ok_or_else(|| self.inner.error(ORDER, Failure::UnitState("clock missing")))?;
        let Some(spell) = self.death_coil_spell(caster)? else {
            return Ok(false);
        };
        if self.death_coil_effect(caster, target, &spell)?.is_none()
            || self.death_coil_unready(caster, &spell, now)
        {
            return Ok(false);
        }
        self.clear_combat_target(caster);
        if let Some(rules) = &mut self.death_coil {
            rules.pending.insert(caster, target);
        }
        self.step_death_coil_cast(caster, target, now)?;
        self.wake_natural_sleep(caster);
        self.cancel_patrol(caster);
        Ok(true)
    }

    pub(super) fn advance_death_coil(&mut self, now: f64) -> Result<(), Error> {
        let Some(rules) = self.death_coil.as_ref() else {
            return Ok(());
        };
        let pending: Vec<(HandleId, HandleId)> = rules
            .pending
            .iter()
            .map(|(&caster, &target)| (caster, target))
            .collect();
        for (caster, target) in pending {
            if self.live(caster).is_some_and(|u| u.paused_since.is_some()) {
                continue;
            }
            self.step_death_coil_cast(caster, target, now)?;
        }
        Ok(())
    }

    fn step_death_coil_cast(
        &mut self,
        caster: HandleId,
        target: HandleId,
        now: f64,
    ) -> Result<(), Error> {
        let spell = self.death_coil_spell(caster)?;
        let effect = match &spell {
            Some(spell) => self.death_coil_effect(caster, target, spell)?,
            None => None,
        };
        let (Some(spell), Some(effect)) = (spell, effect) else {
            return self.cancel_death_coil_cast(caster);
        };
        if self.death_coil_unready(caster, &spell, now) {
            return self.cancel_death_coil_cast(caster);
        }
        let (Some(from), Some(to)) = (
            self.live(caster).and_then(|u| u.position),
            self.live(target).and_then(|u| u.position),
        ) else {
            return Err(self
                .inner
                .error(ORDER, Failure::UnitState("unit position missing")));
        };
        if combat::distance(from, to) <= spell.range {
            if self
                .live(caster)
                .and_then(|u| u.activity.as_ref())
                .is_some_and(|a| a.moving())
            {
                self.steer_unit(caster, None, ORDER)?;
            }
            return self.apply_death_coil_cast(caster, target, &spell, effect, now);
        }
        if !self
            .live(caster)
            .and_then(|u| u.activity.as_ref())
            .is_some_and(|a| a.moving())
        {
            self.steer_unit(caster, Some(to), ORDER)?;
        }
        Ok(())
    }

    fn cancel_death_coil_cast(&mut self, caster: HandleId) -> Result<(), Error> {
        self.forget_death_coil_cast(caster);
        if self.live(caster).is_some() {
            self.steer_unit(caster, None, ORDER)?;
        }
        Ok(())
    }

    fn apply_death_coil_cast(
        &mut self,
        caster: HandleId,
        target: HandleId,
        spell: &Spell,
        effect: Effect,
        now: f64,
    ) -> Result<(), Error> {
        self.forget_death_coil_cast(caster);
        if let Some(rules) = &mut self.death_coil {
            rules.ready_at.insert(caster, now + spell.cooldown);
        }
        self.clear_combat_target(caster);
        if let Entry::Unit { record } = self.inner.entry_mut(caster)?
            && let Some(vitals) = &mut record.vitals
        {
            vitals.mana -= spell.cost;
        }
        let played = match self.inner.entry_mut(caster)? {
            Entry::Unit { record } => match &mut record.animation {
                Some(animation) if animation.has_sequence(CAST_SEQUENCE) => {
                    animation.select(CAST_SEQUENCE, now, None)
                }
                _ => Ok(()),
            },
            _ => Ok(()),
        };
        played.map_err(|e| self.inner.error(ORDER, Failure::UnitAnimation(e)))?;
        match effect {
            Effect::Damage(damage) => self.damage_unit(caster, target, damage)?,
            Effect::Heal(amount) => self.heal_unit(target, amount)?,
        }
        self.queue_spell_effect(caster, Some(target))
    }
}
