//! Transport Cargo Load / Unload (`Aloa`, `Acar`, `Adro`, `Adri`), decoded from Legacy
//! `Warcraft III.exe` 1.29.2.9231; see `docs/re-notes/ability-cargo-load.md`.
//!
//! Native details:
//! - `CAbilityCargoLoad` vtable `0xf205f0`: `[7] +0x01c` = `0xb4b780` (`'Aloa'`),
//!   `[196] +0x310` = `0xb4b840` (order `0xd004e`, `"load"`), `[267] +0x42c` = `0xb4bd90`.
//! - `0xb4bd90` looks up `'Acar'` (`0x41636172`) on the carrier, reads `Rng` (`0x46f840`),
//!   loads via `0xb50f30(cargo_hold, passenger, 0)` when in range (or walks via `0xb50bc0`).
//! - `CAbilityCargoHold` (`'Acar'`, vtable `0xf20d5c`): handles target order `0xd004f`
//!   (`"unload"`, `0xb4c760`) to unload one passenger.
//! - `CAbilityCargoDrop` (`'Adro'`, vtable `0xf214b4`): `[196] +0x310` = `0xb4dd10`
//!   (order `0xd0050`, `"unloadall"`), `[197] +0x314` = `0xb4dd20` (`0x4000002`, point order),
//!   `[264] +0x420` = `0xb4e010` -> `0xb4f6b0` (walks when out of `'Acar'` `Rng`, then unloads
//!   up to 10 slots via `0xb4fae0` + `0xb4fca0`).
//! - `CAbilityCargoDropInstant` (`'Adri'`, vtable `0xf210c4`): `[196] +0x310` = `0xb4d8f0`
//!   (order `0xd0051`, `"unloadallinstant"`), `[197] +0x314` = `0xb4d900` (`0x4000001`).
//! - Keeps `ObjectHost::unit_loaded_in` synchronized for `IsUnitInTransport` / `IsUnitLoaded`.
//! - When a carrier has `Aloa` without `Acar`, the existing refusal stays in place.
//!
//! Remaining fidelity items documented in `docs/re-notes/ability-cargo-load.md`:
//! - Drop-on-death (`Achd`), post-unload stagger timer (`unloaded * Dur`), `nonsapper`
//!   exclusion, `0x696c10` touching/adjacency check, and boarding/unboarding animation/sound.
use super::{Entry, Error, ExecutedUnit, Failure, ObjectHost, combat, unit_types};
use pcx_objects::editor::{FieldKind, SlkId};
use pcx_script::{HandleId, Value};
use pcx_sim::world::FieldValue;
use std::collections::BTreeMap;

const NATIVE: &str = "IssueTargetOrder";
const CARGO_LOAD_ORDER: &str = "load";
const CARGO_UNLOAD_ORDER: &str = "unload";
const CARGO_UNLOAD_ALL_ORDER: &str = "unloadall";
const CARGO_UNLOAD_ALL_INSTANT_ORDER: &str = "unloadallinstant";
/// Class code of Cargo Hold (`0xb4bdaf`, `0x41636172`).
const CARGO_HOLD_CLASS: &str = "Acar";
/// Class code of Cargo Drop (`0xb4dcb0`, `0x4164726f`).
const CARGO_DROP_CLASS: &str = "Adro";
/// Class code of Cargo Drop Instant (`0xb4d8e0`, `0x41647269`).
const CARGO_DROP_INSTANT_CLASS: &str = "Adri";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CargoEntry {
    passenger: HandleId,
    size: u32,
}

#[derive(Default)]
pub(super) struct Cargos {
    loaded: BTreeMap<HandleId, Vec<CargoEntry>>,
    pending_load: BTreeMap<HandleId, HandleId>,
    pending_unload: BTreeMap<HandleId, [f32; 2]>,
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

    /// Whether `order` is the registered cargo `unload` order (`0xd004f`).
    pub(super) fn is_cargo_unload_order(&self, order: i32) -> bool {
        self.order_registry
            .as_ref()
            .and_then(|registry| registry.id(CARGO_UNLOAD_ORDER))
            == Some(order)
    }

    /// Whether `order` is the registered cargo `unloadall` order (`0xd0050`).
    pub(super) fn is_cargo_unload_all_order(&self, order: i32) -> bool {
        self.order_registry
            .as_ref()
            .and_then(|registry| registry.id(CARGO_UNLOAD_ALL_ORDER))
            == Some(order)
    }

    /// Whether `order` is the registered cargo `unloadallinstant` order (`0xd0051`).
    pub(super) fn is_cargo_unload_all_instant_order(&self, order: i32) -> bool {
        self.order_registry
            .as_ref()
            .and_then(|registry| registry.id(CARGO_UNLOAD_ALL_INSTANT_ORDER))
            == Some(order)
    }

    /// Cancel any in-progress walk to load or unload when another order supersedes it.
    pub(super) fn cancel_pending_cargo(&mut self, unit: HandleId) {
        let Some(state) = self.cargos.as_mut() else {
            return;
        };
        state.pending_load.remove(&unit);
        state.pending_unload.remove(&unit);
    }

    /// Clean up cargo references when a carrier or passenger is removed/reset.
    pub(super) fn forget_cargo_unit(&mut self, unit: HandleId) {
        self.unit_loaded_in.remove(&unit);
        self.unit_loaded_in.retain(|_, carrier| *carrier != unit);
        let Some(state) = self.cargos.as_mut() else {
            return;
        };
        state.pending_load.remove(&unit);
        state.pending_load.retain(|_, passenger| *passenger != unit);
        state.pending_unload.remove(&unit);
        state.loaded.remove(&unit);
        for entries in state.loaded.values_mut() {
            entries.retain(|entry| entry.passenger != unit);
        }
    }

    fn ability_of_class(
        &self,
        carrier: HandleId,
        class: &str,
    ) -> Result<Option<([u8; 4], i32)>, Error> {
        let Some(abilities) = self.executed_unit(carrier)?.abilities.as_ref() else {
            return Ok(None);
        };
        let learned: Vec<([u8; 4], i32)> =
            abilities.levels().filter(|(_, rank)| *rank > 0).collect();
        for (alias, rank) in learned {
            let parent = self
                .ability_parent_code(alias)
                .map_err(|why| self.cargo_error(format!("cargo {class}: {why}")))?;
            let code = self
                .ability_data_text(parent, "code")
                .map_err(|why| self.cargo_error(format!("cargo {class}: {why}")))?;
            if code.trim() == class {
                return Ok(Some((alias, rank)));
            }
        }
        Ok(None)
    }

    fn cargo_hold_ability(&self, carrier: HandleId) -> Result<Option<([u8; 4], i32)>, Error> {
        self.ability_of_class(carrier, CARGO_HOLD_CLASS)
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
        if let Some(state) = self.cargos.as_mut() {
            state.pending_unload.remove(&caster);
        }
        let ok = self.try_load_passenger(caster, passenger, max_capacity, range, &targs)?;
        Ok(Value::Bool(ok))
    }

    /// `IssueTargetOrder(carrier, "unload", passenger)` (`0xd004f`).
    #[inline(never)]
    pub(super) fn order_cargo_unload_one(
        &mut self,
        carrier: HandleId,
        target: &Value,
    ) -> Result<Value, Error> {
        let Value::Handle(passenger) = *target else {
            return Ok(Value::Bool(false));
        };
        let (carrier_ok, carrier_pos) = match self.inner.entry(carrier) {
            Ok(Entry::Unit { record }) if is_live_unit(record) && record.paused_since.is_none() => {
                (true, record.position)
            }
            _ => (false, None),
        };
        if !carrier_ok || self.cargo_hold_ability(carrier)?.is_none() {
            return Ok(Value::Bool(false));
        }
        let Some(dest) = carrier_pos else {
            return Ok(Value::Bool(false));
        };
        let removed = self.cargos.as_mut().and_then(|state| {
            let entries = state.loaded.get_mut(&carrier)?;
            let idx = entries.iter().position(|e| e.passenger == passenger)?;
            Some(entries.remove(idx))
        });
        let Some(entry) = removed else {
            return Ok(Value::Bool(false));
        };
        self.unload_passenger(entry.passenger, dest, NATIVE)?;
        Ok(Value::Bool(true))
    }

    /// `IssuePointOrder`-family call whose order is `"unloadall"` (`0xd0050`).
    #[inline(never)]
    pub(super) fn cargo_drop_native(
        &mut self,
        name: &str,
        args: &[Value],
        location: bool,
    ) -> Result<Value, Error> {
        let fail = |detail: &str| self.inner.error(name, Failure::UnitActivity(detail.into()));
        let carrier = match args[0] {
            Value::Null => return Ok(Value::Bool(false)),
            Value::Handle(id) => id,
            _ => return Err(fail("unit handle required")),
        };
        if matches!(
            self.inner
                .entry(carrier)
                .map_err(|e| self.inner.error(name, e.failure))?,
            Entry::RemovedUnit { .. }
        ) {
            return Ok(Value::Bool(false));
        }
        let record = self.executed_unit(carrier)?;
        if !is_live_unit(record) || record.paused_since.is_some() {
            return Ok(Value::Bool(false));
        }
        if self.ability_of_class(carrier, CARGO_DROP_CLASS)?.is_none() {
            return Ok(Value::Bool(false));
        }
        let Some((hold_alias, hold_rank)) = self.cargo_hold_ability(carrier)? else {
            return Ok(Value::Bool(false));
        };
        let dest = if location {
            self.location_point(&args[2], name).map_err(|e| {
                self.inner.error(
                    name,
                    Failure::UnitActivity(format!(
                        "location argument {:?}: {}",
                        args[2], e.failure
                    )),
                )
            })?
        } else {
            let [_, _, Value::Real(x), Value::Real(y)] = args else {
                return Err(self.inner.error(name, Failure::Signature));
            };
            [*x, *y]
        };
        if !dest[0].is_finite() || !dest[1].is_finite() {
            return Err(fail("finite destination required"));
        }
        let (_, range, _) = self.cargo_hold_params(hold_alias, hold_rank)?;
        if let Some(state) = self.cargos.as_mut() {
            state.pending_load.remove(&carrier);
        }
        let ok = self.try_unload_all(carrier, dest, range, name)?;
        Ok(Value::Bool(ok))
    }

    /// `IssueImmediateOrder`-family call whose order is `"unloadallinstant"` (`0xd0051`).
    #[inline(never)]
    pub(super) fn cargo_drop_instant_native(
        &mut self,
        name: &str,
        args: &[Value],
    ) -> Result<Value, Error> {
        let fail = |detail: &str| self.inner.error(name, Failure::UnitActivity(detail.into()));
        let carrier = match args[0] {
            Value::Null => return Ok(Value::Bool(false)),
            Value::Handle(id) => id,
            _ => return Err(fail("unit handle required")),
        };
        if matches!(
            self.inner
                .entry(carrier)
                .map_err(|e| self.inner.error(name, e.failure))?,
            Entry::RemovedUnit { .. }
        ) {
            return Ok(Value::Bool(false));
        }
        let (live, pos) = {
            let record = self.executed_unit(carrier)?;
            (
                is_live_unit(record) && record.paused_since.is_none(),
                record.position,
            )
        };
        if !live
            || self
                .ability_of_class(carrier, CARGO_DROP_INSTANT_CLASS)?
                .is_none()
            || self.cargo_hold_ability(carrier)?.is_none()
        {
            return Ok(Value::Bool(false));
        }
        let Some(dest) = pos else {
            return Ok(Value::Bool(false));
        };
        let ok = self.unload_all_at(carrier, dest, name)?;
        Ok(Value::Bool(ok))
    }

    #[inline(never)]
    pub(super) fn advance_cargo_load(&mut self) -> Result<(), Error> {
        let Some(state) = self.cargos.as_ref() else {
            return Ok(());
        };
        let pending_load: Vec<(HandleId, HandleId)> = state
            .pending_load
            .iter()
            .map(|(&carrier, &passenger)| (carrier, passenger))
            .collect();
        let pending_unload: Vec<(HandleId, [f32; 2])> = state
            .pending_unload
            .iter()
            .map(|(&carrier, &dest)| (carrier, dest))
            .collect();
        for (carrier, passenger) in pending_load {
            let Some((hold_alias, hold_rank)) = self.cargo_hold_ability(carrier)? else {
                if let Some(state) = self.cargos.as_mut() {
                    state.pending_load.remove(&carrier);
                }
                continue;
            };
            let (max_capacity, range, targs) = self.cargo_hold_params(hold_alias, hold_rank)?;
            self.try_load_passenger(carrier, passenger, max_capacity, range, &targs)?;
        }
        for (carrier, dest) in pending_unload {
            let Some((hold_alias, hold_rank)) = self.cargo_hold_ability(carrier)? else {
                if let Some(state) = self.cargos.as_mut() {
                    state.pending_unload.remove(&carrier);
                }
                continue;
            };
            let (_, range, _) = self.cargo_hold_params(hold_alias, hold_rank)?;
            self.try_unload_all(carrier, dest, range, "unloadall")?;
        }
        Ok(())
    }

    fn try_unload_all(
        &mut self,
        carrier: HandleId,
        dest: [f32; 2],
        range: f32,
        name: &str,
    ) -> Result<bool, Error> {
        let (carrier_ok, carrier_pos) = match self.inner.entry(carrier) {
            Ok(Entry::Unit { record }) if is_live_unit(record) && record.paused_since.is_none() => {
                (true, record.position)
            }
            _ => (false, None),
        };
        let has_cargo = self
            .cargos
            .as_ref()
            .and_then(|s| s.loaded.get(&carrier))
            .is_some_and(|entries| !entries.is_empty());
        if !carrier_ok || !has_cargo {
            if let Some(state) = self.cargos.as_mut() {
                state.pending_unload.remove(&carrier);
            }
            return Ok(false);
        }
        let Some(from) = carrier_pos else {
            return Ok(false);
        };
        if combat::distance(from, dest) > range {
            self.cargos
                .get_or_insert_with(Default::default)
                .pending_unload
                .insert(carrier, dest);
            if !self
                .executed_unit(carrier)?
                .activity
                .as_ref()
                .is_some_and(|a| a.moving())
            {
                self.steer_unit(carrier, Some(dest), name)?;
            }
            return Ok(true);
        }
        if let Some(state) = self.cargos.as_mut() {
            state.pending_unload.remove(&carrier);
        }
        self.unload_all_at(carrier, dest, name)
    }

    fn unload_all_at(
        &mut self,
        carrier: HandleId,
        dest: [f32; 2],
        name: &str,
    ) -> Result<bool, Error> {
        let entries = self
            .cargos
            .as_mut()
            .and_then(|state| state.loaded.remove(&carrier))
            .unwrap_or_default();
        if entries.is_empty() {
            return Ok(false);
        }
        let mut unloaded = false;
        for entry in entries {
            if self.unload_passenger(entry.passenger, dest, name)? {
                unloaded = true;
            }
        }
        Ok(unloaded)
    }

    fn unload_passenger(
        &mut self,
        passenger: HandleId,
        dest: [f32; 2],
        name: &str,
    ) -> Result<bool, Error> {
        self.unit_loaded_in.remove(&passenger);
        let live = match self.inner.entry(passenger) {
            Ok(Entry::Unit { record }) => record.combat.as_ref().is_none_or(|c| !c.dead),
            _ => false,
        };
        if !live {
            return Ok(false);
        }
        let prepared = self.prepare_unit_visibility_at(passenger, true, name, Some(dest))?;
        self.commit_unit_visibility(passenger, prepared, name)?;
        Ok(true)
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
        self.unit_loaded_in.insert(passenger, carrier);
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

    #[test]
    fn pending_cargo_is_cleared_for_carrier_only() {
        let mut cargos = Cargos::default();
        cargos.pending_load.insert(h(1), h(2));
        cargos.pending_load.insert(h(3), h(4));
        cargos.pending_unload.insert(h(1), [10.0, 20.0]);
        cargos.pending_unload.insert(h(3), [30.0, 40.0]);
        cargos.pending_load.remove(&h(1));
        cargos.pending_unload.remove(&h(1));
        assert!(!cargos.pending_load.contains_key(&h(1)));
        assert!(!cargos.pending_unload.contains_key(&h(1)));
        assert_eq!(cargos.pending_load.get(&h(3)), Some(&h(4)));
        assert_eq!(cargos.pending_unload.get(&h(3)), Some(&[30.0, 40.0]));
    }
}
