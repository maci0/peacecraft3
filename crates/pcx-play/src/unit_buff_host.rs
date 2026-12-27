//! Active per-unit buff state and the `UnitRemoveBuffs` /
//! `UnitRemoveBuffsEx` removal filters derived from the selected client's shared
//! helper `0x6D87A0`.
//!
//! The helper walks the unit's ability chain and evaluates vtable slots `0x1E0`
//! (negative), `0x1E4` (positive), `0x1E8` (aura), `0x334` (timed life),
//! `0x1D8` (magic), `0x1DC` (physical), and `0x338` (auto-dispel), removing each
//! matching buff. The basic `UnitRemoveBuffs` wrapper calls the helper with
//! timed-life/aura enabled and magic/physical/auto-dispel disabled;
//! `UnitRemoveBuffsEx` reorders its booleans into the helper's stack order
//! (physical, magic, timed-life, aura, auto-dispel, remove-positive,
//! remove-negative).
//!
//! The shipped `Units\AbilityBuffData.slk` carries only `alias`, `code`,
//! `isEffect`, `race` and editor metadata; it does not encode polarity,
//! resistance, timed-life or dispel class. A buff-producing ability host will
//! supply the rawcode (checked against the buff table spelling when the
//! applying ability is implemented) and the class traits; classification is the
//! applying ability's behavior, not a value invented here or derived from the
//! buff tables. Producers (Slow and Polymorph in `unit_curse_host`) attach and
//! remove buffs through the crate-internal hooks below; the bounded per-unit
//! state backs the removal filters and is not a public API. A buff that
//! `UnitRemoveBuffs` removes is reported to its producer so the effect ends.
use super::{Entry, Error, Failure, ObjectHost};
use pcx_script::{HandleId, Value};
use std::collections::BTreeMap;

const REMOVE: &str = "UnitRemoveBuffs";
const REMOVE_EX: &str = "UnitRemoveBuffsEx";

const NATIVES: [(&str, &[&str], &str); 2] = [
    (REMOVE, &["unit", "boolean", "boolean"], "nothing"),
    (
        REMOVE_EX,
        &[
            "unit", "boolean", "boolean", "boolean", "boolean", "boolean", "boolean", "boolean",
        ],
        "nothing",
    ),
];

/// Classification of one active buff as the applying ability declares it,
/// matching the shared removal helper's predicate slots. The buff tables do not
/// encode these bits; a buff-producing ability host supplies them from its own
/// behavior when a producer is implemented.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct BuffTraits {
    pub positive: bool,
    pub negative: bool,
    pub magic: bool,
    pub physical: bool,
    pub timed_life: bool,
    pub aura: bool,
    pub auto_dispellable: bool,
    /// Whether `magic` was read from the buff's class (slot `0x1d8`). The base class answers 1,
    /// so a class nobody read is unknown, not non-magic: a dispel that tests the magic bit
    /// refuses such a buff.
    pub magic_decoded: bool,
}

/// One active buff on a unit, as attached by a producer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ActiveBuff {
    rawcode: [u8; 4],
    traits: BuffTraits,
}

impl ActiveBuff {
    pub(crate) const fn new(rawcode: [u8; 4], traits: BuffTraits) -> Self {
        Self { rawcode, traits }
    }

    pub(crate) const fn rawcode(&self) -> [u8; 4] {
        self.rawcode
    }
}

/// Cap on buffs retained per unit in the test-only producer hook.
pub(crate) const MAX_BUFFS_PER_UNIT: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RemoveOptions {
    remove_positive: bool,
    remove_negative: bool,
    magic: bool,
    physical: bool,
    timed_life: bool,
    aura: bool,
    auto_dispel: bool,
}

impl RemoveOptions {
    fn basic(remove_positive: bool, remove_negative: bool) -> Self {
        Self {
            remove_positive,
            remove_negative,
            magic: false,
            physical: false,
            timed_life: true,
            aura: true,
            auto_dispel: false,
        }
    }
}

/// The dispel of a Purge cast (`0xba0870` calling `0x6d87a0`): positive and negative buffs whose
/// class is magic, never timed-life buffs or auras.
pub(crate) const PURGE_DISPEL: RemoveOptions = RemoveOptions {
    remove_positive: true,
    remove_negative: true,
    magic: true,
    physical: false,
    timed_life: false,
    aura: false,
    auto_dispel: false,
};

/// The shared helper's filter, read from `0x6D87A0`. A buff that is neither
/// positive nor negative is never removable through this path.
fn should_remove(buff: &ActiveBuff, options: &RemoveOptions) -> bool {
    if !buff.traits.positive && !buff.traits.negative {
        return false;
    }
    if !((options.remove_positive && buff.traits.positive)
        || (options.remove_negative && buff.traits.negative))
    {
        return false;
    }
    if !options.aura && buff.traits.aura {
        return false;
    }
    if !options.timed_life && buff.traits.timed_life {
        return false;
    }
    if options.physical && !buff.traits.physical {
        return false;
    }
    if options.magic && !buff.traits.magic {
        return false;
    }
    if options.auto_dispel && !buff.traits.auto_dispellable {
        return false;
    }
    true
}

#[derive(Default)]
pub(super) struct State {
    active: BTreeMap<HandleId, Vec<ActiveBuff>>,
}

impl State {
    /// Checks whether `unit` carries a non-aura, non-timed-life buff matching `0x6d76a0`
    /// (`Aadm`) or `0x6d77e0` (`Asps`). Undecoded magic bits stay conservatively matched
    /// because the base buff class slot `+0x1d8` returns 1.
    pub(super) fn has_dispellable_buff(
        &self,
        unit: HandleId,
        want_positive: bool,
        want_negative: bool,
        require_auto_dispel: bool,
    ) -> bool {
        self.active.get(&unit).is_some_and(|buffs| {
            buffs.iter().any(|buff| {
                let t = buff.traits;
                if t.aura || t.timed_life {
                    return false;
                }
                if t.magic_decoded && !t.magic {
                    return false;
                }
                if require_auto_dispel && !t.auto_dispellable {
                    return false;
                }
                (want_positive && t.positive) || (want_negative && t.negative)
            })
        })
    }

    pub(super) fn has_buff(&self, unit: HandleId, rawcode: [u8; 4]) -> bool {
        self.active
            .get(&unit)
            .is_some_and(|buffs| buffs.iter().any(|buff| buff.rawcode == rawcode))
    }
}

pub(crate) struct PreparedBuffReplacement {
    unit: HandleId,
    remove: Vec<[u8; 4]>,
    buff: ActiveBuff,
}

impl ObjectHost {
    pub(super) fn unit_buff_declarations(&self, source: &str) -> Result<(), Error> {
        for (name, args, result) in NATIVES {
            if let Some(native) = self.inner.program.natives().get(name) {
                Self::contract(&self.inner, name, args, result, false, Some("unit"))?;
                if native.source != source {
                    return Err(self.inner.error(name, Failure::Source));
                }
            }
        }
        Ok(())
    }

    /// `Ok(Some(()))` for a live `unit`, `Ok(None)` for a removed tombstone,
    /// and `Err` for any other family.
    fn unit_liveness(&self, native: &str, unit: HandleId) -> Result<Option<()>, Error> {
        let fail = |failure| self.inner.error(native, failure);
        match self.inner.entry(unit).map_err(|e| fail(e.failure))? {
            Entry::Unit { .. } => Ok(Some(())),
            Entry::RemovedUnit { .. } => Ok(None),
            _ => Err(fail(Failure::WrongFamily)),
        }
    }

    /// Internal, bounded hook for a buff-producing ability host to attach an
    /// active buff to a live unit. The producer supplies the rawcode and class
    /// traits from its own behavior; this is not a public API and does not
    /// claim buff-table-derived classification. Refuses removed units and is
    /// capped at [`MAX_BUFFS_PER_UNIT`] per unit.
    pub(crate) fn attach_unit_buff(
        &mut self,
        unit: HandleId,
        buff: ActiveBuff,
    ) -> Result<(), Error> {
        if self.unit_liveness("unit buff", unit)?.is_none() {
            return Err(self
                .inner
                .error("unit buff", Failure::UnitState("unit removed")));
        }
        let active = self.unit_buffs.active.entry(unit).or_default();
        if active.len() >= MAX_BUFFS_PER_UNIT {
            return Err(self
                .inner
                .error("unit buff", Failure::Budget("unit buff capacity")));
        }
        active.push(buff);
        self.record_placement_event(
            unit,
            crate::ai_placement::PlacementEventKind::BuffApplied(buff.rawcode),
        );
        Ok(())
    }

    /// Reserve replacement before the producer publishes effects or consumes identities.
    pub(crate) fn prepare_buff_replacement(
        &mut self,
        unit: HandleId,
        remove: &[[u8; 4]],
        buff: ActiveBuff,
    ) -> Result<PreparedBuffReplacement, Error> {
        if self.unit_liveness("unit buff", unit)?.is_none() {
            return Err(self
                .inner
                .error("unit buff", Failure::UnitState("unit removed")));
        }
        let active = self.unit_buffs.active.entry(unit).or_default();
        let retained = active
            .iter()
            .filter(|b| !remove.contains(&b.rawcode))
            .count();
        if retained >= MAX_BUFFS_PER_UNIT {
            return Err(self
                .inner
                .error("unit buff", Failure::Budget("unit buff capacity")));
        }
        active
            .try_reserve(1)
            .map_err(|_| self.inner.error("unit buff", Failure::Capacity))?;
        let mut removals = Vec::new();
        removals
            .try_reserve_exact(remove.len())
            .map_err(|_| self.inner.error("unit buff", Failure::Capacity))?;
        removals.extend_from_slice(remove);
        Ok(PreparedBuffReplacement {
            unit,
            remove: removals,
            buff,
        })
    }

    /// No callbacks or buff mutations may occur between preparation and commit.
    pub(crate) fn commit_buff_replacement(&mut self, prepared: PreparedBuffReplacement) {
        let PreparedBuffReplacement { unit, remove, buff } = prepared;
        for rawcode in remove {
            self.detach_unit_buff(unit, rawcode);
        }
        self.unit_buffs
            .active
            .get_mut(&unit)
            .expect("prepared buff list")
            .push(buff);
        self.record_placement_event(
            unit,
            crate::ai_placement::PlacementEventKind::BuffApplied(buff.rawcode),
        );
    }

    /// Whether a live buff has an unqualified movement-vector contribution.
    pub(crate) fn has_unqualified_motion_buff(&self, unit: HandleId) -> bool {
        self.unit_buffs.active.get(&unit).is_some_and(|buffs| {
            buffs
                .iter()
                .any(|buff| !self.curse_buff_uses_order_motion(unit, buff.rawcode))
        })
    }

    /// The active buffs attached to a unit, in application order. A removed unit
    /// reports an empty set (its buffs are forgotten on `RemoveUnit`).
    pub(crate) fn unit_buffs(&self, unit: HandleId) -> Result<Vec<ActiveBuff>, Error> {
        if self.unit_liveness("unit buff", unit)?.is_none() {
            return Ok(Vec::new());
        }
        Ok(self
            .unit_buffs
            .active
            .get(&unit)
            .map(Vec::as_slice)
            .unwrap_or(&[])
            .to_vec())
    }

    /// Up to 8 active buff `(rawcode, Buffart)` pairs for the unit panel's `Status:`
    /// bar (`0x88d050(1, 8)`), deduplicated in application order.
    pub fn unit_buff_icons(&self, unit: HandleId) -> Result<Vec<([u8; 4], String)>, Error> {
        const MAX_VISIBLE_BUFFS: usize = 8;
        let buffs = self.unit_buffs(unit)?;
        if buffs.is_empty() {
            return Ok(Vec::new());
        }
        let Ok(input) = self.heroes_admission() else {
            return Ok(Vec::new());
        };
        let mut seen = Vec::new();
        let mut icons = Vec::new();
        for buff in buffs {
            if icons.len() >= MAX_VISIBLE_BUFFS {
                break;
            }
            let raw = buff.rawcode();
            if seen.contains(&raw) {
                continue;
            }
            seen.push(raw);
            let Ok(code) = std::str::from_utf8(&raw) else {
                continue;
            };
            let Ok(object) = input
                .tables
                .object(pcx_objects::editor::defaults::Family::Buff, code)
            else {
                continue;
            };
            let Some(art) = object
                .profile("Buffart")
                .into_iter()
                .map(|cell| cell.text.trim())
                .find(|text| !text.is_empty() && !matches!(*text, "_" | "-"))
            else {
                continue;
            };
            icons.push((raw, art.to_string()));
        }
        Ok(icons)
    }

    /// Active buff and carried aura-ability `(rawcode, Targetart, Targetattach)`
    /// entries for attaching effect models to a unit, deduplicated by
    /// `(rawcode, Targetart)` in application/ability order.
    pub fn unit_buff_target_effects(&self, unit: HandleId) -> Result<Vec<BuffTargetEffect>, Error> {
        if self.unit_liveness("unit buff", unit)?.is_none() {
            return Ok(Vec::new());
        }
        let Ok(input) = self.heroes_admission() else {
            return Ok(Vec::new());
        };
        let mut seen = Vec::new();
        let mut effects = Vec::new();
        if let Some(buffs) = self.unit_buffs.active.get(&unit) {
            for buff in buffs {
                let raw = buff.rawcode();
                let Ok(code) = std::str::from_utf8(&raw) else {
                    continue;
                };
                let Ok(object) = input
                    .tables
                    .object(pcx_objects::editor::defaults::Family::Buff, code)
                else {
                    continue;
                };
                let target_arts = object.profile("Targetart");
                let target_attaches = object.profile("Targetattach");
                parse_target_effects(
                    raw,
                    target_arts.iter().map(|cell| cell.text),
                    target_attaches.iter().map(|cell| cell.text),
                    &mut seen,
                    &mut effects,
                );
            }
        }
        // Aura-carrier abilities (e.g. `AHad` -> `DevotionAura.mdl`) author
        // their carrier visual on `Family::Ability`, distinct from the buff
        // row applied to allies (`BHad` -> `GeneralAuraTarget.mdl`).
        if self.aura_active(unit)
            && let Some(rules) = self.powerup_rules()
            && let Ok(record) = self.executed_unit(unit)
        {
            for (alias, rank) in record
                .abilities
                .iter()
                .flat_map(|abilities| abilities.levels())
            {
                if rank <= 0 {
                    continue;
                }
                let Ok(code_str) = std::str::from_utf8(&alias) else {
                    continue;
                };
                let Ok(object) = input
                    .tables
                    .object(pcx_objects::editor::defaults::Family::Ability, code_str)
                else {
                    continue;
                };
                let Ok(class_cell) = object.cell(pcx_objects::editor::SlkId::AbilityData, "code")
                else {
                    continue;
                };
                if !rules.is_aura_class(class_cell.text.trim()) {
                    continue;
                }
                let target_arts = object.profile("Targetart");
                let target_attaches = object.profile("Targetattach");
                parse_target_effects(
                    alias,
                    target_arts.iter().map(|cell| cell.text),
                    target_attaches.iter().map(|cell| cell.text),
                    &mut seen,
                    &mut effects,
                );
            }
        }
        Ok(effects)
    }

    /// Removes every active buff of `rawcode` from a unit and reports whether one was present.
    pub(crate) fn detach_unit_buff(&mut self, unit: HandleId, rawcode: [u8; 4]) -> bool {
        let Some(active) = self.unit_buffs.active.get_mut(&unit) else {
            return false;
        };
        let before = active.len();
        active.retain(|buff| buff.rawcode != rawcode);
        let removed = before != active.len();
        if removed {
            self.record_placement_event(
                unit,
                crate::ai_placement::PlacementEventKind::BuffRemoved(rawcode),
            );
        }
        removed
    }

    pub(super) fn forget_unit_buffs(&mut self, unit: HandleId) {
        if let Some(buffs) = self.unit_buffs.active.remove(&unit) {
            for buff in buffs {
                self.record_placement_event(
                    unit,
                    crate::ai_placement::PlacementEventKind::BuffRemoved(buff.rawcode),
                );
            }
        }
    }

    /// Removes every buff of `unit` the filter selects and reports each to its producer so its
    /// effect ends.
    pub(crate) fn remove_matching_buffs(
        &mut self,
        unit: HandleId,
        options: &RemoveOptions,
    ) -> Result<(), Error> {
        let mut removed = Vec::new();
        if let Some(active) = self.unit_buffs.active.get_mut(&unit) {
            active.retain(|buff| {
                let remove = should_remove(buff, options);
                if remove {
                    removed.push(buff.rawcode);
                }
                !remove
            });
        }
        for &rawcode in &removed {
            self.record_placement_event(
                unit,
                crate::ai_placement::PlacementEventKind::BuffRemoved(rawcode),
            );
        }
        for rawcode in removed {
            self.curse_buff_removed(unit, rawcode)?;
            self.orb_buff_removed(unit, rawcode)?;
            self.aura_buff_removed(unit, rawcode)?;
        }
        Ok(())
    }

    /// The first buff of `unit` that is positive or negative and whose magic bit nobody read.
    pub(crate) fn undecoded_magic_buff(&self, unit: HandleId) -> Option<[u8; 4]> {
        self.unit_buffs.active.get(&unit)?.iter().find_map(|buff| {
            let polar = buff.traits.positive || buff.traits.negative;
            (polar && !buff.traits.magic_decoded).then_some(buff.rawcode)
        })
    }

    pub(super) fn unit_buff_native(
        &mut self,
        name: &str,
        args: &[Value],
    ) -> Option<Result<Value, Error>> {
        if !NATIVES.iter().any(|(n, ..)| *n == name)
            || self.inner.program.natives().get(name).is_none()
        {
            return None;
        }
        Some((|| {
            let (unit, options) = match (name, args) {
                (REMOVE, [unit, Value::Bool(positive), Value::Bool(negative)]) => {
                    (unit.clone(), RemoveOptions::basic(*positive, *negative))
                }
                (
                    REMOVE_EX,
                    [
                        unit,
                        Value::Bool(positive),
                        Value::Bool(negative),
                        Value::Bool(magic),
                        Value::Bool(physical),
                        Value::Bool(timed_life),
                        Value::Bool(aura),
                        Value::Bool(auto_dispel),
                    ],
                ) => (
                    unit.clone(),
                    RemoveOptions {
                        remove_positive: *positive,
                        remove_negative: *negative,
                        magic: *magic,
                        physical: *physical,
                        timed_life: *timed_life,
                        aura: *aura,
                        auto_dispel: *auto_dispel,
                    },
                ),
                _ => return Err(self.inner.error(name, Failure::Signature)),
            };
            let id = match unit {
                Value::Null => return Ok(Value::Null),
                Value::Handle(id) => id,
                _ => return Err(self.inner.error(name, Failure::WrongFamily)),
            };
            match self
                .inner
                .entry(id)
                .map_err(|e| self.inner.error(name, e.failure))?
            {
                Entry::RemovedUnit { .. } => return Ok(Value::Null),
                Entry::Unit { .. } => {}
                _ => return Err(self.inner.error(name, Failure::WrongFamily)),
            }
            self.remove_matching_buffs(id, &options)?;
            Ok(Value::Null)
        })())
    }
}

/// `(rawcode, Targetart, Targetattach)` entry for one active buff effect.
pub type BuffTargetEffect = ([u8; 4], String, Option<String>);

fn parse_target_effects<'a>(
    raw: [u8; 4],
    target_arts: impl IntoIterator<Item = &'a str>,
    target_attaches: impl IntoIterator<Item = &'a str>,
    seen: &mut Vec<([u8; 4], String)>,
    out: &mut Vec<BuffTargetEffect>,
) {
    let attach = target_attaches
        .into_iter()
        .map(str::trim)
        .find(|text| !text.is_empty() && !matches!(*text, "_" | "-"))
        .map(str::to_string);
    for entry in target_arts {
        for art in entry.split(',') {
            let art = art.trim();
            if art.is_empty() || matches!(art, "_" | "-") {
                continue;
            }
            let key = (raw, art.to_ascii_lowercase());
            if seen.contains(&key) {
                continue;
            }
            seen.push(key);
            out.push((raw, art.to_string(), attach.clone()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn buff(rawcode: [u8; 4], traits: BuffTraits) -> ActiveBuff {
        ActiveBuff::new(rawcode, traits)
    }

    #[test]
    fn basic_removal_follows_the_helper_polarity_gate() {
        let positive = buff(
            *b"BHab",
            BuffTraits {
                positive: true,
                ..Default::default()
            },
        );
        let negative = buff(
            *b"Bcor",
            BuffTraits {
                negative: true,
                ..Default::default()
            },
        );
        let neither = buff(*b"Bncl", BuffTraits::default());
        let both = buff(
            *b"Bfro",
            BuffTraits {
                positive: true,
                negative: true,
                ..Default::default()
            },
        );

        let only_positive = RemoveOptions::basic(true, false);
        let only_negative = RemoveOptions::basic(false, true);
        let neither_flag = RemoveOptions::basic(false, false);

        assert!(should_remove(&positive, &only_positive));
        assert!(!should_remove(&negative, &only_positive));
        assert!(should_remove(&negative, &only_negative));
        assert!(!should_remove(&positive, &only_negative));
        assert!(!should_remove(&neither, &only_positive));
        assert!(!should_remove(&neither, &only_negative));
        assert!(!should_remove(&positive, &neither_flag));
        assert!(!should_remove(&negative, &neither_flag));
        assert!(should_remove(&both, &only_positive));
        assert!(should_remove(&both, &only_negative));
    }

    #[test]
    fn ex_filters_apply_only_when_the_corresponding_boolean_is_set() {
        let timed = buff(
            *b"BTLf",
            BuffTraits {
                positive: true,
                timed_life: true,
                ..Default::default()
            },
        );
        let aura = buff(
            *b"BHab",
            BuffTraits {
                positive: true,
                aura: true,
                ..Default::default()
            },
        );
        let magic = buff(
            *b"Bmgs",
            BuffTraits {
                positive: true,
                magic: true,
                ..Default::default()
            },
        );
        let physical = buff(
            *b"Bphy",
            BuffTraits {
                positive: true,
                physical: true,
                ..Default::default()
            },
        );
        let dispellable = buff(
            *b"Bdis",
            BuffTraits {
                positive: true,
                auto_dispellable: true,
                ..Default::default()
            },
        );
        let opaque = buff(
            *b"Bnod",
            BuffTraits {
                positive: true,
                ..Default::default()
            },
        );

        let keep_timed = RemoveOptions {
            remove_positive: true,
            remove_negative: false,
            magic: false,
            physical: false,
            timed_life: false,
            aura: false,
            auto_dispel: false,
        };
        let keep_aura = RemoveOptions {
            timed_life: false,
            aura: false,
            ..keep_timed
        };
        assert!(!should_remove(&timed, &keep_timed));
        assert!(!should_remove(&aura, &keep_aura));
        assert!(!should_remove(&timed, &keep_aura));
        assert!(!should_remove(&aura, &keep_timed));

        let require_resist = RemoveOptions {
            remove_positive: true,
            remove_negative: false,
            magic: true,
            physical: true,
            timed_life: true,
            aura: true,
            auto_dispel: false,
        };
        assert!(!should_remove(&magic, &require_resist));
        assert!(!should_remove(&physical, &require_resist));
        let require_magic = RemoveOptions {
            physical: false,
            ..require_resist
        };
        assert!(should_remove(&magic, &require_magic));
        assert!(!should_remove(&physical, &require_magic));

        let require_auto = RemoveOptions {
            auto_dispel: true,
            ..keep_timed
        };
        assert!(should_remove(&dispellable, &require_auto));
        assert!(!should_remove(&opaque, &require_auto));
        assert!(should_remove(&opaque, &keep_timed));
    }

    #[test]
    fn target_effects_split_dedup_and_preserve_attach() {
        let mut seen = Vec::new();
        let mut out = Vec::new();
        parse_target_effects(
            *b"BHad",
            [
                " _, Abilities\\Spells\\Human\\DevotionAura\\DevotionAura.mdl , - , abilities\\spells\\human\\devotionaura\\devotionaura.mdl ",
            ],
            ["_", "origin"],
            &mut seen,
            &mut out,
        );
        parse_target_effects(*b"BHab", [" "], ["-"], &mut seen, &mut out);
        parse_target_effects(*b"Bcor", ["first.mdl, second.mdl"], [], &mut seen, &mut out);
        assert_eq!(
            out,
            vec![
                (
                    *b"BHad",
                    "Abilities\\Spells\\Human\\DevotionAura\\DevotionAura.mdl".to_string(),
                    Some("origin".to_string()),
                ),
                (*b"Bcor", "first.mdl".to_string(), None),
                (*b"Bcor", "second.mdl".to_string(), None),
            ]
        );
    }

    #[test]
    fn target_effects_keep_distinct_buff_and_carrier_aura_rawcodes() {
        let mut seen = Vec::new();
        let mut out = Vec::new();
        parse_target_effects(
            *b"BHad",
            ["Abilities\\Spells\\Other\\GeneralAuraTarget\\GeneralAuraTarget.mdl"],
            ["origin"],
            &mut seen,
            &mut out,
        );
        parse_target_effects(
            *b"AHad",
            ["Abilities\\Spells\\Human\\DevotionAura\\DevotionAura.mdl"],
            ["origin"],
            &mut seen,
            &mut out,
        );
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].0, *b"BHad");
        assert_eq!(out[1].0, *b"AHad");
        assert!(out[1].1.ends_with("DevotionAura.mdl"));
    }
}
