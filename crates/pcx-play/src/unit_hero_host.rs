//! Ability learning on the existing executed unit, using selected stock/map data.
use super::*;
use crate::hero_skills::Rules;
use crate::inventory_powerup::AttributeBonus;
use crate::playercolor_host::{EventSubject, HeroEvent};
use pcx_objects::editor::Overlay;
use pcx_script::value::FunctionId;
use std::collections::BTreeSet;

#[path = "unit_ability_checkpoint.rs"]
mod checkpoint;

#[path = "autocast_host.rs"]
mod autocast;
#[path = "ability_cooldown.rs"]
mod cooldown;
#[path = "hero_experience_host.rs"]
mod experience;
#[path = "hero_experience_kills.rs"]
mod experience_kills;
#[path = "ability_tooltip.rs"]
mod tooltip;

impl ObjectHost {
    pub(crate) fn ability_readiness_at(
        unit: &ExecutedUnit,
        mana_cost: f32,
        ready_at: Option<f64>,
        now: f64,
    ) -> crate::ability_profile::Readiness {
        crate::ability_profile::Readiness {
            mana_cost,
            mana: unit.vitals.map(|vitals| vitals.mana),
            cooldown_remaining: ready_at.map_or(0.0, |due| (due - now).max(0.0)),
            paused: unit.paused_since.is_some() || unit.construction.is_some(),
        }
    }
}

struct HeroDelivery {
    trigger: HandleId,
    filter: Option<FunctionId>,
    event: HandleId,
    player: Option<HandleId>,
}

const LEARN: &str = "SelectHeroSkill";
const LEVEL: &str = "GetHeroLevel";
const POINTS: &str = "GetHeroSkillPoints";
const ABILITY: &str = "GetUnitAbilityLevel";
/// Attribute queries and the source stat each reads from the unit balance columns.
const ATTRIBUTES: [(&str, &str); 3] = [
    ("GetHeroStr", "STR"),
    ("GetHeroAgi", "AGI"),
    ("GetHeroInt", "INT"),
];
/// Attribute setters (`unit, integer, boolean -> nothing`) and the stat each modifies.
const SET_ATTRIBUTES: [(&str, &str); 3] = [
    ("SetHeroStr", "STR"),
    ("SetHeroAgi", "AGI"),
    ("SetHeroInt", "INT"),
];
/// Ability-list edits on the unit's ability state. Both are `(unit, integer) returns boolean`.
const ADD_ABILITY: &str = "UnitAddAbility";
const REMOVE_ABILITY: &str = "UnitRemoveAbility";
/// `(unit, boolean) returns boolean` sets or clears the alarm-ignore bit of the unit's `Aalr`
/// ability, `(unit) returns boolean` reads it (`docs/re-notes/unit-alarm-ignore.md`).
const ALARM_NATIVES: [(&str, &[&str]); 2] = [
    ("UnitIgnoreAlarm", &["unit", "boolean"]),
    ("UnitIgnoreAlarmToggled", &["unit"]),
];
/// `(unit, integer) returns boolean`: adds a signed delta to a hero's unspent skill points.
const MODIFY_SKILL_POINTS: &str = "UnitModifySkillPoints";
const STRIP_HERO_LEVEL: &str = "UnitStripHeroLevel";

#[cfg(test)]
mod cached_tests {
    use super::*;
    #[test]
    fn cached_learned_ranks_follow_current_source_rules_and_refusals_preserve_progress() {
        let mut rules = crate::hero_skills::tests::rules();
        rules.initial_level = 1;
        rules.first_rank = 1;
        rules.progression.max_level = 10;
        let budget = HeroBudget {
            abilities_per_unit: 8,
            overlay_objects: 0,
            modifications_per_ability: 0,
        };
        let original = UnitAbilities {
            hero: Some(HeroProgress {
                level: 1,
                skill_points: 1,
                experience: None,
            }),
            levels: vec![(*b"B001", 1)],
            cooldowns: vec![],
            autocast_disabled: Vec::new(),
            autocast_enabled: Vec::new(),
            autocast_revision: 0,
            autocast_order: None,
            alarm_ignored: Vec::new(),
            learnable: vec![Skill {
                alias: *b"A001",
                maximum: 3,
                required: 1,
                skip: 2,
                dependency: None,
            }],
        };
        let saved = crate::game_cache::CachedUnit {
            rawcode: *b"H001",
            client_sha256: [0; 32],
            install: "synthetic".into(),
            edition: "fixture".into(),
            hero: Some([3, 1]),
            experience: None,
            abilities: vec![(*b"A001", 2), (*b"B001", 1)],
            cooldowns: vec![(*b"A001", 2, 1.125f32.to_bits())],
            permanent_strength: 0,
            pools: [5f32, 10., 1., 2.].map(f32::to_bits),
            items: vec![],
            rally: None,
        };
        let mut restored = original.clone();
        restored.restore_cached(&saved, &rules, budget).unwrap();
        assert_eq!(restored.level(*b"A001"), 2);
        assert_eq!(restored.cooldowns, saved.cooldowns);
        assert_eq!(
            restored.hero,
            Some(HeroProgress {
                level: 3,
                skill_points: 1,
                experience: None,
            })
        );
        for case in 0..5 {
            let mut invalid = saved.clone();
            match case {
                0 => invalid.hero = Some([2, 1]),
                1 => invalid.abilities[0].1 = 4,
                2 => {
                    invalid.abilities.pop();
                }
                3 => invalid.hero = Some([3, 2]),
                _ => invalid.hero = None,
            }
            let mut untouched = original.clone();
            assert!(
                untouched.restore_cached(&invalid, &rules, budget).is_err(),
                "case {case}"
            );
            assert_eq!(untouched, original);
        }
        rules.experience = Some(std::sync::Arc::new(crate::hero_experience::tests::rules()));
        let mut with_xp = saved.clone();
        with_xp.experience = Some(crate::hero_experience::State {
            xp: 39,
            suspended: true,
        });
        restored.restore_cached(&with_xp, &rules, budget).unwrap();
        assert_eq!(
            restored.hero.as_ref().unwrap().experience,
            with_xp.experience
        );
        let before = restored.clone();
        with_xp.experience.as_mut().unwrap().xp = 0;
        assert!(restored.restore_cached(&with_xp, &rules, budget).is_err());
        assert_eq!(restored, before);
        restored.restore_cached(&saved, &rules, budget).unwrap();
        assert_eq!(restored.hero.as_ref().unwrap().experience, None);
    }

    #[test]
    fn cached_restore_preserves_source_ability_order_over_reordered_payload() {
        let mut rules = crate::hero_skills::tests::rules();
        rules.initial_level = 1;
        rules.first_rank = 1;
        rules.progression.max_level = 10;
        let budget = HeroBudget {
            abilities_per_unit: 8,
            overlay_objects: 0,
            modifications_per_ability: 0,
        };
        // Fresh source order: authored abilList (`AInv`), implicit hero alias (`AHer`), then hero learn slots (`AHhb`).
        let source = UnitAbilities {
            hero: Some(HeroProgress {
                level: 1,
                skill_points: 1,
                experience: None,
            }),
            levels: vec![(*b"AInv", 1), (*b"AHer", 1)],
            cooldowns: vec![],
            autocast_disabled: Vec::new(),
            autocast_enabled: Vec::new(),
            autocast_revision: 0,
            autocast_order: None,
            alarm_ignored: Vec::new(),
            learnable: vec![Skill {
                alias: *b"AHhb",
                maximum: 3,
                required: 1,
                skip: 2,
                dependency: None,
            }],
        };
        let expected = vec![(*b"AInv", 1), (*b"AHer", 1), (*b"AHhb", 1)];
        for abilities in [
            vec![(*b"AHer", 1), (*b"AHhb", 1), (*b"AInv", 1)],
            vec![(*b"AInv", 1), (*b"AHer", 1), (*b"AHhb", 1)],
            vec![(*b"AHhb", 1), (*b"AInv", 1), (*b"AHer", 1)],
        ] {
            let saved = crate::game_cache::CachedUnit {
                rawcode: *b"H001",
                client_sha256: [0; 32],
                install: "synthetic".into(),
                edition: "fixture".into(),
                hero: Some([1, 0]),
                experience: None,
                abilities,
                cooldowns: vec![],
                permanent_strength: 0,
                pools: [5f32, 10., 1., 2.].map(f32::to_bits),
                items: vec![],
                rally: None,
            };
            let mut restored = source.clone();
            restored.restore_cached(&saved, &rules, budget).unwrap();
            assert_eq!(restored.levels().collect::<Vec<_>>(), expected);
        }
        // Invalid rank in a reordered payload must leave the source state unchanged.
        let invalid = crate::game_cache::CachedUnit {
            rawcode: *b"H001",
            client_sha256: [0; 32],
            install: "synthetic".into(),
            edition: "fixture".into(),
            hero: Some([1, 0]),
            experience: None,
            abilities: vec![(*b"AHer", 1), (*b"AHhb", 4), (*b"AInv", 1)],
            cooldowns: vec![],
            permanent_strength: 0,
            pools: [5f32, 10., 1., 2.].map(f32::to_bits),
            items: vec![],
            rally: None,
        };
        let mut untouched = source.clone();
        assert!(untouched.restore_cached(&invalid, &rules, budget).is_err());
        assert_eq!(untouched, source);
    }

    #[test]
    fn grant_and_withdraw_keep_the_list_within_budget_and_report_overrides() {
        let mut state = UnitAbilities {
            hero: None,
            levels: vec![(*b"B001", 1)],
            cooldowns: vec![],
            autocast_disabled: vec![],
            autocast_enabled: Vec::new(),
            autocast_revision: 0,
            autocast_order: None,
            alarm_ignored: Vec::new(),
            learnable: vec![],
        };
        assert_eq!(
            state.grant(*b"A001", 1, 1),
            Err("per-unit ability budget exceeded")
        );
        assert_eq!(state.grant(*b"A001", 1, 2), Ok(true));
        assert_eq!(
            state.grant(*b"A001", 1, 2),
            Ok(false),
            "a listed alias is not appended again"
        );
        assert_eq!(state.levels, vec![(*b"B001", 1), (*b"A001", 1)]);
        assert!(state.withdraw(*b"B001"));
        assert!(!state.withdraw(*b"B001"));
        assert!(!state.has_alias_overrides(*b"A001"));
        state.cooldowns.push((*b"A001", 1, 0));
        assert!(state.has_alias_overrides(*b"A001"));
        state.cooldowns.clear();
        state.autocast_disabled.push(*b"A001");
        assert!(state.has_alias_overrides(*b"A001"));
    }
}

#[derive(Clone, Copy, Debug)]
pub struct HeroBudget {
    pub abilities_per_unit: usize,
    pub overlay_objects: usize,
    pub modifications_per_ability: usize,
}

/// Why an authored learnable row is shown but cannot be taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LearnBlock {
    Dependency,
    MaxRank,
    NoPoints,
    HeroLevel { required: i32 },
}

/// One admitted hero ability as the skill menu lists it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LearnableSkill {
    pub alias: [u8; 4],
    pub rank: i32,
    pub maximum: i32,
    /// `None` means `SelectHeroSkill` would accept this alias now.
    pub block: Option<LearnBlock>,
}

/// Learn-menu icon. Fields come from the research profiles, not the cast button.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResearchIcon {
    /// Upcoming rank displayed by the research title and number overlay.
    pub rank: i32,
    pub ability: [u8; 4],
    pub art: String,
    pub position: [usize; 2],
    pub hotkey: char,
    pub title: String,
    pub description: String,
    pub block: Option<LearnBlock>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeroProgress {
    pub level: i32,
    pub skill_points: i32,
    /// None is unadmitted or absent from an older recreation cache; never fabricated XP.
    pub experience: Option<crate::hero_experience::State>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Skill {
    alias: [u8; 4],
    maximum: i32,
    required: i32,
    skip: i32,
    dependency: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnitAbilities {
    /// Aliases switched OFF from their `UnitAbilities.auto` default.
    pub(super) autocast_disabled: Vec<[u8; 4]>,
    /// Aliases switched ON from a default of off.
    pub(super) autocast_enabled: Vec<[u8; 4]>,
    pub(super) autocast_revision: u64,
    pub(super) autocast_order: Option<(u64, i32)>,
    /// Abilities of class `Aalr` whose alarm-ignore bit (`0x80` of the ability flags) is set.
    pub(super) alarm_ignored: Vec<[u8; 4]>,
    pub hero: Option<HeroProgress>,
    levels: Vec<([u8; 4], i32)>,
    learnable: Vec<Skill>,
    /// Per-unit, one-based rank overrides; durations retain their exact f32 bits.
    pub(super) cooldowns: Vec<([u8; 4], i32, u32)>,
}
impl UnitAbilities {
    pub(crate) fn autocast_modified(&self) -> bool {
        !self.autocast_disabled.is_empty() || !self.autocast_enabled.is_empty()
    }
    pub(crate) fn alarm_modified(&self) -> bool {
        !self.alarm_ignored.is_empty()
    }
    pub(crate) fn autocast_current_order(&self) -> Option<i32> {
        self.autocast_order.map(|(_, order)| order)
    }
    pub(crate) fn clear_autocast_order(&mut self) {
        self.autocast_order = None;
    }

    pub(crate) fn mirror_snapshot(&self) -> Self {
        Self {
            hero: None,
            levels: self.levels.clone(),
            learnable: Vec::new(),
            cooldowns: Vec::new(),
            autocast_disabled: Vec::new(),
            autocast_enabled: Vec::new(),
            autocast_revision: 0,
            autocast_order: None,
            alarm_ignored: Vec::new(),
        }
    }

    pub(crate) fn cooldowns(&self) -> &[([u8; 4], i32, u32)] {
        &self.cooldowns
    }
    pub fn levels(&self) -> impl Iterator<Item = ([u8; 4], i32)> + '_ {
        self.levels.iter().copied()
    }
    pub fn level(&self, ability: [u8; 4]) -> i32 {
        self.levels
            .iter()
            .find(|(alias, _)| *alias == ability)
            .map_or(0, |(_, level)| *level)
    }
    /// Lists `ability` at `rank`. `Ok(false)` leaves the list unchanged when it is already listed.
    fn grant(
        &mut self,
        ability: [u8; 4],
        rank: i32,
        capacity: usize,
    ) -> Result<bool, &'static str> {
        if self.levels.iter().any(|(alias, _)| *alias == ability) {
            return Ok(false);
        }
        if self.levels.len() >= capacity {
            return Err("per-unit ability budget exceeded");
        }
        self.levels
            .try_reserve(1)
            .map_err(|_| "ability allocation")?;
        self.levels.push((ability, rank));
        Ok(true)
    }
    /// Drops the list entry. The caller has already refused any state this entry keys.
    fn withdraw(&mut self, ability: [u8; 4]) -> bool {
        let Some(index) = self.levels.iter().position(|(alias, _)| *alias == ability) else {
            return false;
        };
        self.levels.remove(index);
        true
    }
    fn is_learnable(&self, ability: [u8; 4]) -> bool {
        self.learnable.iter().any(|skill| skill.alias == ability)
    }
    /// Project ranks onto freshly prepared source abilities and hero slots.
    pub(in super::super) fn cache_levels(
        &self,
        ranks: &[([u8; 4], i32)],
    ) -> Result<Vec<([u8; 4], i32)>, String> {
        let mut levels = Vec::new();
        levels
            .try_reserve_exact(
                self.levels
                    .len()
                    .checked_add(ranks.len())
                    .ok_or("cached ability count overflow")?,
            )
            .map_err(|_| "cached ability allocation failed")?;
        levels.extend_from_slice(&self.levels);
        for skill in &self.learnable {
            if let Some(&(alias, rank)) = ranks.iter().find(|(alias, _)| *alias == skill.alias) {
                if rank <= 0 {
                    return Err("cached learned rank is not positive".into());
                }
                if let Some((_, level)) = levels.iter_mut().find(|(saved, _)| *saved == alias) {
                    *level = rank;
                } else {
                    levels.push((alias, rank));
                }
            }
        }
        Ok(levels)
    }
    /// Cooldown overrides or autocast state keyed by `ability`.
    fn has_alias_overrides(&self, ability: [u8; 4]) -> bool {
        self.cooldowns.iter().any(|(alias, _, _)| *alias == ability)
            || self.autocast_disabled.contains(&ability)
            || self.autocast_enabled.contains(&ability)
            || self.alarm_ignored.contains(&ability)
    }
    fn capacity(&self) -> Result<i32, String> {
        self.learnable.iter().try_fold(0i32, |sum, skill| {
            sum.checked_add((skill.maximum - self.level(skill.alias)).max(0))
                .ok_or_else(|| "hero skill capacity overflow".into())
        })
    }
    fn restore_cached(
        &mut self,
        saved: &crate::game_cache::CachedUnit,
        rules: &Rules,
        budget: HeroBudget,
    ) -> Result<(), String> {
        saved.validate()?;
        if saved.abilities.len() > budget.abilities_per_unit {
            return Err("cached ability count exceeds current admission".into());
        }
        let hero = match (&self.hero, saved.hero) {
            (Some(_), Some([level, skill_points]))
                if level >= rules.initial_level && level <= rules.progression.max_level =>
            {
                Some(HeroProgress {
                    level,
                    skill_points,
                    experience: saved.experience,
                })
            }
            (None, None) => None,
            _ => return Err("cached hero class/level differs from current source rules".into()),
        };
        for (alias, initial) in &self.levels {
            if !self.learnable.iter().any(|skill| skill.alias == *alias)
                && !saved.abilities.contains(&(*alias, *initial))
            {
                return Err("cached unit lacks a current source ability".into());
            }
        }
        for (alias, level) in &saved.abilities {
            if let Some(skill) = self.learnable.iter().find(|skill| skill.alias == *alias) {
                let hero = hero.as_ref().ok_or("cached learned rank without a hero")?;
                let required = skill
                    .skip
                    .checked_mul((*level - rules.first_rank).max(0))
                    .and_then(|n| n.checked_add(skill.required))
                    .ok_or("cached skill requirement overflow")?;
                if *level < rules.first_rank || *level > skill.maximum || hero.level < required {
                    return Err("cached rank exceeds current learning rules".into());
                }
            } else if !self.levels.contains(&(*alias, *level)) {
                return Err("cached ability is absent from current unit data".into());
            }
        }
        let levels = self.cache_levels(&saved.abilities)?;
        let mut candidate = self.clone();
        if let (Some(hero), Some(experience_rules), Some(experience)) =
            (&hero, &rules.experience, saved.experience)
            && experience_rules
                .thresholds
                .level_for(rules.initial_level, experience.xp)?
                != hero.level
        {
            return Err("cached XP differs from source hero level".into());
        }
        candidate.levels = levels;
        candidate.hero = hero;
        candidate.cooldowns = saved.cooldowns.clone();
        let capacity = candidate.capacity()?;
        if candidate
            .hero
            .as_ref()
            .is_some_and(|hero| hero.skill_points > capacity)
        {
            return Err("cached skill points exceed current capacity".into());
        }
        *self = candidate;
        Ok(())
    }
}

pub(crate) struct Admission {
    pub(crate) tables: std::sync::Arc<DefaultTables>,
    catalog_origin: crate::scripts::AssetIdentity,
    overlay: Overlay,
    rules: Rules,
    budget: HeroBudget,
    learn: bool,
    level: bool,
    points: bool,
    ability: bool,
    /// Admitted `GetHeroStr`, `GetHeroAgi`, `GetHeroInt` in `ATTRIBUTES` order.
    attributes: [bool; 3],
    /// Admitted `SetHeroStr`, `SetHeroAgi`, `SetHeroInt` in `SET_ATTRIBUTES` order.
    set_attributes: [bool; 3],
    cooldown_natives: [bool; cooldown::NATIVES.len()],
    experience_natives: [bool; experience::NATIVES.len()],
    /// Admitted `UnitAddAbility`, `UnitRemoveAbility` in that order.
    ability_edit: [bool; 2],
    /// Admitted `UnitIgnoreAlarm`, `UnitIgnoreAlarmToggled` in `ALARM_NATIVES` order.
    alarm_natives: [bool; 2],
    /// Admitted `UnitModifySkillPoints`.
    modify_skill_points: bool,
    /// Admitted `UnitStripHeroLevel`.
    strip_hero_level: bool,
}

impl ObjectHost {
    pub(in super::super) fn restore_cached_abilities(
        &self,
        state: &mut UnitAbilities,
        saved: &crate::game_cache::CachedUnit,
    ) -> Result<(), Error> {
        let fail = |detail: &str| self.hero_error("RestoreUnit", detail.into());
        let input = self
            .admitted_units()?
            .heroes
            .as_ref()
            .ok_or_else(|| fail("cached ability rules missing"))?;
        for (alias, rank, _) in &saved.cooldowns {
            if *rank
                > input
                    .number(*alias, "levels")
                    .map_err(|e| self.hero_error("RestoreUnit", e))?
            {
                return Err(fail("cached cooldown rank exceeds current source levels"));
            }
            self.hero_ability_level_cell(*alias, "Cool", *rank, FieldKind::Unreal)
                .map_err(|e| self.hero_error("RestoreUnit", e))?;
        }
        state
            .restore_cached(saved, &input.rules, input.budget)
            .map_err(|detail| self.hero_error("RestoreUnit", detail))
    }
    pub(crate) fn unit_implicit_hero_alias(&self) -> Option<[u8; 4]> {
        self.units
            .as_ref()?
            .heroes
            .as_ref()
            .map(|input| input.rules.hero_alias)
    }
    pub(crate) fn admitted_morph_rules(
        &self,
    ) -> Option<Result<Arc<crate::unit_morph_rules::Rules>, String>> {
        Some(self.units.as_ref()?.heroes.as_ref()?.rules.morph.clone())
    }
    pub(crate) fn admitted_autocast_rules(&self) -> Result<&crate::autocast_rules::Rules, String> {
        self.heroes_admission()?
            .rules
            .autocast
            .as_deref()
            .map_err(Clone::clone)
    }
    pub(crate) fn admitted_root_rules(
        &self,
    ) -> Option<Result<Arc<crate::unit_root_rules::Rules>, String>> {
        Some(self.units.as_ref()?.heroes.as_ref()?.rules.root.clone())
    }
    pub(crate) fn admitted_mirror_rules(
        &self,
    ) -> Option<Result<Arc<crate::mirror_image_rules::Rules>, String>> {
        Some(
            self.units
                .as_ref()?
                .heroes
                .as_ref()?
                .rules
                .mirror_image
                .clone(),
        )
    }
    pub(crate) fn hero_initial_level(&self) -> Option<i32> {
        self.units
            .as_ref()?
            .heroes
            .as_ref()
            .map(|input| input.rules.initial_level)
    }

    /// Retain the caller's existing tables; scalar W3A learning-field overrides stay explicit.
    pub fn with_hero_skills(
        mut self,
        tables: impl Into<std::sync::Arc<DefaultTables>>,
        catalog_origin: crate::scripts::AssetIdentity,
        overlay: Overlay,
        rules: Rules,
        budget: HeroBudget,
    ) -> Result<Self, Error> {
        let tables = tables.into();
        let fail = |s: &str| self.inner.error(LEARN, Failure::HeroSkills(s.into()));
        let units = self.admitted_units()?;
        if units.heroes.is_some() || units.records != 0 {
            return Err(fail("admit once, before unit creation"));
        }
        if tables.identity().install != catalog_origin.source
            || tables.identity().edition_version.is_empty()
            || [
                &catalog_origin.source,
                &catalog_origin.edition,
                &catalog_origin.version,
            ]
            .iter()
            .any(|s| s.trim().is_empty())
        {
            return Err(fail(
                "ability tables do not identify the selected unit catalog",
            ));
        }
        if overlay.mods.len().saturating_add(overlay.custom.len()) > budget.overlay_objects
            || overlay
                .mods
                .values()
                .chain(overlay.custom.values().map(|(_, mods)| mods))
                .any(|mods| mods.len() > budget.modifications_per_ability)
        {
            return Err(fail("ability overlay budget exceeded"));
        }
        let mut present = [false; 7];
        for (index, (name, args, result)) in [
            (LEARN, &["unit", "integer"][..], "nothing"),
            (LEVEL, &["unit"][..], "integer"),
            (POINTS, &["unit"][..], "integer"),
            (ABILITY, &["unit", "integer"][..], "integer"),
            (ATTRIBUTES[0].0, &["unit", "boolean"][..], "integer"),
            (ATTRIBUTES[1].0, &["unit", "boolean"][..], "integer"),
            (ATTRIBUTES[2].0, &["unit", "boolean"][..], "integer"),
        ]
        .into_iter()
        .enumerate()
        {
            let Some(native) = self.inner.program.natives().get(name) else {
                continue;
            };
            Self::contract(
                &self.inner,
                name,
                args,
                result,
                name != LEARN && native.is_constant,
                Some(KIND),
            )?;
            if native.source != units.declaration_source {
                return Err(self.inner.error(name, Failure::Source));
            }
            present[index] = true;
        }
        let mut set_attributes = [false; 3];
        for (index, (name, _)) in SET_ATTRIBUTES.into_iter().enumerate() {
            let Some(native) = self.inner.program.natives().get(name) else {
                continue;
            };
            Self::contract(
                &self.inner,
                name,
                &["unit", "integer", "boolean"],
                "nothing",
                false,
                Some(KIND),
            )?;
            if native.source != units.declaration_source {
                return Err(self.inner.error(name, Failure::Source));
            }
            set_attributes[index] = true;
        }
        let [
            learn,
            level,
            points,
            ability,
            strength,
            agility,
            intelligence,
        ] = present;
        for (name, result) in [
            ("GetLevelingUnit", "unit"),
            ("GetLearningUnit", "unit"),
            ("GetLearnedSkill", "integer"),
            ("GetLearnedSkillLevel", "integer"),
        ] {
            if let Some(native) = self.inner.program.natives().get(name) {
                Self::contract(&self.inner, name, &[], result, true, None)?;
                if native.source != units.declaration_source {
                    return Err(self.inner.error(name, Failure::Source));
                }
            }
        }
        let mut cooldown_natives = [false; cooldown::NATIVES.len()];
        for (index, (name, params, result)) in cooldown::NATIVES.into_iter().enumerate() {
            if let Some(native) = self.inner.program.natives().get(name) {
                Self::contract(
                    &self.inner,
                    name,
                    params,
                    result,
                    false,
                    params.contains(&KIND).then_some(KIND),
                )?;
                if native.source != units.declaration_source {
                    return Err(self.inner.error(name, Failure::Source));
                }
                cooldown_natives[index] = true;
            }
        }
        let mut ability_edit = [false; 2];
        for (index, name) in [ADD_ABILITY, REMOVE_ABILITY].into_iter().enumerate() {
            if let Some(native) = self.inner.program.natives().get(name) {
                Self::contract(
                    &self.inner,
                    name,
                    &["unit", "integer"],
                    "boolean",
                    false,
                    Some(KIND),
                )?;
                if native.source != units.declaration_source {
                    return Err(self.inner.error(name, Failure::Source));
                }
                ability_edit[index] = true;
            }
        }
        let mut alarm_natives = [false; 2];
        for (index, (name, params)) in ALARM_NATIVES.into_iter().enumerate() {
            if let Some(native) = self.inner.program.natives().get(name) {
                Self::contract(&self.inner, name, params, "boolean", false, Some(KIND))?;
                if native.source != units.declaration_source {
                    return Err(self.inner.error(name, Failure::Source));
                }
                alarm_natives[index] = true;
            }
        }
        let mut modify_skill_points = false;
        if let Some(native) = self.inner.program.natives().get(MODIFY_SKILL_POINTS) {
            Self::contract(
                &self.inner,
                MODIFY_SKILL_POINTS,
                &["unit", "integer"],
                "boolean",
                false,
                Some(KIND),
            )?;
            if native.source != units.declaration_source {
                return Err(self.inner.error(MODIFY_SKILL_POINTS, Failure::Source));
            }
            modify_skill_points = true;
        }
        let mut strip_hero_level = false;
        if let Some(native) = self.inner.program.natives().get(STRIP_HERO_LEVEL) {
            Self::contract(
                &self.inner,
                STRIP_HERO_LEVEL,
                &["unit", "integer"],
                "boolean",
                false,
                Some(KIND),
            )?;
            if native.source != units.declaration_source {
                return Err(self.inner.error(STRIP_HERO_LEVEL, Failure::Source));
            }
            strip_hero_level = true;
        }
        let mut experience_natives = [false; experience::NATIVES.len()];
        if rules.experience.is_some() {
            for (index, (name, params, result)) in experience::NATIVES.into_iter().enumerate() {
                if let Some(native) = self.inner.program.natives().get(name) {
                    Self::contract(
                        &self.inner,
                        name,
                        params,
                        result,
                        native.is_constant,
                        Some(KIND),
                    )?;
                    if native.source != units.declaration_source {
                        return Err(self.inner.error(name, Failure::Source));
                    }
                    experience_natives[index] = true;
                }
            }
        }
        self.units.as_mut().expect("admitted").heroes = Some(Admission {
            tables,
            catalog_origin,
            overlay,
            rules,
            budget,
            learn,
            level,
            points,
            ability,
            attributes: [strength, agility, intelligence],
            set_attributes,
            cooldown_natives,
            experience_natives,
            ability_edit,
            alarm_natives,
            modify_skill_points,
            strip_hero_level,
        });
        Ok(self)
    }

    pub(in super::super) fn prepare_unit_abilities(
        &self,
        definition: &Definition,
    ) -> Result<Option<UnitAbilities>, Error> {
        let Some(input) = self.admitted_units()?.heroes.as_ref() else {
            return Ok(None);
        };
        let result = || -> Result<UnitAbilities, String> {
            let mut state = UnitAbilities {
                hero: None,
                levels: Vec::new(),
                learnable: Vec::new(),
                cooldowns: Vec::new(),
                autocast_disabled: Vec::new(),
                autocast_enabled: Vec::new(),
                autocast_revision: 0,
                autocast_order: None,
                alarm_ignored: Vec::new(),
            };
            for alias in ability_list(definition, "abilList", input.budget.abilities_per_unit)? {
                // The unit creator (0x66ffda) ignores the result of the ability factory
                // (0xaf3ba0), which returns no ability for an id without an object-data row.
                // See `docs/re-notes/custom-object-resolution.md`.
                if !input.defined(alias)? {
                    continue;
                }
                // Resolve the same alias even when a custom row shares a stock code.
                input.number(alias, "levels")?;
                state
                    .levels
                    .try_reserve(1)
                    .map_err(|_| "ability allocation")?;
                state.levels.push((alias, input.rules.first_rank));
            }
            if definition.rawcode[0].is_ascii_uppercase() {
                if state.level(input.rules.hero_alias) == 0 {
                    if state.levels.len() >= input.budget.abilities_per_unit {
                        return Err("per-unit ability budget exceeded".into());
                    }
                    state
                        .levels
                        .try_reserve(1)
                        .map_err(|_| "hero component allocation")?;
                    state
                        .levels
                        .push((input.rules.hero_alias, input.rules.first_rank));
                }
                let list = ability_list(definition, "heroAbilList", input.rules.slots)?;
                if list.len().saturating_add(state.levels.len()) > input.budget.abilities_per_unit {
                    return Err("per-unit ability budget exceeded".into());
                }
                for alias in list {
                    let maximum = input.number(alias, "levels")?;
                    let required = input.number(alias, "reqLevel")?;
                    let skip = input.number(alias, "levelSkip")?;
                    if maximum < 0 || required < 0 || skip < 0 {
                        return Err(format!("{alias:?}: negative learning rule"));
                    }
                    let dependency = input.requirements(alias)?;
                    state
                        .learnable
                        .try_reserve(1)
                        .map_err(|_| "skill allocation")?;
                    state.learnable.push(Skill {
                        alias,
                        maximum,
                        required,
                        skip: if skip == 0 {
                            input.rules.progression.ability_level_skip
                        } else {
                            skip
                        },
                        dependency,
                    });
                }
                let capacity = state.learnable.iter().try_fold(0i32, |sum, skill| {
                    sum.checked_add(skill.maximum)
                        .ok_or("initial skill capacity overflow")
                })?;
                state.hero = Some(HeroProgress {
                    level: input.rules.initial_level,
                    skill_points: input.rules.initial_points.min(capacity),
                    experience: input.rules.experience.as_ref().map(|rules| rules.initial),
                });
                state
                    .levels
                    .try_reserve(state.learnable.len())
                    .map_err(|_| "learned ability allocation")?;
            }
            Ok(state)
        };
        result()
            .map(Some)
            .map_err(|e| self.hero_error("CreateUnit", e))
    }

    fn hero_error(&self, name: &str, detail: String) -> Error {
        let mut error = self.inner.error(name, Failure::HeroSkills(detail));
        if let Some(input) = self.units.as_ref().and_then(|u| u.heroes.as_ref()) {
            error.source_context.push_str(&format!(
                "; ability tables {:?}; selected catalog {:?}; hero rules {:?}",
                input.tables.identity(),
                input.catalog_origin,
                input.rules.origin()
            ));
        }
        error
    }

    pub(super) fn hero_native(
        &mut self,
        name: &str,
        args: &[Value],
    ) -> Option<Result<Value, Error>> {
        let input = self.units.as_ref()?.heroes.as_ref()?;
        if let Some(index) = experience::NATIVES
            .iter()
            .position(|(native, _, _)| *native == name)
        {
            return input.experience_natives[index].then(|| self.hero_experience_call(name, args));
        }
        if let Some(index) = cooldown::NATIVES
            .iter()
            .position(|(native, _, _)| *native == name)
        {
            return input.cooldown_natives[index].then(|| self.ability_cooldown_call(name, args));
        }
        if let Some(index) = ATTRIBUTES.iter().position(|(native, _)| *native == name) {
            let (_, stat) = ATTRIBUTES[index];
            return input.attributes[index].then(|| self.hero_attribute(name, stat, args));
        }
        if let Some(index) = SET_ATTRIBUTES
            .iter()
            .position(|(native, _)| *native == name)
        {
            let (_, stat) = SET_ATTRIBUTES[index];
            return input.set_attributes[index].then(|| self.set_hero_attribute(name, stat, args));
        }
        if name == MODIFY_SKILL_POINTS {
            return input
                .modify_skill_points
                .then(|| self.unit_modify_skill_points(args));
        }
        if name == STRIP_HERO_LEVEL {
            return input
                .strip_hero_level
                .then(|| self.unit_strip_hero_level(args));
        }
        if let Some(index) = [ADD_ABILITY, REMOVE_ABILITY]
            .iter()
            .position(|native| *native == name)
        {
            return input.ability_edit[index].then(|| self.unit_ability_edit(name, args));
        }
        if let Some(index) = ALARM_NATIVES.iter().position(|(native, _)| *native == name) {
            return input.alarm_natives[index].then(|| self.unit_alarm_call(name, args));
        }
        if !match name {
            LEARN => input.learn,
            LEVEL => input.level,
            POINTS => input.points,
            ABILITY => input.ability,
            _ => false,
        } {
            return None;
        }
        Some(self.hero_call(name, args))
    }

    /// Growth-derived attribute of an admitted hero. Without `includeBonuses` the total holds
    /// the base and retained permanent strength only; held passive items are read only with it.
    fn hero_attribute(&self, name: &str, stat: &str, args: &[Value]) -> Result<Value, Error> {
        let [unit, Value::Bool(include_bonuses)] = args else {
            return Err(self.hero_error(name, "unit and includeBonuses required".into()));
        };
        let unit = match unit {
            Value::Null => return Ok(Value::Int(0)),
            Value::Handle(unit) => *unit,
            _ => return Err(self.hero_error(name, "unit identity required".into())),
        };
        // A removed unit fails the handle gate of the native wrapper, so it reads zero.
        // Dead units pass that gate, and their combat state is not consulted here.
        if matches!(self.inner.entry(unit)?, Entry::RemovedUnit { .. }) {
            return Ok(Value::Int(0));
        }
        let record = self.created_unit(unit, name)?;
        if record.illusion.is_some() {
            return Ok(Value::Int(0));
        }
        let state = record
            .abilities
            .as_ref()
            .ok_or_else(|| self.hero_error(name, "ability state not admitted".into()))?;
        // Non-hero units take the wrapper's uppercase-rawcode branch, which returns 0. The
        // constant-zero registration returns 0 too, so this holds for either binding.
        let Some(hero) = &state.hero else {
            return Ok(Value::Int(0));
        };
        let bonus = if *include_bonuses {
            self.unit_hero_bonus(unit)?
        } else {
            AttributeBonus {
                strength: record.permanent_strength,
                agility: self.hero_permanent_agility.get(&unit).copied().unwrap_or(0),
                intelligence: self
                    .hero_permanent_intelligence
                    .get(&unit)
                    .copied()
                    .unwrap_or(0),
                ..AttributeBonus::default()
            }
        };
        let initial = self
            .hero_initial_level()
            .ok_or_else(|| self.hero_error(name, "hero rules not admitted".into()))?;
        let value = Self::derive_hero_attribute(
            &record.definition,
            Some((initial, hero.level)),
            bonus,
            stat,
        )
        .map_err(|e| self.hero_error(name, e))?;
        // `i32::MAX as f32` rounds up to 2147483648.0, so this admits values
        // whose `as i32` saturates to i32::MAX rather than refusing them.
        if f64::from(value) > f64::from(i32::MAX) {
            return Err(self.hero_error(name, format!("hero attribute {stat} exceeds integer")));
        }
        Ok(Value::Int(value as i32))
    }

    /// `SetHeroStr` (`0x4a8ac0` -> `0x69db30` -> `0xb3dd30`), `SetHeroAgi` (`0x4a87d0` ->
    /// `0x69c990` -> `0xb3dbb0`), `SetHeroInt` (`0x4a8840` -> `0x69ce80` -> `0xb3dcc0`).
    /// Null, removed, non-hero and illusion units are silent no-ops. The `delta` from the
    /// current base/permanent value is applied to the hero's permanent attribute offset;
    /// `permanent` chooses flat pool delta (`0x6be8c0`/`0x680350` mode 2) versus
    /// ratio-preserving repricing (mode 1) for STR/INT vitals.
    fn set_hero_attribute(
        &mut self,
        name: &str,
        stat: &str,
        args: &[Value],
    ) -> Result<Value, Error> {
        let [unit, Value::Int(new_value), Value::Bool(permanent)] = args else {
            return Err(self.hero_error(name, "unit, value and permanent flag required".into()));
        };
        let unit = match unit {
            Value::Null => return Ok(Value::Null),
            Value::Handle(unit) => *unit,
            _ => return Err(self.hero_error(name, "unit identity required".into())),
        };
        if matches!(self.inner.entry(unit)?, Entry::RemovedUnit { .. }) {
            return Ok(Value::Null);
        }
        let record = self.created_unit(unit, name)?;
        if record.illusion.is_some() {
            return Ok(Value::Null);
        }
        let state = record
            .abilities
            .as_ref()
            .ok_or_else(|| self.hero_error(name, "ability state not admitted".into()))?;
        let Some(hero) = &state.hero else {
            return Ok(Value::Null);
        };
        if *new_value < 0 {
            return Err(self.hero_error(
                name,
                format!("negative hero attribute {stat} is unsupported"),
            ));
        }
        let initial = self
            .hero_initial_level()
            .ok_or_else(|| self.hero_error(name, "hero rules not admitted".into()))?;
        let permanent_only = AttributeBonus {
            strength: record.permanent_strength,
            agility: self.hero_permanent_agility.get(&unit).copied().unwrap_or(0),
            intelligence: self
                .hero_permanent_intelligence
                .get(&unit)
                .copied()
                .unwrap_or(0),
            ..AttributeBonus::default()
        };
        let current = Self::derive_hero_attribute(
            &record.definition,
            Some((initial, hero.level)),
            permanent_only,
            stat,
        )
        .map_err(|e| self.hero_error(name, e))?;
        if f64::from(current) > f64::from(i32::MAX) {
            return Err(self.hero_error(name, format!("hero attribute {stat} exceeds integer")));
        }
        let delta = new_value.checked_sub(current as i32).ok_or_else(|| {
            self.hero_error(name, format!("hero attribute {stat} delta overflow"))
        })?;
        if delta == 0 {
            return Ok(Value::Null);
        }
        let combined = self.unit_hero_bonus(unit)?;
        let (next_permanent, combined_current) = match stat {
            "STR" => (
                record.permanent_strength.checked_add(delta),
                combined.strength,
            ),
            "AGI" => (
                self.hero_permanent_agility
                    .get(&unit)
                    .copied()
                    .unwrap_or(0)
                    .checked_add(delta),
                combined.agility,
            ),
            "INT" => (
                self.hero_permanent_intelligence
                    .get(&unit)
                    .copied()
                    .unwrap_or(0)
                    .checked_add(delta),
                combined.intelligence,
            ),
            _ => unreachable!("known attribute stat"),
        };
        let next_permanent = next_permanent
            .ok_or_else(|| self.hero_error(name, format!("permanent {stat} overflows")))?;
        combined_current
            .checked_add(delta)
            .ok_or_else(|| self.hero_error(name, format!("combined hero {stat} overflows")))?;
        let next_vitals = if let Some(mut vitals) = record.vitals {
            let dead = record.combat.as_ref().is_some_and(|combat| combat.dead);
            match stat {
                "STR" => {
                    let per_str = self
                        .life_per_strength()
                        .ok_or_else(|| self.hero_error(name, "life per strength missing".into()))?;
                    let (life, max_life) = if *permanent {
                        let change = crate::inventory_powerup_host::scale_life_component(
                            delta as f32 * per_str,
                            record.health_handicap,
                            self.health_rounding(),
                        );
                        let next_max = vitals.max_life + change;
                        if !change.is_finite() || !next_max.is_finite() || next_max <= 0.0 {
                            return Err(self.hero_error(
                                name,
                                "permanent strength life change produces invalid max life".into(),
                            ));
                        }
                        let next_life = if dead {
                            0.0
                        } else {
                            (vitals.life + change).clamp(1.0, next_max)
                        };
                        (next_life, next_max)
                    } else {
                        let (life, max_life) = crate::inventory_powerup_host::reprice_life_scaled(
                            vitals.life,
                            vitals.max_life,
                            per_str,
                            delta,
                            record.health_handicap,
                            self.health_rounding(),
                        )
                        .map_err(|e| self.hero_error(name, e))?;
                        crate::inventory_powerup_host::clamp_life_pools(life, max_life, dead)
                    };
                    vitals.life = life;
                    vitals.max_life = max_life;
                }
                "INT" => {
                    let per_int = self.mana_per_intelligence().ok_or_else(|| {
                        self.hero_error(name, "mana per intelligence missing".into())
                    })?;
                    let (mana, max_mana) = if *permanent {
                        let change =
                            crate::inventory_powerup_host::round_life(delta as f32 * per_int);
                        let next_max = vitals.max_mana + change;
                        if !change.is_finite() || !next_max.is_finite() || next_max < 0.0 {
                            return Err(self.hero_error(
                                name,
                                "permanent intelligence mana change produces invalid max mana"
                                    .into(),
                            ));
                        }
                        ((vitals.mana + change).clamp(0.0, next_max), next_max)
                    } else {
                        let (mana, max_mana) = crate::inventory_powerup_host::reprice_mana(
                            vitals.mana,
                            vitals.max_mana,
                            per_int,
                            delta,
                        )
                        .map_err(|e| self.hero_error(name, e))?;
                        crate::inventory_powerup_host::clamp_mana_pools(mana, max_mana)
                    };
                    vitals.mana = mana;
                    vitals.max_mana = max_mana;
                }
                "AGI" => {}
                _ => unreachable!("known attribute stat"),
            }
            Some(vitals)
        } else {
            None
        };
        match stat {
            "STR" => {
                let Entry::Unit { record } = self.inner.entry_mut(unit)? else {
                    unreachable!("matched a unit above")
                };
                record.permanent_strength = next_permanent;
            }
            "AGI" => {
                if next_permanent == 0 {
                    self.hero_permanent_agility.remove(&unit);
                } else {
                    self.hero_permanent_agility.insert(unit, next_permanent);
                }
            }
            "INT" => {
                if next_permanent == 0 {
                    self.hero_permanent_intelligence.remove(&unit);
                } else {
                    self.hero_permanent_intelligence
                        .insert(unit, next_permanent);
                }
            }
            _ => unreachable!("known attribute stat"),
        }
        if let Some(vitals) = next_vitals {
            let Entry::Unit { record } = self.inner.entry_mut(unit)? else {
                unreachable!("matched a unit above")
            };
            record.vitals = Some(vitals);
        }
        Ok(Value::Null)
    }

    /// `UnitIgnoreAlarm` and `UnitIgnoreAlarmToggled` (`0x4af2d0`, `0x4af330`): the first ability
    /// of the unit whose class code is the alarm class (`0x6d6570`), no ability returning false.
    /// The set native stores the flag in state bit `0x80` of that ability and returns true; the
    /// query returns the bit.
    fn unit_alarm_call(&mut self, name: &str, args: &[Value]) -> Result<Value, Error> {
        let (unit, set) = match args {
            [unit] if name == ALARM_NATIVES[1].0 => (unit, None),
            [unit, Value::Bool(flag)] if name == ALARM_NATIVES[0].0 => (unit, Some(*flag)),
            _ => return Err(self.hero_error(name, "unit and flag required".into())),
        };
        let unit = match unit {
            Value::Null => return Ok(Value::Bool(false)),
            Value::Handle(unit) => *unit,
            _ => return Err(self.hero_error(name, "unit identity required".into())),
        };
        if matches!(self.inner.entry(unit)?, Entry::RemovedUnit { .. }) {
            return Ok(Value::Bool(false));
        }
        let code = self
            .heroes_admission()
            .map_err(|detail| self.hero_error(name, detail))?
            .rules
            .autocast
            .as_ref()
            .map_err(|detail| self.hero_error(name, detail.clone()))?
            .alarm_code
            .ok_or_else(|| self.hero_error(name, "alarm class code not read".into()))?;
        let record = self.created_unit(unit, name)?;
        let state = record
            .abilities
            .as_ref()
            .ok_or_else(|| self.hero_error(name, "ability state not admitted".into()))?;
        let mut found = None;
        for (alias, _) in state.levels() {
            let text = self
                .ability_data_text(alias, "code")
                .map_err(|detail| self.hero_error(name, detail))?;
            if text.as_bytes() == code {
                found = Some(alias);
                break;
            }
        }
        let Some(alias) = found else {
            return Ok(Value::Bool(false));
        };
        let Some(flag) = set else {
            return Ok(Value::Bool(state.alarm_ignored.contains(&alias)));
        };
        let Entry::Unit { record } = self.inner.entry_mut(unit)? else {
            unreachable!("matched a unit above")
        };
        let ignored = &mut record.abilities.as_mut().expect("checked").alarm_ignored;
        ignored.retain(|held| *held != alias);
        if flag {
            if ignored.try_reserve(1).is_err() {
                return Err(self.hero_error(name, "alarm state allocation".into()));
            }
            ignored.push(alias);
        }
        Ok(Value::Bool(true))
    }

    /// Adds or removes one entry of the unit's ability list, which the command card, the
    /// `GetUnitAbilityLevel` query and the family hosts read. Adding grants the alias at the
    /// admitted first rank and returns false when it is already listed. Removing returns false
    /// when the alias is not listed. Hero progression entries refuse, since their learn and
    /// remove effects are not derived here. Removal also refuses the families whose runtime
    /// state is keyed by the unit, and aliases holding cooldown or autocast-off records.
    /// `UnitModifySkillPoints` (`0x4af4b0` -> `0x697730` -> `0xb3f670`, see
    /// `docs/re-notes/hero-skill-points.md`). Null, removed, non-hero and illusion units return
    /// false. A decrease is limited to the unspent points and an increase to the unlearned ranks
    /// of the hero skill slots; the call is true whenever the first limit leaves a nonzero delta,
    /// even when the second limit then applies nothing.
    fn unit_modify_skill_points(&mut self, args: &[Value]) -> Result<Value, Error> {
        let [unit, Value::Int(delta)] = args else {
            return Err(self.hero_error(MODIFY_SKILL_POINTS, "unit and delta required".into()));
        };
        let unit = match unit {
            Value::Null => return Ok(Value::Bool(false)),
            Value::Handle(unit) => *unit,
            _ => return Err(self.hero_error(MODIFY_SKILL_POINTS, "unit identity required".into())),
        };
        if matches!(self.inner.entry(unit)?, Entry::RemovedUnit { .. }) {
            return Ok(Value::Bool(false));
        }
        let record = self.created_unit(unit, MODIFY_SKILL_POINTS)?;
        if record.illusion.is_some() {
            return Ok(Value::Bool(false));
        }
        let state = record.abilities.as_ref().ok_or_else(|| {
            self.hero_error(MODIFY_SKILL_POINTS, "ability state not admitted".into())
        })?;
        let Some(hero) = &state.hero else {
            return Ok(Value::Bool(false));
        };
        // The native negates in 32 bits, so i32::MIN is not clamped by the unspent points.
        let mut change = *delta;
        if change.wrapping_neg() > hero.skill_points {
            change = hero.skill_points.wrapping_neg();
        }
        if change == 0 {
            return Ok(Value::Bool(false));
        }
        let room = state
            .capacity()
            .map_err(|e| self.hero_error(MODIFY_SKILL_POINTS, e))?;
        let points = hero.skill_points.wrapping_add(change.min(room));
        let Entry::Unit { record } = self.inner.entry_mut(unit)? else {
            unreachable!()
        };
        record
            .abilities
            .as_mut()
            .expect("admitted")
            .hero
            .as_mut()
            .expect("hero")
            .skill_points = points;
        Ok(Value::Bool(true))
    }

    /// Lower a hero's level per Legacy `UnitStripHeroLevel` (`0x4af870` -> `0x69ea60` ->
    /// `0xb40c10`): clamp `how_many` unsigned to `level`, strip skills whose level requirement
    /// exceeds each new level, else decrement unspent skill points or the highest-ranked learned
    /// hero ability, and clamp XP to the new level threshold (or 0 when stripping at level 1).
    fn unit_strip_hero_level(&mut self, args: &[Value]) -> Result<Value, Error> {
        let [unit, Value::Int(how_many)] = args else {
            return Err(self.hero_error(STRIP_HERO_LEVEL, "unit and level count required".into()));
        };
        let unit = match unit {
            Value::Null => return Ok(Value::Bool(false)),
            Value::Handle(unit) => *unit,
            _ => return Err(self.hero_error(STRIP_HERO_LEVEL, "unit identity required".into())),
        };
        if matches!(self.inner.entry(unit)?, Entry::RemovedUnit { .. }) {
            return Ok(Value::Bool(false));
        }
        let record = self.created_unit(unit, STRIP_HERO_LEVEL)?;
        if record.illusion.is_some() {
            return Ok(Value::Bool(false));
        }
        let state = record.abilities.as_ref().ok_or_else(|| {
            self.hero_error(STRIP_HERO_LEVEL, "ability state not admitted".into())
        })?;
        let Some(hero) = &state.hero else {
            return Ok(Value::Bool(false));
        };
        if hero.level <= 1 && hero.experience.is_none_or(|xp| xp.xp == 0) {
            return Ok(Value::Bool(false));
        }
        let steps = (*how_many as u32).min(hero.level.max(0) as u32);
        if steps == 0 {
            return Ok(Value::Bool(false));
        }
        let initial = self.hero_initial_level();
        let xp_rules = self
            .admitted_units()?
            .heroes
            .as_ref()
            .and_then(|h| h.rules.experience.as_ref());
        let mut level = hero.level;
        let mut skill_points = hero.skill_points;
        let mut experience = hero.experience;
        let mut levels = state.levels.clone();
        let mut changed = false;
        for _ in 0..steps {
            if level <= 1 {
                if let Some(xp) = experience.as_mut() {
                    xp.xp = 0;
                    changed = true;
                }
                break;
            }
            level -= 1;
            let mut stripped_any = false;
            for skill in &state.learnable {
                let Some(pos) = levels.iter().position(|(alias, _)| *alias == skill.alias) else {
                    continue;
                };
                let mut rank = levels[pos].1;
                let mut removed = 0i32;
                while rank > 0 {
                    let req = skill
                        .required
                        .saturating_add(rank.saturating_sub(1).saturating_mul(skill.skip));
                    if level >= req {
                        break;
                    }
                    rank -= 1;
                    removed += 1;
                }
                if removed > 0 {
                    stripped_any = true;
                    if rank == 0 {
                        levels.remove(pos);
                    } else {
                        levels[pos].1 = rank;
                    }
                }
            }
            if !stripped_any {
                if skill_points > 0 {
                    skill_points -= 1;
                } else {
                    let mut best: Option<(usize, i32)> = None;
                    for skill in &state.learnable {
                        let Some(pos) = levels.iter().position(|(alias, _)| *alias == skill.alias)
                        else {
                            continue;
                        };
                        let rank = levels[pos].1;
                        if rank > 0 && best.is_none_or(|(_, best_rank)| rank > best_rank) {
                            best = Some((pos, rank));
                        }
                    }
                    if let Some((pos, rank)) = best {
                        if rank <= 1 {
                            levels.remove(pos);
                        } else {
                            levels[pos].1 = rank - 1;
                        }
                    }
                }
            }
            if let (Some(xp), Some(rules), Some(initial)) = (experience.as_mut(), xp_rules, initial)
            {
                xp.xp = rules
                    .thresholds
                    .minimum_for(initial, level)
                    .map_err(|e| self.hero_error(STRIP_HERO_LEVEL, e))?;
            }
            changed = true;
        }
        if !changed {
            return Ok(Value::Bool(false));
        }
        let vitals = if level != hero.level {
            self.prepare_hero_vital_level(unit, level)?
        } else {
            None
        };
        let Entry::Unit { record } = self.inner.entry_mut(unit)? else {
            unreachable!()
        };
        if let Some(vitals) = vitals {
            record.vitals = Some(vitals);
        }
        let abilities = record.abilities.as_mut().expect("admitted");
        abilities.levels = levels;
        let hero = abilities.hero.as_mut().expect("hero");
        hero.level = level;
        hero.skill_points = skill_points;
        hero.experience = experience;
        Ok(Value::Bool(true))
    }

    fn unit_ability_edit(&mut self, name: &str, args: &[Value]) -> Result<Value, Error> {
        let [unit, Value::Int(ability)] = args else {
            return Err(self.hero_error(name, "unit and ability rawcode required".into()));
        };
        let unit = match unit {
            Value::Null => return Ok(Value::Bool(false)),
            Value::Handle(unit) => *unit,
            _ => return Err(self.hero_error(name, "unit identity required".into())),
        };
        if matches!(self.inner.entry(unit)?, Entry::RemovedUnit { .. }) {
            return Ok(Value::Bool(false));
        }
        let alias = ability.to_be_bytes();
        let adding = name == ADD_ABILITY;
        let withdrawing_slow = !adding && self.bound_slow_alias(alias);
        let (first_rank, capacity, hero_component) = {
            let input = self
                .heroes_admission()
                .map_err(|detail| self.hero_error(name, detail))?;
            if adding {
                input
                    .number(alias, "levels")
                    .map_err(|detail| self.hero_error(name, detail))?;
            }
            (
                input.rules.first_rank,
                input.budget.abilities_per_unit,
                alias == input.rules.hero_alias || input.rules.other_implicit.contains(&alias),
            )
        };
        let record = self.created_unit(unit, name)?;
        let state = record
            .abilities
            .as_ref()
            .ok_or_else(|| self.hero_error(name, "ability state not admitted".into()))?;
        let listed = state.levels().any(|(listed, _)| listed == alias);
        if !adding && !listed {
            return Ok(Value::Bool(false));
        }
        let alias_text = String::from_utf8_lossy(&alias).into_owned();
        if hero_component || state.is_learnable(alias) {
            return Err(self.hero_error(
                name,
                format!(
                    "hero progression entry {alias_text}: add and remove effects are not derived"
                ),
            ));
        }
        if !adding {
            if let Some(family) = self.unit_keyed_family(alias)
                && !withdrawing_slow
            {
                return Err(self.hero_error(
                    name,
                    format!(
                        "{family} runtime state of {alias_text} is keyed by the unit and not withdrawn"
                    ),
                ));
            }
            if state.has_alias_overrides(alias) && !withdrawing_slow {
                return Err(self.hero_error(
                    name,
                    format!("cooldown or autocast state of {alias_text} is not withdrawn"),
                ));
            }
        }
        if self.pending_form_upgrade(unit) && adding != listed {
            return Err(self.hero_error(
                name,
                "mode1 upgrade ability changes are not qualified".into(),
            ));
        }
        if withdrawing_slow {
            self.withdraw_slow_ability(unit, alias);
        }
        let Entry::Unit { record } = self.inner.entry_mut(unit)? else {
            unreachable!()
        };
        let state = record.abilities.as_mut().expect("checked");
        if withdrawing_slow {
            state.cooldowns.retain(|(a, _, _)| *a != alias);
            state.autocast_enabled.retain(|a| *a != alias);
            state.autocast_disabled.retain(|a| *a != alias);
            state.alarm_ignored.retain(|a| *a != alias);
        }
        let outcome = if adding {
            state.grant(alias, first_rank, capacity)
        } else {
            Ok(state.withdraw(alias))
        };
        let changed = outcome.map_err(|detail| self.hero_error(name, detail.into()))?;
        if changed {
            self.sync_unit_auras(unit)?;
        }
        Ok(Value::Bool(changed))
    }

    /// The family whose host state is keyed by the unit rather than by the ability list.
    fn unit_keyed_family(&self, ability: [u8; 4]) -> Option<&'static str> {
        if ability == crate::map_startup_host::HOLY_LIGHT_ROW {
            return Some("holy light");
        }
        if ability == crate::playercolor_host::objects::divine_shield::ABILITY {
            return Some("divine shield");
        }
        if ability == crate::playercolor_host::objects::unit_summon::ABILITY {
            return Some("summoning");
        }
        if self.mirror_alias(ability) {
            return Some("mirror image");
        }
        if self.curse_alias_is_bound(ability) {
            return Some("curse");
        }
        if self.chain_alias_is_bound(ability) {
            return Some("chain lightning");
        }
        None
    }

    fn hero_call(&mut self, name: &str, args: &[Value]) -> Result<Value, Error> {
        let (unit, ability) = match (name, args) {
            (LEVEL | POINTS, [unit]) => (unit, None),
            (ABILITY | LEARN, [unit, Value::Int(ability)]) => (unit, Some(ability.to_be_bytes())),
            _ => return Err(self.hero_error(name, "unit/ability arguments required".into())),
        };
        if matches!(unit, Value::Null) {
            return Ok(if name == LEARN {
                Value::Null
            } else {
                Value::Int(0)
            });
        }
        let Value::Handle(unit) = unit else {
            return Err(self.hero_error(name, "unit identity required".into()));
        };
        let record = self.created_unit(*unit, name)?;
        let state = record
            .abilities
            .as_ref()
            .ok_or_else(|| self.hero_error(name, "ability state not admitted".into()))?;
        if name == ABILITY {
            let alias = ability.expect("argument");
            let level = state.level(alias);
            if level == 0
                && self
                    .admitted_units()?
                    .heroes
                    .as_ref()
                    .expect("admitted")
                    .rules
                    .other_implicit
                    .contains(&alias)
            {
                return Err(self.hero_error(
                    name,
                    "implicit ability component state is not derived".into(),
                ));
            }
            return Ok(Value::Int(level));
        }
        if record.illusion.is_some() {
            return Ok(if name == LEVEL || name == POINTS {
                Value::Int(0)
            } else {
                Value::Null
            });
        }
        if name == LEVEL {
            let level = if let Some(hero) = &state.hero {
                hero.level
            } else {
                if state.level(
                    self.admitted_units()?
                        .heroes
                        .as_ref()
                        .expect("admitted")
                        .rules
                        .hero_alias,
                ) > 0
                {
                    return Err(self.hero_error(
                        name,
                        "explicit hero component counters are not derived".into(),
                    ));
                }
                unit_class_level(&record.definition).map_err(|e| self.hero_error(name, e))?
            };
            return Ok(Value::Int(level));
        }
        let Some(hero) = &state.hero else {
            return Ok(if name == POINTS {
                Value::Int(0)
            } else {
                Value::Null
            });
        };
        if name == POINTS {
            return Ok(Value::Int(hero.skill_points));
        }
        let alias = ability.expect("argument");
        let Some(skill) = state.learnable.iter().find(|s| s.alias == alias) else {
            return Ok(Value::Null);
        };
        let level = state.level(alias);
        if hero.skill_points <= 0 || level >= skill.maximum {
            return Ok(Value::Null);
        }
        let required = level
            .checked_mul(skill.skip)
            .and_then(|n| n.checked_add(skill.required))
            .ok_or_else(|| self.hero_error(name, "required hero level overflow".into()))?;
        if hero.level < required {
            return Ok(Value::Null);
        }
        if let Some(dependency) = &skill.dependency {
            // shortcut: dependency-controlled learning needs the authored requirement/availability consumer before it can mutate state.
            return Err(self.hero_error(
                name,
                format!("{alias:?}: dependency-controlled learning unsupported: {dependency}"),
            ));
        }
        let events = self.prepare_hero_events(
            *unit,
            name,
            "EVENT_UNIT_HERO_SKILL",
            "EVENT_PLAYER_HERO_SKILL",
        )?;
        let first_rank = self
            .admitted_units()?
            .heroes
            .as_ref()
            .expect("admitted")
            .rules
            .first_rank;
        let learned_rank = if level == 0 {
            first_rank
        } else {
            level
                .checked_add(1)
                .ok_or_else(|| self.hero_error(name, "learned rank overflow".into()))?
        };
        let Entry::Unit { record } = self.inner.entry_mut(*unit)? else {
            unreachable!()
        };
        let state = record.abilities.as_mut().expect("admitted");
        if let Some((_, rank)) = state.levels.iter_mut().find(|(a, _)| *a == alias) {
            *rank = learned_rank;
        } else {
            state.levels.push((alias, first_rank));
        }
        state.hero.as_mut().expect("hero").skill_points -= 1;
        self.sync_unit_auras(*unit)?;
        self.push_hero_events(
            events,
            *unit,
            HeroEvent::Skill {
                ability: i32::from_be_bytes(alias),
                level: learned_rank,
            },
        );
        Ok(Value::Null)
    }

    /// Aliases `SelectHeroSkill` would accept right now. This is not the menu list.
    pub fn skills_ready_to_learn(&self, unit: HandleId) -> Result<Vec<[u8; 4]>, Error> {
        Ok(self
            .learnable_skills(unit)?
            .into_iter()
            .filter(|skill| skill.block.is_none())
            .map(|skill| skill.alias)
            .collect())
    }

    /// Every admitted `heroAbilList` entry, including ranks that cannot be taken.
    pub fn learnable_skills(&self, unit: HandleId) -> Result<Vec<LearnableSkill>, Error> {
        let record = self.executed_unit(unit)?;
        let Some(abilities) = record.abilities.as_ref() else {
            return Ok(Vec::new());
        };
        let Some(hero) = &abilities.hero else {
            return Ok(Vec::new());
        };
        let mut listed = Vec::new();
        for skill in &abilities.learnable {
            let rank = abilities.level(skill.alias);
            let block = if skill.dependency.is_some() {
                Some(LearnBlock::Dependency)
            } else if rank >= skill.maximum {
                Some(LearnBlock::MaxRank)
            } else if hero.skill_points <= 0 {
                Some(LearnBlock::NoPoints)
            } else {
                let Some(required) = rank
                    .checked_mul(skill.skip)
                    .and_then(|offset| offset.checked_add(skill.required))
                else {
                    return Err(
                        self.hero_error("SelectHeroSkill", "required hero level overflow".into())
                    );
                };
                if hero.level < required {
                    Some(LearnBlock::HeroLevel { required })
                } else {
                    None
                }
            };
            listed.push(LearnableSkill {
                alias: skill.alias,
                rank,
                maximum: skill.maximum,
                block,
            });
        }
        Ok(listed)
    }

    fn prepare_hero_events(
        &mut self,
        unit: HandleId,
        name: &str,
        unit_global: &str,
        player_global: &str,
    ) -> Result<Vec<HeroDelivery>, Error> {
        let owner = self.current_unit_owner(unit, name)?.0;
        let event =
            self.unit_event_enumerand(name, unit_global, "unitevent", "ConvertUnitEvent")?;
        let player_event = self.unit_event_enumerand(
            name,
            player_global,
            "playerunitevent",
            "ConvertPlayerUnitEvent",
        )?;
        let mut fired = Vec::new();
        for entry in &self.inner.arena {
            let (trigger, filter, identity, player, qualified) = match entry {
                Entry::RegisteredUnitEvent {
                    trigger,
                    unit: watched,
                    enumerand,
                    unitevent,
                } if *watched == unit && event.is_none_or(|event| event == *enumerand) => {
                    (*trigger, None, *unitevent, None, event.is_some())
                }
                Entry::RegisteredPlayerUnitEvent(r)
                    if r.player == owner
                        && player_event.is_none_or(|event| event == r.enumerand) =>
                {
                    (
                        r.trigger,
                        r.filter,
                        r.playerunitevent,
                        Some(r.player),
                        player_event.is_some(),
                    )
                }
                _ => continue,
            };
            match self.inner.entry(trigger)? {
                Entry::DeadTrigger
                | Entry::Trigger {
                    enabled: Some(false),
                    ..
                } => continue,
                Entry::Trigger { .. } => {}
                _ => return Err(self.inner.error(name, Failure::WrongFamily)),
            }
            if !qualified {
                return Err(self.hero_error(
                    name,
                    "hero event identity is not declared by the selected source".into(),
                ));
            }
            if self.trigger_runtime.is_none() {
                return Err(self.hero_error(name, "hero listeners require event runtime".into()));
            }
            let filter = self.resolve_event_filter(filter)?;
            fired
                .try_reserve(1)
                .map_err(|_| self.inner.error(name, Failure::Capacity))?;
            fired.push(HeroDelivery {
                trigger,
                filter,
                event: identity,
                player,
            });
        }
        self.reserve_event_delivery(fired.len())?;
        Ok(fired)
    }

    fn push_hero_events(&mut self, events: Vec<HeroDelivery>, unit: HandleId, kind: HeroEvent) {
        for event in events {
            self.push_reserved_event(
                event.trigger,
                event.filter,
                EventSubject {
                    unit: Some(unit),
                    player: event.player,
                    hero: Some(kind),
                    ..EventSubject::default()
                },
                Some(event.event),
            );
        }
    }

    pub(super) fn change_hero_level(&mut self, args: &[Value]) -> Result<Value, Error> {
        let [unit, Value::Int(level), Value::Bool(eye)] = args else {
            return Err(self.hero_error(
                SET_HERO_LEVEL,
                "unit, level and eye-candy flag required".into(),
            ));
        };
        if matches!(unit, Value::Null) {
            return Ok(Value::Null);
        }
        let Value::Handle(unit) = unit else {
            return Err(self.inner.error(SET_HERO_LEVEL, Failure::WrongFamily));
        };
        let record = self.created_unit(*unit, SET_HERO_LEVEL)?;
        let state = record.abilities.as_ref().expect("admitted ability state");
        let Some(hero) = &state.hero else {
            return Ok(Value::Null);
        };
        let maximum = self
            .admitted_units()?
            .heroes
            .as_ref()
            .expect("admitted")
            .rules
            .progression
            .max_level;
        let next = (*level).min(maximum);
        if next <= hero.level {
            return Ok(Value::Null);
        }
        let points = hero
            .skill_points
            .checked_add(next - hero.level)
            .ok_or_else(|| self.hero_error(SET_HERO_LEVEL, "skill point overflow".into()))?
            .min(
                state
                    .capacity()
                    .map_err(|e| self.hero_error(SET_HERO_LEVEL, e))?,
            );
        let experience = match (
            hero.experience,
            self.admitted_units()?
                .heroes
                .as_ref()
                .and_then(|h| h.rules.experience.as_ref()),
        ) {
            (Some(mut state), Some(rules)) => {
                let initial = self.hero_initial_level().expect("hero rules");
                state.xp = state.xp.max(
                    rules
                        .thresholds
                        .minimum_for(initial, next)
                        .map_err(|e| self.hero_error(SET_HERO_LEVEL, e))?,
                );
                Some(state)
            }
            _ => hero.experience,
        };
        let events = self.prepare_hero_events(
            *unit,
            SET_HERO_LEVEL,
            "EVENT_UNIT_HERO_LEVEL",
            "EVENT_PLAYER_HERO_LEVEL",
        )?;
        let vitals = self.prepare_hero_vital_level(*unit, next)?;
        let Entry::Unit { record } = self.inner.entry_mut(*unit)? else {
            unreachable!()
        };
        if let Some(vitals) = vitals {
            record.vitals = Some(vitals);
        }
        record.requested_hero_level = Some(*level);
        record.requested_show_eye_candy = Some(*eye);
        let hero = record
            .abilities
            .as_mut()
            .expect("admitted")
            .hero
            .as_mut()
            .expect("hero");
        hero.level = next;
        hero.skill_points = points;
        hero.experience = experience;
        self.push_hero_events(events, *unit, HeroEvent::Level);
        Ok(Value::Null)
    }
}

impl Admission {
    /// Whether any object data defines the ability: a map record (custom or modified stock) or
    /// a shipped row. An id with neither has no row to instantiate.
    fn defined(&self, alias: [u8; 4]) -> Result<bool, String> {
        let name = std::str::from_utf8(&alias).map_err(|_| "non-UTF8 ability alias")?;
        Ok(self.overlay.new_object(name).is_some()
            || !self.overlay.on(name).is_empty()
            || self.tables.object(Family::Ability, name).is_ok())
    }
    fn base(&self, alias: [u8; 4]) -> Result<(&str, &[pcx_objects::Mod]), String> {
        crate::ability_profile::base(&self.tables, &self.overlay, alias)
    }
    fn number(&self, alias: [u8; 4], column: &str) -> Result<i32, String> {
        let (base, mods) = self.base(alias)?;
        let metadata = self.tables.editor().fields().iter().filter(|f| f.from == SlkId::AbilityMetaData)
            .filter(|f| matches!(&f.source, FieldSource::Column { slk: SlkId::AbilityData, column: name } if name == column))
            .collect::<Vec<_>>();
        if metadata.len() > 1 {
            return Err(format!(
                "{alias:?}: ambiguous AbilityData/{column} metadata"
            ));
        }
        if let Some(field) = metadata.first()
            && let Some(entry) = mods.iter().rev().find(|m| m.field == field.fourcc)
        {
            if entry.selectors.is_some_and(|s| s != [0, 0])
                || field.kind != FieldKind::Int
                || field.index != -1
                || entry.value_type != pcx_objects::ValueType::Int
            {
                return Err(format!("{alias:?}: unsupported indexed {column} override"));
            }
            let pcx_objects::Value::Int(value) = entry.value else {
                return Err(format!("{alias:?}: noninteger {column} override"));
            };
            return Ok(value as i32);
        }
        if !mods.is_empty() && metadata.is_empty() {
            return Err(format!("{alias:?}: missing {column} override metadata"));
        }
        let cell = self
            .tables
            .object(Family::Ability, base)
            .map_err(|e| e.to_string())?
            .cell(SlkId::AbilityData, column)
            .map_err(|e| e.to_string())?;
        match cell.typed(FieldKind::Int).map_err(|e| e.to_string())? {
            defaults::Value::Integer(n) => {
                i32::try_from(n).map_err(|_| format!("{alias:?}: {column} exceeds integer range"))
            }
            _ => Err(format!(
                "{alias:?}: missing/inapplicable AbilityData/{column}"
            )),
        }
    }
    fn requirements(&self, alias: [u8; 4]) -> Result<Option<String>, String> {
        let (base, mods) = self.base(alias)?;
        if mods.iter().any(|m| self.tables.editor().field(m.field).is_none()
            || self.tables.editor().field(m.field).is_some_and(|f| matches!(&f.source,FieldSource::Profile {key,..} if key.eq_ignore_ascii_case("Requires") || key.eq_ignore_ascii_case("Requiresamount")))) {
            return Ok(Some("unknown or requirement-changing map overrides".into()));
        }
        let object = self
            .tables
            .object(Family::Ability, base)
            .map_err(|e| e.to_string())?;
        let requirements = object.profile("Requires");
        if requirements.iter().any(|c| c.parse_error.is_some()) {
            return Err(format!("{alias:?}: malformed Requires profile"));
        }
        if requirements
            .iter()
            .any(|c| !matches!(c.text.trim(), "" | "_" | "-"))
        {
            return Ok(Some(
                requirements
                    .iter()
                    .map(|c| c.text)
                    .collect::<Vec<_>>()
                    .join(";"),
            ));
        }
        Ok(None)
    }
}

impl ObjectHost {
    /// Whether hero skills were admitted, so ability ranks and AbilityData are readable.
    pub fn has_hero_skills(&self) -> bool {
        self.units.as_ref().is_some_and(|u| u.heroes.is_some())
    }
    /// Unspent hero skill points on `unit`, or `None` when not a hero.
    pub fn hero_unspent_skill_points(&self, unit: HandleId) -> Option<i32> {
        self.executed_unit(unit)
            .ok()?
            .abilities
            .as_ref()?
            .hero
            .as_ref()
            .map(|hero| hero.skill_points)
    }

    /// Presentation of a learned, player-available ability; orders still validate cast readiness.
    pub fn ability_button(
        &self,
        unit: HandleId,
        ability: [u8; 4],
    ) -> Result<Option<crate::ability_profile::Button>, Error> {
        let record = self.executed_unit(unit)?;
        let rank = record
            .abilities
            .as_ref()
            .map_or(0, |abilities| abilities.level(ability));
        if rank <= 0 || !self.unit_ability_available(unit, ability)? {
            return Ok(None);
        }
        let input = self
            .heroes_admission()
            .map_err(|detail| self.hero_error(ABILITY, detail))?;
        let position =
            crate::ability_profile::button_position(&input.tables, &input.overlay, ability)
                .map_err(|detail| self.hero_error(ABILITY, detail))?;
        let art = self
            .hero_ability_profile(ability, "Art")
            .map_err(|detail| self.hero_error(ABILITY, detail))?;
        Ok(Some(crate::ability_profile::Button {
            ability,
            rank,
            art,
            position,
        }))
    }

    /// Presentation of every learned, player-available ability that authors both a `Buttonpos`
    /// and an `Art`, in unit ability order. Presence on the card is not a cast-readiness or
    /// implemented-command claim.
    pub fn learned_ability_buttons(
        &self,
        unit: HandleId,
    ) -> Result<Vec<crate::ability_profile::Button>, Error> {
        if !self.has_hero_skills() {
            return Ok(Vec::new());
        }
        let record = self.executed_unit(unit)?;
        let aliases: Vec<[u8; 4]> = record
            .abilities
            .iter()
            .flat_map(|abilities| abilities.levels())
            .filter(|(_, rank)| *rank > 0)
            .map(|(alias, _)| alias)
            .collect();
        let input = self
            .heroes_admission()
            .map_err(|detail| self.hero_error(ABILITY, detail))?;
        let mut buttons = Vec::new();
        for alias in aliases {
            if !crate::ability_profile::has_button_position(&input.tables, &input.overlay, alias)
                .map_err(|detail| self.hero_error(ABILITY, detail))?
                || self
                    .hero_ability_profiles(alias, "Art")
                    .map_err(|detail| self.hero_error(ABILITY, detail))?
                    .is_empty()
            {
                continue;
            }
            if let Some(button) = self.ability_button(unit, alias)? {
                buttons.push(button);
            }
        }
        Ok(buttons)
    }

    /// Learn-menu presentation. Uses the research profile fields, not cast `Art`/`Buttonpos`/`Tip`.
    pub fn research_icon(
        &self,
        unit: HandleId,
        ability: [u8; 4],
    ) -> Result<Option<ResearchIcon>, Error> {
        let listed = self.learnable_skills(unit)?;
        let Some(skill) = listed.into_iter().find(|skill| skill.alias == ability) else {
            return Ok(None);
        };
        let input = self
            .heroes_admission()
            .map_err(|detail| self.hero_error(ABILITY, detail))?;
        let position = crate::ability_profile::profile_position(
            &input.tables,
            &input.overlay,
            ability,
            "Researchbuttonpos",
        )
        .map_err(|detail| self.hero_error(ABILITY, detail))?;
        let art = self
            .hero_ability_profile(ability, "Researchart")
            .map_err(|detail| self.hero_error(ABILITY, detail))?;
        let hotkey = self
            .hero_ability_profile(ability, "Researchhotkey")
            .map_err(|detail| self.hero_error(ABILITY, detail))?;
        let mut letters = hotkey.chars();
        let Some(hotkey) = letters.next().filter(|key| key.is_ascii_alphabetic()) else {
            return Err(self.hero_error(
                ABILITY,
                format!("{ability:?}: research hotkey is not a letter"),
            ));
        };
        if letters.next().is_some() {
            return Err(self.hero_error(
                ABILITY,
                format!("{ability:?}: research hotkey is not a letter"),
            ));
        }
        let rank = skill.rank;
        let maximum = skill.maximum;
        let block = skill.block;
        let text = |key: &str| {
            let values = self.hero_ability_profiles(ability, key)?;
            let index = usize::try_from(rank).unwrap_or(0);
            let raw = values
                .get(index)
                .or_else(|| values.first())
                .ok_or_else(|| format!("{ability:?}: no {key} profile"))?;
            tooltip::expand(raw, |row, field| self.tooltip_value(row, field))
                .map_err(|error| format!("{ability:?} {key}: {error}"))
        };
        let expanded = text("Researchtip").map_err(|detail| self.hero_error(ABILITY, detail))?;
        let shown = shown_research_rank(rank, maximum)
            .map_err(|detail| self.hero_error(ABILITY, format!("{ability:?}: {detail}")))?;
        let title = tooltip::source_integer(&expanded, shown)
            .map_err(|detail| self.hero_error(ABILITY, detail))?;
        if title.contains('%') || title.contains('<') {
            return Err(self.hero_error(
                ABILITY,
                format!("{ability:?}: research tip left a format or reference"),
            ));
        }
        let description =
            text("Researchubertip").map_err(|detail| self.hero_error(ABILITY, detail))?;
        Ok(Some(ResearchIcon {
            rank: shown,
            ability,
            art,
            position,
            hotkey,
            title,
            description,
            block,
        }))
    }

    /// Exact ranked ability cell, including the matching W3A level override.
    pub(crate) fn hero_ability_level_cell(
        &self,
        alias: [u8; 4],
        stem: &str,
        rank: i32,
        kind: FieldKind,
    ) -> Result<String, String> {
        self.hero_ability_level_cell_inner(alias, stem, rank, kind, false)
    }

    /// Source numeric policies may interpret authored empty markers; other callers remain strict.
    pub(crate) fn hero_ability_level_cell_including_marker(
        &self,
        alias: [u8; 4],
        stem: &str,
        rank: i32,
        kind: FieldKind,
    ) -> Result<String, String> {
        self.hero_ability_level_cell_inner(alias, stem, rank, kind, true)
    }

    fn hero_ability_level_cell_inner(
        &self,
        alias: [u8; 4],
        stem: &str,
        rank: i32,
        kind: FieldKind,
        include_marker: bool,
    ) -> Result<String, String> {
        if rank < 1 {
            return Err("ability rank must be positive".into());
        }
        let input = self.heroes_admission()?;
        Self::ranked_ability_cell(
            &input.tables,
            &input.overlay,
            alias,
            stem,
            rank,
            kind,
            include_marker,
        )
    }

    pub(crate) fn unit_ability_level_cell(
        &self,
        alias: [u8; 4],
        stem: &str,
        rank: i32,
        kind: FieldKind,
    ) -> Result<String, String> {
        if let Some((tables, overlay)) = self.unit_ability_source() {
            Self::ranked_ability_cell(tables, overlay, alias, stem, rank, kind, false)
        } else {
            self.hero_ability_level_cell(alias, stem, rank, kind)
        }
    }

    fn ranked_ability_cell(
        tables: &defaults::DefaultTables,
        overlay: &Overlay,
        alias: [u8; 4],
        stem: &str,
        rank: i32,
        kind: FieldKind,
        include_marker: bool,
    ) -> Result<String, String> {
        if rank < 1 {
            return Err("ability rank must be positive".into());
        }
        let (base, mods) = crate::ability_profile::base(tables, overlay, alias)?;
        for entry in mods.iter().rev() {
            let field = tables
                .editor()
                .field(entry.field)
                .ok_or_else(|| format!("{alias:?}: unknown ability override {:?}", entry.field))?;
            let FieldSource::Column {
                slk: SlkId::AbilityData,
                column,
            } = &field.source
            else {
                continue;
            };
            let metadata = tables
                .metadata(field.fourcc)
                .ok_or("ability override metadata missing")?;
            let (mapped, data) = if column == "Data" {
                let ordinal = metadata
                    .attribute("data")
                    .ok_or("ability data ordinal missing")?
                    .text
                    .parse::<u32>()
                    .map_err(|_| "invalid ability data ordinal")?;
                let letter = char::from_u32(
                    u32::from(b'A')
                        .checked_add(ordinal.checked_sub(1).ok_or("zero data ordinal")?)
                        .ok_or("ability data ordinal overflow")?,
                )
                .ok_or("invalid data ordinal")?;
                (format!("Data{letter}"), Some(ordinal))
            } else {
                (column.clone(), None)
            };
            if mapped != stem || entry.selectors.is_some_and(|s| s[0] != rank as u32) {
                continue;
            }
            if field.index != -1 {
                return Err(format!("{alias:?}: indexed {stem} override unsupported"));
            }
            if let Some([_, pointer]) = entry.selectors {
                if let Some(ordinal) = data {
                    if pointer != ordinal {
                        return Err(format!(
                            "{alias:?}: {stem} override data pointer {pointer} does not match metadata data column {ordinal}"
                        ));
                    }
                } else if pointer != 0 {
                    return Err(format!("{alias:?}: indexed {stem} override unsupported"));
                }
            }
            if let Some(specific) = metadata.attribute("useSpecific")
                && !matches!(specific.text.trim(), "" | "_" | "-")
                && !specific.text.split(',').any(|id| id.trim() == base)
            {
                return Err(format!(
                    "{alias:?}: {stem} override does not apply to {base}"
                ));
            }
            let valid = matches!(
                (kind, field.kind, entry.value_type),
                (FieldKind::Int, FieldKind::Int, pcx_objects::ValueType::Int)
                    | (
                        FieldKind::Bool,
                        FieldKind::Bool,
                        pcx_objects::ValueType::Int
                    )
                    | (
                        FieldKind::Real | FieldKind::Unreal,
                        FieldKind::Real | FieldKind::Unreal,
                        pcx_objects::ValueType::Real | pcx_objects::ValueType::Unreal
                    )
                    | (
                        FieldKind::Token,
                        FieldKind::Token,
                        pcx_objects::ValueType::Str
                    )
            );
            if !valid {
                return Err(format!("{alias:?}: wrong type for {stem} override"));
            }
            return Ok(match &entry.value {
                pcx_objects::Value::Int(value) => (*value as i32).to_string(),
                pcx_objects::Value::Real(value) if value.is_finite() => value.to_string(),
                pcx_objects::Value::Str(value) => std::str::from_utf8(value)
                    .map_err(|_| format!("{alias:?}: non-UTF8 {stem} override"))?
                    .trim()
                    .to_owned(),
                _ => return Err(format!("{alias:?}: nonfinite {stem} override")),
            });
        }
        let object = tables
            .object(Family::Ability, base)
            .map_err(|e| e.to_string())?;
        let cell = object
            .level_cell(stem, rank as u32)
            .map_err(|e| e.to_string())?;
        match cell.typed(kind).map_err(|e| e.to_string())? {
            defaults::Value::Marker(_) if include_marker => Ok(cell.text.trim().to_owned()),
            defaults::Value::Integer(_)
            | defaults::Value::Real(_)
            | defaults::Value::Text(_)
            | defaults::Value::Boolean(_) => Ok(cell.text.trim().to_owned()),
            _ => Err(format!("{alias:?}: missing {stem}{rank}")),
        }
    }

    pub(crate) fn heroes_admission(&self) -> Result<&Admission, String> {
        self.units
            .as_ref()
            .and_then(|u| u.heroes.as_ref())
            .ok_or_else(|| "hero skills are not admitted".into())
    }

    /// The stock ability row an alias derives from: the alias itself, or the row a map's
    /// custom ability was created from.
    pub(crate) fn hero_ability_base(&self, alias: [u8; 4]) -> Result<String, String> {
        Ok(self.heroes_admission()?.base(alias)?.0.to_owned())
    }

    /// Integer `AbilityData` column of an ability alias, through the selected tables.
    pub(crate) fn hero_ability_number(&self, alias: [u8; 4], column: &str) -> Result<i32, String> {
        self.heroes_admission()?.number(alias, column)
    }

    /// Non-empty `AbilityFunc`/`AbilityData`/strings profile values under `key`, in authored order.
    pub(crate) fn hero_ability_profiles(
        &self,
        alias: [u8; 4],
        key: &str,
    ) -> Result<Vec<String>, String> {
        let input = self.heroes_admission()?;
        crate::ability_profile::profiles(&input.tables, &input.overlay, alias, key)
    }

    /// The single profile value under `key`; zero or several values refuse.
    pub(crate) fn hero_ability_profile(&self, alias: [u8; 4], key: &str) -> Result<String, String> {
        match self.hero_ability_profiles(alias, key)?.as_slice() {
            [one] => Ok(one.clone()),
            [] => Err(format!("{alias:?}: no {key} profile")),
            _ => Err(format!("{alias:?}: ambiguous {key} profile")),
        }
    }
}

fn shown_research_rank(rank: i32, maximum: i32) -> Result<i32, &'static str> {
    let next = rank.checked_add(1).ok_or("next research rank overflow")?;
    Ok(if next > maximum { maximum } else { next })
}

pub(super) fn ability_list(
    definition: &Definition,
    column: &str,
    maximum: usize,
) -> Result<Vec<[u8; 4]>, String> {
    let mut fields = definition.fields.iter().filter(|(_, f)| {
        f.metadata.as_ref().is_some_and(|m|
        matches!(&m.source,FieldSource::Column {slk:SlkId::UnitAbilities,column:c} if c==column))
    });
    let (id, field) = fields
        .next()
        .ok_or_else(|| format!("missing UnitAbilities/{column}"))?;
    if fields.next().is_some() {
        return Err(format!("ambiguous UnitAbilities/{column}"));
    }
    let metadata = field.metadata.as_ref().expect("selected metadata");
    if metadata.fourcc != *id
        || metadata.from != SlkId::UnitMetaData
        || metadata.index != -1
        || metadata.kind != FieldKind::Token
    {
        return Err(format!("unsupported UnitAbilities/{column} metadata"));
    }
    let text = match &field.value {
        Ok(FieldValue::Cell(text)) => text.as_str(),
        Ok(FieldValue::Override(pcx_objects::Value::Str(text))) => {
            std::str::from_utf8(text).map_err(|_| "invalid ability-list UTF8")?
        }
        // An SLK row without this cell has an empty list, as the other list readers take it.
        Err(pcx_sim::world::FieldProblem::Missing) => return Ok(Vec::new()),
        _ => return Err(format!("unsupported UnitAbilities/{column}")),
    };
    if matches!(text.trim(), "" | "_" | "-") {
        return Ok(Vec::new());
    }
    let mut result = Vec::new();
    let mut seen = BTreeSet::new();
    for alias in text.split(',').map(str::trim) {
        if result.len() >= maximum {
            return Err(format!("UnitAbilities/{column} budget exceeded"));
        }
        let raw =
            one_fourcc(alias).ok_or_else(|| format!("invalid UnitAbilities/{column} alias"))?;
        if !seen.insert(raw) {
            return Err(format!("duplicate UnitAbilities/{column} alias"));
        }
        result
            .try_reserve(1)
            .map_err(|_| "ability-list allocation")?;
        result.push(raw);
    }
    Ok(result)
}
fn unit_class_level(definition: &Definition) -> Result<i32, String> {
    let mut values = definition.fields.iter().filter(|(_, f)| {
        f.metadata.as_ref().is_some_and(|m|
        matches!(&m.source,FieldSource::Column {slk:SlkId::UnitBalance,column} if column=="level"))
    });
    let (id, field) = values.next().ok_or("missing UnitBalance/level")?;
    if values.next().is_some() {
        return Err("ambiguous UnitBalance/level".into());
    }
    let metadata = field.metadata.as_ref().expect("selected metadata");
    if metadata.fourcc != *id
        || metadata.from != SlkId::UnitMetaData
        || metadata.index != -1
        || metadata.kind != FieldKind::Int
    {
        return Err("unsupported UnitBalance/level metadata".into());
    }
    match &field.value {
        Ok(FieldValue::Cell(text)) => text
            .trim()
            .parse()
            .map_err(|_| "invalid UnitBalance/level".into()),
        Ok(FieldValue::Override(pcx_objects::Value::Int(value))) => Ok(*value as i32),
        _ => Err("unsupported UnitBalance/level".into()),
    }
}

#[path = "unit_hero_attribute.rs"]
mod attributes;

#[cfg(test)]
mod research_rank_tests {
    use super::shown_research_rank;

    #[test]
    fn next_rank_stops_at_the_authored_maximum() {
        assert_eq!(shown_research_rank(0, 3).unwrap(), 1);
        assert_eq!(shown_research_rank(2, 3).unwrap(), 3);
        assert_eq!(shown_research_rank(3, 3).unwrap(), 3);
        assert!(shown_research_rank(i32::MAX, 3).is_err());
    }
}
