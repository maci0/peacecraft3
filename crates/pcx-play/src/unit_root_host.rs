//! Immediate `root` and `unroot` orders of the selected client's `CAbilityRoot` class.
//!
//! Decoded rule set: `docs/re-notes/unit-root-burrow.md`. A unit with the class ability starts
//! rooted. `unroot` is accepted once and moves it to the uprooted state; `root` as an immediate
//! order is always refused by the class. Uprooted movement is not modelled and stays refused.
use super::UnitAbilities;
use super::combat::Combat;
use super::{Entry, Error, Failure, ObjectHost};
use pcx_objects::editor::FieldKind;
use pcx_script::{HandleId, Value};
use pcx_sim::world::Definition;

impl ObjectHost {
    fn root_error(&self, name: &str, why: impl Into<String>) -> Error {
        self.inner.error(name, Failure::UnitActivity(why.into()))
    }
    pub(super) fn root_native(
        &mut self,
        name: &str,
        args: &[Value],
    ) -> Option<Result<Value, Error>> {
        let rules = self.admitted_root_rules()?.ok()?;
        if let Some(order) = self.immediate_order_id(name, args) {
            if order != rules.class.root && order != rules.class.unroot {
                return None;
            }
            return Some(self.issue_root_order(name, args, order, &rules, false));
        }
        let order = self.root_point_order_id(name, args)?;
        if order != rules.class.root {
            return None;
        }
        Some(self.issue_root_order(name, args, order, &rules, true))
    }
    fn root_point_order_id(&self, name: &str, args: &[Value]) -> Option<i32> {
        let by_id = match name {
            "IssuePointOrder" | "IssuePointOrderLoc" => false,
            "IssuePointOrderById" | "IssuePointOrderByIdLoc" => true,
            _ => return None,
        };
        match (by_id, args.get(1)) {
            (true, Some(Value::Int(id))) => Some(*id),
            (false, Some(Value::Str(text))) => self.order_registry.as_ref()?.id(text),
            _ => None,
        }
    }
    /// Whether `unit` has left the rooted state through an accepted `unroot`.
    pub(crate) fn unit_uprooted(&self, unit: HandleId) -> bool {
        self.uprooted.contains(&unit)
    }
    /// Reported order while `CAbilityRoot::unroot` holds its transition lock (`0xd01e5`).
    pub(super) fn root_current_order(&self, unit: HandleId) -> Option<i32> {
        self.unrooting.get(&unit).map(|&(order, _)| order)
    }
    pub(super) fn next_root_boundary(&self, until: f64) -> Option<f64> {
        let now = self.timer_game_time()?;
        self.unrooting
            .iter()
            .filter(|(unit, _)| matches!(self.inner.entry(**unit), Ok(Entry::Unit { .. })))
            .map(|(_, &(_, done_at))| done_at.max(now))
            .filter(|due| *due <= until)
            .min_by(f64::total_cmp)
    }
    pub(super) fn advance_root(&mut self, now: f64) {
        let inner = &self.inner;
        self.unrooting.retain(|unit, &mut (_, done_at)| {
            matches!(inner.entry(*unit), Ok(Entry::Unit { .. })) && done_at > now
        });
    }
    /// The root-class ability among `abilities` and its rank; at most one may be owned.
    fn owned_root_ability(
        &self,
        abilities: &UnitAbilities,
        rules: &crate::unit_root_rules::Rules,
    ) -> Result<Option<([u8; 4], i32)>, String> {
        let mut owned = Vec::new();
        for (alias, rank) in abilities.levels().filter(|(_, rank)| *rank > 0) {
            if self.ability_data_text(alias, "code")?.as_bytes() == rules.class.code {
                owned.push((alias, rank));
            }
        }
        match owned.as_slice() {
            [] => Ok(None),
            [one] => Ok(Some(*one)),
            _ => Err("ambiguous owned root ability".into()),
        }
    }
    /// A created unit owning the root class starts rooted: the attach routine (`0xb8f470`) sets
    /// the logical heading to `Misc/RootAngle` with `snap = 0` (`0x7fe7c0`), applies the rooted
    /// attack mask (`DataA`) through `0xb8ed70(1)` replacing the `weapsOn` set, and sets unit
    /// bit `0x8000000`.
    pub(super) fn apply_creation_root_mask(
        &self,
        definition: &Definition,
        abilities: Option<&UnitAbilities>,
        combat: Option<&mut Combat>,
        activity: Option<&mut super::UnitActivity>,
    ) -> Result<(), String> {
        let (Some(Ok(rules)), Some(abilities)) = (self.admitted_root_rules(), abilities) else {
            return Ok(());
        };
        let Some((ability, rank)) = self.owned_root_ability(abilities, &rules)? else {
            return Ok(());
        };
        if self.native_clock_driving()
            && let Some(root_angle) = rules.root_angle_deg
            && let Some(heading) = activity.and_then(|a| a.heading_mut())
        {
            self.apply_native_logical_heading(heading, root_angle)?;
        }
        if let Some(combat) = combat {
            let mask = self
                .hero_ability_level_cell(ability, "DataA", rank, FieldKind::Int)?
                .parse::<i32>()
                .map_err(|_| "malformed root DataA".to_string())?;
            combat.weapon = super::combat::weapon_for_ability_mask(definition, mask)?;
        }
        Ok(())
    }
    fn issue_root_order(
        &mut self,
        name: &str,
        args: &[Value],
        order: i32,
        rules: &crate::unit_root_rules::Rules,
        is_point: bool,
    ) -> Result<Value, Error> {
        let unit = match args.first() {
            Some(Value::Null) => return Ok(Value::Bool(false)),
            Some(Value::Handle(u)) => *u,
            _ => return Err(self.inner.error(name, Failure::Signature)),
        };
        match self.inner.entry(unit)? {
            Entry::RemovedUnit { .. } => return Ok(Value::Bool(false)),
            Entry::Unit { .. } => {}
            _ => return Err(self.inner.error(name, Failure::WrongFamily)),
        }
        if self
            .order_registry
            .as_ref()
            .is_none_or(|r| r.binding().image_sha256 != rules.image_sha256)
        {
            return Err(self.root_error(name, "order/client identity differs"));
        }
        // `0xb8de60` refuses `root` as an immediate order; `0xb8dec0` accepts `root` as a point
        // order only when uprooted (state bit `0x8000000` clear).
        if order == rules.class.root && !is_point {
            return Ok(Value::Bool(false));
        }
        let record = self.executed_unit(unit)?;
        let Some(abilities) = &record.abilities else {
            return Err(self.root_error(name, "owned ability state missing"));
        };
        let Some((ability, rank)) = self
            .owned_root_ability(abilities, rules)
            .map_err(|e| self.root_error(name, e))?
        else {
            return Ok(Value::Bool(false));
        };
        let rooting = order == rules.class.root;
        if !self.unit_ability_available(unit, ability)?
            || (!rooting && self.unit_uprooted(unit))
            || (rooting && !self.unit_uprooted(unit))
        {
            return Ok(Value::Bool(false));
        }
        if record.paused_since.is_some()
            || record.combat.as_ref().is_some_and(|c| c.dead)
            || record.construction.is_some()
            || record.construction_request.is_some()
        {
            return Err(self.root_error(
                name,
                "root/unroot of a paused, dead or constructing unit takes the deferred order path, which is not decoded",
            ));
        }
        let cell = |key: &str| {
            self.hero_ability_level_cell(ability, key, rank, FieldKind::Int)
                .map_err(|e| self.root_error(name, e))?
                .parse::<i32>()
                .map_err(|_| self.root_error(name, format!("malformed root {key}")))
        };
        if cell("Cost")? != 0 || self.ability_cooldown_duration(unit, ability, rank)? != 0. {
            return Err(self.root_error(
                name,
                "root/unroot with a mana cost or cooldown is not qualified",
            ));
        }
        // `DataA` is the rooted attack-enable mask (`0xb8ed70(1)`); `DataB` is uprooted (`0xb8ed70(0)`).
        let mask_key = if rooting { "DataA" } else { "DataB" };
        let weapon = super::combat::weapon_for_ability_mask(&record.definition, cell(mask_key)?)
            .map_err(|e| self.root_error(name, e))?;
        let target_defense = if rooting {
            self.rooted_defense.get(&unit).copied()
        } else {
            let raw = self
                .hero_ability_level_cell(ability, "DataD", rank, FieldKind::Int)
                .map_err(|e| self.root_error(name, e))?
                .trim()
                .parse::<i32>()
                .map_err(|_| self.root_error(name, "malformed root DataD"))?;
            let index = usize::try_from(raw)
                .map_err(|_| self.root_error(name, "root DataD must be non-negative"))?;
            let defense_count = pcx_objects::editor::misc::DEFENSE_TYPES.len();
            if index >= defense_count {
                return Err(self.root_error(
                    name,
                    format!(
                        "root DataD defense type {index} outside {defense_count} defense types"
                    ),
                ));
            }
            Some(index)
        };
        if !self
            .prepare_ability_events(
                unit,
                "EVENT_UNIT_ISSUED_ORDER",
                "EVENT_PLAYER_UNIT_ISSUED_ORDER",
            )?
            .is_empty()
        {
            return Err(self.root_error(
                name,
                "issued-order event delivery for the root class is not decoded",
            ));
        }
        // `0xb8e9cc` arms `0xd01e4` after `Dur` on root; `0xb8eaeb` arms `0xd01e5` after `HeroDur` on unroot.
        let dur_key = if rooting { "Dur" } else { "HeroDur" };
        let transition_dur = self
            .hero_ability_level_cell(ability, dur_key, rank, FieldKind::Unreal)
            .map_err(|e| self.root_error(name, e))?
            .trim()
            .parse::<f32>()
            .map_err(|_| self.root_error(name, format!("malformed root {dur_key}")))?;
        if !transition_dur.is_finite() || transition_dur < 0.0 {
            return Err(self.root_error(
                name,
                format!("root {dur_key} must be finite and non-negative"),
            ));
        }
        if rooting {
            self.uprooted.remove(&unit);
            self.rooted_defense.remove(&unit);
        } else {
            self.uprooted.insert(unit);
        }
        if transition_dur > 0.0
            && let Some(now) = self.timer_game_time()
        {
            self.unrooting
                .insert(unit, (order, now + f64::from(transition_dur)));
        }
        let mut previous_defense = None;
        if let Entry::Unit { record } = self.inner.entry_mut(unit)?
            && let Some(combat) = &mut record.combat
        {
            combat.weapon = weapon;
            if let Some(defense) = target_defense {
                if !rooting {
                    previous_defense = Some(combat.defense);
                }
                combat.defense = defense;
            }
        }
        if let Some(defense) = previous_defense {
            self.rooted_defense.insert(unit, defense);
        }
        Ok(Value::Bool(true))
    }
}
