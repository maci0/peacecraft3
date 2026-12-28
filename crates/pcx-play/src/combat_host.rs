//! Weapon attacks between executed units on the owned game clock.
//!
//! Weapon, armor and missile values come from each unit's resolved catalog
//! fields; damage bonuses, armor factor and ranges from the selected `[Misc]`
//! rules. Recreation choices, all unqualified against the original: reach is
//! weapon range plus both collision radii; idle units acquire the nearest
//! enemy in acquire range; units are enemies unless the attacker's owner has
//! an explicit passive alliance toward the target's owner, and Neutral Passive
//! units are never acquired automatically; dice draw from the shared script
//! RNG; armor uses the factor in the usual reduction curve. Attack-move reuses
//! that acquisition policy during travel and resumes its accepted endpoint after
//! losing a target; native interrupt/resume and event nesting remain unqualified.
use super::{
    Entry, Error, EventSubject, ExecutedUnit, Failure, ObjectHost, VisionCapability, VisionState,
};
use crate::inventory_powerup::{AttributeBonus, Orb};
use crate::script_random::real;
use crate::unit_activity::heading::attack_timing;
use pcx_objects::editor::misc::{ATTACK_TYPES, CombatRules, DEFENSE_TYPES};
use pcx_objects::editor::{FieldSource, SlkId};
use pcx_script::{HandleId, Value};
use pcx_sim::world::{Definition, FieldValue};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Relation {
    Friend,
    Neutral,
    Enemy,
}

pub(super) type AbilityEvent = (
    HandleId,
    Option<pcx_script::value::FunctionId>,
    Option<HandleId>,
    Option<HandleId>,
);

const ORDER: &str = "IssueTargetOrder";
const ORDER_BY_ID: &str = "IssueTargetOrderById";
/// Registry name of the ground-attack point order.
const GROUND_ORDER: &str = "attackground";
const KILL: &str = "KillUnit";
/// Cargo load order text.
const CARGO_LOAD: &str = "load";
/// The Night Elf Sentinel order string (`Aesn`).
const SENTINEL_ORDER: &str = "sentinel";

pub(super) const ABSENT_MISSILE_SPEED: &str =
    "missile launch needs Missilespeed, absent from the unit profile";
pub(super) const ABSENT_DAMAGE_POINT: &str =
    "attack swing needs dmgpt1, absent from the unit weapon";

/// How a weapon's hit reaches its target.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MissileSpeed {
    /// `normal` or `instant`: damage applies at the swing's hit point.
    Instant,
    /// A missile weapon with its profile's `Missilespeed`.
    Travel(f32),
    /// A missile weapon whose profile gives no `Missilespeed`. A launch needs the
    /// speed, so the launch refuses; creation and orders do not.
    Absent,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Weapon {
    pub range: f32,
    pub acquire: f32,
    pub cooldown: f32,
    /// `None` when the `dmgpt{n}` cell is absent/empty (`""`/`_`); `Some(0.0)` when it is `"-"`.
    /// A swing refuses when `None`; creation and orders do not.
    pub damage_point: Option<f32>,
    pub base: i32,
    pub dice: i32,
    pub sides: i32,
    pub attack: usize,
    pub missile_speed: MissileSpeed,
    /// `UnitWeapons` `minRange`; zero when the cell is empty.
    pub min_range: f32,
    /// The weapon's splash columns, when all five are numeric.
    pub splash: Option<Splash>,
    /// Whether the weapon's `targs` list names air; `None` when the unit has no `targs` column.
    /// Only a held orb consults it: attack eligibility by target class is not otherwise modelled.
    pub reaches_air: Option<bool>,
}

/// `Farea1`/`Harea1`/`Qarea1` radii with the `Hfact1`/`Qfact1` damage factors of the
/// middle and outer rings, and the `splashTargs1` classes (the columns of the weapon's number).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Splash {
    pub full: f32,
    pub half: f32,
    pub quarter: f32,
    pub half_factor: f32,
    pub quarter_factor: f32,
    pub targets: SplashTargets,
}

/// Parsed `splashTargs1` tokens. `ground`, `air` and `structure` select unit classes.
/// `enemy` limits the splash to units hostile to the shooter and `notself` spares the shooter;
/// no relationship token means no restriction (the stock siege rows, which list neither, are
/// the only ones that hit allies). `debris`, `tree`, `wall`, `ward` and `item` name objects that
/// are not units and have no effect here. Any other token (`neutral`, vulnerability and so on)
/// sets `unsupported`, because its meaning for splash is not established.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SplashTargets {
    pub ground: bool,
    pub air: bool,
    pub structure: bool,
    pub enemy: bool,
    pub not_self: bool,
    pub unsupported: bool,
}

impl SplashTargets {
    fn parse(tokens: &str) -> Self {
        let mut parsed = Self::default();
        for token in tokens.split(',').map(str::trim).filter(|t| !t.is_empty()) {
            if token.eq_ignore_ascii_case("ground") {
                parsed.ground = true;
            } else if token.eq_ignore_ascii_case("air") {
                parsed.air = true;
            } else if token.eq_ignore_ascii_case("structure") {
                parsed.structure = true;
            } else if token.eq_ignore_ascii_case("enemy") {
                parsed.enemy = true;
            } else if token.eq_ignore_ascii_case("notself") {
                parsed.not_self = true;
            } else if token.eq_ignore_ascii_case("debris")
                || token.eq_ignore_ascii_case("tree")
                || token.eq_ignore_ascii_case("wall")
                || token.eq_ignore_ascii_case("ward")
                || token.eq_ignore_ascii_case("item")
            {
            } else {
                parsed.unsupported = true;
            }
        }
        parsed
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Combat {
    pub weapon: Option<Weapon>,
    /// Current `CAbilityAttack+0x248` acquire range (initialized from `weapon.acquire`,
    /// updated by accepted `SetUnitAcquireRange` overrides above `acquire_range_min`).
    pub(crate) current_acquire: Option<f32>,
    pub armor: f32,
    pub defense: usize,
    pub target: Option<HandleId>,
    /// Whether the retained target came from an accepted script attack order.
    pub(crate) target_order_issued: bool,
    pub dead: bool,
    pub(super) ready_at: f64,
    pub(crate) swing: Option<(HandleId, f64)>,
    pub(super) chase: Option<[f32; 2]>,
    /// Retained accepted attack-move or patrol endpoint while acquisition interrupts travel.
    pub attack_destination: Option<[f32; 2]>,
    /// Point of an accepted attack-ground order, until another order replaces it.
    pub ground_target: Option<[f32; 2]>,
    /// Game time at which the pending attack-ground swing releases its shot.
    pub(super) ground_swing: Option<f64>,
    /// Next due game time for `CAbilityAttack` `0xd01c1` automatic acquisition scan.
    pub(crate) next_acquire_scan_at: Option<f64>,
    /// Mirrors `CAbilityAttack+0x20` bit `0x2000` (initial jittered `0xd01c1` pending).
    pub(crate) initial_scan_pending: bool,
    /// Due game time for `CAbilityAttack` `0xd01af` reaction delay after automatic acquisition.
    pub(crate) reaction_ready_at: Option<f64>,
}

struct Missile {
    source: HandleId,
    target: HandleId,
    impact_at: f64,
    damage: f32,
    /// The orb armed at launch, whose effect runs on impact.
    orb: Option<MissileOrb>,
}

/// An orb armed by a missile weapon, with what impact needs to redo the armor step: the
/// roll before the victim's armor and the weapon's attack type.
struct MissileOrb {
    orb: Orb,
    base: f32,
    weapon: Weapon,
}

/// A damage error plus whether the victim's life was already committed, so a
/// due missile list can distinguish a pre-damage refusal from a post-hit failure.
struct DamageFailure {
    error: Box<Error>,
    applied: bool,
}

impl Combat {
    pub(super) fn replace_form_profile(&mut self, source: &Self) {
        self.weapon = source.weapon;
        self.current_acquire = source.current_acquire;
        self.armor = source.armor;
        self.defense = source.defense;
    }

    pub(super) fn resume_after_pause(&mut self, elapsed: f64) {
        self.ready_at += elapsed;
        if let Some((_, impact)) = &mut self.swing {
            *impact += elapsed;
        }
        if let Some(release) = &mut self.ground_swing {
            *release += elapsed;
        }
        if let Some(scan) = &mut self.next_acquire_scan_at {
            *scan += elapsed;
        }
        if let Some(ready) = &mut self.reaction_ready_at {
            *ready += elapsed;
        }
    }
}

pub(super) struct Rules {
    rules: CombatRules,
    /// `Misc/AttackHalfAngle` (radians), when admitted from profile data (`0xb1d929` -> `0x7ff310`).
    attack_half_angle: Option<f32>,
    /// Full source-bound `CAbilityAttack` scan/reaction/acquire timing rules, when admitted.
    attack_timing: Option<attack_timing::Rules>,
    attack_order: i32,
    /// The registered `attackground` order, when the selected registry has one.
    pub(super) ground_order: Option<i32>,
    /// From the selected neutral rule, set once the host is assembled.
    neutral_passive: Option<i32>,
    pub(super) neutral_aggressive: Option<i32>,
    passive: i32,
    player_death: i32,
    unit_death: i32,
    death_event: Option<HandleId>,
    unit_attacked: i32,
    player_attacked: i32,
    missiles: Vec<Missile>,
    pub(super) ground_missiles: Vec<super::attack_ground::GroundMissile>,
}

/// `None` is an omitted SLK cell, which is empty.
pub(super) fn column<'a>(
    d: &'a Definition,
    slk: SlkId,
    wanted: &str,
) -> Result<Option<&'a FieldValue>, String> {
    let mut found = d.fields.values().filter(|f| {
        f.metadata.as_ref().is_some_and(|m| {
            m.from == SlkId::UnitMetaData
                && matches!(&m.source, FieldSource::Column { slk: s, column } if *s == slk && column == wanted)
        })
    });
    let field = found
        .next()
        .ok_or_else(|| format!("missing unit field {wanted}"))?;
    if found.next().is_some() {
        return Err(format!("ambiguous unit field {wanted}"));
    }
    match &field.value {
        Ok(value) => Ok(Some(value)),
        Err(pcx_sim::world::FieldProblem::Missing) => Ok(None),
        Err(e) => Err(format!("unit field {wanted}: {e:?}")),
    }
}

fn profile<'a>(d: &'a Definition, wanted: &str) -> Result<Option<&'a FieldValue>, String> {
    let mut found = d.fields.values().filter(|f| {
        f.metadata.as_ref().is_some_and(|m| {
            matches!(&m.source, FieldSource::Profile { key, index, .. } if key == wanted && matches!(index, -1 | 0))
        })
    });
    let Some(field) = found.next() else {
        return Ok(None);
    };
    if found.next().is_some() {
        return Err(format!("ambiguous unit profile {wanted}"));
    }
    match &field.value {
        Ok(value) => Ok(Some(value)),
        Err(pcx_sim::world::FieldProblem::Missing) => Ok(None),
        Err(e) => Err(format!("unit profile {wanted}: {e:?}")),
    }
}

/// An SLK `-`/empty cell is an empty numeric.
pub(super) fn number(value: &FieldValue, name: &str) -> Result<Option<f32>, String> {
    let parsed = match value {
        FieldValue::Cell(s) if matches!(s.trim(), "-" | "" | "_") => return Ok(None),
        FieldValue::Cell(s) => s.trim().parse::<f32>().ok(),
        FieldValue::Override(pcx_objects::Value::Int(n)) => Some(*n as f32),
        FieldValue::Override(pcx_objects::Value::Real(n) | pcx_objects::Value::Unreal(n)) => {
            Some(*n)
        }
        _ => None,
    };
    parsed
        .filter(|v| v.is_finite())
        .map(Some)
        .ok_or_else(|| format!("unit field {name} is not a finite number"))
}

pub(super) fn text<'a>(value: &'a FieldValue, name: &str) -> Result<&'a str, String> {
    match value {
        FieldValue::Cell(s) => Ok(s.trim()),
        FieldValue::Override(pcx_objects::Value::Str(bytes)) => {
            std::str::from_utf8(bytes).map_err(|_| format!("unit field {name} is not UTF-8"))
        }
        _ => Err(format!("unit field {name} is not text")),
    }
}

/// The modelled weapon of an attack-enable mask (bit 0 attack 1, bit 1 attack 2). The model
/// holds one weapon: attack 1 when it is enabled, else attack 2, else none. Both enabled
/// attacks at once are not modelled.
pub(super) fn weapon_for_mask(d: &Definition, mask: i32) -> Result<Option<Weapon>, String> {
    if mask & 1 != 0 {
        read_weapon(d, 1)
    } else if mask & 2 != 0 {
        read_weapon(d, 2)
    } else {
        Ok(None)
    }
}

/// The modelled weapon of an ability's attack mask (the root class `DataA`/`DataB`). A slot the
/// mask enables on a unit that has no such attack (placeholder `weapTp`, as on a Hunter's Hall)
/// enables nothing, so the next enabled slot is tried before giving up.
pub(super) fn weapon_for_ability_mask(d: &Definition, mask: i32) -> Result<Option<Weapon>, String> {
    for n in [1u8, 2] {
        if mask & (1 << (n - 1)) == 0 {
            continue;
        }
        let name = format!("weapTp{n}");
        let kind = column(d, SlkId::UnitWeapons, &name)?
            .ok_or_else(|| format!("unit field {name} is empty"))
            .and_then(|v| text(v, &name))?;
        if !matches!(kind, "_" | "-" | "") {
            return read_weapon(d, n);
        }
    }
    Ok(None)
}

/// Weapon `n` (1 or 2) of the unit's `UnitWeapons` row. Weapon 2 is absent when its `weapTp2`
/// cell is a placeholder. Both weapons carry their own splash columns.
pub(super) fn read_weapon(d: &Definition, n: u8) -> Result<Option<Weapon>, String> {
    let num = |slk, name: &str| match column(d, slk, name)? {
        Some(v) => number(v, name),
        None => Ok(None),
    };
    let word = |slk, name: &str| {
        column(d, slk, name)?
            .ok_or_else(|| format!("unit field {name} is empty"))
            .and_then(|v| text(v, name))
    };
    let required =
        |slk, name: &str| num(slk, name)?.ok_or_else(|| format!("unit field {name} is empty"));
    let kind = word(SlkId::UnitWeapons, &format!("weapTp{n}"))?;
    if n == 2 && matches!(kind, "_" | "-" | "") {
        return Ok(None);
    }
    let attack_name = word(SlkId::UnitWeapons, &format!("atkType{n}"))?;
    let attack = ATTACK_TYPES
        .iter()
        .position(|t| t.eq_ignore_ascii_case(attack_name))
        .ok_or_else(|| format!("unsupported attack type {attack_name}"))?;
    let missile_speed = match kind {
        "normal" | "instant" => MissileSpeed::Instant,
        "missile" | "msplash" | "mbounce" | "mline" | "artillery" | "aline" => {
            match profile(d, "missilespeed")?
                .map(|v| number(v, "Missilespeed"))
                .transpose()?
                .flatten()
            {
                Some(speed) if speed > 0.0 => MissileSpeed::Travel(speed),
                Some(_) => return Err("missile weapon with a non-positive Missilespeed".into()),
                None => MissileSpeed::Absent,
            }
        }
        other => return Err(format!("unsupported weapon type {other}")),
    };
    let reaches_air = optional_column(d, &format!("targs{n}"))?
        .map(|v| text(v, "targs"))
        .transpose()?
        .map(|tokens| SplashTargets::parse(tokens).air);
    // `dmgplus`/`dice`/`sides` are integer columns read through the float
    // path above. A bare `as i32` saturates out-of-range values (and truncates
    // fractions) silently, so a map override like `3e9` would become a
    // max-int weapon instead of refusing. Require a whole value in range;
    // `f64::from(i32::MAX)` is exact, so the upper bound admits i32::MAX.
    let whole = |value: f32, name: &str| -> Result<i32, String> {
        let value = f64::from(value);
        if value.is_finite()
            && value.fract() == 0.0
            && (f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(&value)
        {
            Ok(value as i32)
        } else {
            Err(format!("unit field {name} is not a whole integer in range"))
        }
    };
    let damage_point_name = format!("dmgpt{n}");
    let damage_point = match column(d, SlkId::UnitWeapons, &damage_point_name)? {
        // Shipped UnitWeapons.slk writes "-" for unused weapon slots; Undead03.w3m
        // enables `nhem` (`uaen=3`) without overriding `dmgpt1`, and Legacy
        // `0x9a1760..0x9a184a` converts "-" to 0.0 (matching `harvest_rules.rs`).
        Some(FieldValue::Cell(s)) if s.trim() == "-" => Some(0.0),
        Some(v) => number(v, &damage_point_name)?,
        None => None,
    };
    Ok(Some(Weapon {
        range: required(SlkId::UnitWeapons, &format!("rangeN{n}"))?,
        acquire: required(SlkId::UnitWeapons, "acquire")?,
        cooldown: required(SlkId::UnitWeapons, &format!("cool{n}"))?,
        damage_point,
        base: whole(
            required(SlkId::UnitWeapons, &format!("dmgplus{n}"))?,
            &format!("dmgplus{n}"),
        )?,
        dice: whole(
            required(SlkId::UnitWeapons, &format!("dice{n}"))?,
            &format!("dice{n}"),
        )?,
        sides: whole(
            required(SlkId::UnitWeapons, &format!("sides{n}"))?,
            &format!("sides{n}"),
        )?,
        attack,
        missile_speed,
        min_range: optional_number(d, "minRange")?.unwrap_or(0.0),
        splash: read_splash(d, n)?,
        reaches_air,
    }))
}

/// `weapTp` values other than `normal` that the client numbers 2 to 8 (`0x6ac6a6`): the weapon
/// types the held command aura counts as ranged.
const RANGED_WEAPON_TYPES: [&str; 7] = [
    "missile",
    "artillery",
    "instant",
    "msplash",
    "mbounce",
    "mline",
    "aline",
];
/// `targs` lists that, taken alone, mark an attack the held damage tests skip (the attack's
/// target mask is exactly `none`, `tree`, `wall` or `debris`: `0xb20150`, `0xb211c0`).
const UNCOUNTED_TARGET_LISTS: [&str; 4] = ["none", "tree", "wall", "debris"];

/// How the client's attack tests (`0xb20150`, `0xb211c0`, `0xb21320`) classify one attack slot.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct AttackClass {
    /// `weapTp` is `normal`.
    pub melee: bool,
    /// `weapTp` is one of `RANGED_WEAPON_TYPES`.
    pub ranged: bool,
    /// The attack is not skipped: it rolls at least one die and its `targs` list is not exactly
    /// one of `UNCOUNTED_TARGET_LISTS`.
    pub counted: bool,
}

/// The slot (1 or 2) of the unit type whose weapon is `weapon`, `None` when neither is.
pub(super) fn weapon_slot(d: &Definition, weapon: &Weapon) -> Option<u8> {
    // A slot that does not read as a weapon is not the one the combat model holds, which was read
    // by this same function.
    [1u8, 2]
        .into_iter()
        .find(|n| matches!(read_weapon(d, *n), Ok(Some(read)) if read == *weapon))
}

/// The class of attack slot `n` of `weapon`'s unit type.
pub(super) fn attack_class(d: &Definition, n: u8, weapon: &Weapon) -> Result<AttackClass, String> {
    let name = format!("weapTp{n}");
    let kind = column(d, SlkId::UnitWeapons, &name)?
        .ok_or_else(|| format!("unit field {name} is empty"))
        .and_then(|v| text(v, &name))?;
    let targets = optional_column(d, &format!("targs{n}"))?
        .map(|v| text(v, "targs"))
        .transpose()?;
    let uncounted_targets = targets.is_some_and(|list| {
        let mut tokens: Vec<String> = list
            .split(',')
            .map(|token| token.trim().to_ascii_lowercase())
            .filter(|token| !token.is_empty() && token != "_" && token != "-")
            .collect();
        tokens.sort();
        tokens.dedup();
        matches!(tokens.as_slice(), [only] if UNCOUNTED_TARGET_LISTS.contains(&only.as_str()))
    });
    Ok(AttackClass {
        melee: kind == "normal",
        ranged: RANGED_WEAPON_TYPES.contains(&kind),
        counted: weapon.dice != 0 && !uncounted_targets,
    })
}

fn read_combat(d: &Definition) -> Result<Combat, String> {
    let num = |slk, name| match column(d, slk, name)? {
        Some(v) => number(v, name),
        None => Ok(None),
    };
    let word = |slk, name| {
        column(d, slk, name)?
            .ok_or_else(|| format!("unit field {name} is empty"))
            .and_then(|v| text(v, name))
    };
    let defense_name = word(SlkId::UnitBalance, "defType")?;
    let defense = DEFENSE_TYPES
        .iter()
        .position(|t| t.eq_ignore_ascii_case(defense_name))
        .ok_or_else(|| format!("unsupported defense type {defense_name}"))?;
    let armor = num(SlkId::UnitBalance, "def")?.unwrap_or(0.0);
    // Same saturating-cast hazard as the weapon integers: `weapsOn=-1` or
    // `3e9` must refuse, not alias (or saturate) into a populated mask.
    let enabled_raw = num(SlkId::UnitWeapons, "weapsOn")?.unwrap_or(0.0);
    let enabled_value = f64::from(enabled_raw);
    if !enabled_value.is_finite()
        || enabled_value.fract() != 0.0
        || !(f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(&enabled_value)
    {
        return Err("unit field weapsOn is not a whole integer in range".into());
    }
    let enabled = enabled_value as i32;
    let weapon = weapon_for_mask(d, enabled)?;
    Ok(Combat {
        current_acquire: weapon.map(|w| w.acquire),
        weapon,
        armor,
        defense,
        target: None,
        target_order_issued: false,
        dead: false,
        ready_at: f64::NEG_INFINITY,
        swing: None,
        chase: None,
        attack_destination: None,
        ground_target: None,
        ground_swing: None,
        next_acquire_scan_at: None,
        initial_scan_pending: false,
        reaction_ready_at: None,
    })
}

/// A `UnitWeapons` column that a unit definition may lack entirely (fixtures that predate
/// splash); an empty cell and an absent column both read as `None`.
fn optional_column<'a>(d: &'a Definition, name: &str) -> Result<Option<&'a FieldValue>, String> {
    match column(d, SlkId::UnitWeapons, name) {
        Err(error) if error.starts_with("missing unit field") => Ok(None),
        other => other,
    }
}

fn optional_number(d: &Definition, name: &str) -> Result<Option<f32>, String> {
    optional_column(d, name)?.map_or(Ok(None), |v| number(v, name))
}

/// The splash columns of weapon `n`; `None` unless all five numbers are present.
fn read_splash(d: &Definition, n: u8) -> Result<Option<Splash>, String> {
    let (Some(full), Some(half), Some(quarter), Some(half_factor), Some(quarter_factor)) = (
        optional_number(d, &format!("Farea{n}"))?,
        optional_number(d, &format!("Harea{n}"))?,
        optional_number(d, &format!("Qarea{n}"))?,
        optional_number(d, &format!("Hfact{n}"))?,
        optional_number(d, &format!("Qfact{n}"))?,
    ) else {
        return Ok(None);
    };
    let targets_column = format!("splashTargs{n}");
    let targets = match optional_column(d, &targets_column)? {
        Some(v) => SplashTargets::parse(text(v, &targets_column)?),
        None => SplashTargets::default(),
    };
    Ok(Some(Splash {
        full,
        half,
        quarter,
        half_factor,
        quarter_factor,
        targets,
    }))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct HeroBonuses {
    pub damage: f32,
    /// Flat attack damage from held passive items, applied once per attack.
    pub held_damage: f32,
    pub armor: f32,
    pub speed: f32,
}

/// Read-only combat numbers for the selected-unit panel.
///
/// Damage dice and hero bonuses are the values combat already applies. The
/// panel formats them; it does not derive a second attack or armor total.
#[derive(Clone, Debug, PartialEq)]
pub struct UnitStatSnapshot {
    pub damage: Option<DamageStat>,
    pub armor: f32,
    pub armor_bonus: f32,
    pub attack: Option<&'static str>,
    pub defense: &'static str,
    pub attributes: Option<HeroAttributeStat>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DamageStat {
    /// Weapon `base + dice`, clamped at zero. Natural hero damage is separate.
    pub minimum: i32,
    /// Weapon `base + dice * sides`, clamped at zero.
    pub maximum: i32,
    /// Primary-attribute damage from growth and permanent strength, not held items.
    pub natural: f32,
    /// Held attribute damage plus flat held damage. Natural hero damage is not included.
    pub bonus: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct HeroAttributeStat {
    pub primary: String,
    pub strength: f32,
    pub agility: f32,
    pub intelligence: f32,
    pub strength_bonus: f32,
    pub agility_bonus: f32,
    pub intelligence_bonus: f32,
}

pub(super) struct PreparedUnitLoss {
    training: Option<super::unit_training::TrainingDeath>,
    construction: Option<super::unit_construction::PreparedConstructionMembership>,
}

impl ObjectHost {
    pub(super) fn combat_step_eligible(&self, unit: HandleId, record: &ExecutedUnit) -> bool {
        self.combat_eligible(unit, record, |unit| {
            self.unit_construction_order(unit).ok().flatten().is_some()
        })
    }

    /// `constructing` says whether the unit has a construction order.
    fn combat_eligible(
        &self,
        unit: HandleId,
        record: &ExecutedUnit,
        constructing: impl Fn(HandleId) -> bool,
    ) -> bool {
        !self.mirror_busy(unit)
            && self.summon_current_order(unit).is_none()
            && self.curse_current_order(unit).is_none()
            && record.construction.is_none()
            && record.construction_request.is_none()
            && !constructing(unit)
            && record.combat.as_ref().is_some_and(|combat| {
                record.paused_since.is_none()
                    && !record.is_sleeping()
                    && !combat.dead
                    && (combat.weapon.is_some() || combat.attack_destination.is_some())
            })
    }

    pub(crate) fn derive_hero_combat(
        definition: &Definition,
        progress: Option<(i32, i32)>,
        bonus: AttributeBonus,
        rules: &CombatRules,
    ) -> Result<HeroBonuses, String> {
        if !definition.rawcode[0].is_ascii_uppercase() {
            return Ok(HeroBonuses {
                damage: 0.0,
                held_damage: bonus.damage as f32,
                armor: 0.0,
                speed: 1.0 + bonus.attack_speed,
            });
        }
        let attribute = |name: &str| Self::derive_hero_attribute(definition, progress, bonus, name);
        let primary =
            column(definition, SlkId::UnitBalance, "Primary")?.ok_or("hero Primary is empty")?;
        let primary = text(primary, "Primary")?;
        if !matches!(primary, "STR" | "AGI" | "INT") {
            return Err(format!("unsupported hero Primary {primary:?}"));
        }
        let agility = attribute("AGI")?;
        let damage = attribute(primary)? * rules.primary_damage_per_attribute;
        let armor = rules.hero_armor_base + agility * rules.armor_per_agility;
        let speed = 1.0 + agility * rules.attack_speed_per_agility + bonus.attack_speed;
        if !damage.is_finite() || !armor.is_finite() || !speed.is_finite() || speed <= 0.0 {
            return Err("invalid derived hero combat bonuses or non-positive attack speed".into());
        }
        Ok(HeroBonuses {
            damage,
            held_damage: bonus.damage as f32,
            armor,
            speed,
        })
    }
}

/// Identity of a unit in a combat trace, read when the event is recorded.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CombatActor {
    pub unit: HandleId,
    pub owner: HandleId,
    /// Current owner's player number; `None` if the owner is not an admitted player.
    pub player: Option<i32>,
    pub rawcode: [u8; 4],
}

/// Diagnostic combat decisions in logical-clock order. Recording reads state only.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CombatTraceEvent {
    /// Target chosen by automatic acquisition (no order issued).
    Acquired {
        source: CombatActor,
        target: CombatActor,
        clock: Option<f64>,
    },
    /// Target set by `IssueTargetOrder`, whatever the owners' relation.
    Ordered {
        source: CombatActor,
        target: CombatActor,
        clock: Option<f64>,
    },
    /// Weapon damage applied to a live target; `life_before` is its life before the hit.
    Damage {
        source: CombatActor,
        target: CombatActor,
        damage: f32,
        life_before: Option<f32>,
        clock: Option<f64>,
    },
}

/// Bounded trace; events past `capacity` are counted in `dropped`, not stored.
#[derive(Debug, Clone, PartialEq)]
pub struct CombatTrace {
    capacity: usize,
    events: Vec<CombatTraceEvent>,
    dropped: usize,
}

impl CombatTrace {
    pub fn events(&self) -> &[CombatTraceEvent] {
        &self.events
    }
    pub fn dropped(&self) -> usize {
        self.dropped
    }
}

impl ObjectHost {
    /// Starts recording combat events. Recording never changes combat outcomes.
    pub fn enable_combat_trace(&mut self, capacity: usize) {
        self.combat_trace = Some(CombatTrace {
            capacity,
            events: Vec::new(),
            dropped: 0,
        });
    }

    pub fn combat_trace(&self) -> Option<&CombatTrace> {
        self.combat_trace.as_ref()
    }

    pub(crate) fn combat_actor(&self, unit: HandleId) -> Option<CombatActor> {
        let record = self.executed_unit(unit).ok()?;
        Some(CombatActor {
            unit,
            owner: record.owner,
            player: self.player_settings(record.owner).ok().map(|s| s.number),
            rawcode: record.definition.rawcode,
        })
    }

    fn record_combat(&mut self, event: impl FnOnce(&Self) -> Option<CombatTraceEvent>) {
        if self.combat_trace.is_none() {
            return;
        }
        let Some(event) = event(self) else {
            return;
        };
        let trace = self.combat_trace.as_mut().expect("trace enabled");
        if trace.events.len() < trace.capacity {
            trace.events.push(event);
        } else {
            trace.dropped += 1;
        }
    }
}

pub(super) fn distance(a: [f32; 2], b: [f32; 2]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt()
}

impl ObjectHost {
    /// Before any unit exists; needs vitals, activity, placement rules and the RNG.
    /// `attack_order` names the registered target order (`"attack"` in the client).
    pub fn admit_combat(&mut self, rules: CombatRules, attack_order: &str) -> Result<(), Error> {
        let fail = |reason| self.inner.error(ORDER, Failure::UnitState(reason));
        if self.combat.is_some()
            || self.unit_vitals.is_none()
            || self.unit_activity.is_none()
            || self.random.is_none()
            || self.executed_units().next().is_some()
        {
            return Err(fail(
                "combat needs vitals, activity and RNG before units, once",
            ));
        }
        let attack_order = self
            .order_registry
            .as_ref()
            .and_then(|r| r.id(attack_order))
            .ok_or_else(|| fail("attack order is not registered"))?;
        for (name, args, result) in [
            (ORDER, &["unit", "string", "widget"][..], "boolean"),
            (ORDER_BY_ID, &["unit", "integer", "widget"][..], "boolean"),
            (KILL, &["unit"][..], "nothing"),
        ] {
            if self.inner.program.natives().get(name).is_some() {
                Self::contract(&self.inner, name, args, result, false, Some("unit"))?;
            }
        }
        let death_event_source = self
            .inner
            .program
            .natives()
            .get("TriggerRegisterDeathEvent")
            .or_else(|| self.inner.program.natives().get("ConvertWidgetEvent"))
            .map_or_else(String::new, |n| n.source.clone());
        let death_event = self.optional_widget_death_event(&death_event_source)?;
        self.combat = Some(Rules {
            rules,
            attack_half_angle: None,
            attack_timing: None,
            attack_order,
            ground_order: self
                .order_registry
                .as_ref()
                .and_then(|r| r.id(GROUND_ORDER)),
            neutral_passive: None,
            neutral_aggressive: None,
            passive: self.source_constant_enumerand("ALLIANCE_PASSIVE", "alliancetype")?,
            player_death: self
                .source_constant_enumerand("EVENT_PLAYER_UNIT_DEATH", "playerunitevent")?,
            unit_death: self.source_constant_enumerand("EVENT_UNIT_DEATH", "unitevent")?,
            death_event,
            unit_attacked: self.source_constant_enumerand("EVENT_UNIT_ATTACKED", "unitevent")?,
            player_attacked: self
                .source_constant_enumerand("EVENT_PLAYER_UNIT_ATTACKED", "playerunitevent")?,
            missiles: Vec::new(),
            ground_missiles: Vec::new(),
        });
        Ok(())
    }

    /// Reads `Misc/AttackHalfAngle` (radians) from profile data (`0xb1d929` -> `0x430620`).
    pub fn read_attack_half_angle(
        profiles: &[(&str, &[u8])],
        max_bytes: usize,
    ) -> Result<f32, String> {
        let ([half_angle], _) =
            pcx_objects::editor::misc::misc_scalars(profiles, ["AttackHalfAngle"], max_bytes)?;
        half_angle
            .filter(|v| v.is_finite() && *v >= 0.0)
            .ok_or_else(|| "missing or invalid Misc/AttackHalfAngle".into())
    }

    /// Admits the `Misc/AttackHalfAngle` (radians) gate for native-clock attack swings.
    pub fn admit_attack_half_angle(&mut self, half_angle: f32) -> Result<(), Error> {
        if !half_angle.is_finite() || half_angle < 0.0 {
            return Err(self.inner.error(
                ORDER,
                Failure::UnitActivity("AttackHalfAngle must be finite and non-negative".into()),
            ));
        }
        let rules = self.combat.as_mut().ok_or_else(|| {
            self.inner
                .error(ORDER, Failure::UnitState("combat must be admitted first"))
        })?;
        rules.attack_half_angle = Some(half_angle);
        Ok(())
    }

    /// Admits source-bound `CAbilityAttack` scan cadence, reaction delay, range buffer,
    /// `AttackHalfAngle`, and acquire-range floor rules.
    pub fn admit_attack_timing(&mut self, timing: attack_timing::Rules) -> Result<(), Error> {
        let rules = self.combat.as_mut().ok_or_else(|| {
            self.inner
                .error(ORDER, Failure::UnitState("combat must be admitted first"))
        })?;
        rules.attack_half_angle = Some(timing.attack_half_angle);
        rules.attack_timing = Some(timing);
        Ok(())
    }

    /// Seeds a unit's initial `CAbilityAttack` `0xd01c1` scan due time from an already-drawn
    /// secondary RNG channel 2 sample (`0xb191e0` / `0xb192ad`), avoiding a duplicate draw in
    /// [`advance_combat`](Self::advance_combat).
    pub fn seed_initial_acquire_scan(
        &mut self,
        unit: HandleId,
        delay_seconds: f32,
    ) -> Result<(), Error> {
        let now = self.timer_game_time().unwrap_or(0.0);
        if let Entry::Unit { record } = self.inner.entry_mut(unit)?
            && let Some(combat) = record.combat.as_mut()
            && combat.weapon.is_some()
        {
            combat.next_acquire_scan_at = Some(now + f64::from(delay_seconds));
            combat.initial_scan_pending = true;
        }
        Ok(())
    }

    /// Native `SetUnitAcquireRange` (`0x4aaf50` -> `0x69c940` -> `0xb22c70`): updates
    /// `Combat::current_acquire` only when the unit has an active weapon and `requested`
    /// is strictly greater than the image-decoded `acquire_range_min` (`50.0` in 1.29.2.9231).
    /// Returns `Ok(true)` if updated, `Ok(false)` on a native no-op.
    pub fn apply_native_acquire_range(
        &mut self,
        unit: HandleId,
        requested: f32,
    ) -> Result<bool, Error> {
        let min_acquire = self
            .combat
            .as_ref()
            .and_then(|r| r.attack_timing)
            .ok_or_else(|| {
                self.inner.error(
                    "SetUnitAcquireRange",
                    Failure::UnitState("attack timing rules must be admitted first"),
                )
            })?
            .acquire_range_min;
        if !requested.is_finite() || requested <= min_acquire {
            return Ok(false);
        }
        match self.inner.entry_mut(unit)? {
            Entry::Unit { record } => {
                if let Some(combat) = record.combat.as_mut()
                    && combat.weapon.is_some()
                {
                    combat.current_acquire = Some(requested);
                    return Ok(true);
                }
                Ok(false)
            }
            Entry::RemovedUnit { .. } => Ok(false),
            _ => Err(self
                .inner
                .error("SetUnitAcquireRange", Failure::WrongFamily)),
        }
    }

    /// Same player, or an effective passive alliance from the caster's owner.
    pub(super) fn is_ally(&self, caster: HandleId, target: HandleId) -> bool {
        let (Ok(caster), Ok(target)) = (self.executed_unit(caster), self.executed_unit(target))
        else {
            return false;
        };
        let (Ok(a), Ok(b)) = (
            self.player_settings(caster.owner),
            self.player_settings(target.owner),
        ) else {
            return false;
        };
        let Some(rules) = self.combat.as_ref() else {
            return false;
        };
        a.identity == b.identity || self.effective_alliance(a, b, rules.passive)
    }

    /// Restores `amount` life, capped at max life.
    pub(super) fn heal_unit(&mut self, target: HandleId, amount: f32) -> Result<(), Error> {
        if let Entry::Unit { record } = self.inner.entry_mut(target)?
            && let Some(vitals) = &mut record.vitals
        {
            vitals.life = (vitals.life + amount).min(vitals.max_life);
        }
        Ok(())
    }

    /// `EVENT_UNIT_SPELL_EFFECT` and `EVENT_PLAYER_UNIT_SPELL_EFFECT` for a caster whose
    /// spell took effect on `target`; `GetSpellTargetUnit` reads the target.
    pub(super) fn queue_spell_effect(
        &mut self,
        caster: HandleId,
        target: Option<HandleId>,
    ) -> Result<(), Error> {
        let subject = EventSubject {
            unit: Some(caster),
            spell_target: target,
            ..EventSubject::default()
        };
        self.queue_ability_event(
            caster,
            "EVENT_UNIT_SPELL_EFFECT",
            "EVENT_PLAYER_UNIT_SPELL_EFFECT",
            subject,
        )
    }

    pub(super) fn prepare_ability_events(
        &mut self,
        caster: HandleId,
        unit_name: &str,
        player_name: &str,
    ) -> Result<Vec<AbilityEvent>, Error> {
        let unit_event = self.source_constant_enumerand(unit_name, "unitevent")?;
        let player_event = self.source_constant_enumerand(player_name, "playerunitevent")?;
        let owner = self.executed_unit(caster)?.owner;
        let mut fired = Vec::new();
        for entry in &self.inner.arena {
            match entry {
                Entry::RegisteredUnitEvent {
                    trigger,
                    unit,
                    unitevent,
                    enumerand,
                } if *unit == caster && *enumerand == unit_event => {
                    fired.push((*trigger, None, Some(*unitevent), None));
                }
                Entry::RegisteredPlayerUnitEvent(r)
                    if r.player == owner && r.enumerand == player_event =>
                {
                    fired.push((r.trigger, r.filter, Some(r.playerunitevent), Some(r.player)));
                }
                _ => {}
            }
        }
        let mut prepared = Vec::new();
        prepared
            .try_reserve_exact(fired.len())
            .map_err(|_| self.inner.error("ability events", Failure::Capacity))?;
        for (trigger, filter, event, player) in fired {
            prepared.push((trigger, self.resolve_event_filter(filter)?, event, player));
        }
        Ok(prepared)
    }
    pub(super) fn commit_ability_events(
        &mut self,
        events: Vec<AbilityEvent>,
        subject: EventSubject,
    ) {
        for (trigger, filter, event, player) in events {
            self.push_reserved_event(trigger, filter, EventSubject { player, ..subject }, event);
        }
    }
    pub(super) fn queue_ability_event(
        &mut self,
        caster: HandleId,
        unit_name: &str,
        player_name: &str,
        subject: EventSubject,
    ) -> Result<(), Error> {
        let events = self.prepare_ability_events(caster, unit_name, player_name)?;
        self.reserve_event_delivery(events.len())?;
        self.commit_ability_events(events, subject);
        Ok(())
    }

    pub fn set_neutral_passive(&mut self, number: i32) {
        if let Some(rules) = &mut self.combat {
            rules.neutral_passive = Some(number);
        }
    }
    pub(crate) fn set_neutral_aggressive(&mut self, number: i32) {
        if let Some(rules) = &mut self.combat {
            rules.neutral_aggressive = Some(number);
        }
    }
    pub(super) fn creep_owner(&self, owner: HandleId, native: &str) -> Result<bool, Error> {
        let aggressive = self
            .combat
            .as_ref()
            .and_then(|r| r.neutral_aggressive)
            .ok_or_else(|| {
                self.inner.error(
                    native,
                    Failure::UnitState("neutral aggressive owner is not admitted"),
                )
            })?;
        Ok(self.player_settings(owner)?.number == aggressive)
    }

    pub(super) fn prepare_unit_combat(&self, d: &Definition) -> Result<Option<Combat>, Error> {
        let Some(input) = &self.combat else {
            return Ok(None);
        };
        let result = || {
            // A unit being created holds no powerup strength and no held passive items.
            Self::derive_hero_combat(
                d,
                self.hero_initial_level().map(|level| (level, level)),
                AttributeBonus::default(),
                &input.rules,
            )?;
            read_combat(d)
        };
        result()
            .map(Some)
            .map_err(|e| self.inner.error(ORDER, Failure::UnitActivity(e)))
    }

    pub(crate) fn hero_combat_bonuses(&self, unit: HandleId) -> Result<HeroBonuses, Error> {
        let record = self.executed_unit(unit)?;
        if let Some(image) = &record.illusion {
            return Ok(image.combat_bonuses);
        }
        let progress = self.hero_initial_level().zip(
            record
                .abilities
                .as_ref()
                .and_then(|abilities| abilities.hero.as_ref())
                .map(|hero| hero.level),
        );
        let rules = &self
            .combat
            .as_ref()
            .ok_or_else(|| {
                self.inner
                    .error("combat", Failure::UnitState("combat missing"))
            })?
            .rules;
        let bonus = self.unit_hero_bonus(unit)?;
        Self::derive_hero_combat(&record.definition, progress, bonus, rules)
            .map_err(|error| self.inner.error("combat", Failure::UnitActivity(error)))
    }

    pub(crate) fn held_combat_bonus(
        natural: &HeroBonuses,
        full: &HeroBonuses,
        held_armor: i32,
    ) -> (f32, f32, f32) {
        (
            (full.damage - natural.damage) + (full.held_damage - natural.held_damage),
            natural.armor,
            (full.armor - natural.armor) + held_armor as f32,
        )
    }

    /// Combat totals for one executed unit, using the same hero and held-item
    /// readers as damage resolution.
    pub fn unit_stat_snapshot(&self, unit: HandleId) -> Result<UnitStatSnapshot, Error> {
        let full_bonus = self.unit_hero_bonus(unit)?;
        let held_armor = full_bonus.armor;
        let prepared = {
            let record = self.executed_unit(unit)?;
            let combat = record.combat.as_ref().ok_or_else(|| {
                self.inner
                    .error("combat", Failure::UnitState("combat missing"))
            })?;
            let defense = *DEFENSE_TYPES.get(combat.defense).ok_or_else(|| {
                self.inner
                    .error("combat", Failure::UnitState("defense type missing"))
            })?;
            let weapon = combat
                .weapon
                .map(|weapon| (weapon.base, weapon.dice, weapon.sides, weapon.attack));
            let hero = record
                .abilities
                .as_ref()
                .and_then(|abilities| abilities.hero.as_ref())
                .map(|hero| (&record.definition, record.permanent_strength, hero.level));
            (combat.armor, defense, weapon, hero)
        };
        let (base_armor, defense, weapon, hero) = prepared;
        let rules = &self
            .combat
            .as_ref()
            .ok_or_else(|| {
                self.inner
                    .error("combat", Failure::UnitState("combat missing"))
            })?
            .rules;
        let (natural, full) = match hero {
            Some((definition, permanent, level)) => {
                let initial = self.hero_initial_level().ok_or_else(|| {
                    self.inner
                        .error("combat", Failure::UnitState("hero rules not admitted"))
                })?;
                let progress = Some((initial, level));
                let natural_bonus = AttributeBonus {
                    strength: permanent,
                    ..AttributeBonus::default()
                };
                let derive = |bonus| {
                    Self::derive_hero_combat(definition, progress, bonus, rules)
                        .map_err(|error| self.inner.error("combat", Failure::UnitActivity(error)))
                };
                (derive(natural_bonus)?, derive(full_bonus)?)
            }
            None => {
                let empty = HeroBonuses {
                    damage: 0.0,
                    held_damage: 0.0,
                    armor: 0.0,
                    speed: 1.0,
                };
                let full = Self::derive_hero_combat(
                    &self.executed_unit(unit)?.definition,
                    None,
                    full_bonus,
                    rules,
                )
                .map_err(|error| self.inner.error("combat", Failure::UnitActivity(error)))?;
                (empty, full)
            }
        };
        let (damage, attack) = match weapon {
            Some((base, dice, sides, attack)) => {
                let dice = dice.max(0);
                let minimum = base.checked_add(dice).ok_or_else(|| {
                    self.inner.error(
                        "combat",
                        Failure::UnitActivity("damage display overflow".into()),
                    )
                })?;
                let span = dice.checked_mul(sides).ok_or_else(|| {
                    self.inner.error(
                        "combat",
                        Failure::UnitActivity("damage display overflow".into()),
                    )
                })?;
                let maximum = base.checked_add(span).ok_or_else(|| {
                    self.inner.error(
                        "combat",
                        Failure::UnitActivity("damage display overflow".into()),
                    )
                })?;
                let (bonus, _, _) = Self::held_combat_bonus(&natural, &full, 0);
                if !natural.damage.is_finite() || !bonus.is_finite() {
                    return Err(self.inner.error(
                        "combat",
                        Failure::UnitActivity("damage bonus is non-finite".into()),
                    ));
                }
                let attack = ATTACK_TYPES.get(attack).copied().ok_or_else(|| {
                    self.inner
                        .error("combat", Failure::UnitState("attack type missing"))
                })?;
                (
                    Some(DamageStat {
                        minimum: minimum.max(0),
                        maximum: maximum.max(0),
                        natural: natural.damage,
                        bonus,
                    }),
                    Some(attack),
                )
            }
            None => (None, None),
        };
        let (_, hero_armor, armor_bonus) = Self::held_combat_bonus(&natural, &full, held_armor);
        let armor_bonus =
            armor_bonus + self.aura_armor_bonus(unit) + self.timed_autocast_armor_bonus(unit);
        let armor = base_armor + hero_armor;
        if !armor.is_finite() || !armor_bonus.is_finite() {
            return Err(self.inner.error(
                "combat",
                Failure::UnitActivity("armor display is non-finite".into()),
            ));
        }
        Ok(UnitStatSnapshot {
            damage,
            armor,
            armor_bonus,
            attack,
            defense,
            attributes: hero
                .map(|(definition, permanent, level)| {
                    self.hero_attribute_stat(unit, definition, permanent, level)
                })
                .transpose()?,
        })
    }

    fn hero_attribute_stat(
        &self,
        unit: HandleId,
        definition: &pcx_sim::world::Definition,
        permanent: i32,
        level: i32,
    ) -> Result<HeroAttributeStat, Error> {
        let fail = |reason: String| self.inner.error("combat", Failure::UnitActivity(reason));
        let initial = self.hero_initial_level().ok_or_else(|| {
            self.inner
                .error("combat", Failure::UnitState("hero rules not admitted"))
        })?;
        let progress = Some((initial, level));
        let full = self.unit_hero_bonus(unit)?;
        let base_bonus = AttributeBonus {
            strength: permanent,
            ..AttributeBonus::default()
        };
        let split = |name: &str| -> Result<(f32, f32), Error> {
            let base = Self::derive_hero_attribute(definition, progress, base_bonus, name)
                .map_err(fail)?;
            let total =
                Self::derive_hero_attribute(definition, progress, full, name).map_err(fail)?;
            let bonus = total - base;
            if !bonus.is_finite() {
                return Err(fail(format!("hero {name} bonus is non-finite")));
            }
            Ok((base, bonus))
        };
        let primary = column(definition, SlkId::UnitBalance, "Primary")
            .map_err(fail)?
            .ok_or_else(|| fail("hero Primary is empty".into()))?;
        let primary = text(primary, "Primary").map_err(fail)?;
        if !matches!(primary, "STR" | "AGI" | "INT") {
            return Err(fail(format!("unsupported hero Primary {primary:?}")));
        }
        let (strength, strength_bonus) = split("STR")?;
        let (agility, agility_bonus) = split("AGI")?;
        let (intelligence, intelligence_bonus) = split("INT")?;
        Ok(HeroAttributeStat {
            primary: primary.to_string(),
            strength,
            agility,
            intelligence,
            strength_bonus,
            agility_bonus,
            intelligence_bonus,
        })
    }

    pub(super) fn combat_attack_order(&self, unit: HandleId) -> Option<i32> {
        let rules = self.combat.as_ref()?;
        let record = self.executed_unit(unit).ok()?;
        let combat = record.combat.as_ref()?;
        if combat.ground_target.is_some() {
            return rules.ground_order;
        }
        (combat.target.is_some() || combat.attack_destination.is_some())
            .then_some(rules.attack_order)
    }

    pub(super) fn combat_script_order(&self, unit: HandleId) -> Option<i32> {
        let order = self.combat_attack_order(unit)?;
        let combat = self.executed_unit(unit).ok()?.combat.as_ref()?;
        if self.native_counter_platform()
            && combat.target.is_some()
            && !combat.target_order_issued
            && combat.attack_destination.is_none()
            && combat.ground_target.is_none()
        {
            // An implicit chase owns motion without publishing a script order.
            Some(0)
        } else {
            Some(order)
        }
    }

    pub(super) fn standard_attack_order(&self, unit: HandleId) -> Option<i32> {
        self.live(unit)?.combat.as_ref()?.weapon?;
        Some(self.combat.as_ref()?.attack_order)
    }

    pub(super) fn is_attack_order(&self, order: i32) -> bool {
        self.combat
            .as_ref()
            .is_some_and(|rules| rules.attack_order == order)
    }

    /// Another order replaces the unit's attack target.
    pub(super) fn clear_combat_target(&mut self, unit: HandleId) {
        self.cancel_mirror_cast(unit);
        self.orb_attack_stopped(unit);
        self.cancel_summon_cast(unit);
        self.forget_holy_cast(unit);
        self.forget_chain_cast(unit);
        self.forget_curse_cast(unit);
        if let Ok(Entry::Unit { record }) = self.inner.entry_mut(unit)
            && let Some(combat) = &mut record.combat
        {
            combat.target = None;
            combat.target_order_issued = false;
            combat.swing = None;
            combat.chase = None;
            combat.attack_destination = None;
            combat.ground_target = None;
            combat.ground_swing = None;
            combat.reaction_ready_at = None;
        }
    }

    pub(super) fn live(&self, unit: HandleId) -> Option<&super::ExecutedUnit> {
        match self.inner.entry(unit).ok()? {
            Entry::Unit { record }
                if record.shown && record.combat.as_ref().is_some_and(|c| !c.dead) =>
            {
                Some(record)
            }
            _ => None,
        }
    }

    pub(super) fn weapon_target(&self, unit: HandleId) -> Option<&super::ExecutedUnit> {
        // Effective protection = explicit `SetUnitInvulnerable` OR an active
        // Divine Shield contribution.
        let shielded = self
            .timer_game_time()
            .is_some_and(|now| self.divine_shield_protects(unit, now));
        self.live(unit).filter(|record| {
            record.invulnerable != Some(true) && !shielded && !self.mirror_protects(unit)
        })
    }

    fn hostile(&self, attacker: &super::ExecutedUnit, target: &super::ExecutedUnit) -> bool {
        self.hostile_owners(attacker.owner, target.owner)
    }

    fn acquisition_candidate(
        &self,
        unit: HandleId,
        owner: HandleId,
        position: [f32; 2],
        acquire: f32,
        id: HandleId,
        vision_gate: Option<(bool, bool)>,
    ) -> Result<Option<(HandleId, f32)>, Error> {
        if id == unit {
            return Ok(None);
        }
        // The range test needs only the unit's record and refuses most candidates, so it runs
        // before the protection and alliance checks. Every check only refuses.
        let Some(other_position) = self.inner.unit_record(id).and_then(|r| r.position) else {
            return Ok(None);
        };
        let dx = (other_position[0] - position[0]).abs();
        let dy = (other_position[1] - position[1]).abs();
        if dx > acquire || dy > acquire {
            return Ok(None);
        }
        let gap = distance(other_position, position);
        if gap > acquire {
            return Ok(None);
        }
        let Some(other) = self.weapon_target(id) else {
            return Ok(None);
        };
        if !self.hostile_owners(owner, other.owner) {
            return Ok(None);
        }
        if let Some((fog, mask)) = vision_gate
            && self.vision_presented(owner, other_position, fog, mask)?
                != Some(VisionState::Visible)
        {
            return Ok(None);
        }
        Ok(Some((id, gap)))
    }

    pub(super) fn hostile_owners(&self, attacker: HandleId, target: HandleId) -> bool {
        let rules = self.combat.as_ref().expect("combat");
        let (Ok(a), Ok(b)) = (self.player_settings(attacker), self.player_settings(target)) else {
            return false;
        };
        if Some(b.number) == rules.neutral_passive || a.identity == b.identity {
            return false;
        }
        !self.effective_alliance(a, b, rules.passive)
    }

    /// `player` treats `owner` as a passive ally, including its own units.
    /// Neutral Passive is not an ally. Same alliance reading as [`Self::hostile_owners`].
    pub(super) fn allied_owners(&self, player: HandleId, owner: HandleId) -> bool {
        let rules = self.combat.as_ref().expect("combat");
        let (Ok(a), Ok(b)) = (self.player_settings(player), self.player_settings(owner)) else {
            return false;
        };
        if a.identity == b.identity {
            return true;
        }
        if Some(b.number) == rules.neutral_passive {
            return false;
        }
        self.effective_alliance(a, b, rules.passive)
    }

    /// How the local player regards `unit`'s owner, for selection circle colours:
    /// its own units and passive allies are friends, Neutral Passive is neutral,
    /// everyone else an enemy (the same alliance rule as [`Self::is_enemy`]).
    pub fn local_relation(&self, unit: HandleId) -> Option<Relation> {
        let rules = self.combat.as_ref()?;
        let Entry::Unit { record } = self.inner.entry(unit).ok()? else {
            return None;
        };
        let owner = self.player_settings(record.owner).ok()?;
        let local = self.local_player_settings()?;
        Some(if owner.identity == local.identity {
            Relation::Friend
        } else if Some(owner.number) == rules.neutral_passive {
            Relation::Neutral
        } else if self.hostile_owners(local.identity, owner.identity) {
            Relation::Enemy
        } else {
            Relation::Friend
        })
    }

    /// Hold Position acquisition: the nearest hostile unit within attack reach (weapon range
    /// plus both collision radii). Acquire range does not apply, and the unit never moves.
    fn hold_position_target(
        &self,
        unit: HandleId,
        range: f32,
        name: &str,
        units: &[(HandleId, bool)],
        vision_gate: Option<(bool, bool)>,
    ) -> Result<Option<HandleId>, Error> {
        let Some(attacker) = self.live(unit) else {
            return Ok(None);
        };
        let Some(position) = attacker.position else {
            return Ok(None);
        };
        let own_radius = self.unit_collision_radius(unit, name)?;
        let mut nearest: Option<(HandleId, f32)> = None;
        for &(id, _) in units {
            if id == unit {
                continue;
            }
            let Some(other) = self.weapon_target(id) else {
                continue;
            };
            let Some(other_position) = other.position else {
                continue;
            };
            if !self.hostile(attacker, other) {
                continue;
            }
            if let Some((fog, mask)) = vision_gate
                && self.vision_presented(attacker.owner, other_position, fog, mask)?
                    != Some(VisionState::Visible)
            {
                continue;
            }
            let gap = distance(position, other_position);
            if gap > range + own_radius + self.unit_collision_radius(id, name)? {
                continue;
            }
            if nearest.is_none_or(|(_, best)| gap < best) {
                nearest = Some((id, gap));
            }
        }
        Ok(nearest.map(|(id, _)| id))
    }

    /// `IsUnitEnemy(unit, player)`: `player` treats the unit's owner as an enemy under the combat
    /// rules' alliance reading (the owner itself, passive allies and Neutral Passive are not).
    /// A recreation reading: the shipped Human05 asks it of every unit coming near a tower,
    /// including Neutral Passive ones, for a trigger meant to answer only for the undead.
    pub(super) fn is_unit_enemy_native(&self, args: &[Value]) -> Result<Value, Error> {
        const NAME: &str = "IsUnitEnemy";
        Self::contract(
            &self.inner,
            NAME,
            &["unit", "player"],
            "boolean",
            true,
            Some("unit"),
        )?;
        let natives = self.inner.program.natives();
        if natives.get(NAME).map(|n| &n.source) != natives.get("CreateUnit").map(|n| &n.source) {
            return Err(self.inner.error(NAME, Failure::Source));
        }
        let [Value::Handle(unit), Value::Handle(player)] = args else {
            return Err(self.inner.error(NAME, Failure::Signature));
        };
        let owner = self.executed_unit(*unit)?.owner;
        Ok(Value::Bool(self.hostile_owners(*player, owner)))
    }

    /// `IsUnitAlly(unit, player)`: `player` treats the unit's owner as a passive ally,
    /// including that player's own units. Neutral Passive is not an ally.
    pub(super) fn is_unit_ally_native(&self, args: &[Value]) -> Result<Value, Error> {
        const NAME: &str = "IsUnitAlly";
        Self::contract(
            &self.inner,
            NAME,
            &["unit", "player"],
            "boolean",
            true,
            Some("unit"),
        )?;
        let natives = self.inner.program.natives();
        if natives.get(NAME).map(|n| &n.source) != natives.get("CreateUnit").map(|n| &n.source) {
            return Err(self.inner.error(NAME, Failure::Source));
        }
        let [Value::Handle(unit), Value::Handle(player)] = args else {
            return Err(self.inner.error(NAME, Failure::Signature));
        };
        let owner = self.executed_unit(*unit)?.owner;
        Ok(Value::Bool(self.allied_owners(*player, owner)))
    }

    /// Whether `attacker`'s owner treats `target` as hostile under the combat rules.
    pub fn is_enemy(&self, attacker: HandleId, target: HandleId) -> bool {
        match (self.live(attacker), self.live(target)) {
            (Some(a), Some(b)) => self.combat.is_some() && self.hostile(a, b),
            _ => false,
        }
    }

    /// Whether `order` is the registered cargo `load` order (`0xd004e`).
    fn cargo_load_order(&self, order: i32) -> bool {
        self.order_registry
            .as_ref()
            .and_then(|registry| registry.id(CARGO_LOAD))
            == Some(order)
    }

    /// `IssueTargetOrder(unit, "load", target)`. Only a cargo-load class ability (`Aloa`
    /// family, getter `0xb4b840`) answers order `0xd004e`; `0x6a19a0` returns `0xdd` for a unit
    /// with no ability that answers it, and `0x49b060` then issues nothing and returns false.
    /// A unit that has such an ability refuses: the load itself is not decoded.
    fn order_cargo_load(&self, caster: HandleId, target: &Value) -> Result<Value, Error> {
        let mut claimed = false;
        let Some(abilities) = self.executed_unit(caster)?.abilities.as_ref() else {
            return Ok(Value::Bool(false));
        };
        for (alias, level) in abilities.levels() {
            if level <= 0 {
                continue;
            }
            let orders = self.hero_ability_profiles(alias, "Order").map_err(|why| {
                self.inner
                    .error(ORDER, Failure::UnitActivity(format!("cargo load: {why}")))
            })?;
            claimed |= orders.iter().any(|name| name == CARGO_LOAD);
        }
        if !claimed {
            return Ok(Value::Bool(false));
        }
        Err(self.inner.error(
            ORDER,
            Failure::UnitActivity(format!(
                "cargo load by a cargo-load ability is not decoded: unit={caster:?} target={target:?}"
            )),
        ))
    }

    pub(super) fn combat_native(
        &mut self,
        name: &str,
        args: &[Value],
    ) -> Option<Result<Value, Error>> {
        let rules = self.combat.as_ref()?;
        if !matches!(name, ORDER | ORDER_BY_ID | KILL) {
            return None;
        }
        self.inner.program.natives().get(name)?;
        let attack_order = rules.attack_order;
        let holy_light_order = self.holy_light_order();
        Some((|| {
            if name == KILL {
                return match args {
                    [Value::Null] => Ok(Value::Null),
                    [Value::Handle(unit)] => {
                        if matches!(self.inner.entry(*unit)?, Entry::Unit { .. }) {
                            self.require_construction_loss_frontier(*unit)?;
                            self.kill_unit(*unit, None)?;
                        }
                        Ok(Value::Null)
                    }
                    _ => Err(self.inner.error(name, Failure::Signature)),
                };
            }
            let [unit, order, target] = args else {
                return Err(self.inner.error(name, Failure::Signature));
            };
            let order = match (name, order) {
                (ORDER, Value::Str(s)) => self.order_registry.as_ref().and_then(|r| r.id(s)),
                (ORDER_BY_ID, Value::Int(id)) => Some(*id),
                _ => return Err(self.inner.error(name, Failure::Signature)),
            };
            if order.is_some() && order == holy_light_order {
                let (Value::Handle(unit), Value::Handle(target)) = (unit, target) else {
                    return Ok(Value::Bool(false));
                };
                return Ok(Value::Bool(self.order_holy_light(*unit, *target)?));
            }
            if let Some(id) = order
                && self.chain_order_claimed(id)
            {
                let (Value::Handle(unit), Value::Handle(target)) = (unit, target) else {
                    return Ok(Value::Bool(false));
                };
                return Ok(Value::Bool(self.order_chain_lightning(*unit, *target, id)?));
            }
            if let Some(id) = order
                && self.curse_order_claimed(id)
            {
                let (Value::Handle(unit), Value::Handle(target)) = (unit, target) else {
                    return Ok(Value::Bool(false));
                };
                return Ok(Value::Bool(self.order_curse(*unit, *target, id)?));
            }
            if order != Some(attack_order) {
                // An order aimed at nothing, or at a unit already removed, issues nothing (the
                // shipped Human04 farm trigger orders `repair` on its removed opening town hall).
                let aimless = match target {
                    Value::Null => true,
                    Value::Handle(id) => {
                        matches!(self.inner.entry(*id)?, Entry::RemovedUnit { .. })
                    }
                    _ => false,
                };
                if aimless {
                    return Ok(Value::Bool(false));
                }
                if let (Some(id), Value::Handle(caster)) = (order, unit)
                    && self.cargo_load_order(id)
                {
                    return self.order_cargo_load(*caster, target);
                }
                if let (Value::Str(text), Value::Handle(caster), Value::Handle(mine)) =
                    (&args[1], unit, target)
                    && text == super::entangle::INSTANT_ORDER
                {
                    return Ok(Value::Bool(self.order_entangle_instant(*caster, *mine)?));
                }
                if let (Value::Str(text), Value::Handle(caster), Value::Handle(tree)) =
                    (&args[1], unit, target)
                    && text == SENTINEL_ORDER
                {
                    return Ok(Value::Bool(self.order_sentinel(*caster, *tree)?));
                }
                if let (Value::Str(text), Value::Handle(caster), Value::Handle(dest)) =
                    (&args[1], unit, target)
                    && text == super::mass_teleport::ORDER
                {
                    return Ok(Value::Bool(self.order_mass_teleport(*caster, *dest)?));
                }
                if let (Value::Str(text), Value::Handle(caster), Value::Handle(victim)) =
                    (&args[1], unit, target)
                    && text == super::mana_burn::ORDER
                {
                    return Ok(Value::Bool(self.order_mana_burn(*caster, *victim)?));
                }
                let detail = match &args[1] {
                    Value::Str(text) if text == super::entangle::TIMED_ORDER => {
                        "the timed entangle stage (Cast1) is not decoded (entangle-mine-conversion.md)"
                    }
                    _ => "only the attack target order is supported",
                };
                return Err(self.inner.error(
                    name,
                    Failure::UnitActivity(format!(
                        "{detail}: unit={unit:?} order={:?} target={target:?}",
                        args[1]
                    )),
                ));
            }
            let (Value::Handle(unit), Value::Handle(target)) = (unit, target) else {
                return Ok(Value::Bool(false));
            };
            let (unit, target) = (*unit, *target);
            if self.live(unit).is_some_and(|record| {
                record.paused_since.is_some() || record.construction.is_some()
            }) {
                return Ok(Value::Bool(false));
            }
            let can_attack = self
                .live(unit)
                .and_then(|u| u.combat.as_ref()?.weapon)
                .is_some();
            if !can_attack || self.weapon_target(target).is_none() || unit == target {
                return Ok(Value::Bool(false));
            }
            self.interrupt_unit_construction(unit)?;
            self.unit_ordered(unit);
            self.cancel_inventory_order(unit);
            self.clear_combat_target(unit);
            if let Entry::Unit { record } = self.inner.entry_mut(unit)? {
                let combat = record.combat.as_mut().expect("live combat");
                combat.target = Some(target);
                combat.target_order_issued = true;
                combat.reaction_ready_at = None;
                if let Some(activity) = &mut record.activity {
                    activity.release_hold();
                }
            }
            self.record_combat(|h| {
                Some(CombatTraceEvent::Ordered {
                    source: h.combat_actor(unit)?,
                    target: h.combat_actor(target)?,
                    clock: h.timer_game_time(),
                })
            });
            Ok(Value::Bool(true))
        })())
    }

    /// Kill a live unit: stop it, free its occupancy, play death, queue events.
    /// Hidden units count as live providers until killed and are killed by this
    /// path: eligibility checks combat death only and never reuses the visible
    /// combat-targeting filter (`weapon_target`/`live`), per the qualified
    /// hidden-unit observation.
    pub(super) fn prepare_unit_loss_finances(
        &mut self,
        unit: HandleId,
    ) -> Result<PreparedUnitLoss, Error> {
        let training = self.prepare_training_death(unit)?;
        let construction = self.prepare_internal_construction_loss(
            unit,
            training.as_ref().and_then(|plan| plan.credit()),
        )?;
        Ok(PreparedUnitLoss {
            training,
            construction,
        })
    }

    pub(crate) fn kill_unit(
        &mut self,
        unit: HandleId,
        killer: Option<HandleId>,
    ) -> Result<(), Error> {
        let eligible = self
            .executed_unit(unit)
            .ok()
            .is_some_and(|record| record.combat.as_ref().is_some_and(|combat| !combat.dead));
        if !eligible {
            return Ok(());
        }
        let prepared = self.prepare_unit_loss_finances(unit)?;
        self.kill_unit_prepared(unit, killer, prepared)
    }

    pub(super) fn kill_unit_prepared(
        &mut self,
        unit: HandleId,
        killer: Option<HandleId>,
        prepared: PreparedUnitLoss,
    ) -> Result<(), Error> {
        let name = "unit death";
        let PreparedUnitLoss {
            training,
            construction,
        } = prepared;
        let upgrade_animation = training
            .as_ref()
            .and_then(|plan| plan.upgraded_death_animation());
        self.restore_linked_mine_on_death(unit)?;
        let Some(record) = self
            .executed_unit(unit)
            .ok()
            .filter(|record| record.combat.as_ref().is_some_and(|combat| !combat.dead))
        else {
            return Ok(());
        };
        self.require_morph_interruption(unit, "unit death")?;
        self.require_black_arrow_unmarked(unit)?;
        let reincarnation = self.plan_reincarnation(unit)?;
        let mut decay = training
            .as_ref()
            .and_then(|plan| plan.upgraded_decay())
            .unwrap_or_else(|| record.decay.clone());
        if let Some(state) = &mut decay {
            state
                .begin(self.timer_game_time().unwrap_or(0.))
                .map_err(|e| self.inner.error(name, Failure::UnitAnimation(e)))?;
        }
        let owner = record.owner;
        let experience = self.plan_hero_kill_experience(unit, killer)?;
        self.forget_morph_unit(unit);
        self.forget_curse_unit(unit);
        self.forget_orb_unit(unit);
        self.forget_aura_unit(unit)?;
        self.forget_purge_unit(unit)?;
        self.forget_mirror_unit(unit);
        let now = self.timer_game_time().unwrap_or(0.0);
        if let Some(plan) = reincarnation {
            self.commit_reincarnation(unit, plan)?;
        }
        self.forget_inventory_unit(unit, false)?;
        self.forget_unit_guard(unit);
        self.steer_unit(unit, None, name)?;
        if let Some(placement) = &mut self.unit_placement {
            placement.hide(unit).map_err(|e| {
                self.inner
                    .error(name, Failure::UnitPlacement(e.to_string()))
            })?;
        }
        if let Some(training) = training {
            self.commit_training_death(training);
        }
        self.forget_hidden_unit_ranges(unit);
        self.forget_unit_activity(unit);
        self.wake_natural_sleep(unit);
        // Candidate explosion sequence: the source name is not verified (see unit_explosion_host).
        let exploded = self.unit_exploded(unit) == Some(true);
        let mut exploded_presented = false;
        if let Entry::Unit { record } = self.inner.entry_mut(unit)? {
            let record = &mut **record;
            let combat = record.combat.as_mut().expect("live combat");
            combat.dead = true;
            record.decay = decay;
            combat.attack_destination = None;
            combat.target = None;
            combat.target_order_issued = false;
            combat.swing = None;
            combat.reaction_ready_at = None;
            if let Some(vitals) = &mut record.vitals {
                vitals.life = 0.0;
            }
            if let Some(prepared) = upgrade_animation {
                exploded_presented = prepared;
            } else if let Some(animation) = &mut record.animation {
                exploded_presented = exploded && animation.has_sequence("death explode");
                let sequence = if exploded_presented {
                    "death explode"
                } else {
                    "death"
                };
                let selected = if !exploded_presented && let Some(decay) = &record.decay {
                    animation.select_for_duration(sequence, now, decay.death)
                } else {
                    animation.select_engine(sequence, now, None)
                };
                selected.map_err(|e| self.inner.error(name, Failure::UnitAnimation(e)))?;
            }
        }
        if let Some(blight) = &mut self.initial_blight {
            blight.remove_growth(unit);
        }
        self.forget_construction_unit(unit, construction)?;
        if exploded && !exploded_presented {
            self.note_unrendered_explosion(unit);
        }
        for (hero, xp) in experience {
            self.assign_hero_experience(hero, xp, false)?;
        }
        let rules = self.combat.as_ref().expect("combat");
        let (player_death, unit_death, death_event) =
            (rules.player_death, rules.unit_death, rules.death_event);
        let subject = EventSubject {
            unit: Some(unit),
            source: killer,
            ..EventSubject::default()
        };
        let mut fired = Vec::new();
        for entry in &self.inner.arena {
            match entry {
                Entry::RegisteredPlayerUnitEvent(r)
                    if r.player == owner && r.enumerand == player_death =>
                {
                    fired.push((r.trigger, r.filter, Some(r.playerunitevent), Some(r.player)));
                }
                Entry::RegisteredUnitEvent {
                    trigger,
                    unit: u,
                    unitevent,
                    enumerand,
                } if *u == unit && *enumerand == unit_death => {
                    fired.push((*trigger, None, Some(*unitevent), None));
                }
                Entry::RegisteredDeathEvent(r) if r.widget == unit => {
                    fired.push((r.trigger, None, death_event, None));
                }
                _ => {}
            }
        }
        for (trigger, filter, event, player) in fired {
            self.queue_event(trigger, filter, EventSubject { player, ..subject }, event)?;
        }
        Ok(())
    }

    /// Lethal or partial life loss from any damage source. Kills name `source`
    /// as killer but a generic source does not start a combat retreat.
    pub(crate) fn damage_unit(
        &mut self,
        source: HandleId,
        target: HandleId,
        damage: f32,
    ) -> Result<(), Error> {
        self.apply_damage(source, target, damage, false)
    }

    #[cfg(test)]
    pub(crate) fn test_advance_combat(&mut self) -> Result<(), Error> {
        self.advance_combat()
    }

    #[cfg(test)]
    pub(crate) fn test_missile_count(&self) -> usize {
        self.combat.as_ref().expect("combat").missiles.len()
    }

    #[cfg(test)]
    pub(crate) fn test_swing(&self, unit: HandleId) -> Option<(HandleId, f64)> {
        self.executed_unit(unit).ok()?.combat.as_ref()?.swing
    }

    #[cfg(test)]
    pub(crate) fn test_weapon_missile_speed(&mut self, unit: HandleId, speed: MissileSpeed) {
        let Entry::Unit { record } = self.inner.entry_mut(unit).unwrap() else {
            panic!("unit");
        };
        record
            .combat
            .as_mut()
            .unwrap()
            .weapon
            .as_mut()
            .unwrap()
            .missile_speed = speed;
    }

    #[cfg(test)]
    pub(crate) fn test_illusion_dealt_factor(&mut self, unit: HandleId, factor: f32) {
        let Entry::Unit { record } = self.inner.entry_mut(unit).unwrap() else {
            panic!("unit");
        };
        record.illusion.as_mut().unwrap().dealt_factor = factor;
    }

    #[cfg(test)]
    pub(crate) fn test_queue_missile(
        &mut self,
        source: HandleId,
        target: HandleId,
        damage: f32,
        impact_at: f64,
    ) {
        self.combat
            .as_mut()
            .expect("combat")
            .missiles
            .push(Missile {
                source,
                target,
                impact_at,
                damage,
                orb: None,
            });
    }

    /// A landed melee hit or missile impact. This is the incoming combat damage
    /// that the ordinary campaign flee leaf observes.
    #[cfg(test)]
    pub(crate) fn combat_damage_unit(
        &mut self,
        source: HandleId,
        target: HandleId,
        damage: f32,
    ) -> Result<(), Error> {
        self.apply_damage(source, target, damage, true)
    }

    pub(super) fn apply_damage(
        &mut self,
        source: HandleId,
        target: HandleId,
        damage: f32,
        combat_hit: bool,
    ) -> Result<(), Error> {
        self.apply_damage_outcome(source, target, damage, combat_hit)
            .map_err(|failure| *failure.error)
    }

    fn apply_damage_outcome(
        &mut self,
        source: HandleId,
        target: HandleId,
        damage: f32,
        combat_hit: bool,
    ) -> Result<(), DamageFailure> {
        let mut applied = false;
        self.apply_damage_with_retreat(source, target, damage, combat_hit, &mut applied)
            .map_err(|error| DamageFailure {
                error: Box::new(error),
                applied,
            })
    }

    /// Runs the orb armed at launch against the target a missile reaches: the corruption
    /// penalty first, with the impact damage recomputed against the lowered armor, then the
    /// fire splash. A target that can no longer be hit takes no orb effect.
    fn orb_impact(&mut self, missile: &mut Missile) -> Result<(), Error> {
        let Some(armed) = missile.orb.take() else {
            return Ok(());
        };
        if self.weapon_target(missile.target).is_none() {
            return Ok(());
        }
        self.orb_debuff(&armed.orb, missile.source, missile.target)?;
        if Self::orb_corrupts(&armed.orb) {
            let (armor, defense) = self.victim_armor(missile.target)?;
            missile.damage = self.armored_damage(armed.base, armed.weapon, armor, defense);
        }
        self.orb_splash(&armed.orb, missile.source, missile.target)
    }

    /// Prepare a retreat before any damage mutation. A refusal propagates with
    /// its source context; only a qualified non-eligible hit declines silently.
    fn campaign_flee_retreat(
        &self,
        source: HandleId,
        target: HandleId,
        resulting_life: f32,
    ) -> Result<Option<super::unit_activity::PreparedSteer>, Error> {
        let Some(destination) =
            self.campaign_flee_damage_decision(source, target, Some(resulting_life))?
        else {
            return Ok(None);
        };
        self.prepare_campaign_flee(target, destination)
    }

    fn apply_damage_with_retreat(
        &mut self,
        source: HandleId,
        target: HandleId,
        damage: f32,
        combat_hit: bool,
        applied: &mut bool,
    ) -> Result<(), Error> {
        if self.weapon_target(target).is_none() {
            return Ok(());
        }
        let damage = self.mirror_damage(source, target, damage)?;
        let record = self.weapon_target(target).expect("validated target");
        let retreat = if combat_hit && damage > 0.0 {
            let life = record.vitals.map(|v| v.life).unwrap_or(0.0) - damage;
            if life > 0.0 {
                self.campaign_flee_retreat(source, target, life)?
            } else {
                None
            }
        } else {
            None
        };
        self.apply_damage_commit(source, target, damage, retreat, applied)
    }

    fn apply_damage_commit(
        &mut self,
        source: HandleId,
        target: HandleId,
        damage: f32,
        retreat: Option<super::unit_activity::PreparedSteer>,
        applied: &mut bool,
    ) -> Result<(), Error> {
        let Some(record) = self.weapon_target(target) else {
            return Ok(());
        };
        let life_before = record.vitals.map(|v| v.life);
        let life = life_before.unwrap_or(0.0) - damage;
        let loss = if life <= 0. {
            Some(self.prepare_unit_loss_finances(target)?)
        } else {
            None
        };
        if damage > 0.0 {
            self.wake_natural_sleep(target);
        }
        self.record_combat(|h| {
            Some(CombatTraceEvent::Damage {
                source: h.combat_actor(source)?,
                target: h.combat_actor(target)?,
                damage,
                life_before,
                clock: h.timer_game_time(),
            })
        });
        if let Some(loss) = loss {
            self.kill_unit_prepared(target, Some(source), loss)?;
            if damage > 0. {
                *applied = true;
            }
            return Ok(());
        }
        if let Entry::Unit { record } = self.inner.entry_mut(target)? {
            let record = &mut **record;
            if let Some(vitals) = &mut record.vitals {
                if life < vitals.life
                    && let Some(site) = &mut record.construction
                {
                    site.note_damage();
                }
                vitals.life = life;
            }
        }
        if damage > 0.0 {
            *applied = true;
        }
        if let Some(prepared) = retreat {
            self.commit_campaign_flee(target, prepared)?;
        }
        Ok(())
    }

    /// The damage after the victim's armor, and the roll before it.
    pub(crate) fn roll_damage(
        &mut self,
        source: HandleId,
        weapon: Weapon,
        target: HandleId,
    ) -> Result<(f32, f32), Error> {
        // Hero armor derives from agility; held armor points are a separate item bonus.
        let (armor, defense) = self.victim_armor(target)?;
        let base = self.roll_base_damage(source, weapon)?;
        Ok((self.armored_damage(base, weapon, armor, defense), base))
    }

    /// The dice roll plus the attacker's flat bonuses, before any victim's armor.
    pub(super) fn roll_base_damage(
        &mut self,
        source: HandleId,
        weapon: Weapon,
    ) -> Result<f32, Error> {
        let bonuses = self.hero_combat_bonuses(source)?;
        let primary_damage =
            bonuses.damage + bonuses.held_damage + self.aura_damage_bonus(source, &weapon)?;
        let mut roll = weapon.base;
        for _ in 0..weapon.dice.max(0) {
            // The display path below already refuses overflowing spans with
            // checked arithmetic; the live roll must not panic in debug or
            // wrap in release on the same magnitudes.
            roll = roll
                .checked_add(self.draw_random_integer(1, weapon.sides.max(1), "combat damage")?)
                .ok_or_else(|| {
                    self.inner.error(
                        "combat damage",
                        Failure::UnitActivity("damage roll overflow".into()),
                    )
                })?;
        }
        let base = roll as f32;
        let frac = self.timed_autocast_damage_fraction(source);
        Ok(base + base * frac + primary_damage)
    }

    /// The victim's armor (with hero and held bonuses) and defense type.
    pub(crate) fn victim_armor(&self, target: HandleId) -> Result<(f32, usize), Error> {
        let combat = self.executed_unit(target)?.combat.as_ref().ok_or_else(|| {
            self.inner
                .error("combat damage", Failure::UnitState("combat missing"))
        })?;
        let armor = combat.armor
            + self.hero_combat_bonuses(target)?.armor
            + self.held_armor_bonus(target)? as f32
            + self.aura_armor_bonus(target)
            + self.timed_autocast_armor_bonus(target)
            - self.orb_armor_penalty(target);
        Ok((armor, combat.defense))
    }

    /// `amount` scaled by the damage-bonus entry of the named attack type against `defense`.
    /// `None` when the selected table has no such attack type.
    pub(super) fn attack_type_damage(
        &self,
        attack: &str,
        amount: f32,
        defense: usize,
    ) -> Option<f32> {
        let rules = &self.combat.as_ref()?.rules;
        let index = ATTACK_TYPES
            .iter()
            .position(|name| name.eq_ignore_ascii_case(attack))?;
        Some(amount * rules.damage_bonus[index][defense])
    }

    pub(super) fn armored_damage(
        &self,
        base: f32,
        weapon: Weapon,
        armor: f32,
        defense: usize,
    ) -> f32 {
        let rules = &self.combat.as_ref().expect("combat").rules;
        let factor = rules.armor_factor;
        let armor_scale = if armor >= 0.0 {
            1.0 - armor * factor / (1.0 + armor * factor)
        } else {
            2.0 - (1.0 - factor).powf(-armor)
        };
        base * rules.damage_bonus[weapon.attack][defense] * armor_scale
    }

    /// One combat step at the current game time, in unit handle order.
    #[cfg_attr(
        feature = "profile-cpu",
        tracing::instrument(skip_all, target = "pcx_cpu", name = "simulation.combat")
    )]
    pub(super) fn resolve_missile_speed(&self, speed: MissileSpeed) -> MissileSpeed {
        match speed {
            MissileSpeed::Absent => self
                .combat
                .as_ref()
                .and_then(|c| c.attack_timing)
                .map_or(MissileSpeed::Absent, |t| {
                    MissileSpeed::Travel(t.default_missile_speed)
                }),
            other => other,
        }
    }

    pub(super) fn advance_combat(&mut self) -> Result<(), Error> {
        let name = "combat";
        if self.combat.is_none() {
            return Ok(());
        }
        let now = self
            .timer_game_time()
            .ok_or_else(|| self.inner.error(name, Failure::UnitState("clock missing")))?;
        self.project_assault_orders()?;
        self.prune_campaign_flee_motion();
        let missiles = std::mem::take(&mut self.combat.as_mut().expect("combat").missiles);
        let (due, pending): (Vec<_>, Vec<_>) =
            missiles.into_iter().partition(|m| m.impact_at <= now);
        self.combat.as_mut().expect("combat").missiles = pending;
        let mut due = due.into_iter();
        while let Some(mut missile) = due.next() {
            let impact = self.orb_impact(&mut missile).and_then(|()| {
                let damage = self.mirror_damage(missile.source, missile.target, missile.damage)?;
                self.life_steal_hit(missile.source, missile.target, damage)
            });
            if let Err(error) = impact {
                // The orb or life-steal effect may have partly run, so this missile is not replayed.
                let combat = self.combat.as_mut().expect("combat");
                let mut restore = Vec::with_capacity(due.len() + combat.missiles.len());
                restore.extend(due);
                restore.append(&mut combat.missiles);
                combat.missiles = restore;
                return Err(error);
            }
            if let Err(failure) =
                self.apply_damage_outcome(missile.source, missile.target, missile.damage, true)
            {
                let combat = self.combat.as_mut().expect("combat");
                let mut restore = Vec::with_capacity(
                    due.len() + combat.missiles.len() + usize::from(!failure.applied),
                );
                if !failure.applied {
                    restore.push(missile);
                }
                restore.extend(due);
                restore.append(&mut combat.missiles);
                combat.missiles = restore;
                return Err(*failure.error);
            }
        }
        self.advance_ground_missiles(now)?;
        self.advance_morph(now)?;
        self.advance_mirror_image(now)?;
        self.advance_holy_light(now)?;
        self.advance_chain_lightning(now)?;
        self.advance_curses(now)?;
        self.advance_orbs(now)?;
        self.advance_auras(now)?;
        self.advance_purges(now)?;
        self.advance_reincarnations(now)?;
        self.advance_unit_expirations(now)?;
        self.advance_summoning(now)?;
        self.advance_immolation(now)?;
        self.advance_mana_burn(now)?;
        self.advance_mass_teleport(now)?;
        // Callbacks are queued, not executed here; later deaths still require live target checks.
        let workers = self.construction_site_workers();
        let units: Vec<_> = self
            .executed_units()
            .map(|(id, unit)| {
                let eligible =
                    self.combat_eligible(id, unit, |worker| workers.binary_search(&worker).is_ok());
                (id, eligible)
            })
            .collect();
        // A missing ledger refuses only a new acquisition. Missiles, expirations,
        // casts, and units that keep an existing target still advance this tick.
        let mut acquisition_refusal: Option<&'static str> = None;
        for &(unit, attacks) in &units {
            if !attacks {
                continue;
            }
            if let Some(point) = self
                .live(unit)
                .and_then(|record| record.combat.as_ref()?.ground_target)
            {
                self.advance_ground_attack(unit, point, now)?;
                continue;
            }
            if self.captain_route_owned(unit) || self.harvest_owns_unit(unit) {
                continue;
            }
            let has_valid_target = self
                .live(unit)
                .and_then(|record| record.combat.as_ref()?.target)
                .is_some_and(|target| self.weapon_target(target).is_some());
            let guard = self.guard_combat_step(unit, now, has_valid_target)?;
            if guard.skip_acquisition {
                if guard.motion_replaced && self.campaign_flee_motion_owns(unit) {
                    self.forget_campaign_flee(unit);
                }
                continue;
            }
            if self.campaign_flee_motion_owns(unit) {
                let moving = self
                    .live(unit)
                    .and_then(|record| record.activity.as_ref())
                    .is_some_and(|activity| activity.moving());
                if moving {
                    continue;
                }
                self.forget_campaign_flee(unit);
            }
            let Some(record) = self.live(unit) else {
                continue;
            };
            let combat = record.combat.as_ref().expect("live combat");
            let Some(weapon) = combat.weapon else {
                if !record.activity.as_ref().is_some_and(|a| a.moving())
                    && let Entry::Unit { record } = self.inner.entry_mut(unit)?
                {
                    record.combat.as_mut().expect("combat").attack_destination = None;
                }
                continue;
            };
            let Some(position) = record.position else {
                continue;
            };
            let idle = !record
                .activity
                .as_ref()
                .is_some_and(|a| a.moving() || a.following());
            let movable = record.activity.as_ref().is_none_or(|a| a.movable());
            let held = record.activity.as_ref().is_some_and(|a| a.held());
            // Native 0xb20dc0..0xb20e15 + 0x67eca0: effective acquire range is current_acquire
            // (+0x248), clamped down to weapon.range whenever !CanMove(1, 0). CanMove is false
            // without a CAbilityMove ([unit+0x3f8] == 0, an immobile movement class); the
            // CAbilityMove disable/lock counters (0xb66f25, 0xb66fad) are not modelled here.
            let base_acquire = combat.current_acquire.unwrap_or(weapon.acquire);
            let effective_acquire = if movable {
                base_acquire
            } else {
                base_acquire.min(weapon.range)
            };
            let destination = combat.attack_destination;
            let previous_target = combat.target;
            let owner = record.owner;
            let next_acquire_scan_at = combat.next_acquire_scan_at;
            let initial_scan_pending = combat.initial_scan_pending;
            let resume = previous_target.is_some()
                || record
                    .activity
                    .as_ref()
                    .and_then(|a| a.destination())
                    .is_some_and(|p| Some(p) != destination);
            let mut target = previous_target.filter(|t| self.weapon_target(*t).is_some());
            let timing = self.combat.as_ref().and_then(|r| r.attack_timing);
            let startup_draws_ch2 = self.startup_random_policies().is_some();
            let scan_due = if let Some(timing) = timing {
                match next_acquire_scan_at {
                    None if startup_draws_ch2 => {
                        // Startup RNG already owns channel 2 draws (`on_unit_created_startup_random`);
                        // do not double-draw here. Schedule the fixed period to avoid scanning every tick.
                        let period = if target.is_some() {
                            timing.engaged_scan_period
                        } else {
                            timing.idle_scan_period
                        };
                        if let Entry::Unit { record } = self.inner.entry_mut(unit)? {
                            let combat = record.combat.as_mut().expect("combat");
                            combat.initial_scan_pending = false;
                            combat.next_acquire_scan_at = Some(now + f64::from(period));
                        }
                        true
                    }
                    None => {
                        // Native 0xb191e0 / 0xb192ad: initial 0xd01c1 delay = idle_scan_period * SecondaryReal(ch=2).
                        let draw =
                            self.draw_random_secondary_real(timing.initial_scan_channel, name)?;
                        let delay = f32::from_bits(
                            real::mul(timing.idle_scan_period.to_bits(), draw.to_bits()).map_err(
                                |e| self.inner.error(name, Failure::UnitActivity(e.to_string())),
                            )?,
                        );
                        let due = now + f64::from(delay);
                        if let Entry::Unit { record } = self.inner.entry_mut(unit)? {
                            let combat = record.combat.as_mut().expect("combat");
                            combat.next_acquire_scan_at = Some(due);
                            combat.initial_scan_pending = true;
                        }
                        now >= due
                    }
                    Some(due) if now >= due => {
                        // Native 0xb1c51a..0xb1c564: clear 0x2000 and reschedule fixed idle/engaged period.
                        let period = if target.is_some() {
                            timing.engaged_scan_period
                        } else {
                            timing.idle_scan_period
                        };
                        if let Entry::Unit { record } = self.inner.entry_mut(unit)? {
                            let combat = record.combat.as_mut().expect("combat");
                            combat.initial_scan_pending = false;
                            combat.next_acquire_scan_at = Some(now + f64::from(period));
                        }
                        true
                    }
                    Some(_) => false,
                }
            } else {
                true
            };
            let searching = scan_due
                && target.is_none()
                && (idle || destination.is_some())
                && (held || effective_acquire > 0.0);
            let vision_gate = if searching {
                match self.vision_capability() {
                    VisionCapability::Unadmitted => None,
                    VisionCapability::Unavailable(reason) => {
                        acquisition_refusal = Some(reason);
                        continue;
                    }
                    VisionCapability::Ready { fog, mask } => Some((fog, mask)),
                }
            } else {
                None
            };
            if scan_due && target.is_none() && (idle || destination.is_some()) {
                #[cfg(feature = "profile-cpu")]
                let _acquisition =
                    tracing::info_span!(target: "pcx_cpu", "combat.acquisition").entered();
                if held {
                    target =
                        self.hold_position_target(unit, weapon.range, name, &units, vision_gate)?;
                } else if effective_acquire > 0.0 {
                    let mut candidates = Vec::new();
                    for &(id, _) in &units {
                        if let Some(candidate) = self.acquisition_candidate(
                            unit,
                            owner,
                            position,
                            effective_acquire,
                            id,
                            vision_gate,
                        )? {
                            candidates.push(candidate);
                        }
                    }
                    if let Some(target_heroes) = self.campaign_target_heroes(unit) {
                        target = self
                            .campaign_acquisition(target_heroes, candidates)
                            .map_err(|reason| {
                                self.inner.error(
                                    name,
                                    Failure::UnitActivity(format!(
                                        "campaign targeting for unit {unit:?}: {reason}"
                                    )),
                                )
                            })?;
                    } else {
                        target = candidates
                            .into_iter()
                            .min_by(|a, b| a.1.total_cmp(&b.1))
                            .map(|(id, _)| id);
                    }
                }
            }
            if target != previous_target {
                let reaction_ready_at = if target.is_some()
                    && let Some(timing) = timing
                    && timing.reaction_delay > 0.0
                {
                    // Native 0xd0163 -> 0xb25220: delay = Misc/ReactionDelay * SecondaryReal(ch=9).
                    let draw =
                        self.draw_random_secondary_real(timing.reaction_delay_channel, name)?;
                    let delay = f32::from_bits(
                        real::mul(timing.reaction_delay.to_bits(), draw.to_bits()).map_err(
                            |e| self.inner.error(name, Failure::UnitActivity(e.to_string())),
                        )?,
                    );
                    Some(now + f64::from(delay))
                } else {
                    None
                };
                self.clear_combat_target(unit);
                if let Entry::Unit { record } = self.inner.entry_mut(unit)? {
                    let combat = record.combat.as_mut().expect("combat");
                    combat.target = target;
                    combat.target_order_issued = false;
                    combat.attack_destination = destination;
                    combat.reaction_ready_at = reaction_ready_at;
                    // Native 0xb18f20/0xb24f40: losing target schedules idle rearm delay when 0x2000 is clear.
                    if target.is_none()
                        && previous_target.is_some()
                        && !initial_scan_pending
                        && let Some(timing) = timing
                    {
                        combat.next_acquire_scan_at =
                            Some(now + f64::from(timing.idle_rearm_delay));
                    }
                }
                if let Some(acquired) = target {
                    self.record_combat(|h| {
                        Some(CombatTraceEvent::Acquired {
                            source: h.combat_actor(unit)?,
                            target: h.combat_actor(acquired)?,
                            clock: h.timer_game_time(),
                        })
                    });
                }
            }
            let Some(target) = target else {
                if let Some(destination) = destination {
                    if resume {
                        self.steer_unit(unit, Some(destination), name)?;
                    } else if idle && let Entry::Unit { record } = self.inner.entry_mut(unit)? {
                        record.combat.as_mut().expect("combat").attack_destination = None;
                    }
                } else if previous_target.is_some() && !idle {
                    self.steer_unit(unit, None, name)?;
                }
                continue;
            };
            // Native 0xb25220 / 0xb226f0: wait until 0xd01af ReactionDelay expires before attacking.
            if let Some(ready) = self
                .executed_unit(unit)?
                .combat
                .as_ref()
                .expect("combat")
                .reaction_ready_at
            {
                if now < ready {
                    continue;
                }
                if let Entry::Unit { record } = self.inner.entry_mut(unit)? {
                    record.combat.as_mut().expect("combat").reaction_ready_at = None;
                }
            }
            let weapon = self.weapon_against(unit, weapon, target)?;
            let target_position = self
                .live(target)
                .and_then(|t| t.position)
                .expect("live target");
            let own_radius = self.unit_collision_radius(unit, name)?;
            let target_radius = self.unit_collision_radius(target, name)?;
            let reach = weapon.range + own_radius + target_radius;
            let gap = distance(position, target_position);
            // Native CAbilityAttack (`0xb1d90d`) tests weapon reach via `0x7ff5d0` (IsUnitInRange).
            let in_reach = if self.native_clock_driving()
                && let Some(placement) = self.unit_placement.as_ref()
                && let Ok(range_rules) = placement.rules().group_range()
            {
                range_rules
                    .unit_in_range_unit(
                        position,
                        own_radius,
                        target_position,
                        target_radius,
                        weapon.range,
                        placement.world_bounds()[0],
                    )
                    .map_err(|e| self.inner.error(name, Failure::UnitActivity(e)))?
            } else {
                gap <= reach
            };
            if !in_reach {
                if held {
                    // Hold Position neither chases nor keeps a target that left its reach.
                    self.clear_combat_target(unit);
                    continue;
                }
                let chase = self
                    .executed_unit(unit)?
                    .combat
                    .as_ref()
                    .expect("combat")
                    .chase;
                let stale = chase.is_none_or(|c| distance(c, target_position) > weapon.range * 0.5);
                if stale || idle {
                    self.steer_unit_in_range(unit, Some(target_position), reach, name)?;
                    if let Entry::Unit { record } = self.inner.entry_mut(unit)? {
                        record.combat.as_mut().expect("combat").chase = Some(target_position);
                    }
                }
                continue;
            }
            if !idle {
                self.steer_unit(unit, None, name)?;
            }
            let facing = (target_position[1] - position[1])
                .atan2(target_position[0] - position[0])
                .to_degrees()
                .rem_euclid(360.0);
            let (swing, ready_at) = {
                let combat = self.executed_unit(unit)?.combat.as_ref().expect("combat");
                (combat.swing, combat.ready_at)
            };
            match swing {
                None if now >= ready_at => {
                    let attack_half_angle = self.combat.as_ref().expect("combat").attack_half_angle;
                    let heading = if let Some(half_angle) = attack_half_angle {
                        match self.prepare_native_attack_facing(unit, target, half_angle)? {
                            Some((prepared, false)) => {
                                self.commit_native_heading_target(unit, prepared);
                                continue;
                            }
                            Some((prepared, true)) => Some(prepared),
                            None => {
                                self.prepare_native_unit_look_at(unit, position, target_position)?
                            }
                        }
                    } else {
                        self.prepare_native_unit_look_at(unit, position, target_position)?
                    };
                    let speed = self.hero_combat_bonuses(unit)?.speed
                        + self.timed_autocast_attack_speed_bonus(unit)
                        - self.attack_speed_penalty(unit);
                    if !speed.is_finite() || speed <= 0.0 {
                        return Err(self.inner.error(
                            name,
                            Failure::UnitActivity(
                                "attack speed multiplier after slow is not positive".into(),
                            ),
                        ));
                    }
                    let Some(damage_point) = weapon.damage_point else {
                        return Err(self
                            .inner
                            .error(name, Failure::UnitActivity(ABSENT_DAMAGE_POINT.into())));
                    };
                    self.orb_swing_start(unit, weapon.range, target)?;
                    if let Entry::Unit { record } = self.inner.entry_mut(unit)? {
                        Self::commit_native_unit_facing(record, facing, heading);
                        let combat = record.combat.as_mut().expect("combat");
                        combat.swing = Some((target, now + f64::from(damage_point / speed)));
                        combat.ready_at = now + f64::from(weapon.cooldown / speed);
                        combat.chase = None;
                        if let Some(animation) = &mut record.animation {
                            animation
                                .select_engine("attack", now, None)
                                .map_err(|e| self.inner.error(name, Failure::UnitAnimation(e)))?;
                        }
                    }
                    self.guard_attacked(target, now);
                    let rules = self.combat.as_ref().expect("combat");
                    let (attacked, player_attacked) = (rules.unit_attacked, rules.player_attacked);
                    let owner = self.executed_unit(target)?.owner;
                    let fired: Vec<_> = self
                        .inner
                        .arena
                        .iter()
                        .filter_map(|e| match e {
                            Entry::RegisteredUnitEvent {
                                trigger,
                                unit: u,
                                unitevent,
                                enumerand,
                            } if *u == target && *enumerand == attacked => {
                                Some((*trigger, None, *unitevent, None))
                            }
                            Entry::RegisteredPlayerUnitEvent(r)
                                if r.player == owner && r.enumerand == player_attacked =>
                            {
                                Some((r.trigger, r.filter, r.playerunitevent, Some(r.player)))
                            }
                            _ => None,
                        })
                        .collect();
                    let subject = EventSubject {
                        unit: Some(target),
                        source: Some(unit),
                        ..EventSubject::default()
                    };
                    for (trigger, filter, event, player) in fired {
                        self.queue_event(
                            trigger,
                            filter,
                            EventSubject { player, ..subject },
                            Some(event),
                        )?;
                    }
                }
                Some((swung, hit_at)) if now >= hit_at => {
                    let missile_speed = self.resolve_missile_speed(weapon.missile_speed);
                    if missile_speed == MissileSpeed::Absent {
                        return Err(self
                            .inner
                            .error(name, Failure::UnitActivity(ABSENT_MISSILE_SPEED.into())));
                    }
                    if self.weapon_target(swung).is_none() {
                        self.orb_attack_stopped(unit);
                        if let Entry::Unit { record } = self.inner.entry_mut(unit)? {
                            record.combat.as_mut().expect("combat").swing = None;
                        }
                        continue;
                    }
                    // A refused melee source consumes no RNG and leaves the swing
                    // pending; the missile impact is the incoming hit instead.
                    let orb = self.orb_for_hit(unit, swung)?;
                    if missile_speed == MissileSpeed::Instant
                        && let Some(orb) = &orb
                    {
                        // The client lowers the armor first, then applies the attack damage.
                        self.orb_debuff(orb, unit, swung)?;
                    }
                    let preflight = missile_speed == MissileSpeed::Instant
                        && self.campaign_flee_source_preflight(unit, swung)?;
                    let checkpoint = self.script_random_primary_checkpoint();
                    let prepared = (|| -> Result<_, Error> {
                        let (damage, base) = self.roll_damage(unit, weapon, swung)?;
                        let damage = if missile_speed == MissileSpeed::Instant {
                            self.mirror_damage(unit, swung, damage)?
                        } else {
                            damage
                        };
                        let retreat = if preflight {
                            let life = self
                                .weapon_target(swung)
                                .map(|victim| victim.vitals.map(|v| v.life).unwrap_or(0.0) - damage)
                                .unwrap_or(0.0);
                            if life > 0.0 {
                                self.campaign_flee_retreat(unit, swung, life)?
                            } else {
                                None
                            }
                        } else {
                            None
                        };
                        Ok((damage, base, retreat))
                    })();
                    let (damage, base, retreat) = match prepared {
                        Ok(prepared) => prepared,
                        Err(error) => {
                            self.restore_script_random_primary(checkpoint);
                            return Err(error);
                        }
                    };
                    let cleared = (|| -> Result<(), Error> {
                        if let Entry::Unit { record } = self.inner.entry_mut(unit)? {
                            record.combat.as_mut().expect("combat").swing = None;
                        }
                        Ok(())
                    })();
                    if let Err(error) = cleared {
                        self.restore_script_random_primary(checkpoint);
                        return Err(error);
                    }
                    match missile_speed {
                        MissileSpeed::Absent => {
                            return Err(self
                                .inner
                                .error(name, Failure::UnitActivity(ABSENT_MISSILE_SPEED.into())));
                        }
                        MissileSpeed::Travel(speed) => {
                            let missiles = &mut self.combat.as_mut().expect("combat").missiles;
                            missiles
                                .try_reserve(1)
                                .map_err(|_| self.inner.error(name, Failure::Capacity))?;
                            missiles.push(Missile {
                                source: unit,
                                target: swung,
                                impact_at: now + f64::from(gap / speed),
                                damage,
                                orb: orb.map(|orb| MissileOrb { orb, base, weapon }),
                            });
                        }
                        MissileSpeed::Instant => {
                            if let Some(orb) = &orb
                                && let Err(error) = self.orb_splash(orb, unit, swung)
                            {
                                self.restore_script_random_primary(checkpoint);
                                return Err(error);
                            }
                            if let Err(error) = self.life_steal_hit(unit, swung, damage) {
                                self.restore_script_random_primary(checkpoint);
                                return Err(error);
                            }
                            let mut applied = false;
                            if let Err(error) =
                                self.apply_damage_commit(unit, swung, damage, retreat, &mut applied)
                            {
                                if !applied {
                                    self.restore_script_random_primary(checkpoint);
                                }
                                return Err(error);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        self.refresh_captain_combat();
        if let Some(reason) = acquisition_refusal {
            return Err(self.inner.error(name, Failure::UnitActivity(reason.into())));
        }
        Ok(())
    }
}
