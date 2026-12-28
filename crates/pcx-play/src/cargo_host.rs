//! `IssueTargetOrder(carrier, "load", passenger)`: Transport Cargo Load (`Aloa`,
//! `CAbilityCargoLoad`) paired with Cargo Hold (`Acar`, `CAbilityCargoHold`, e.g. `Sch3` on
//! Goblin Zeppelin `nzep`). Decoded from Legacy `Warcraft III.exe` 1.29.2.9231, see
//! `docs/re-notes/ability-cargo-load.md`.
//!
//! Native details:
//! - `CAbilityCargoLoad` vtable `0xf205f0`: `[7] +0x01c` = `0xb4b780` (`'Aloa'`),
//!   `[196] +0x310` = `0xb4b840` (order `0xd004e`), `[267] +0x42c` = `0xb4bd90`.
//! - `0xb4bd90` looks up `'Acar'` (`0x41636172`) on the carrier, reads `Rng` (`0x46f840`),
//!   loads via `0xb50f30(cargo_hold, passenger, 0)` when in range (or walks via `0xb50bc0`).
//! - When a carrier has `Aloa` without `Acar`, the existing refusal stays in place.
//!
//! Remaining fidelity items documented in `docs/re-notes/ability-cargo-load.md`:
//! - Unload orders (`unload`, `unloadall`, `unloadallinstant`) and drop-on-death (`Achd`).
//! - `nonsapper` target flag exclusion and `0x696c10` touching/adjacency check.
//! - Transport boarding/unboarding animation and sound effects.
use super::{Entry, Error, ExecutedUnit, Failure, ObjectHost, combat, unit_types};
use pcx_objects::editor::{FieldKind, SlkId};
use pcx_script::{HandleId, Value};
use pcx_sim::world::FieldValue;
use std::collections::BTreeMap;

const NATIVE: &str = "IssueTargetOrder";
const CARGO_LOAD_ORDER: &str = "load";
/// Class code of Cargo Hold (`0xb4bdaf`, `0x41636172`).
const CARGO_HOLD_CLASS: &str = "Acar";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CargoEntry {
    passenger: HandleId,
    size: u32,
}

#[derive(Default)]
pub(super) struct Cargos {
    loaded: BTreeMap<HandleId, Vec<CargoEntry>>,
    pending_load: BTreeMap<HandleId, HandleId>,
}

fn is_live_unit(record: &ExecutedUnit) -> bool {
    record.shown && record.combat.as_ref().is_none_or(|c| !c.dead)
}

fn unit_cargo_size(record: &ExecutedUnit) -> Option<u32> {
    let field = combat::column(&record.definition, SlkId::UnitData, "cargoSize")
        .ok()
        .flatten()?;
    if matches!(field, FieldValue::Cell(text) if matches!(text.trim(), "-" | "_" | "")) {
        return None;
    }
    let raw = combat::number(field, "cargoSize").ok().flatten()?;
    if !raw.is_finite() || raw <= 0.0 || raw.fract() != 0.0 {
        return None;
    }
    Some(raw as u32)
}

fn passenger_matches_targs(
    host: &ObjectHost,
    carrier: HandleId,
    passenger: HandleId,
    targs: &str,
) -> bool {
    let (Ok(carrier_rec), Ok(passenger_rec)) =
        (host.executed_unit(carrier), host.executed_unit(passenger))
    else {
        return false;
    };
    let lists = |token: &str| targs.split(',').any(|entry| entry.trim() == token);

    let is_bldg = unit_types::structure(&passenger_rec.definition).unwrap_or(false);
    let is_air = unit_types::flying(&passenger_rec.definition);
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

    let stance = if passenger_rec.invulnerable.unwrap_or(false) {
        "invu"
    } else {
        "vuln"
    };
    if !lists(stance) {
        return false;
    }

    let same_owner = carrier_rec.owner == passenger_rec.owner;
    if same_owner {
        lists("player") || lists("friend") || lists("ally")
    } else if host.is_ally(carrier, passenger) {
        lists("friend") || lists("ally")
    } else if host.is_enemy(carrier, passenger) {
        lists("enemy")
    } else {
        lists("neutral")
    }
}

fn cargo_has_capacity(entries: &[CargoEntry], add_size: u32, max_capacity: u32) -> bool {
    let used: u32 = entries
        .iter()
        .fold(0u32, |acc, entry| acc.saturating_add(entry.size));
    used.saturating_add(add_size) <= max_capacity
}

impl ObjectHost {
    fn cargo_error(&self, why: impl Into<String>) -> Error {
        self.inner.error(NATIVE, Failure::UnitActivity(why.into()))
    }

    /// Clean up cargo references when a carrier or passenger is removed/reset.
    pub(super) fn forget_cargo_unit(&mut self, unit: HandleId) {
        let Some(state) = self.cargos.as_mut() else {
            return;
        };
        state.pending_load.remove(&unit);
        state.pending_load.retain(|_, passenger| *passenger != unit);
        state.loaded.remove(&unit);
        for entries in state.loaded.values_mut() {
            entries.retain(|entry| entry.passenger != unit);
        }
    }

    fn cargo_hold_ability(&self, carrier: HandleId) -> Result<Option<([u8; 4], i32)>, Error> {
        let Some(abilities) = self.executed_unit(carrier)?.abilities.as_ref() else {
            return Ok(None);
        };
        let learned: Vec<([u8; 4], i32)> =
            abilities.levels().filter(|(_, rank)| *rank > 0).collect();
        for (alias, rank) in learned {
            let parent = self
                .ability_parent_code(alias)
                .map_err(|why| self.cargo_error(format!("cargo load: {why}")))?;
            let code = self
                .ability_data_text(parent, "code")
                .map_err(|why| self.cargo_error(format!("cargo load: {why}")))?;
            if code.trim() == CARGO_HOLD_CLASS {
                return Ok(Some((alias, rank)));
            }
        }
        Ok(None)
    }

    fn cargo_hold_params(&self, alias: [u8; 4], rank: i32) -> Result<(u32, f32, String), Error> {
        let cell = |stem: &str, kind: FieldKind| {
            self.unit_ability_level_cell(alias, stem, rank, kind)
                .map_err(|why| self.cargo_error(format!("cargo hold {stem}{rank}: {why}")))
        };
        let max_cap_f = cell("DataA", FieldKind::Int)?
            .trim()
            .parse::<f32>()
            .map_err(|_| self.cargo_error(format!("cargo hold DataA{rank} is not a number")))?;
        if !max_cap_f.is_finite() || max_cap_f < 0.0 {
            return Err(self.cargo_error(format!("cargo hold DataA{rank} must be nonnegative")));
        }
        let range = cell("Rng", FieldKind::Unreal)?
            .trim()
            .parse::<f32>()
            .map_err(|_| self.cargo_error(format!("cargo hold Rng{rank} is not a number")))?;
        if !range.is_finite() || range < 0.0 {
            return Err(self.cargo_error(format!("cargo hold Rng{rank} must be nonnegative")));
        }
        let targs = cell("targs", FieldKind::Token)?;
        Ok((max_cap_f as u32, range, targs))
    }

    /// `IssueTargetOrder(unit, "load", target)`.
    /// Returns `Ok(Bool(false))` when the carrier has no `load` ability; keeps the explicit
    /// refusal when it has `Aloa` without a Cargo Hold (`Acar`) ability.
    #[inline(never)]
    pub(super) fn order_cargo_load(
        &mut self,
        caster: HandleId,
        target: &Value,
    ) -> Result<Value, Error> {
        let mut claimed = false;
        let Some(abilities) = self.executed_unit(caster)?.abilities.as_ref() else {
            return Ok(Value::Bool(false));
        };
        let learned: Vec<([u8; 4], i32)> =
            abilities.levels().filter(|(_, level)| *level > 0).collect();
        for (alias, _) in learned {
            let orders = self
                .hero_ability_profiles(alias, "Order")
                .map_err(|why| self.cargo_error(format!("cargo load: {why}")))?;
            claimed |= orders.iter().any(|name| name == CARGO_LOAD_ORDER);
        }
        if !claimed {
            return Ok(Value::Bool(false));
        }
        let Some((hold_alias, hold_rank)) = self.cargo_hold_ability(caster)? else {
            return Err(self.cargo_error(format!(
                "cargo load by a cargo-load ability is not decoded: unit={caster:?} target={target:?}"
            )));
        };
        let Value::Handle(passenger) = *target else {
            return Ok(Value::Bool(false));
        };
        if passenger == caster {
            return Ok(Value::Bool(false));
        }
        let (max_capacity, range, targs) = self.cargo_hold_params(hold_alias, hold_rank)?;
        let ok = self.try_load_passenger(caster, passenger, max_capacity, range, &targs)?;
        Ok(Value::Bool(ok))
    }

    #[inline(never)]
    pub(super) fn advance_cargo_load(&mut self) -> Result<(), Error> {
        let Some(state) = self.cargos.as_ref() else {
            return Ok(());
        };
        if state.pending_load.is_empty() {
            return Ok(());
        }
        let pending: Vec<(HandleId, HandleId)> = state
            .pending_load
            .iter()
            .map(|(&carrier, &passenger)| (carrier, passenger))
            .collect();
        for (carrier, passenger) in pending {
            let Some((hold_alias, hold_rank)) = self.cargo_hold_ability(carrier)? else {
                if let Some(state) = self.cargos.as_mut() {
                    state.pending_load.remove(&carrier);
                }
                continue;
            };
            let (max_capacity, range, targs) = self.cargo_hold_params(hold_alias, hold_rank)?;
            self.try_load_passenger(carrier, passenger, max_capacity, range, &targs)?;
        }
        Ok(())
    }

    fn try_load_passenger(
        &mut self,
        carrier: HandleId,
        passenger: HandleId,
        max_capacity: u32,
        range: f32,
        targs: &str,
    ) -> Result<bool, Error> {
        let (carrier_ok, carrier_pos) = match self.inner.entry(carrier) {
            Ok(Entry::Unit { record }) if is_live_unit(record) && record.paused_since.is_none() => {
                (true, record.position)
            }
            _ => (false, None),
        };
        let (passenger_ok, passenger_pos, size) = match self.inner.entry(passenger) {
            Ok(Entry::Unit { record }) if is_live_unit(record) => {
                (true, record.position, unit_cargo_size(record))
            }
            _ => (false, None, None),
        };
        let Some(size) = size else {
            if let Some(state) = self.cargos.as_mut() {
                state.pending_load.remove(&carrier);
            }
            return Ok(false);
        };
        if !carrier_ok || !passenger_ok || !passenger_matches_targs(self, carrier, passenger, targs)
        {
            if let Some(state) = self.cargos.as_mut() {
                state.pending_load.remove(&carrier);
            }
            return Ok(false);
        }
        let has_room = self
            .cargos
            .as_ref()
            .and_then(|s| s.loaded.get(&carrier))
            .is_none_or(|entries| cargo_has_capacity(entries, size, max_capacity));
        if !has_room {
            if let Some(state) = self.cargos.as_mut() {
                state.pending_load.remove(&carrier);
            }
            return Ok(false);
        }
        let (Some(from), Some(to)) = (carrier_pos, passenger_pos) else {
            return Ok(false);
        };
        if combat::distance(from, to) > range {
            self.cargos
                .get_or_insert_with(Default::default)
                .pending_load
                .insert(carrier, passenger);
            if !self
                .executed_unit(carrier)?
                .activity
                .as_ref()
                .is_some_and(|a| a.moving())
            {
                self.steer_unit(carrier, Some(to), NATIVE)?;
            }
            return Ok(true);
        }
        if let Some(state) = self.cargos.as_mut() {
            state.pending_load.remove(&carrier);
        }
        self.clear_combat_target(passenger);
        if self
            .executed_unit(passenger)?
            .activity
            .as_ref()
            .is_some_and(|a| a.moving())
        {
            self.steer_unit(passenger, None, NATIVE)?;
        }
        let prepared = self.prepare_unit_visibility(passenger, false, NATIVE)?;
        self.commit_unit_visibility(passenger, prepared, NATIVE)?;
        self.cargos
            .get_or_insert_with(Default::default)
            .loaded
            .entry(carrier)
            .or_default()
            .push(CargoEntry { passenger, size });
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::num::NonZeroU64;

    fn h(n: u64) -> HandleId {
        HandleId::new(NonZeroU64::new(n).unwrap())
    }

    #[test]
    fn cargo_capacity_respects_sum_of_passenger_sizes() {
        let loaded = vec![
            CargoEntry {
                passenger: h(1),
                size: 2,
            },
            CargoEntry {
                passenger: h(2),
                size: 4,
            },
        ];
        assert!(cargo_has_capacity(&loaded, 2, 8));
        assert!(!cargo_has_capacity(&loaded, 3, 8));
        assert!(!cargo_has_capacity(&loaded, u32::MAX, 8));
    }
}
