//! `IssueImmediateOrder(unit, "immolation")`: Demon Hunter Immolation (`AEim`,
//! `CAbilityImmolation`) activation and periodic burn/drain tick.
//! Decoded from Legacy `Warcraft III.exe` 1.29.2.9231, see
//! `docs/re-notes/ability-immolation.md` and `docs/re-notes/mana-shield-immolation.md`.
//!
//! Native details:
//! - Vtable: `0xf277ec` (`[196] +0x310`: `0xb6d700` ON order `0xd00d1`,
//!   `[200] +0x320`: `0xb6d710` OFF order `0xd00d2`, `[211] +0x34c`: `0xb6da30` OFF cleanup,
//!   `[221] +0x374`: `0xb6d740` reads `DataC`, `[242] +0x3c8`: `0xb6d760` creates/refreshes
//!   `BEim` `0x4245696d` with `DataA` damage, `Area` radius, `Dur` interval).
//! - Activation does not interrupt the caster's movement order (see `NightElf06`
//!   `war3map.j:2731..2733`).
//!
//! Remaining fidelity items documented in `docs/re-notes/ability-immolation.md`:
//! - `BEim` / `BEia` buff attachment, visual/sound effects, and `0xb6da30` ref-matched detach.
//! - Exact magic-resistance / spell-immunity filtering and organic/structure edge cases.
use super::{Entry, Error, ExecutedUnit, Failure, ObjectHost, unit_types};
use pcx_objects::editor::FieldKind;
use pcx_script::HandleId;
use std::collections::BTreeMap;

/// Class code of Immolation (`0xb6d610`).
const CLASS_CODE: &[u8] = b"AEim";

#[derive(Clone, Debug, PartialEq)]
struct ActiveImmolation {
    alias: [u8; 4],
    rank: i32,
    next_tick: f64,
    dur: f64,
    area: f32,
    damage_per_tick: f32,
    mana_per_sec: f32,
    mana_buffer: f32,
    targs: String,
}

#[derive(Default)]
pub(super) struct Immolations {
    active: BTreeMap<HandleId, ActiveImmolation>,
}

fn is_live_unit(record: &ExecutedUnit) -> bool {
    record.shown && record.combat.as_ref().is_none_or(|c| !c.dead)
}

fn immolation_mana_after_drain(mana: f32, drain: f32, buffer: f32) -> Option<f32> {
    let drain = drain.max(0.0);
    if mana < drain || mana <= 0.0 || (drain > 0.0 && mana < buffer.max(0.0)) {
        None
    } else {
        Some((mana - drain).max(0.0))
    }
}

fn immolation_target_matches_targs(
    host: &ObjectHost,
    caster: HandleId,
    target: HandleId,
    targs: &str,
) -> bool {
    let (Ok(caster_rec), Ok(target_rec)) = (host.executed_unit(caster), host.executed_unit(target))
    else {
        return false;
    };
    if target_rec.invulnerable.unwrap_or(false) {
        return false;
    }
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

    if lists("organic") && host.unit_has_class(target, "mechanical").unwrap_or(false) {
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
    fn immolation_error(&self, name: &str, why: impl Into<String>) -> Error {
        self.inner.error(name, Failure::UnitActivity(why.into()))
    }

    /// Clear any active Immolation state for `unit` (called on removal or order reset).
    pub(super) fn clear_immolation(&mut self, unit: HandleId) {
        if let Some(state) = self.immolations.as_mut() {
            state.active.remove(&unit);
        }
    }

    /// Clear active Immolation state only if it belongs to `alias`.
    pub(super) fn clear_immolation_alias(&mut self, unit: HandleId, alias: [u8; 4]) {
        if let Some(state) = self.immolations.as_mut()
            && state.active.get(&unit).is_some_and(|e| e.alias == alias)
        {
            state.active.remove(&unit);
        }
    }

    fn immolation_on_alias(
        &self,
        unit: HandleId,
        order: i32,
    ) -> Result<Option<([u8; 4], i32)>, Error> {
        if !self.autocast_class_on_order(CLASS_CODE, order) {
            return Ok(None);
        }
        let Ok(record) = self.executed_unit(unit) else {
            return Ok(None);
        };
        let Some(abilities) = record.abilities.as_ref() else {
            return Ok(None);
        };
        for (alias, rank) in abilities.levels() {
            if rank <= 0 {
                continue;
            }
            let Ok(code) = self.ability_data_text(alias, "code") else {
                continue;
            };
            if code.as_bytes() == CLASS_CODE {
                return Ok(Some((alias, rank)));
            }
        }
        Ok(None)
    }

    /// Intercept Immolation ON (`0xd00d1`) before the generic autocast toggle refusal.
    /// Returns `Ok(None)` when `order` is not an `AEim` ON order on a unit carrying `AEim`.
    #[inline(never)]
    pub(super) fn try_enable_immolation(
        &mut self,
        name: &str,
        args: &[pcx_script::Value],
        order: i32,
    ) -> Result<Option<bool>, Error> {
        let Some(pcx_script::Value::Handle(unit)) = args.first() else {
            return Ok(None);
        };
        let unit = *unit;
        let Some((alias, rank)) = self.immolation_on_alias(unit, order)? else {
            return Ok(None);
        };
        if self.unit_autocast_enabled(unit, alias)? != Some(false) {
            return Ok(Some(false));
        }
        let now = self
            .timer_game_time()
            .ok_or_else(|| self.immolation_error(name, "immolation ON needs the game clock"))?;
        let cell = |stem: &str, kind: FieldKind| {
            self.hero_ability_level_cell(alias, stem, rank, kind)
                .map_err(|why| {
                    self.immolation_error(name, format!("immolation {stem}{rank}: {why}"))
                })
        };
        let number = |stem: &str, kind: FieldKind| -> Result<f32, Error> {
            let value = cell(stem, kind)?.trim().parse::<f32>().map_err(|_| {
                self.immolation_error(name, format!("immolation {stem}{rank} is not a number"))
            })?;
            if value.is_finite() && value >= 0.0 {
                Ok(value)
            } else {
                Err(self.immolation_error(
                    name,
                    format!("immolation {stem}{rank} must be finite and nonnegative"),
                ))
            }
        };
        let cost = number("Cost", FieldKind::Int)?;
        let dur = f64::from(number("Dur", FieldKind::Unreal)?);
        let area = number("Area", FieldKind::Unreal)?;
        let damage_per_tick = number("DataA", FieldKind::Unreal)?;
        let mana_per_sec = number("DataB", FieldKind::Unreal)?;
        let mana_buffer = number("DataC", FieldKind::Unreal)?;
        let targs = cell("targs", FieldKind::Token)?;

        let (live_ok, mana) = {
            let Ok(record) = self.executed_unit(unit) else {
                return Ok(Some(false));
            };
            let ok = is_live_unit(record) && record.paused_since.is_none();
            (ok, record.vitals.as_ref().map(|v| v.mana))
        };
        if !live_ok {
            return Ok(Some(false));
        }
        let required = cost.max(mana_buffer);
        if let Some(mana) = mana
            && mana < required
        {
            return Ok(Some(false));
        }
        if let Entry::Unit { record } = self.inner.entry_mut(unit)?
            && let Some(vitals) = record.vitals.as_mut()
        {
            vitals.mana = (vitals.mana - cost).max(0.0);
        }
        self.set_unit_autocast_flag(unit, alias, true)?;
        self.immolations
            .get_or_insert_with(Default::default)
            .active
            .insert(
                unit,
                ActiveImmolation {
                    alias,
                    rank,
                    next_tick: now + dur.max(0.0),
                    dur,
                    area,
                    damage_per_tick,
                    mana_per_sec,
                    mana_buffer,
                    targs,
                },
            );
        Ok(Some(true))
    }

    /// Advance active Immolation mana drains and periodic AoE damage ticks.
    #[inline(never)]
    pub(super) fn advance_immolation(&mut self, now: f64) -> Result<(), Error> {
        let Some(state) = self.immolations.as_ref() else {
            return Ok(());
        };
        let due: Vec<(HandleId, ActiveImmolation)> = state
            .active
            .iter()
            .filter_map(|(&unit, entry)| (now >= entry.next_tick).then_some((unit, entry.clone())))
            .collect();
        for (unit, mut entry) in due {
            let (ok, pos, mana) = match self.executed_unit(unit) {
                Ok(record) => {
                    let has_rank = record
                        .abilities
                        .as_ref()
                        .is_some_and(|a| a.level(entry.alias) >= entry.rank);
                    let on =
                        self.unit_autocast_enabled(unit, entry.alias).ok().flatten() == Some(true);
                    let live = is_live_unit(record) && record.paused_since.is_none();
                    (
                        has_rank && on && live,
                        record.position,
                        record.vitals.as_ref().map(|v| v.mana),
                    )
                }
                Err(_) => (false, None, None),
            };
            if !ok {
                self.clear_immolation(unit);
                continue;
            }
            let drain = entry.mana_per_sec * entry.dur as f32;
            if let Some(mana) = mana {
                let Some(left) = immolation_mana_after_drain(mana, drain, entry.mana_buffer) else {
                    self.clear_immolation(unit);
                    let _ = self.set_unit_autocast_flag(unit, entry.alias, false);
                    continue;
                };
                if let Entry::Unit { record } = self.inner.entry_mut(unit)?
                    && let Some(vitals) = record.vitals.as_mut()
                {
                    vitals.mana = left;
                }
            }
            if let Some(from) = pos
                && entry.damage_per_tick > 0.0
                && entry.area > 0.0
            {
                let radius_sq = f64::from(entry.area) * f64::from(entry.area);
                let mut targets = Vec::new();
                for (candidate, record) in self.executed_units() {
                    if candidate == unit || !is_live_unit(record) {
                        continue;
                    }
                    let Some(to) = record.position else {
                        continue;
                    };
                    let dx = f64::from(to[0]) - f64::from(from[0]);
                    let dy = f64::from(to[1]) - f64::from(from[1]);
                    if dx * dx + dy * dy <= radius_sq
                        && immolation_target_matches_targs(self, unit, candidate, &entry.targs)
                    {
                        targets.push(candidate);
                    }
                }
                for target in targets {
                    if self.live(target).is_some() {
                        self.damage_unit(unit, target, entry.damage_per_tick)?;
                    }
                }
            }
            entry.next_tick = if entry.dur > 0.0 {
                entry.next_tick + entry.dur
            } else {
                now + 1.0
            };
            if let Some(state) = self.immolations.as_mut()
                && state.active.contains_key(&unit)
            {
                state.active.insert(unit, entry);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mana_drain_shuts_off_below_drain_or_buffer() {
        assert_eq!(immolation_mana_after_drain(25.0, 7.0, 10.0), Some(18.0));
        assert_eq!(immolation_mana_after_drain(10.0, 7.0, 10.0), Some(3.0));
        assert_eq!(immolation_mana_after_drain(9.9, 7.0, 10.0), None);
        assert_eq!(immolation_mana_after_drain(6.0, 7.0, 0.0), None);
        assert_eq!(immolation_mana_after_drain(0.0, 0.0, 0.0), None);
    }
}
