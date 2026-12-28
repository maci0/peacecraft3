//! Point-target summon orders: Sentry Ward (`Aeye` / `"evileye"`) and Force of Nature
//! (`AEfn` / `"forceofnature"`).
//!
//! Native evidence (`Warcraft III.exe` 1.29.2.9231, `native-code` + `shipped-byte`):
//! - `Aeye` (`0xc1e720`, order `0xd0089` `"evileye"`, `vt[+0x314]` `0x100002` point target):
//!   spawns `UnitID` (`'oeye'`) at the target point with duration `Dur`, spending `Cost` mana.
//! - `AEfn` (`0xba2ff0`, order `0xd00d0` `"forceofnature"`): converts up to `DataA` living
//!   trees within `Area` of the target point into `UnitID` (`'efon'`) treants with duration
//!   `Dur`, spending `Cost` mana.
//! - Both `Orc05.w3m:war3map.j` intro cinematic triggers (`L3246..3290`, `L3590..3618`)
//!   hide their casters via `ShowUnitHide` before calling `IssuePointOrderLocBJ`, so hidden
//!   casters must be admitted.
//!
//! Shortcut: casts settle immediately rather than after `castpt` windup, and per-caster
//! cooldown (`Cool`) / `EVENT_UNIT_SUMMON` / `SPELL_EFFECT` events are deferred so no new
//! fields are added to `ObjectHost` or `ExecutedUnit`.
use super::{Entry, Error, Failure, ObjectHost};
use pcx_objects::editor::FieldKind;
use pcx_script::{HandleId, Value};

const EVIL_EYE_ORDER: &str = "evileye";
const EVIL_EYE_CLASS: &str = "Aeye";
const FORCE_OF_NATURE_ORDER: &str = "forceofnature";
const FORCE_OF_NATURE_CLASS: &str = "AEfn";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PointSummonKind {
    EvilEye,
    ForceOfNature,
}

impl PointSummonKind {
    fn class(self) -> &'static str {
        match self {
            Self::EvilEye => EVIL_EYE_CLASS,
            Self::ForceOfNature => FORCE_OF_NATURE_CLASS,
        }
    }

    fn order_name(self) -> &'static str {
        match self {
            Self::EvilEye => EVIL_EYE_ORDER,
            Self::ForceOfNature => FORCE_OF_NATURE_ORDER,
        }
    }
}

struct PointSummonSpell {
    unit: [u8; 4],
    cost: f32,
    duration: f64,
    area: f32,
    count: usize,
}

impl ObjectHost {
    pub(super) fn point_summon_native(
        &mut self,
        name: &str,
        args: &[Value],
    ) -> Option<Result<Value, Error>> {
        let location = matches!(name, "IssuePointOrderLoc" | "IssuePointOrderByIdLoc");
        if !(location || matches!(name, "IssuePointOrder" | "IssuePointOrderById")) {
            return None;
        }
        let wanted = if location { 3 } else { 4 };
        if args.len() != wanted {
            return None;
        }
        let by_id = name.contains("ById");
        let order_id = match (&args[1], by_id) {
            (Value::Str(text), false) => self.order_registry.as_ref()?.id(text)?,
            (Value::Int(id), true) => *id,
            _ => return None,
        };
        let registry = self.order_registry.as_ref()?;
        let kind = if registry.id(EVIL_EYE_ORDER) == Some(order_id) {
            PointSummonKind::EvilEye
        } else if registry.id(FORCE_OF_NATURE_ORDER) == Some(order_id) {
            PointSummonKind::ForceOfNature
        } else {
            return None;
        };
        Some((|| {
            let caster = match args[0] {
                Value::Null => return Ok(Value::Bool(false)),
                Value::Handle(id) => id,
                _ => {
                    return Err(self
                        .inner
                        .error(name, Failure::HeroSkills("caster must be a unit".into())));
                }
            };
            let target = if location {
                self.location_point(&args[2], name)?
            } else {
                let (Value::Real(x), Value::Real(y)) = (&args[2], &args[3]) else {
                    return Err(self.inner.error(name, Failure::Signature));
                };
                if !x.is_finite() || !y.is_finite() {
                    return Err(self.inner.error(
                        name,
                        Failure::HeroSkills("point summon target must be finite".into()),
                    ));
                }
                [*x, *y]
            };
            self.issue_point_summon(caster, kind, target, name)
        })())
    }

    pub(crate) fn issue_point_summon(
        &mut self,
        caster: HandleId,
        kind: PointSummonKind,
        target: [f32; 2],
        name: &str,
    ) -> Result<Value, Error> {
        if matches!(self.inner.entry(caster)?, Entry::RemovedUnit { .. }) {
            return Ok(Value::Bool(false));
        }
        let record = self.executed_unit(caster)?;
        if record.combat.as_ref().is_some_and(|combat| combat.dead) || record.paused_since.is_some()
        {
            return Ok(Value::Bool(false));
        }
        let Some((alias, rank)) = self.find_point_summon_ability(caster, kind) else {
            return Ok(Value::Bool(false));
        };
        let spell = self.read_point_summon_spell(alias, rank, kind, name)?;
        let (owner, face, mana) = {
            let record = self.executed_unit(caster)?;
            let mana = record
                .vitals
                .ok_or_else(|| {
                    self.inner.error(
                        name,
                        Failure::HeroSkills(format!(
                            "{} requires caster vitals",
                            kind.order_name()
                        )),
                    )
                })?
                .mana;
            (record.owner, record.face, mana)
        };
        if mana < spell.cost {
            return Ok(Value::Bool(false));
        }
        let (trees, spawn_points): (Vec<HandleId>, Vec<[f32; 2]>) = match kind {
            PointSummonKind::EvilEye => (Vec::new(), vec![target]),
            PointSummonKind::ForceOfNature => {
                let mut candidates = Vec::new();
                let radius_sq = f64::from(spell.area) * f64::from(spell.area);
                for (handle, creation, state) in self.destructables_with_handles() {
                    if state.dead
                        || state.hidden
                        || state.invulnerable
                        || !state.life.is_some_and(|life| life > 0.0)
                    {
                        continue;
                    }
                    let dx = f64::from(creation.x) - f64::from(target[0]);
                    let dy = f64::from(creation.y) - f64::from(target[1]);
                    let dist_sq = dx * dx + dy * dy;
                    if dist_sq <= radius_sq {
                        candidates.push((dist_sq, handle, [creation.x, creation.y]));
                    }
                }
                candidates.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
                candidates.truncate(spell.count);
                if candidates.is_empty() {
                    return Ok(Value::Bool(false));
                }
                let trees = candidates.iter().map(|c| c.1).collect();
                let points = candidates.iter().map(|c| c.2).collect();
                (trees, points)
            }
        };
        self.check_unit_creation_capacity(spawn_points.len())?;
        let now = self.timer_game_time();
        if let Some(now) = now
            && !(now + spell.duration).is_finite()
        {
            return Err(self.inner.error(
                name,
                Failure::HeroSkills("summon expiration time overflow".into()),
            ));
        }
        for tree in trees {
            if let Some(result) =
                self.destructable_native("KillDestructable", &[Value::Handle(tree)])
            {
                result?;
            }
        }
        let mut spawned = Vec::new();
        spawned.try_reserve_exact(spawn_points.len()).map_err(|_| {
            self.inner
                .error(name, Failure::HeroSkills("summon allocation failed".into()))
        })?;
        for point in spawn_points {
            let Value::Handle(unit) = self.create_summoned_unit(&[
                Value::Handle(owner),
                Value::Int(i32::from_be_bytes(spell.unit)),
                Value::Real(point[0]),
                Value::Real(point[1]),
                Value::Real(face),
            ])?
            else {
                return Err(self.inner.error(
                    name,
                    Failure::HeroSkills("unit factory returned no summoned unit".into()),
                ));
            };
            spawned.push(unit);
        }
        if let Entry::Unit { record } = self.inner.entry_mut(caster)?
            && let Some(vitals) = &mut record.vitals
        {
            vitals.mana -= spell.cost;
        }
        if let Some(now) = now
            && spell.duration > 0.0
        {
            for unit in spawned {
                self.unit_expirations.insert(unit, now + spell.duration);
            }
        }
        let has_activity = self.unit_activity.is_some()
            && self
                .executed_unit(caster)
                .ok()
                .is_some_and(|u| u.shown && u.position.is_some() && u.activity.is_some());
        self.clear_combat_target(caster);
        if has_activity {
            self.steer_unit_in_range(caster, None, 0.0, name)?;
        }
        Ok(Value::Bool(true))
    }

    fn find_point_summon_ability(
        &self,
        caster: HandleId,
        kind: PointSummonKind,
    ) -> Option<([u8; 4], i32)> {
        let record = self.executed_unit(caster).ok()?;
        let abilities = record.abilities.as_ref()?;
        let candidates: Vec<([u8; 4], i32)> = abilities
            .levels()
            .filter(|&(_, level)| level >= 1)
            .collect();
        for (alias, rank) in candidates {
            // Skip synthetic pseudo-abilities (e.g. `AHer`) without an `AbilityData.slk` row.
            let Ok(parent) = self.ability_parent_code(alias) else {
                continue;
            };
            let Ok(code) = self.ability_data_text(parent, "code") else {
                continue;
            };
            if code.trim() == kind.class() {
                return Some((alias, rank));
            }
        }
        None
    }

    fn read_point_summon_spell(
        &self,
        alias: [u8; 4],
        rank: i32,
        kind: PointSummonKind,
        name: &str,
    ) -> Result<PointSummonSpell, Error> {
        let fail = |detail: String| self.inner.error(name, Failure::HeroSkills(detail));
        let unit_text = self
            .hero_ability_level_cell_including_marker(alias, "UnitID", rank, FieldKind::Token)
            .map_err(fail)?;
        let unit_token = unit_text
            .split(',')
            .map(str::trim)
            .find(|tok| tok.len() == 4)
            .ok_or_else(|| fail(format!("{} missing UnitID", kind.order_name())))?;
        let unit = <[u8; 4]>::try_from(unit_token.as_bytes())
            .map_err(|_| fail(format!("{} invalid UnitID", kind.order_name())))?;
        let number = |stem: &str, field_kind: FieldKind| -> Result<f64, Error> {
            let cell = self
                .hero_ability_level_cell_including_marker(alias, stem, rank, field_kind)
                .map_err(fail)?;
            let trimmed = cell.trim();
            if matches!(trimmed, "" | "-" | "_") {
                return Ok(0.0);
            }
            let value = trimmed
                .parse::<f64>()
                .map_err(|_| fail(format!("{} {stem} is not numeric", kind.order_name())))?;
            if !value.is_finite() || value < 0.0 {
                return Err(fail(format!(
                    "{} {stem} must be finite and nonnegative",
                    kind.order_name()
                )));
            }
            Ok(value)
        };
        let cost = number("Cost", FieldKind::Int)? as f32;
        let duration = number("Dur", FieldKind::Unreal)?;
        let (area, count) = match kind {
            PointSummonKind::EvilEye => (0.0, 1),
            PointSummonKind::ForceOfNature => {
                let area = number("Area", FieldKind::Unreal)? as f32;
                let count = number("DataA", FieldKind::Int)? as usize;
                if count == 0 {
                    return Err(fail("forceofnature DataA must be positive".into()));
                }
                (area, count)
            }
        };
        Ok(PointSummonSpell {
            unit,
            cost,
            duration,
            area,
            count,
        })
    }
}
