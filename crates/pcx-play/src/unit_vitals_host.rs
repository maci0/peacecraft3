//! Live life and mana on executed units, from each unit's resolved
//! `UnitBalance` columns plus selected hero attribute bonuses. State names
//! resolve through the script's own `UNIT_STATE_*` constants.
//!
//! Regeneration integrates the per-second rates over game time between
//! advances. Day and night eligibility uses the admitted time-of-day clock.
use super::unit_activity::{balance_real, balance_signed_real};
use super::unit_creation::ExecutedUnit;
use super::{Entry, Error, Failure, ObjectHost};
use crate::inventory_powerup::AttributeBonus;
use crate::inventory_powerup_host::{
    reprice_life_scaled, reprice_mana, reprice_max_life, reprice_max_mana, round_life,
    scale_life_component,
};
use pcx_objects::editor::FieldSource;
use pcx_objects::editor::misc::HeroVitals;
use pcx_objects::editor::{FieldKind, SlkId};
use pcx_script::{HandleId, Value};
use pcx_sim::world::{Definition, FieldValue};

const GET: &str = "GetUnitState";
const WIDGET_LIFE: &str = "GetWidgetLife";
const REGEN: &str = "unit regeneration";
type RegenMotion<'a> = (
    &'a [super::unit_activity::AcceptedSpan],
    &'a [(HandleId, [f32; 2])],
);

/// `UnitBalance` `regenType` tokens. Only the four stock tokens and `day` are admitted.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RegenType {
    Always,
    Day,
    Night,
    Never,
    /// Blight terrain regeneration, requiring an admitted terrain layer.
    Blight,
}

/// Per-second rates before the hero attribute terms, and the life eligibility token.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Regen {
    pub life_per_second: f32,
    pub mana_per_second: f32,
    /// Whether the unit's base `unit+0x1e0` mana regeneration op is armed (`0x6a1070`).
    /// At `CUnit::Init` (`0x66f65f`), heroes whose base `manaN == 0.0` skip arming it,
    /// and later INT-derived max-mana growth (`0x680350`) does not call `0x6a1070`.
    /// The authored `mana_per_second` still feeds `AIrm`/fraction bonuses (`0xbc9b80`).
    pub base_mana_armed: bool,
    pub life_type: RegenType,
    /// Game time through which this unit's regeneration is integrated. Set to the
    /// creation time, so a unit never regenerates for time before it existed.
    pub through: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Vitals {
    pub life: f32,
    pub max_life: f32,
    pub mana: f32,
    pub max_mana: f32,
    pub regen: Regen,
}

pub(super) struct Rules {
    bonuses: HeroVitals,
    /// Enumerands of LIFE, MAX_LIFE, MANA, MAX_MANA.
    states: [i32; 4],
}

/// An SLK `-` cell is empty and reads as zero for a numeric column.
fn balance_or_empty(definition: &Definition, column: &str) -> Result<f32, String> {
    empty_as_zero(definition, column, balance_real(definition, column))
}

/// [`balance_or_empty`] for a column whose negative values are admitted.
fn signed_balance_or_empty(definition: &Definition, column: &str) -> Result<f32, String> {
    empty_as_zero(definition, column, balance_signed_real(definition, column))
}

fn empty_as_zero(
    definition: &Definition,
    column: &str,
    read: Result<f32, String>,
) -> Result<f32, String> {
    match read {
        Err(_)
            if definition.fields.values().any(|f| {
                f.metadata.as_ref().is_some_and(
                    |m| matches!(&m.source, FieldSource::Column { column: c, .. } if c == column),
                ) && matches!(&f.value, Ok(FieldValue::Cell(s)) if s.trim() == "-")
            }) =>
        {
            Ok(0.0)
        }
        other => other,
    }
}

/// The `UnitBalance` `regenType` token of a resolved unit.
fn regen_type(definition: &Definition) -> Result<RegenType, String> {
    let mut matches = definition.fields.iter().filter(|(id, f)| {
        f.metadata.as_ref().is_some_and(|m| {
            m.fourcc == **id
                && m.from == SlkId::UnitMetaData
                && matches!(m.index, -1 | 0)
                && m.kind == FieldKind::Token
                && matches!(&m.source, FieldSource::Column { slk: SlkId::UnitBalance, column } if column == "regenType")
        })
    });
    let (_, field) = matches.next().ok_or("missing unit balance regenType")?;
    if matches.next().is_some() {
        return Err("ambiguous unit balance regenType".into());
    }
    // A map may override the token with a string (`uhrt`); both spellings name one token.
    let token = match field
        .value
        .as_ref()
        .map_err(|e| format!("regenType: {e:?}"))?
    {
        FieldValue::Cell(token) => token.trim(),
        FieldValue::Override(pcx_objects::Value::Str(bytes)) => std::str::from_utf8(bytes)
            .map_err(|_| "unit balance regenType override is not UTF-8")?
            .trim(),
        _ => return Err("unsupported unit balance regenType field".into()),
    };
    match token {
        "always" => Ok(RegenType::Always),
        "day" => Ok(RegenType::Day),
        "night" => Ok(RegenType::Night),
        "none" => Ok(RegenType::Never),
        "blight" => Ok(RegenType::Blight),
        other => Err(format!("unsupported regenType {other}")),
    }
}

impl ObjectHost {
    pub(super) fn blight_native(
        &mut self,
        name: &str,
        args: &[Value],
    ) -> Option<Result<Value, Error>> {
        if !matches!(
            name,
            "SetBlight" | "SetBlightLoc" | "SetBlightRect" | "IsPointBlighted"
        ) {
            return None;
        }
        Some((|| {
            let fail = |why: String| self.inner.error(name, Failure::UnitActivity(why));
            if name == "IsPointBlighted" {
                Self::contract(&self.inner, name, &["real", "real"], "boolean", false, None)?;
                let [x, y] = args else {
                    return Err(self.inner.error(name, Failure::Signature));
                };
                let point = [
                    x.as_real()
                        .ok_or_else(|| fail("blight x coordinate missing".into()))?,
                    y.as_real()
                        .ok_or_else(|| fail("blight y coordinate missing".into()))?,
                ];
                let now = self
                    .timer_game_time()
                    .ok_or_else(|| fail("blight clock missing".into()))?;
                let state = self
                    .initial_blight
                    .as_ref()
                    .ok_or_else(|| fail("terrain blight state missing".into()))?;
                let dynamic = state.is_blighted_at(point, now).map_err(fail)?;
                let placement = self
                    .unit_placement
                    .as_ref()
                    .ok_or_else(|| fail("blight pathing grid missing".into()))?;
                let flags = placement
                    .pathing_flags(point)
                    .map_err(|error| fail(error.to_string()))?;
                return Ok(Value::Bool(dynamic || flags & 0x20 != 0));
            }
            let signature: &[&str] = match name {
                "SetBlightLoc" => &["player", "location", "real", "boolean"],
                "SetBlightRect" => &["player", "rect", "boolean"],
                _ => &["player", "real", "real", "real", "boolean"],
            };
            Self::contract(&self.inner, name, signature, "nothing", false, None)?;
            if name == "SetBlightRect" {
                let (owner, rect, add) = match args {
                    [Value::Null, Value::Null | Value::Handle(_), Value::Bool(_)]
                    | [Value::Handle(_), Value::Null, Value::Bool(_)] => return Ok(Value::Null),
                    [Value::Handle(owner), Value::Handle(rect), Value::Bool(add)] => {
                        (*owner, *rect, *add)
                    }
                    _ => return Err(self.inner.error(name, Failure::Signature)),
                };
                self.player_settings(owner)?;
                let bounds = self.rectangle_bounds(rect)?;
                if !add {
                    return Err(fail("script blight removal is not admitted".into()));
                }
                let now = self
                    .timer_game_time()
                    .ok_or_else(|| fail("blight clock missing".into()))?;
                let blight = self
                    .initial_blight
                    .as_ref()
                    .ok_or_else(|| fail("terrain blight state missing".into()))?;
                let rules = blight
                    .growth_rules
                    .as_ref()
                    .ok_or_else(|| fail("blight image rules missing".into()))?;
                let patch = crate::terrain_blight::Growth::fixed_rect(
                    bounds,
                    blight.growth_origin(),
                    rules.spacing,
                    rules.fine_spacing,
                    now,
                )
                .map_err(fail)?;
                self.initial_blight
                    .as_mut()
                    .expect("checked")
                    .add_script_patch(owner, patch)
                    .map_err(fail)?;
                return Ok(Value::Null);
            }
            let (owner, point, radius, add) = match args {
                [Value::Handle(owner), location, radius, Value::Bool(add)]
                    if name == "SetBlightLoc" =>
                {
                    (
                        *owner,
                        self.location_point(location, name)?,
                        radius.as_real(),
                        *add,
                    )
                }
                [Value::Handle(owner), x, y, radius, Value::Bool(add)] if name == "SetBlight" => {
                    let point = [
                        x.as_real()
                            .ok_or_else(|| fail("blight x coordinate missing".into()))?,
                        y.as_real()
                            .ok_or_else(|| fail("blight y coordinate missing".into()))?,
                    ];
                    (*owner, point, radius.as_real(), *add)
                }
                _ => return Err(self.inner.error(name, Failure::Signature)),
            };
            self.player_settings(owner)?;
            if !add {
                return Err(fail("script blight removal is not admitted".into()));
            }
            let radius = radius.ok_or_else(|| fail("blight radius missing".into()))?;
            let now = self
                .timer_game_time()
                .ok_or_else(|| fail("blight clock missing".into()))?;
            let blight = self
                .initial_blight
                .as_ref()
                .ok_or_else(|| fail("terrain blight state missing".into()))?;
            let rules = blight
                .growth_rules
                .as_ref()
                .ok_or_else(|| fail("blight image rules missing".into()))?;
            let patch = crate::terrain_blight::Growth::fixed(
                point,
                blight.growth_origin(),
                rules.spacing,
                rules.fine_spacing,
                now,
                radius,
            )
            .map_err(fail)?;
            self.initial_blight
                .as_mut()
                .expect("checked")
                .add_script_patch(owner, patch)
                .map_err(fail)?;
            #[cfg(feature = "test-fixtures")]
            if std::env::var_os("PCX_AI_PLACEMENT_TRACE").is_some() {
                eprintln!(
                    "script blight: time={now} owner={owner:?} point={point:?} radius={radius}"
                );
            }
            Ok(Value::Null)
        })())
    }

    /// Rebuild cached pools from this map's unit and prepared item definitions before publication.
    pub(super) fn prepare_cached_restored_vitals<'a>(
        &self,
        record: &ExecutedUnit,
        items: impl Iterator<Item = &'a Definition>,
    ) -> Result<Vitals, Error> {
        let fail = |detail: String| self.inner.error("RestoreUnit", Failure::GameCache(detail));
        let mut vitals = record
            .vitals
            .ok_or_else(|| fail("cached unit vital admission missing".into()))?;
        if !vitals.max_life.is_finite()
            || vitals.max_life <= 0.0
            || !vitals.max_mana.is_finite()
            || vitals.max_mana < 0.0
        {
            return Err(fail("current unit vital maxima are invalid".into()));
        }
        let hero = record.definition.rawcode[0].is_ascii_uppercase();
        if record.permanent_strength < 0 || (!hero && record.permanent_strength != 0) {
            return Err(fail("cached permanent strength is unsupported".into()));
        }
        if hero {
            let initial = self
                .hero_initial_level()
                .ok_or_else(|| fail("current hero progression is not admitted".into()))?;
            let level = record
                .abilities
                .as_ref()
                .and_then(|abilities| abilities.hero.as_ref())
                .ok_or_else(|| fail("cached hero progress is missing".into()))?
                .level;
            let delta = |name: &str, coefficient: f32| -> Result<f32, Error> {
                let base = Self::derive_hero_attribute(
                    &record.definition,
                    Some((initial, initial)),
                    AttributeBonus::default(),
                    name,
                )
                .map_err(fail)?;
                let current = Self::derive_hero_attribute(
                    &record.definition,
                    Some((initial, level)),
                    AttributeBonus::default(),
                    name,
                )
                .map_err(fail)?;
                let change = (current - base) * coefficient;
                Ok(if name == "STR" {
                    scale_life_component(change, record.health_handicap, self.health_rounding())
                } else {
                    change
                })
            };
            vitals = adjust_hero_vitals(
                vitals,
                delta("STR", self.life_per_strength().expect("admitted vitals"))?,
                delta(
                    "INT",
                    self.mana_per_intelligence().expect("admitted vitals"),
                )?,
            )
            .map_err(fail)?;
            if record.permanent_strength != 0 {
                (vitals.life, vitals.max_life) = reprice_life_scaled(
                    vitals.life,
                    vitals.max_life,
                    self.life_per_strength().expect("admitted vitals"),
                    record.permanent_strength,
                    record.health_handicap,
                    self.health_rounding(),
                )
                .map_err(fail)?;
            }
        }
        vitals.life = vitals.max_life;
        vitals.mana = vitals.max_mana;
        let mut combined = AttributeBonus {
            strength: record.permanent_strength,
            ..AttributeBonus::default()
        };
        for definition in items {
            let passive = self.definition_passive(definition)?;
            if !hero && (passive.strength != 0 || passive.agility != 0) {
                return Err(fail(
                    "passive hero attributes on a non-hero are unsupported".into(),
                ));
            }
            for (total, extra) in [
                (&mut combined.strength, passive.strength),
                (&mut combined.agility, passive.agility),
                (&mut combined.intelligence, passive.intelligence),
                (&mut combined.armor, passive.armor),
                (&mut combined.damage, passive.damage),
                (&mut combined.max_life, passive.max_life),
                (&mut combined.max_mana, passive.max_mana),
                (&mut combined.life_regen, passive.life_regen),
            ] {
                *total = total
                    .checked_add(extra)
                    .ok_or_else(|| fail("combined cached passive bonus overflows".into()))?;
            }
            combined.mana_regen_fraction += passive.mana_regen_fraction;
            if !combined.mana_regen_fraction.is_finite() {
                return Err(fail("combined cached mana regeneration overflows".into()));
            }
            combined.attack_speed += passive.attack_speed;
            if !combined.attack_speed.is_finite() {
                return Err(fail("combined cached attack speed overflows".into()));
            }
            if passive.strength != 0 {
                (vitals.life, vitals.max_life) = reprice_life_scaled(
                    vitals.life,
                    vitals.max_life,
                    self.life_per_strength().expect("admitted vitals"),
                    passive.strength,
                    record.health_handicap,
                    self.health_rounding(),
                )
                .map_err(fail)?;
            }
            if passive.max_life != 0 {
                (vitals.life, vitals.max_life) =
                    reprice_max_life(vitals.life, vitals.max_life, passive.max_life)
                        .map_err(fail)?;
            }
            if hero && passive.intelligence != 0 {
                (vitals.mana, vitals.max_mana) = reprice_mana(
                    vitals.mana,
                    vitals.max_mana,
                    self.mana_per_intelligence().expect("admitted vitals"),
                    passive.intelligence,
                )
                .map_err(fail)?;
            }
            if passive.max_mana != 0 {
                (vitals.mana, vitals.max_mana) =
                    reprice_max_mana(vitals.mana, vitals.max_mana, passive.max_mana)
                        .map_err(fail)?;
            }
            vitals.life = vitals.max_life;
            vitals.mana = vitals.max_mana;
        }
        if hero {
            let initial = self.hero_initial_level().expect("admitted hero");
            let level = record
                .abilities
                .as_ref()
                .and_then(|abilities| abilities.hero.as_ref())
                .expect("checked hero progress")
                .level;
            for name in ["STR", "AGI", "INT"] {
                let value = Self::derive_hero_attribute(
                    &record.definition,
                    Some((initial, level)),
                    combined,
                    name,
                )
                .map_err(fail)?;
                if f64::from(value) > f64::from(i32::MAX) {
                    return Err(fail(format!("combined cached {name} exceeds integer")));
                }
            }
        }
        Ok(vitals)
    }

    pub(super) fn require_blight_projection(
        &self,
        unit: HandleId,
        name: &str,
    ) -> Result<(), Error> {
        if self.initial_blight.is_some()
            && let Some(vitals) = self.executed_unit(unit)?.vitals
            && vitals.regen.life_type == RegenType::Blight
            && self
                .timer_game_time()
                .is_some_and(|now| now > vitals.regen.through)
        {
            return Err(self.inner.error(
                name,
                Failure::UnitActivity(
                    "blight relocation requires regeneration projected through the current clock"
                        .into(),
                ),
            ));
        }
        Ok(())
    }

    /// Admit map-authored blight once, before creations. Runtime setters remain
    /// unsupported until their player layers and painting rules are admitted.
    pub fn admit_initial_blight(
        &mut self,
        blight: crate::terrain_blight::InitialBlight,
    ) -> Result<(), Error> {
        if self.initial_blight.is_some()
            || self.executed_units().next().is_some()
            || self.unit_activity.is_none()
        {
            return Err(self.inner.error(
                REGEN,
                Failure::UnitActivity(
                    "initial blight requires activity and no created units, once".into(),
                ),
            ));
        }
        self.initial_blight = Some(blight);
        Ok(())
    }

    pub(crate) fn vitals_bonuses(&self) -> Option<HeroVitals> {
        self.unit_vitals.as_ref().map(|rules| rules.bonuses)
    }

    /// Before any unit exists; heroes (upper-case rawcode) add level-one attributes.
    pub fn admit_unit_vitals(&mut self, bonuses: HeroVitals) -> Result<(), Error> {
        if self.units.is_none()
            || self.executed_units().next().is_some()
            || self.unit_vitals.is_some()
        {
            return Err(self.inner.error(
                GET,
                Failure::UnitState("vitals require the unit catalog and no created units, once"),
            ));
        }
        // Regeneration advances with the unit activity projection, so it needs that clock.
        if self.unit_activity.is_none() {
            return Err(self.inner.error(
                GET,
                Failure::UnitState("vitals regeneration requires admitted unit activity"),
            ));
        }
        Self::contract(
            &self.inner,
            GET,
            &["unit", "unitstate"],
            "real",
            true,
            Some("unit"),
        )?;
        let mut states = [0; 4];
        for (slot, global) in states.iter_mut().zip([
            "UNIT_STATE_LIFE",
            "UNIT_STATE_MAX_LIFE",
            "UNIT_STATE_MANA",
            "UNIT_STATE_MAX_MANA",
        ]) {
            *slot = self.source_constant_enumerand(global, "unitstate")?;
        }
        self.unit_vitals = Some(Rules { bonuses, states });
        Ok(())
    }

    /// Life per strength point from the admitted hero bonuses; `None` when vitals are not admitted.
    pub(super) fn life_per_strength(&self) -> Option<f32> {
        self.unit_vitals
            .as_ref()
            .map(|rules| rules.bonuses.life_per_strength)
    }

    /// Mana per intelligence point from the admitted hero bonuses; `None` without vitals.
    pub(super) fn mana_per_intelligence(&self) -> Option<f32> {
        self.unit_vitals
            .as_ref()
            .map(|rules| rules.bonuses.mana_per_intelligence)
    }

    pub(super) fn prepare_unit_vitals(
        &self,
        definition: &Definition,
        health_handicap: f32,
    ) -> Result<Option<Vitals>, Error> {
        let Some(rules) = &self.unit_vitals else {
            return Ok(None);
        };
        let fail = |e: String| self.inner.error(GET, Failure::UnitActivity(e));
        let mut max_life = balance_real(definition, "HP").map_err(fail)?;
        let mut max_mana = balance_or_empty(definition, "manaN").map_err(fail)?;
        let mut mana = balance_or_empty(definition, "mana0").map_err(fail)?;
        let regen = Regen {
            life_per_second: balance_or_empty(definition, "regenHP").map_err(fail)?,
            mana_per_second: signed_balance_or_empty(definition, "regenMana").map_err(fail)?,
            base_mana_armed: max_mana > 0.0,
            life_type: regen_type(definition).map_err(fail)?,
            through: self
                .timer_game_time()
                .ok_or_else(|| fail("regeneration requires the game clock".into()))?,
        };
        if !health_handicap.is_finite() {
            return Err(fail("invalid health handicap".into()));
        }
        max_life = self.scale_health_component(max_life, health_handicap);
        if definition.rawcode[0].is_ascii_uppercase() {
            let strength = balance_real(definition, "STR").map_err(fail)?;
            let intelligence = balance_real(definition, "INT").map_err(fail)?;
            max_life += self.scale_health_component(
                strength * rules.bonuses.life_per_strength,
                health_handicap,
            );
            max_mana += intelligence * rules.bonuses.mana_per_intelligence;
            mana = max_mana;
        }
        Ok(Some(Vitals {
            life: max_life,
            max_life,
            mana: mana.min(max_mana),
            max_mana,
            regen,
        }))
    }

    /// Why freshly projected pools cannot be published, if they cannot.
    /// Maximum life must be positive and finite; maximum mana may be zero.
    pub(super) fn projected_pool_problem(vitals: &Vitals) -> Option<&'static str> {
        if !vitals.max_life.is_finite() || vitals.max_life <= 0.0 {
            Some("projected maximum life must be positive and finite")
        } else if !vitals.life.is_finite() || !(0.0..=vitals.max_life).contains(&vitals.life) {
            Some("projected life must be finite and within the maximum")
        } else if !vitals.max_mana.is_finite() || vitals.max_mana < 0.0 {
            Some("projected maximum mana must be finite and nonnegative")
        } else if !vitals.mana.is_finite() || !(0.0..=vitals.max_mana).contains(&vitals.mana) {
            Some("projected mana must be finite and within the maximum")
        } else {
            None
        }
    }

    fn scale_health_component(&self, value: f32, factor: f32) -> f32 {
        scale_life_component(value, factor, self.health_rounding())
    }

    fn health_components(
        &self,
        unit: HandleId,
        record: &ExecutedUnit,
    ) -> Result<(f32, f32), String> {
        let base = balance_real(&record.definition, "HP")?;
        if !record.definition.rawcode[0].is_ascii_uppercase() {
            return Ok((base, 0.0));
        }
        if let Some(image) = &record.illusion {
            return Ok((
                base,
                (image.attributes.strength + image.attributes.strength_bonus)
                    * self
                        .life_per_strength()
                        .ok_or("unit vitals are not admitted")?,
            ));
        }
        let bonus = self.unit_hero_bonus(unit).map_err(|e| e.to_string())?;
        let progress = self.hero_initial_level().zip(
            record
                .abilities
                .as_ref()
                .and_then(|a| a.hero.as_ref())
                .map(|h| h.level),
        );
        let strength = Self::derive_hero_attribute(&record.definition, progress, bonus, "STR")?;
        Ok((
            base,
            strength
                * self
                    .life_per_strength()
                    .ok_or("unit vitals are not admitted")?,
        ))
    }

    /// Project one owner's requested raw factor onto an existing unit. The base
    /// term follows the native ratio update; the strength term is applied as a
    /// direct pool delta afterwards. Held flat maximum-life bonuses are untouched.
    pub(super) fn project_health_handicap(
        &self,
        unit: HandleId,
        record: &ExecutedUnit,
        vitals: Vitals,
        requested: f32,
        rounding: Option<crate::player_handicap::LifeRounding>,
    ) -> Result<Vitals, String> {
        if !requested.is_finite() || !record.health_handicap.is_finite() {
            return Err("invalid health handicap".into());
        }
        let (base, strength) = self.health_components(unit, record)?;
        let base_change = self.scale_health_component(base, requested)
            - self.scale_health_component(base, record.health_handicap);
        let (life, max_life) =
            Self::change_health_base(vitals.life, vitals.max_life, base_change, rounding)?;
        let strength_change = self.scale_health_component(strength, requested)
            - self.scale_health_component(strength, record.health_handicap);
        let (life, max_life) = Self::change_health_strength(life, max_life, strength_change)?;
        Ok(Vitals {
            life,
            max_life,
            ..vitals
        })
    }

    fn change_health_base(
        life: f32,
        max_life: f32,
        change: f32,
        rounding: Option<crate::player_handicap::LifeRounding>,
    ) -> Result<(f32, f32), String> {
        if !life.is_finite() || !max_life.is_finite() || !change.is_finite() {
            return Err("non-finite health handicap pool".into());
        }
        let next_max = max_life + change;
        if !next_max.is_finite() {
            return Err("health handicap maximum overflow".into());
        }
        let mut next_life = if life <= 0.0 || max_life <= 0.0 || next_max <= 0.0 {
            0.0
        } else {
            match rounding {
                Some(rounding) => rounding.round(next_max * (life / max_life)),
                None => round_life(next_max * (life / max_life)),
            }
        };
        if life > 0.0 && next_max > 0.0 && next_life <= 0.0 {
            next_life = 1.0;
        }
        next_life = next_life.clamp(0.0, next_max.max(0.0));
        Ok((next_life, next_max))
    }

    fn change_health_strength(life: f32, max_life: f32, change: f32) -> Result<(f32, f32), String> {
        if !life.is_finite() || !max_life.is_finite() || !change.is_finite() {
            return Err("non-finite health handicap strength pool".into());
        }
        let next_max = max_life + change;
        if !next_max.is_finite() {
            return Err("health handicap maximum overflow".into());
        }
        let mut next_life = if life <= 0.0 || next_max <= 0.0 {
            0.0
        } else {
            life + change
        };
        if life > 0.0 && next_max > 0.0 && next_life <= 0.0 {
            next_life = 1.0;
        }
        next_life = next_life.clamp(0.0, next_max.max(0.0));
        Ok((next_life, next_max))
    }

    /// Stage the vital side of a level change before changing hero counters.
    /// Native level-up applies the change in attribute contribution to both pools.
    pub(super) fn prepare_hero_vital_level(
        &self,
        unit: HandleId,
        next: i32,
    ) -> Result<Option<Vitals>, Error> {
        let Some(rules) = &self.unit_vitals else {
            return Ok(None);
        };
        let record = self.executed_unit(unit)?;
        let Some(vitals) = record.vitals else {
            return Err(self
                .inner
                .error("SetHeroLevel", Failure::UnitState("vitals missing")));
        };
        let current = record
            .abilities
            .as_ref()
            .and_then(|a| a.hero.as_ref())
            .map(|h| h.level);
        let old = self.hero_initial_level().zip(current);
        let new = self.hero_initial_level().map(|initial| (initial, next));
        let bonus = self.unit_hero_bonus(unit)?;
        let definition = &record.definition;
        let result = || -> Result<Vitals, String> {
            let delta = |name: &str, coefficient: f32| -> Result<f32, String> {
                Ok((Self::derive_hero_attribute(definition, new, bonus, name)?
                    - Self::derive_hero_attribute(definition, old, bonus, name)?)
                    * coefficient)
            };
            let life = scale_life_component(
                delta("STR", rules.bonuses.life_per_strength)?,
                record.health_handicap,
                self.health_rounding(),
            );
            let mana = delta("INT", rules.bonuses.mana_per_intelligence)?;
            adjust_hero_vitals(vitals, life, mana)
        };
        result()
            .map(Some)
            .map_err(|e| self.inner.error("SetHeroLevel", Failure::UnitActivity(e)))
    }

    pub fn unit_vitals(&self, unit: HandleId) -> Result<Option<Vitals>, Error> {
        Ok(self.executed_unit(unit)?.vitals)
    }

    /// Test-only fixture mutation for pools that no admitted native can set.
    #[cfg(test)]
    pub(crate) fn set_test_life(&mut self, unit: HandleId, life: f32) {
        let Entry::Unit { record } = self.inner.entry_mut(unit).expect("fixture unit") else {
            panic!("fixture unit");
        };
        record.vitals.as_mut().expect("fixture vitals").life = life;
    }

    /// Test-only fixture mutation for pools that no admitted native can set.
    #[cfg(test)]
    pub(crate) fn set_test_maximum(
        &mut self,
        unit: HandleId,
        max_life: Option<f32>,
        max_mana: Option<f32>,
    ) {
        let Entry::Unit { record } = self.inner.entry_mut(unit).expect("fixture unit") else {
            panic!("fixture unit");
        };
        let vitals = record.vitals.as_mut().expect("fixture vitals");
        if let Some(maximum) = max_life {
            vitals.max_life = maximum;
        }
        if let Some(maximum) = max_mana {
            vitals.max_mana = maximum;
        }
    }

    /// Integrate each unit's life and mana regeneration from its own clock to `now`.
    /// Dead and nonpositive-life units do not regenerate. Errors leave every pool
    /// and clock unchanged, so a retry integrates the same spans.
    pub(super) fn advance_unit_regen(&mut self, now: f64) -> Result<(), Error> {
        let mut work = usize::MAX;
        self.advance_unit_regen_motion(now, None, &mut work)
    }

    #[cfg_attr(
        feature = "profile-cpu",
        tracing::instrument(skip_all, target = "pcx_cpu", name = "simulation.regeneration")
    )]
    pub(super) fn advance_unit_regen_motion(
        &mut self,
        now: f64,
        motion: Option<RegenMotion<'_>>,
        work: &mut usize,
    ) -> Result<(), Error> {
        let Some(rules) = &self.unit_vitals else {
            return Ok(());
        };
        let bonuses = rules.bonuses;
        let fail = |e: String| self.inner.error(REGEN, Failure::UnitActivity(e));
        if !now.is_finite() {
            return Err(fail("finite game time required".into()));
        }
        let units: Vec<HandleId> = self
            .executed_units()
            .filter(|(_, u)| u.vitals.is_some())
            .map(|(id, _)| id)
            .collect();
        let mut next = Vec::with_capacity(units.len());
        for unit in units {
            if let Some((life, mana)) =
                self.project_regen_unit(unit, &bonuses, now, motion, work)?
            {
                next.push((unit, life, mana));
            }
        }
        for (unit, life, mana) in next {
            if let Entry::Unit { record } = self.inner.entry_mut(unit)?
                && let Some(vitals) = &mut record.vitals
            {
                vitals.life = life;
                vitals.mana = mana;
                vitals.regen.through = now;
            }
        }
        Ok(())
    }

    /// Read-only regeneration projection for one unit. `None` means the unit is
    /// already at `now`; otherwise the pools are integrated through `now` with the
    /// old rates and maximum, without touching the record.
    pub(super) fn project_regen_unit(
        &self,
        unit: HandleId,
        bonuses: &HeroVitals,
        now: f64,
        motion: Option<RegenMotion<'_>>,
        work: &mut usize,
    ) -> Result<Option<(f32, f32)>, Error> {
        let fail = |e: String| self.inner.error(REGEN, Failure::UnitActivity(e));
        let record = self.executed_unit(unit)?;
        let vitals = record.vitals.expect("filtered to vitals");
        let from = vitals.regen.through;
        if now < from {
            return Err(fail("unit regeneration clock moved backwards".into()));
        }
        if now == from {
            return Ok(None);
        }
        // The clock still moves on a dead or lifeless unit, so a later revive
        // cannot regenerate across the dead span.
        if record.paused_since.is_some() {
            return Ok(Some((vitals.life, vitals.mana)));
        }
        if record.combat.as_ref().is_some_and(|c| c.dead) {
            let life = self.dead_regen_residual(record, vitals, from, now);
            return Ok(Some((life, vitals.mana)));
        }
        if vitals.life <= 0.0 {
            return Ok(Some((vitals.life, vitals.mana)));
        }
        let elapsed = now - from;
        let (life_rate, mana_rate, bonus_life_rate) = self.regen_rates(unit, bonuses)?;
        let daytime = self.daytime_between(from, now);
        let day = || match &daytime {
            Ok(Some(seconds)) => Ok(*seconds),
            Ok(None) => Err(fail(
                "day/night regeneration needs the admitted time-of-day window".into(),
            )),
            Err(reason) => Err(fail(reason.clone())),
        };
        let life_seconds = if life_rate == 0.0 {
            0.0
        } else {
            match vitals.regen.life_type {
                RegenType::Always => elapsed,
                RegenType::Never => 0.0,
                RegenType::Day => day()?,
                RegenType::Night => elapsed - day()?,
                RegenType::Blight => self.blight_seconds(unit, from, now, motion, work)?,
            }
        };
        let life = (f64::from(vitals.life) + life_rate * life_seconds + bonus_life_rate * elapsed)
            .min(f64::from(vitals.max_life));
        let mana =
            (f64::from(vitals.mana) + mana_rate * elapsed).clamp(0.0, f64::from(vitals.max_mana));
        Ok(Some((life as f32, mana as f32)))
    }

    /// Legacy 1.29.2.9231 `0x6a0090 -> 0x6830d0 (0x683276) -> 0x6a0f20 -> 0x801c90 -> 0x8b8860`
    /// defers life-regen cancellation by `0x10db050` (`0.0001f`). Once that delay elapses, a
    /// regenerating dead unit freezes at `clamp(soft_mul(regenHP, delay), 0.0, max_life)`.
    fn dead_regen_residual(
        &self,
        record: &ExecutedUnit,
        vitals: Vitals,
        from: f64,
        now: f64,
    ) -> f32 {
        let Some(delay) = self
            .unit_decay
            .as_ref()
            .map(|rules| rules.regen_cancel_delay)
            .filter(|d| *d > 0.0)
        else {
            return vitals.life;
        };
        if vitals.life != 0.0
            || vitals.max_life <= 0.0
            || vitals.regen.life_per_second <= 0.0
            || vitals.regen.life_type != RegenType::Always
            || record.decay.is_none()
            || now - from < f64::from(delay)
        {
            return vitals.life;
        }
        // Matches f32 multiply (0x99ffe0): 0.5f * 0.0001f = 0x3851b717, 0.25f * 0.0001f = 0x37d1b717.
        (vitals.regen.life_per_second * delay).min(vitals.max_life)
    }

    fn blight_seconds(
        &self,
        unit: HandleId,
        from: f64,
        now: f64,
        motion: Option<RegenMotion<'_>>,
        work: &mut usize,
    ) -> Result<f64, Error> {
        let fail = |detail| self.inner.error(REGEN, Failure::UnitActivity(detail));
        let blight = self
            .initial_blight
            .as_ref()
            .ok_or_else(|| fail("blight regeneration needs terrain blight state".into()))?;
        let record = self.executed_unit(unit)?;
        let current = record
            .position
            .ok_or_else(|| fail("blight regeneration needs accepted position".into()))?;
        let Some((spans, starts)) = motion else {
            if record.activity.as_ref().is_some_and(|a| a.moving()) {
                return Err(fail(
                    "blight regeneration needs motion projected before a clock rebase".into(),
                ));
            }
            return blight
                .seconds_at(current, current, from, now, work)
                .map_err(fail);
        };
        let mut position = starts
            .binary_search_by_key(&unit, |(id, _)| *id)
            .ok()
            .map(|i| starts[i].1)
            .unwrap_or(current);
        let begin = spans.partition_point(|s| s.unit < unit);
        let end = spans.partition_point(|s| s.unit <= unit);
        let mut cursor = from;
        let mut total = 0.0;
        for span in &spans[begin..end] {
            if span.end <= from {
                continue;
            }
            if span.start > now || span.end > now || span.end <= span.start {
                return Err(fail(
                    "blight motion span is outside the regeneration interval".into(),
                ));
            }
            let start = span.start.max(from);
            if start < cursor {
                return Err(fail("blight motion spans overlap".into()));
            }
            total += blight
                .seconds_at(position, position, cursor, start, work)
                .map_err(fail)?;
            let fraction = (start - span.start) / (span.end - span.start);
            let clipped = std::array::from_fn(|i| {
                (f64::from(span.from[i])
                    + (f64::from(span.to[i]) - f64::from(span.from[i])) * fraction)
                    as f32
            });
            total += blight
                .seconds_at(clipped, span.to, start, span.end, work)
                .map_err(fail)?;
            cursor = span.end;
            position = span.to;
        }
        if position != current {
            return Err(fail(
                "blight regeneration needs relocation reconciled at the projection boundary".into(),
            ));
        }
        total += blight
            .seconds_at(position, position, cursor, now, work)
            .map_err(fail)?;
        Ok(total)
    }

    /// Base life, mana and unconditional bonus life rates. Base life eligibility
    /// does not gate hero strength or held-item regeneration. Base `regenMana`
    /// only contributes directly when `unit+0x1e0` is armed (`0x6a1070`), while
    /// held mana fractions scale `regenMana` plus intelligence (`0xbc9b80`). The
    /// mana rate may be negative: the native pool integrates rate times elapsed
    /// time, clamped to zero and the maximum.
    fn regen_rates(&self, unit: HandleId, bonuses: &HeroVitals) -> Result<(f64, f64, f64), Error> {
        let record = self.executed_unit(unit)?;
        let vitals = record.vitals.expect("filtered to vitals");
        let life = f64::from(vitals.regen.life_per_second);
        let base_mana = f64::from(vitals.regen.mana_per_second);
        let mut active_mana = if vitals.regen.base_mana_armed {
            base_mana
        } else {
            0.0
        };
        let mut fraction_base = base_mana;
        let bonus = self.unit_hero_bonus(unit)?;
        let mut bonus_life = f64::from(bonus.life_regen)
            + self.aura_life_regen(unit)
            + self.timed_autocast_life_regen(unit);
        if let Some(image) = &record.illusion {
            bonus_life += f64::from(image.attributes.strength + image.attributes.strength_bonus)
                * f64::from(bonuses.life_regen_per_strength);
            let int_regen =
                f64::from(image.attributes.intelligence + image.attributes.intelligence_bonus)
                    * f64::from(bonuses.mana_regen_per_intelligence);
            active_mana += int_regen;
            fraction_base += int_regen;
        } else if record.definition.rawcode[0].is_ascii_uppercase() {
            let progress = self.hero_initial_level().zip(
                record
                    .abilities
                    .as_ref()
                    .and_then(|a| a.hero.as_ref())
                    .map(|h| h.level),
            );
            let derive = |name: &str| {
                Self::derive_hero_attribute(&record.definition, progress, bonus, name)
                    .map_err(|e| self.inner.error(REGEN, Failure::UnitActivity(e)))
            };
            bonus_life += f64::from(derive("STR")?) * f64::from(bonuses.life_regen_per_strength);
            let int_regen =
                f64::from(derive("INT")?) * f64::from(bonuses.mana_regen_per_intelligence);
            active_mana += int_regen;
            fraction_base += int_regen;
        }
        let mana_fraction = f64::from(bonus.mana_regen_fraction);
        if fraction_base < 0.0 && mana_fraction != 0.0 {
            // The native fraction scaling of a draining rate is not decoded.
            return Err(self.inner.error(
                REGEN,
                Failure::UnitActivity(
                    "held mana regeneration fraction on a negative mana rate is not decoded".into(),
                ),
            ));
        }
        let mana = active_mana + fraction_base * mana_fraction + self.aura_mana_regen(unit);
        if !(life.is_finite()
            && life >= 0.0
            && mana.is_finite()
            && mana_fraction.is_finite()
            && mana_fraction >= 0.0
            && bonus_life.is_finite()
            && bonus_life >= 0.0)
        {
            return Err(self.inner.error(
                REGEN,
                Failure::UnitActivity("invalid regeneration rate".into()),
            ));
        }
        Ok((life, mana, bonus_life))
    }

    /// `SetUnitState` on an admitted state. Current life and mana stay within
    /// their maximum. Assignments to the maximum states are retained as
    /// executed requests but leave the live maxima unchanged, matching the
    /// controlled native observations. True when the assignment leaves a
    /// living unit without life.
    pub(super) fn unit_vital_assignment_is_lethal(
        &self,
        unit: HandleId,
        enumerand: i32,
        value: f32,
    ) -> bool {
        let Some(states) = self.unit_vitals.as_ref().map(|rules| rules.states) else {
            return false;
        };
        let Ok(record) = self.executed_unit(unit) else {
            return false;
        };
        let Some(vitals) = record.vitals else {
            return false;
        };
        let life = if states[0] == enumerand {
            value.min(vitals.max_life)
        } else {
            vitals.life
        };
        life <= 0. && record.combat.as_ref().is_some_and(|combat| !combat.dead)
    }

    pub(super) fn assign_unit_vital(&mut self, unit: HandleId, enumerand: i32, value: f32) -> bool {
        let Some(states) = self.unit_vitals.as_ref().map(|r| r.states) else {
            return false;
        };
        let Ok(Entry::Unit { record }) = self.inner.entry_mut(unit) else {
            return false;
        };
        let Some(v) = &mut record.vitals else {
            return false;
        };
        match states.iter().position(|&s| s == enumerand) {
            Some(0) => v.life = value.min(v.max_life),
            Some(2) => v.mana = value.clamp(0.0, v.max_mana),
            Some(1 | 3) => {}
            _ => {}
        }
        v.life <= 0.0 && record.combat.as_ref().is_some_and(|c| !c.dead)
    }

    pub(super) fn unit_vitals_native(
        &self,
        name: &str,
        args: &[Value],
    ) -> Option<Result<Value, Error>> {
        if name == WIDGET_LIFE {
            return Some(self.widget_life(args));
        }
        if name != GET {
            return None;
        }
        let rules = self.unit_vitals.as_ref()?;
        Some((|| {
            let [unit, Value::Handle(state)] = args else {
                return Err(self.inner.error(GET, Failure::Signature));
            };
            let Entry::Symbolic { kind, enumerand } = self.inner.entry(*state)? else {
                return Err(self.inner.error(GET, Failure::WrongFamily));
            };
            if kind != "unitstate" {
                return Err(self.inner.error(GET, Failure::WrongFamily));
            }
            if !rules.states.contains(enumerand) {
                return Err(self.inner.error(GET, Failure::OutsideDomain(*enumerand)));
            }
            // Null and removed units read as zero, so the BJ dead test holds.
            match unit {
                Value::Null => Ok(Value::Real(0.0)),
                Value::Handle(id) => Ok(Value::Real(
                    self.unit_state_value(*id, *enumerand)?.unwrap_or(0.0),
                )),
                _ => Err(self.inner.error(GET, Failure::WrongFamily)),
            }
        })())
    }

    fn widget_life(&self, args: &[Value]) -> Result<Value, Error> {
        let fail = |failure| self.inner.error(WIDGET_LIFE, failure);
        Self::contract(
            &self.inner,
            WIDGET_LIFE,
            &["widget"],
            "real",
            false,
            Some("widget"),
        )?;
        let natives = self.inner.program.natives();
        if natives.get(WIDGET_LIFE).map(|n| &n.source) != natives.get(GET).map(|n| &n.source) {
            return Err(fail(Failure::Source));
        }
        if self.unit_vitals.is_none() {
            return Err(fail(Failure::UnitState("vitals not admitted")));
        }
        let [Value::Handle(id)] = args else {
            return Err(fail(Failure::WrongFamily));
        };
        let Entry::Unit { record } = self.inner.entry(*id).map_err(|e| fail(e.failure))? else {
            return Err(fail(Failure::WrongFamily));
        };
        let life = record
            .vitals
            .map(|vitals| vitals.life)
            .filter(|life| life.is_finite())
            .ok_or_else(|| fail(Failure::UnitState("missing or nonfinite unit life")))?;
        Ok(Value::Real(life))
    }

    /// Live value of an admitted unit state on `unit`. `None` for a removed unit.
    pub(super) fn unit_state_value(
        &self,
        unit: HandleId,
        enumerand: i32,
    ) -> Result<Option<f32>, Error> {
        let rules = self.unit_vitals.as_ref().ok_or_else(|| {
            self.inner
                .error(GET, Failure::UnitState("vitals not admitted"))
        })?;
        let slot = rules
            .states
            .iter()
            .position(|s| *s == enumerand)
            .ok_or_else(|| self.inner.error(GET, Failure::OutsideDomain(enumerand)))?;
        match self.inner.entry(unit)? {
            Entry::RemovedUnit { .. } => Ok(None),
            Entry::Unit { record } => {
                let vitals = record
                    .vitals
                    .ok_or_else(|| self.inner.error(GET, Failure::UnitState("vitals missing")))?;
                Ok(Some(
                    [vitals.life, vitals.max_life, vitals.mana, vitals.max_mana][slot],
                ))
            }
            _ => Err(self.inner.error(GET, Failure::WrongFamily)),
        }
    }
}

/// Preserve explicit maximum changes and the absolute deficit, rather than a percentage.
fn adjust_hero_vitals(old: Vitals, life_delta: f32, mana_delta: f32) -> Result<Vitals, String> {
    let mut next = Vitals {
        life: old.life + life_delta,
        max_life: old.max_life + life_delta,
        mana: old.mana + mana_delta,
        max_mana: old.max_mana + mana_delta,
        regen: old.regen,
    };
    if [
        old.life,
        old.max_life,
        old.mana,
        old.max_mana,
        life_delta,
        mana_delta,
        next.life,
        next.max_life,
        next.mana,
        next.max_mana,
    ]
    .iter()
    .any(|n| !n.is_finite())
        || next.max_life <= 0.0
        || next.max_mana < 0.0
    {
        return Err("invalid derived hero vital pools".into());
    }
    if old.life <= 0.0 || next.life <= 0.0 {
        return Err(
            "hero vital change across the living/dead minimum boundary is not derived".into(),
        );
    }
    next.life = next.life.min(next.max_life);
    next.mana = next.mana.clamp(0.0, next.max_mana);
    Ok(next)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hero_vital_delta_preserves_absolute_deficit_and_clamps_mana() {
        let regen = Regen {
            life_per_second: 0.25,
            mana_per_second: 0.01,
            base_mana_armed: true,
            life_type: RegenType::Always,
            through: 0.0,
        };
        let old = Vitals {
            life: 40.0,
            max_life: 100.0,
            mana: 7.0,
            max_mana: 40.0,
            regen,
        };
        let next = adjust_hero_vitals(old, 25.0, 15.0).unwrap();
        assert_eq!(
            next,
            Vitals {
                life: 65.0,
                max_life: 125.0,
                mana: 22.0,
                max_mana: 55.0,
                regen,
            }
        );
        assert_ne!(next.life / next.max_life, old.life / old.max_life);
        let lower = adjust_hero_vitals(old, -15.0, -10.0).unwrap();
        assert_eq!(
            lower,
            Vitals {
                life: 25.0,
                max_life: 85.0,
                mana: 0.0,
                max_mana: 30.0,
                regen,
            }
        );
        for (life, mana) in [
            (-40.0, 0.0),
            (f32::INFINITY, 0.0),
            (0.0, f32::NAN),
            (0.0, -41.0),
        ] {
            assert!(adjust_hero_vitals(old, life, mana).is_err());
        }
    }
}
