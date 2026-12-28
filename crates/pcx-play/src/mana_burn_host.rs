//! `IssueTargetOrder(unit, "manaburn", target)`: Demon Hunter Mana Burn (`AEmb`,
//! `CAbilityManaBurn`). Decoded from the reviewed client (`Warcraft III.exe`
//! 1.29.2.9231), see `docs/re-notes/ability-mana-burn.md`.
//!
//! Native details:
//! - Vtable: `0xf96b8c` (`[7] +0x01c`: `0xc4a940` `'AEmb'`, `[196] +0x310`: `0xc4a9a0` order
//!   `0xd00d3`, `[254] +0x3f8`: `0xc4a9c0` requires `target.max_mana > 0.0` or error `0x7d`,
//!   `[267] +0x42c`: `0xc4aa10` creates `CMissileManaBurn` vtable `0xf96fc8`).
//! - `CMissileManaBurn` impact (`0xc4b010`): burns `min(target.mana, DataA)` after `DataB`
//!   seconds (`0xd01d2`) and applies `burned * DataC` damage (`0x4000` spell flag).
//!
//! Remaining fidelity items documented in `docs/re-notes/ability-mana-burn.md`:
//! - Exact magic-resistance / spell-immunity reduction through `0x69e310` / `0x6a9940`.
//! - Floating mana-burned text popup and Mana Burn beam/impact visual effects.
use super::{Entry, Error, ExecutedUnit, Failure, ObjectHost, combat, unit_types};
use pcx_objects::editor::FieldKind;
use pcx_script::HandleId;
use std::collections::BTreeMap;

const NATIVE: &str = "IssueTargetOrder";
/// Order string for Mana Burn (`0xe930d8`).
pub(super) const ORDER: &str = "manaburn";
/// Class code of Mana Burn (`0xc4a940`).
const CLASS_CODE: &str = "AEmb";

#[derive(Clone, Debug, PartialEq)]
struct PendingBolt {
    caster: HandleId,
    target: HandleId,
    hit_at: f64,
    max_burn: f32,
    damage_factor: f32,
}

#[derive(Default)]
pub(super) struct ManaBurns {
    pending: BTreeMap<HandleId, HandleId>,
    bolts: Vec<PendingBolt>,
    ready_at: BTreeMap<HandleId, f64>,
}

struct SpellData {
    max_burn: f32,
    delay: f64,
    damage_factor: f32,
    cooldown: f64,
    cost: f32,
    range: f32,
    targs: String,
}

fn is_live_unit(record: &ExecutedUnit) -> bool {
    record.shown && record.combat.as_ref().is_none_or(|c| !c.dead)
}

fn compute_burn_and_damage(target_mana: f32, max_burn: f32, damage_factor: f32) -> (f32, f32) {
    let burned = target_mana.max(0.0).min(max_burn.max(0.0));
    let damage = burned * damage_factor.max(0.0);
    (burned, damage)
}

fn mana_burn_target_matches_targs(
    host: &ObjectHost,
    caster: HandleId,
    target: HandleId,
    targs: &str,
) -> bool {
    let (Ok(caster_rec), Ok(target_rec)) = (host.executed_unit(caster), host.executed_unit(target))
    else {
        return false;
    };
    let lists = |token: &str| targs.split(',').any(|entry| entry.trim() == token);

    let is_bldg = unit_types::structure(&target_rec.definition).unwrap_or(false);
    let is_air = unit_types::flying(&target_rec.definition);
    let kind_ok = if is_bldg {
        lists("structure")
    } else if is_air {
        lists("air")
    } else {
        lists("ground")
    };
    if !kind_ok {
        return false;
    }

    if target_rec.invulnerable.unwrap_or(false) {
        return false;
    }

    let same_owner = caster_rec.owner == target_rec.owner;
    if same_owner {
        lists("player")
    } else if host.is_ally(caster, target) {
        lists("ally")
    } else if host.is_enemy(caster, target) {
        lists("enemy")
    } else {
        lists("neutral")
    }
}

impl ObjectHost {
    fn mana_burn_error(&self, why: impl Into<String>) -> Error {
        self.inner.error(NATIVE, Failure::UnitActivity(why.into()))
    }

    /// Cooldown deadline for `alias` if it is this caster's `AEmb` ability.
    pub(super) fn mana_burn_cooldown_deadline(
        &self,
        unit: HandleId,
        alias: [u8; 4],
    ) -> Option<f64> {
        let state = self.mana_burns.as_ref()?;
        let rank = self
            .executed_unit(unit)
            .ok()?
            .abilities
            .as_ref()?
            .level(alias);
        if rank <= 0 {
            return None;
        }
        let parent = self.ability_parent_code(alias).ok()?;
        let code = self.ability_data_text(parent, "code").ok()?;
        if code.trim() != CLASS_CODE {
            return None;
        }
        state.ready_at.get(&unit).copied()
    }

    /// Cancel any pending walk-to-cast Mana Burn order for `caster`.
    pub(super) fn cancel_mana_burn(&mut self, caster: HandleId) {
        if let Some(state) = self.mana_burns.as_mut() {
            state.pending.remove(&caster);
        }
    }

    fn mana_burn_spell(&self, caster: HandleId) -> Result<Option<SpellData>, Error> {
        let Some(abilities) = self.executed_unit(caster)?.abilities.as_ref() else {
            return Ok(None);
        };
        let learned: Vec<([u8; 4], i32)> =
            abilities.levels().filter(|(_, rank)| *rank > 0).collect();
        for (alias, rank) in learned {
            let parent = self
                .ability_parent_code(alias)
                .map_err(|why| self.mana_burn_error(format!("manaburn: {why}")))?;
            let code = self
                .ability_data_text(parent, "code")
                .map_err(|why| self.mana_burn_error(format!("manaburn: {why}")))?;
            if code.trim() != CLASS_CODE {
                continue;
            }
            let cell = |stem: &str, kind: FieldKind| {
                self.hero_ability_level_cell(alias, stem, rank, kind)
                    .map_err(|why| self.mana_burn_error(format!("manaburn {stem}{rank}: {why}")))
            };
            let number = |stem: &str, kind: FieldKind| -> Result<f32, Error> {
                let value = cell(stem, kind)?.trim().parse::<f32>().map_err(|_| {
                    self.mana_burn_error(format!("manaburn {stem}{rank} is not a number"))
                })?;
                if value.is_finite() && value >= 0.0 {
                    Ok(value)
                } else {
                    Err(self.mana_burn_error(format!(
                        "manaburn {stem}{rank} must be finite and nonnegative"
                    )))
                }
            };
            return Ok(Some(SpellData {
                max_burn: number("DataA", FieldKind::Unreal)?,
                delay: f64::from(number("DataB", FieldKind::Unreal)?),
                damage_factor: number("DataC", FieldKind::Unreal)?,
                cooldown: f64::from(number("Cool", FieldKind::Unreal)?),
                cost: number("Cost", FieldKind::Int)?,
                range: number("Rng", FieldKind::Unreal)?,
                targs: cell("targs", FieldKind::Token)?,
            }));
        }
        Ok(None)
    }

    fn mana_burn_target_valid(&self, caster: HandleId, target: HandleId, targs: &str) -> bool {
        let Ok(Entry::Unit { record }) = self.inner.entry(target) else {
            return false;
        };
        if !is_live_unit(record) {
            return false;
        }
        // Native `0xc4a9c0`: refuses targets without positive max mana (`0x7d`).
        if !record.vitals.as_ref().is_some_and(|v| v.max_mana > 0.0) {
            return false;
        }
        mana_burn_target_matches_targs(self, caster, target, targs)
    }

    /// `IssueTargetOrder(caster, "manaburn", target)`.
    #[inline(never)]
    pub(super) fn order_mana_burn(
        &mut self,
        caster: HandleId,
        target: HandleId,
    ) -> Result<bool, Error> {
        let Some(spell) = self.mana_burn_spell(caster)? else {
            return Ok(false);
        };
        let now = self
            .timer_game_time()
            .ok_or_else(|| self.mana_burn_error("manaburn requires an admitted clock"))?;
        let ready = {
            let Ok(record) = self.executed_unit(caster) else {
                return Ok(false);
            };
            if !is_live_unit(record) || record.paused_since.is_some() {
                return Ok(false);
            }
            Self::ability_readiness_at(
                record,
                spell.cost,
                self.mana_burns
                    .as_ref()
                    .and_then(|s| s.ready_at.get(&caster).copied()),
                now,
            )
            .ready()
        };
        if !ready || !self.mana_burn_target_valid(caster, target, &spell.targs) {
            return Ok(false);
        }
        self.clear_combat_target(caster);
        self.mana_burns
            .get_or_insert_with(Default::default)
            .pending
            .insert(caster, target);
        self.step_mana_burn_cast(caster, target, &spell, now)?;
        Ok(true)
    }

    /// Advance pending walk-to-cast Mana Burn orders and apply due bolt impacts.
    #[inline(never)]
    pub(super) fn advance_mana_burn(&mut self, now: f64) -> Result<(), Error> {
        let Some(state) = self.mana_burns.as_mut() else {
            return Ok(());
        };
        let pending: Vec<(HandleId, HandleId)> = state
            .pending
            .iter()
            .map(|(&caster, &target)| (caster, target))
            .collect();
        for (caster, target) in pending {
            let paused = self
                .executed_unit(caster)
                .ok()
                .is_some_and(|r| r.paused_since.is_some());
            if paused {
                continue;
            }
            let Some(spell) = self.mana_burn_spell(caster)? else {
                self.cancel_mana_burn(caster);
                continue;
            };
            self.step_mana_burn_cast(caster, target, &spell, now)?;
        }

        let mut remaining = Vec::new();
        let mut due = Vec::new();
        let Some(state) = self.mana_burns.as_mut() else {
            return Ok(());
        };
        for bolt in std::mem::take(&mut state.bolts) {
            if now >= bolt.hit_at {
                due.push(bolt);
            } else {
                remaining.push(bolt);
            }
        }
        state.bolts = remaining;
        for bolt in due {
            self.apply_mana_burn_bolt(bolt)?;
        }
        Ok(())
    }

    #[inline(never)]
    fn step_mana_burn_cast(
        &mut self,
        caster: HandleId,
        target: HandleId,
        spell: &SpellData,
        now: f64,
    ) -> Result<(), Error> {
        let ready = self.executed_unit(caster).ok().is_some_and(|record| {
            is_live_unit(record)
                && Self::ability_readiness_at(
                    record,
                    spell.cost,
                    self.mana_burns
                        .as_ref()
                        .and_then(|s| s.ready_at.get(&caster).copied()),
                    now,
                )
                .ready()
        });
        if !ready || !self.mana_burn_target_valid(caster, target, &spell.targs) {
            self.cancel_mana_burn(caster);
            if self.live(caster).is_some()
                && self
                    .executed_unit(caster)?
                    .activity
                    .as_ref()
                    .is_some_and(|a| a.moving())
            {
                self.steer_unit(caster, None, NATIVE)?;
            }
            return Ok(());
        }
        let (Some(from), Some(to)) = (
            self.executed_unit(caster).ok().and_then(|u| u.position),
            self.executed_unit(target).ok().and_then(|u| u.position),
        ) else {
            return Ok(());
        };
        if combat::distance(from, to) > spell.range {
            if !self
                .executed_unit(caster)?
                .activity
                .as_ref()
                .is_some_and(|a| a.moving())
            {
                self.steer_unit(caster, Some(to), NATIVE)?;
            }
            return Ok(());
        }
        self.cancel_mana_burn(caster);
        if self
            .executed_unit(caster)?
            .activity
            .as_ref()
            .is_some_and(|a| a.moving())
        {
            self.steer_unit(caster, None, NATIVE)?;
        }
        self.mana_burns
            .get_or_insert_with(Default::default)
            .ready_at
            .insert(caster, now + spell.cooldown);
        if let Entry::Unit { record } = self.inner.entry_mut(caster)?
            && let Some(vitals) = &mut record.vitals
        {
            vitals.mana = (vitals.mana - spell.cost).max(0.0);
        }
        let bolt = PendingBolt {
            caster,
            target,
            hit_at: now + spell.delay,
            max_burn: spell.max_burn,
            damage_factor: spell.damage_factor,
        };
        if spell.delay <= 0.0 {
            self.apply_mana_burn_bolt(bolt)?;
        } else {
            self.mana_burns
                .get_or_insert_with(Default::default)
                .bolts
                .push(bolt);
        }
        Ok(())
    }

    fn apply_mana_burn_bolt(&mut self, bolt: PendingBolt) -> Result<(), Error> {
        let current_mana = match self.inner.entry(bolt.target) {
            Ok(Entry::Unit { record }) if is_live_unit(record) => {
                record.vitals.as_ref().map(|v| v.mana)
            }
            _ => None,
        };
        let Some(current_mana) = current_mana else {
            return Ok(());
        };
        let (burned, damage) =
            compute_burn_and_damage(current_mana, bolt.max_burn, bolt.damage_factor);
        if let Entry::Unit { record } = self.inner.entry_mut(bolt.target)?
            && let Some(vitals) = &mut record.vitals
        {
            vitals.mana = (vitals.mana - burned).max(0.0);
        }
        if damage > 0.0 && self.live(bolt.target).is_some() {
            self.damage_unit(bolt.caster, bolt.target, damage)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn burn_and_damage_clamps_to_available_mana() {
        assert_eq!(compute_burn_and_damage(40.0, 100.0, 1.0), (40.0, 40.0));
        assert_eq!(compute_burn_and_damage(180.0, 100.0, 1.0), (100.0, 100.0));
        assert_eq!(compute_burn_and_damage(100.0, 50.0, 0.5), (50.0, 25.0));
        assert_eq!(compute_burn_and_damage(0.0, 100.0, 1.0), (0.0, 0.0));
    }
}
