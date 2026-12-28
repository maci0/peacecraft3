//! `IssueTargetOrder(unit, "massteleport", target)`: Archmage Mass Teleport (`AHmt`,
//! `CAbilityMassTeleport`). Decoded from the reviewed client (`Warcraft III.exe`
//! 1.29.2.9231), see `docs/re-notes/ability-mass-teleport.md`.
//!
//! Field mappings in the ability level record (`0x70`-byte entries, `native-code`):
//! - `0x46e900` (`+0x18`): `Area` — gather radius around the caster (`700` in shipped `AHmt`).
//! - `0x46ed70` (`+0x20`): `DataA` — max units teleported including the caster (`24`, so `23`
//!   companions in shipped `AHmt`).
//! - `0x46ee20` (`+0x24`): `DataB` — channel delay in seconds (`3.0` in shipped `AHmt`).
//! - `0x46eed0` (`+0x28`): `DataC` — cluster flag (combined with `[Misc] MassTeleportCluster`).
//!
//! Companion selection (`0xb31070`, sorted by `0xb31650`):
//! - Excludes the caster itself, dead/hidden/paused units, structures (`isbldg == 1`),
//!   non-allied units, and units carrying `Aloc`.
//! - Priority order: `same_owner` DESC, `is_hero` DESC (rawcode first byte `'A'..='Z'`),
//!   `level` DESC (hero level or `UnitBalance/level`), `distance` ASC, `handle` DESC.
//! - Truncated to `max(0, DataA - 1)`.
//!
//! Remaining fidelity items documented in `docs/re-notes/ability-mass-teleport.md`:
//! - Start-channel buff stripping (`Bvul`, `BHds`, `BOvd`), `Btrv` exclusion, and `Arep` gate.
//! - `MassTeleportCluster` tight offset formation and visual/audio effect emission.
//! - Exact interrupt/retarget event ordering against `0xd01c1`.
use super::{Entry, Error, ExecutedUnit, Failure, ObjectHost, combat, unit_creation, unit_types};
use pcx_objects::editor::{FieldKind, SlkId};
use pcx_script::HandleId;
use pcx_sim::world::FieldValue;
use std::collections::BTreeMap;

const NATIVE: &str = "IssueTargetOrder";
/// Order string for Mass Teleport (`0xeb2fac`).
pub(super) const ORDER: &str = "massteleport";
/// Class code of Mass Teleport (`0xb2f4a0`).
const CLASS_CODE: &str = "AHmt";
/// Locust ability excluded from companion selection (`0xb3189c`, `0x416c6f63`).
const LOCUST_ALIAS: &str = "Aloc";

#[derive(Clone, Debug, PartialEq)]
struct PendingCast {
    caster: HandleId,
    target: HandleId,
    alias: [u8; 4],
    rank: i32,
    complete_at: f64,
    area: f32,
    max_companions: usize,
    cooldown: f64,
    cost: f32,
}

#[derive(Default)]
pub(super) struct MassTeleports {
    pending: BTreeMap<HandleId, PendingCast>,
    ready_at: BTreeMap<HandleId, f64>,
}

struct SpellData {
    alias: [u8; 4],
    rank: i32,
    area: f32,
    max_companions: usize,
    delay: f64,
    cooldown: f64,
    cost: f32,
    range: f32,
    targs: String,
}

fn is_live_unit(record: &ExecutedUnit) -> bool {
    record.shown && record.combat.as_ref().is_none_or(|c| !c.dead)
}

fn has_locust(record: &ExecutedUnit) -> bool {
    unit_creation::lists_admitted_alias(&record.definition, LOCUST_ALIAS)
}

fn unit_level_for_sort(record: &ExecutedUnit) -> i32 {
    if let Some(hero) = record.abilities.as_ref().and_then(|a| a.hero.as_ref()) {
        return hero.level;
    }
    let Ok(Some(field)) = combat::column(&record.definition, SlkId::UnitBalance, "level") else {
        return 0;
    };
    if matches!(field, FieldValue::Cell(text) if text.trim() == "-") {
        return 0;
    }
    combat::number(field, "level")
        .ok()
        .flatten()
        .filter(|v| v.is_finite() && *v >= 0.0)
        .map_or(0, |v| v as i32)
}

fn is_hero_rawcode(record: &ExecutedUnit) -> bool {
    record.definition.rawcode[0].is_ascii_uppercase()
}

fn target_matches_targs(
    host: &ObjectHost,
    caster: HandleId,
    target: HandleId,
    targs: &str,
) -> bool {
    let Ok(caster_rec) = host.executed_unit(caster) else {
        return false;
    };
    let Ok(target_rec) = host.executed_unit(target) else {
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

    let stance = if target_rec.invulnerable.unwrap_or(false) {
        "invu"
    } else {
        "vuln"
    };
    if !lists(stance) {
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

fn sort_companion_candidates(candidates: &mut [(bool, bool, i32, f64, HandleId)]) {
    candidates.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| b.1.cmp(&a.1))
            .then_with(|| b.2.cmp(&a.2))
            .then_with(|| a.3.total_cmp(&b.3))
            .then_with(|| b.4.cmp(&a.4))
    });
}

impl ObjectHost {
    fn mass_teleport_error(&self, why: impl Into<String>) -> Error {
        self.inner.error(NATIVE, Failure::UnitActivity(why.into()))
    }

    /// Cooldown deadline for `alias` if it is this caster's `AHmt` ability.
    pub(super) fn mass_teleport_cooldown_deadline(
        &self,
        unit: HandleId,
        alias: [u8; 4],
    ) -> Option<f64> {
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
        self.mass_teleports.ready_at.get(&unit).copied()
    }

    /// Cancel any pending Mass Teleport channel owned by `caster` without charging mana or cooldown.
    pub(super) fn cancel_mass_teleport(&mut self, caster: HandleId) {
        self.mass_teleports.pending.remove(&caster);
    }

    fn mass_teleport_spell(&self, caster: HandleId) -> Result<Option<SpellData>, Error> {
        let Some(abilities) = self.executed_unit(caster)?.abilities.as_ref() else {
            return Ok(None);
        };
        let learned: Vec<([u8; 4], i32)> =
            abilities.levels().filter(|(_, rank)| *rank > 0).collect();
        for (alias, rank) in learned {
            let parent = self
                .ability_parent_code(alias)
                .map_err(|why| self.mass_teleport_error(format!("massteleport: {why}")))?;
            let code = self
                .ability_data_text(parent, "code")
                .map_err(|why| self.mass_teleport_error(format!("massteleport: {why}")))?;
            if code.trim() != CLASS_CODE {
                continue;
            }
            let cell = |stem: &str, kind: FieldKind| {
                self.hero_ability_level_cell(alias, stem, rank, kind)
                    .map_err(|why| {
                        self.mass_teleport_error(format!("massteleport {stem}{rank}: {why}"))
                    })
            };
            let number = |stem: &str, kind: FieldKind| -> Result<f32, Error> {
                let value = cell(stem, kind)?.trim().parse::<f32>().map_err(|_| {
                    self.mass_teleport_error(format!("massteleport {stem}{rank} is not a number"))
                })?;
                if value.is_finite() && value >= 0.0 {
                    Ok(value)
                } else {
                    Err(self.mass_teleport_error(format!(
                        "massteleport {stem}{rank} must be finite and nonnegative"
                    )))
                }
            };
            let area = number("Area", FieldKind::Unreal)?;
            let max_total = number("DataA", FieldKind::Int)? as i32;
            let delay = f64::from(number("DataB", FieldKind::Unreal)?);
            let cooldown = f64::from(number("Cool", FieldKind::Unreal)?);
            let cost = number("Cost", FieldKind::Int)?;
            let range = number("Rng", FieldKind::Unreal)?;
            let targs = cell("targs", FieldKind::Token)?;
            return Ok(Some(SpellData {
                alias,
                rank,
                area,
                max_companions: max_total.saturating_sub(1).max(0) as usize,
                delay,
                cooldown,
                cost,
                range,
                targs,
            }));
        }
        Ok(None)
    }

    /// `IssueTargetOrder(caster, "massteleport", target)`. Returns `false` when the caster has
    /// no learned `AHmt` ability, lacks mana, is on cooldown, or the target fails validation.
    pub(super) fn order_mass_teleport(
        &mut self,
        caster: HandleId,
        target: HandleId,
    ) -> Result<bool, Error> {
        let Some(spell) = self.mass_teleport_spell(caster)? else {
            return Ok(false);
        };
        let now = self
            .timer_game_time()
            .ok_or_else(|| self.mass_teleport_error("massteleport requires an admitted clock"))?;
        let (caster_ok, caster_pos, mana_ok) = {
            let Ok(record) = self.executed_unit(caster) else {
                return Ok(false);
            };
            let ready = Self::ability_readiness_at(
                record,
                spell.cost,
                self.mass_teleports.ready_at.get(&caster).copied(),
                now,
            )
            .ready();
            let ok = is_live_unit(record) && record.paused_since.is_none() && !has_locust(record);
            (ok, record.position, ready)
        };
        if !caster_ok || !mana_ok {
            return Ok(false);
        }
        let (target_ok, target_pos) = match self.inner.entry(target) {
            Ok(Entry::Unit { record }) if is_live_unit(record) => (true, record.position),
            _ => (false, None),
        };
        if !target_ok || !target_matches_targs(self, caster, target, &spell.targs) {
            return Ok(false);
        }
        let (Some(from), Some(to)) = (caster_pos, target_pos) else {
            return Ok(false);
        };
        if combat::distance(from, to) > spell.range {
            return Ok(false);
        }
        self.clear_combat_target(caster);
        if self
            .executed_unit(caster)?
            .activity
            .as_ref()
            .is_some_and(|a| a.moving())
        {
            self.steer_unit(caster, None, NATIVE)?;
        }
        let cast = PendingCast {
            caster,
            target,
            alias: spell.alias,
            rank: spell.rank,
            complete_at: now + spell.delay,
            area: spell.area,
            max_companions: spell.max_companions,
            cooldown: spell.cooldown,
            cost: spell.cost,
        };
        if spell.delay <= 0.0 {
            self.execute_mass_teleport(cast, now)?;
        } else {
            self.mass_teleports.pending.insert(caster, cast);
        }
        Ok(true)
    }

    /// Complete any pending Mass Teleport casts whose `DataB` channel delay has elapsed.
    pub(super) fn advance_mass_teleport(&mut self, now: f64) -> Result<(), Error> {
        let due: Vec<HandleId> = self
            .mass_teleports
            .pending
            .iter()
            .filter_map(|(&caster, cast)| (now >= cast.complete_at).then_some(caster))
            .collect();
        for caster in due {
            if let Some(cast) = self.mass_teleports.pending.remove(&caster) {
                self.execute_mass_teleport(cast, now)?;
            }
        }
        Ok(())
    }

    fn execute_mass_teleport(&mut self, cast: PendingCast, now: f64) -> Result<(), Error> {
        let (caster_ok, caster_pos, caster_owner, mana_ok) = {
            let Ok(record) = self.executed_unit(cast.caster) else {
                return Ok(());
            };
            let has_rank = record
                .abilities
                .as_ref()
                .is_some_and(|a| a.level(cast.alias) >= cast.rank);
            let ready = Self::ability_readiness_at(
                record,
                cast.cost,
                self.mass_teleports.ready_at.get(&cast.caster).copied(),
                now,
            )
            .ready();
            let ok = has_rank
                && is_live_unit(record)
                && record.paused_since.is_none()
                && !has_locust(record);
            (ok, record.position, record.owner, ready)
        };
        let (target_ok, target_pos) = match self.inner.entry(cast.target) {
            Ok(Entry::Unit { record }) if is_live_unit(record) => (true, record.position),
            _ => (false, None),
        };
        if !caster_ok || !mana_ok || !target_ok {
            return Ok(());
        }
        let (Some(from), Some(to)) = (caster_pos, target_pos) else {
            return Ok(());
        };
        let radius_sq = f64::from(cast.area) * f64::from(cast.area);
        let mut candidates: Vec<(bool, bool, i32, f64, HandleId)> = Vec::new();
        for (unit, record) in self.executed_units() {
            if unit == cast.caster || unit == cast.target {
                continue;
            }
            if !is_live_unit(record) || record.paused_since.is_some() || has_locust(record) {
                continue;
            }
            if unit_types::structure(&record.definition).unwrap_or(false) {
                continue;
            }
            if !self.is_ally(cast.caster, unit) {
                continue;
            }
            let Some(pos) = record.position else {
                continue;
            };
            let dx = f64::from(pos[0]) - f64::from(from[0]);
            let dy = f64::from(pos[1]) - f64::from(from[1]);
            let dist_sq = dx * dx + dy * dy;
            if dist_sq > radius_sq {
                continue;
            }
            let same_owner = record.owner == caster_owner;
            let is_hero = is_hero_rawcode(record);
            let level = unit_level_for_sort(record);
            candidates.push((same_owner, is_hero, level, dist_sq, unit));
        }
        // Native `0xb31650`: same_owner DESC, is_hero DESC, level DESC, dist ASC, handle DESC.
        sort_companion_candidates(&mut candidates);
        candidates.truncate(cast.max_companions);

        self.mass_teleports
            .ready_at
            .insert(cast.caster, now + cast.cooldown);
        if let Entry::Unit { record } = self.inner.entry_mut(cast.caster)?
            && let Some(vitals) = &mut record.vitals
        {
            vitals.mana = (vitals.mana - cast.cost).max(0.0);
        }

        self.relocate_unit_to(cast.caster, to, NATIVE)?;
        for (_, _, _, _, companion) in candidates {
            self.relocate_unit_to(companion, to, NATIVE)?;
        }
        Ok(())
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
    fn companion_sort_matches_native_priority_order() {
        let mut items = vec![
            // Ally hero lvl 10 close
            (false, true, 10, 1.0, h(1)),
            // Own footman lvl 1 far
            (true, false, 1, 900.0, h(2)),
            // Own footman lvl 2 far
            (true, false, 2, 900.0, h(3)),
            // Own footman lvl 2 close (handle 4)
            (true, false, 2, 100.0, h(4)),
            // Own footman lvl 2 close (handle 5 - higher handle wins tiebreak)
            (true, false, 2, 100.0, h(5)),
            // Own hero lvl 3 far
            (true, true, 3, 500.0, h(6)),
            // Own hero lvl 6 far
            (true, true, 6, 800.0, h(7)),
        ];
        sort_companion_candidates(&mut items);
        let order: Vec<HandleId> = items.into_iter().map(|entry| entry.4).collect();
        assert_eq!(order, vec![h(7), h(6), h(5), h(4), h(3), h(2), h(1)]);
    }
}
