use super::super::EventSubject;
use super::*;
use crate::inventory::{InventoryBudget, Policy, Rules};
use crate::inventory_powerup::{AttributeBonus, HeldAura, OrbKind, Rules as PowerupRules};
use crate::inventory_powerup_host::{
    clamp_life_pools, clamp_mana_pools, grant_strength, reprice_life_scaled, reprice_mana,
    reprice_max_life, reprice_max_mana,
};
use crate::item_heal::heal_life;

/// The proc state of a spell orb is kept once per holder, so a second one is refused.
const TWO_SPELL_ORBS: &str =
    "two spell orbs on one holder are unsupported: the proc counters are kept once per holder";
/// Each Spell Shield blocks on its own cooldown and the client asks them in ability-list order,
/// which the held slots do not record.
const TWO_SPELL_SHIELDS: &str =
    "two Spell Shields on one holder are unsupported: the client tries them in ability-list order";

/// Passive item or powerup deltas applied to one unit's pools.
#[derive(Clone, Copy)]
struct PassiveDelta {
    strength: i32,
    max_life: i32,
    max_mana: i32,
    intelligence: i32,
    health_handicap: f32,
}

struct ResolvedPickup {
    trigger: HandleId,
    filter: Option<pcx_script::value::FunctionId>,
    event: HandleId,
    player: HandleId,
}
use crate::playercolor_host::UseCheck;
use pcx_objects::editor::{FieldSource, SlkId};
use pcx_sim::world::FieldValue;

#[derive(Clone, Copy)]
struct VitalPools {
    life: f32,
    max_life: f32,
    mana: f32,
    max_mana: f32,
}

pub(super) struct State {
    rules: Rules,
    budget: InventoryBudget,
    pickup: i32,
    drop: i32,
    pending: Vec<(HandleId, HandleId, i32)>,
    /// Drops and gives that wait for the holder to arrive.
    transfers: Vec<PendingTransfer>,
    attributes: Option<PowerupRules>,
}

/// Where a held item goes when its holder arrives.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Destination {
    Ground([f32; 2]),
    Unit(HandleId),
}

#[derive(Clone, Copy, Debug)]
struct PendingTransfer {
    holder: HandleId,
    item: HandleId,
    to: Destination,
}

/// Where the player released an item dragged from an inventory slot.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ItemDrop {
    /// Another slot of the same inventory: the items trade places.
    Slot(usize),
    /// A ground point: the holder walks there and drops the item.
    Ground([f32; 2]),
    /// Another unit: the holder walks to it and gives the item.
    Unit(HandleId),
}

/// What the host did with a player's inventory command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemCommand {
    /// Done at once.
    Done,
    /// The holder is walking to the destination and acts on arrival.
    Walking,
    /// Not done. The text says why, for the player.
    Refused(&'static str),
}
const CALLS: &[(&str, &[&str], &str, bool)] = &[
    ("UnitHasItem", &["unit", "item"], "boolean", false),
    ("UnitAddItem", &["unit", "item"], "boolean", false),
    (
        "UnitAddItemToSlotById",
        &["unit", "integer", "integer"],
        "boolean",
        false,
    ),
    ("UnitRemoveItem", &["unit", "item"], "nothing", false),
    (
        "UnitRemoveItemFromSlot",
        &["unit", "integer"],
        "item",
        false,
    ),
    ("UnitItemInSlot", &["unit", "integer"], "item", false),
    ("UnitInventorySize", &["unit"], "integer", false),
    ("RemoveItem", &["item"], "nothing", false),
    ("GetItemX", &["item"], "real", false),
    ("GetItemY", &["item"], "real", false),
    ("GetItemTypeId", &["item"], "integer", false),
    (
        "SetItemInvulnerable",
        &["item", "boolean"],
        "nothing",
        false,
    ),
    ("IsItemInvulnerable", &["item"], "boolean", false),
    ("SetItemDroppable", &["item", "boolean"], "nothing", false),
    ("SetItemDropOnDeath", &["item", "boolean"], "nothing", false),
    ("UnitUseItem", &["unit", "item"], "boolean", false),
    (
        "UnitUseItemTarget",
        &["unit", "item", "widget"],
        "boolean",
        false,
    ),
    (
        "UnitUseItemPoint",
        &["unit", "item", "real", "real"],
        "boolean",
        false,
    ),
];
fn gap(a: [f32; 2], b: [f32; 2]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}
/// Trigger, filter and registered event of each use-event registration of a player.
type UseEventPlan = Vec<(HandleId, Option<HandleId>, HandleId)>;
impl ObjectHost {
    pub fn with_inventory(mut self, rules: Rules, budget: InventoryBudget) -> Result<Self, Error> {
        let fail = |s| self.inner.error("inventory", Failure::ItemState(s));
        if self.items.as_ref().is_none_or(|s| s.inventory.is_some()) {
            return Err(fail("item catalog required; inventory admits once"));
        }
        if self.order_registry.as_ref().is_none_or(|registry| {
            registry.binding().image_sha256 != rules.order_source.image_sha256
        }) {
            return Err(fail("matching selected order registry required"));
        }
        std::alloc::Layout::array::<HandleId>(budget.max_slots_per_unit)
            .map_err(|_| self.inner.error("inventory", Failure::Capacity))?;
        std::alloc::Layout::array::<(HandleId, HandleId, i32)>(budget.max_pending_orders)
            .map_err(|_| self.inner.error("inventory", Failure::Capacity))?;
        let source = &self
            .inner
            .program
            .natives()
            .get(CREATE)
            .ok_or_else(|| fail("CreateItem declaration missing"))?
            .source;
        for &(name, args, result, constant) in CALLS {
            if let Some(native) = self.inner.program.natives().get(name) {
                Self::contract(&self.inner, name, args, result, constant, Some("item"))?;
                if &native.source != source {
                    return Err(self.inner.error(name, Failure::Source));
                }
            }
        }
        for (name, result) in [
            ("GetManipulatedItem", "item"),
            ("GetManipulatingUnit", "unit"),
        ] {
            if let Some(native) = self.inner.program.natives().get(name) {
                Self::contract(&self.inner, name, &[], result, true, Some("item"))?;
                if &native.source != source {
                    return Err(self.inner.error(name, Failure::Source));
                }
            }
        }
        for (name, args) in [
            ("IssueTargetOrder", &["unit", "string", "widget"][..]),
            ("IssueTargetOrderById", &["unit", "integer", "widget"][..]),
        ] {
            if let Some(native) = self.inner.program.natives().get(name) {
                Self::contract(&self.inner, name, args, "boolean", false, Some("unit"))?;
                if &native.source != source {
                    return Err(self.inner.error(name, Failure::Source));
                }
            }
        }
        let pickup =
            self.source_constant_enumerand("EVENT_PLAYER_UNIT_PICKUP_ITEM", "playerunitevent")?;
        let drop =
            self.source_constant_enumerand("EVENT_PLAYER_UNIT_DROP_ITEM", "playerunitevent")?;
        for (unit, _) in self
            .executed_units()
            .filter(|(unit, _)| self.pending_form_upgrade(*unit))
        {
            self.prepare_upgrade_inventory_rules(unit, &rules, budget.max_slots_per_unit)?;
        }
        self.items.as_mut().expect("admitted").inventory = Some(State {
            rules,
            budget,
            pickup,
            drop,
            pending: Vec::new(),
            transfers: Vec::new(),
            attributes: None,
        });
        Ok(self)
    }
    /// Admits automatic powerup activation. Grants change unit life pools, so vitals must be admitted first.
    pub fn with_inventory_powerup(mut self, rules: PowerupRules) -> Result<Self, Error> {
        if self.unit_vitals.is_none() {
            return Err(self.inner.error(
                "inventory",
                Failure::ItemState("unit vitals required before powerup grants"),
            ));
        }
        let Some(state) = self.items.as_mut().and_then(|s| s.inventory.as_mut()) else {
            return Err(self.inner.error(
                "inventory",
                Failure::ItemState("inventory must be admitted before powerups"),
            ));
        };
        if state.attributes.is_some() {
            return Err(self.inner.error(
                "inventory",
                Failure::ItemState("powerup rules already admitted"),
            ));
        }
        state.attributes = Some(rules);
        Ok(self)
    }
    pub(crate) fn powerup_rules(&self) -> Option<&PowerupRules> {
        self.items
            .as_ref()
            .and_then(|s| s.inventory.as_ref())
            .and_then(|s| s.attributes.as_ref())
    }
    fn inventory_state(&self) -> Result<&State, Error> {
        self.items
            .as_ref()
            .and_then(|s| s.inventory.as_ref())
            .ok_or_else(|| {
                self.inner
                    .error("inventory", Failure::ItemState("inventory not admitted"))
            })
    }
    pub(in super::super) fn prepare_structure_upgrade_inventory(
        &self,
        unit: HandleId,
    ) -> Result<(), Error> {
        // An unadmitted inventory family has no public item-mutation path.
        let Some(state) = self
            .items
            .as_ref()
            .and_then(|items| items.inventory.as_ref())
        else {
            return Ok(());
        };
        self.prepare_upgrade_inventory_rules(unit, &state.rules, state.budget.max_slots_per_unit)
    }

    fn prepare_upgrade_inventory_rules(
        &self,
        unit: HandleId,
        rules: &Rules,
        budget: usize,
    ) -> Result<(), Error> {
        let fail = |detail: String| {
            self.inner
                .error("SetProduce", Failure::UnitActivity(detail))
        };
        let record = self.executed_unit(unit)?;
        let abilities = record
            .abilities
            .as_ref()
            .ok_or_else(|| fail("mode1 upgrade inventory ability state is not admitted".into()))?;
        let policy = rules
            .policy(
                abilities
                    .levels()
                    .filter(|(alias, _)| Some(*alias) != self.unit_implicit_hero_alias()),
                budget,
            )
            .map_err(fail)?;
        if policy.slots != 0
            || policy.get_items
            || policy.use_items
            || policy.drop_items
            || policy.drop_on_death
        {
            return Err(fail(
                "mode1 upgrade inventory capability is not qualified".into(),
            ));
        }
        Ok(())
    }

    pub fn inventory_policy(&self, unit: HandleId) -> Result<Policy, Error> {
        let unit = self.executed_unit(unit)?;
        self.inventory_policy_for(unit)
    }
    pub(crate) fn inventory_policy_for(
        &self,
        unit: &super::super::ExecutedUnit,
    ) -> Result<Policy, Error> {
        let state = self.inventory_state()?;
        let abilities = unit.abilities.as_ref().ok_or_else(|| {
            self.inner.error(
                "inventory",
                Failure::ItemState("unit ability state not admitted"),
            )
        })?;
        state
            .rules
            .policy(
                abilities
                    .levels()
                    .filter(|(alias, _)| Some(*alias) != self.unit_implicit_hero_alias()),
                state.budget.max_slots_per_unit,
            )
            .map_err(|s| self.inner.error("inventory", Failure::UnitActivity(s)))
    }
    pub fn can_drop_inventory_item(&self, unit: HandleId, item: HandleId) -> Result<bool, Error> {
        Ok(self.inventory_policy(unit)?.drop_items
            && self
                .live_item(item)?
                .is_some_and(|r| r.held_by.is_some_and(|(u, _)| u == unit))
            && self.item_flag(item, "droppable")?)
    }
    pub fn can_use_inventory_item(&self, unit: HandleId, item: HandleId) -> Result<bool, Error> {
        Ok(self.inventory_policy(unit)?.use_items
            && self
                .live_item(item)?
                .is_some_and(|r| r.held_by.is_some_and(|(u, _)| u == unit))
            && self.item_flag(item, "usable")?)
    }
    pub(crate) fn cancel_inventory_order(&mut self, unit: HandleId) {
        if let Some(state) = self.items.as_mut().and_then(|s| s.inventory.as_mut()) {
            state.pending.retain(|(u, _, _)| *u != unit);
            state.transfers.retain(|t| t.holder != unit);
        }
    }
    pub(crate) fn inventory_order(&self, unit: HandleId) -> Option<i32> {
        self.items
            .as_ref()?
            .inventory
            .as_ref()?
            .pending
            .iter()
            .find(|(u, _, _)| *u == unit)
            .map(|(_, _, o)| *o)
    }
    pub(crate) fn item_flag(&self, item: HandleId, column: &str) -> Result<bool, Error> {
        let item = self
            .live_item(item)?
            .ok_or_else(|| self.inner.error("inventory", Failure::Identity))?;
        if column == "drop"
            && let Some(value) = item.drop_on_death
        {
            return Ok(value);
        }
        if column == "droppable"
            && let Some(value) = item.droppable
        {
            return Ok(value);
        }
        self.definition_flag(&item.definition, column)
    }

    /// A boolean `ItemData` column of an unexecuted definition, read the same way as an item.
    pub(crate) fn definition_flag(
        &self,
        definition: &pcx_sim::world::Definition,
        column: &str,
    ) -> Result<bool, Error> {
        let mut fields = definition.fields.iter().filter(|(id,field)| {
            field.metadata.as_ref().is_some_and(|metadata| metadata.fourcc==**id
                && matches!(metadata.kind,pcx_objects::editor::FieldKind::Bool|pcx_objects::editor::FieldKind::Int)
                && matches!(&metadata.source,FieldSource::Column{slk:SlkId::ItemData,column:source}if source==column))
        });
        let (_, field) = fields.next().ok_or_else(|| {
            self.inner
                .error("inventory", Failure::ItemState("item policy field missing"))
        })?;
        if fields.next().is_some() {
            return Err(self.inner.error(
                "inventory",
                Failure::ItemState("item policy field ambiguous"),
            ));
        }
        match field.value.as_ref() {
            Ok(FieldValue::Cell(s)) if s.trim() == "0" => Ok(false),
            Ok(FieldValue::Cell(s)) if s.trim() == "1" => Ok(true),
            Ok(FieldValue::Override(pcx_objects::Value::Int(n))) if *n == 0 || *n == 1 => {
                Ok(*n != 0)
            }
            _ => Err(self.inner.error(
                "inventory",
                Failure::ItemState("item policy is not boolean"),
            )),
        }
    }
    pub(crate) fn held_slot(&self, unit: HandleId, slot: usize) -> Option<HandleId> {
        self.executed_items()
            .find(|(_, r)| r.held_by == Some((unit, slot)))
            .map(|(id, _)| id)
    }
    fn reserve_item_events(&mut self, changes: &[(HandleId, bool)]) -> Result<(), Error> {
        let state = self.inventory_state()?;
        let mut count = 0usize;
        for &(unit, pickup) in changes {
            let owner = self.executed_unit(unit)?.owner;
            let enumerand = if pickup { state.pickup } else { state.drop };
            for entry in &self.inner.arena {
                if let Entry::RegisteredPlayerUnitEvent(r) = entry
                    && r.player == owner
                    && r.enumerand == enumerand
                {
                    if r.filter.is_some() {
                        // queue_event accepts a condition or a filter. Resolve both here.
                        self.resolve_event_filter(r.filter)?;
                    }
                    count = count
                        .checked_add(1)
                        .ok_or_else(|| self.inner.error("inventory", Failure::Capacity))?;
                }
            }
        }
        self.reserve_event_delivery(count)
    }
    fn item_event(&mut self, unit: HandleId, item: HandleId, pickup: bool) -> Result<(), Error> {
        let owner = self.executed_unit(unit)?.owner;
        let state = self.inventory_state()?;
        let enumerand = if pickup { state.pickup } else { state.drop };
        let fired: Vec<_> = self
            .inner
            .arena
            .iter()
            .filter_map(|e| match e {
                Entry::RegisteredPlayerUnitEvent(r)
                    if r.player == owner && r.enumerand == enumerand =>
                {
                    Some((r.trigger, r.filter, r.playerunitevent, r.player))
                }
                _ => None,
            })
            .collect();
        for (trigger, filter, event, player) in fired {
            self.queue_event(
                trigger,
                filter,
                EventSubject {
                    unit: Some(unit),
                    item: Some(item),
                    player: Some(player),
                    ..EventSubject::default()
                },
                Some(event),
            )?;
        }
        Ok(())
    }
    /// Passive strength and agility of one item while held. Powerups and usable items add none.
    /// Refusals are raised here, before the caller writes any state.
    /// Passive bonus of an unexecuted definition. Without admitted attribute rules there is no
    /// passive bonus, as for a held item, so the classification matches the pickup path.
    pub(crate) fn definition_passive(
        &self,
        definition: &pcx_sim::world::Definition,
    ) -> Result<AttributeBonus, Error> {
        let Some(rules) = self
            .items
            .as_ref()
            .and_then(|s| s.inventory.as_ref())
            .and_then(|s| s.attributes.as_ref())
        else {
            return Ok(AttributeBonus::default());
        };
        let held = rules
            .held_attributes(definition)
            .map_err(|e| self.inner.error("inventory", Failure::UnitActivity(e)))?;
        Ok(held.unwrap_or_default())
    }

    pub(crate) fn held_attributes(&self, item: HandleId) -> Result<AttributeBonus, Error> {
        let Some(rules) = self
            .items
            .as_ref()
            .and_then(|s| s.inventory.as_ref())
            .and_then(|s| s.attributes.as_ref())
        else {
            return Ok(AttributeBonus::default());
        };
        let record = self.live_item(item)?.ok_or_else(|| {
            self.inner
                .error("inventory", Failure::ItemState("item not live"))
        })?;
        let held = rules
            .held_attributes(&record.definition)
            .map_err(|e| self.inner.error("inventory", Failure::UnitActivity(e)))?;
        Ok(held.unwrap_or_default())
    }

    /// The aura of a held item, `None` without one or without admitted aura rules.
    pub(crate) fn item_aura(&self, item: HandleId) -> Result<Option<HeldAura>, Error> {
        let Some(rules) = self
            .items
            .as_ref()
            .and_then(|s| s.inventory.as_ref())
            .and_then(|s| s.attributes.as_ref())
        else {
            return Ok(None);
        };
        let record = self.live_item(item)?.ok_or_else(|| {
            self.inner
                .error("inventory", Failure::ItemState("item not live"))
        })?;
        rules
            .held_aura(&record.definition)
            .map_err(|e| self.inner.error("inventory", Failure::UnitActivity(e)))
    }

    /// Whether `class` is a hero reincarnation class (`AOre`, `ACrn`) of the admitted rules.
    pub(crate) fn hero_reincarnation_class(&self, class: &str) -> bool {
        self.items
            .as_ref()
            .and_then(|s| s.inventory.as_ref())
            .and_then(|s| s.attributes.as_ref())
            .is_some_and(|rules| rules.is_hero_reincarnation(class))
    }

    /// Flat hero bonus of a unit: retained powerup/setter attributes plus passive bonuses of held items.
    pub(crate) fn unit_hero_bonus(&self, unit: HandleId) -> Result<AttributeBonus, Error> {
        let record = self.executed_unit(unit)?;
        let mut bonus = AttributeBonus {
            strength: record.permanent_strength,
            agility: self.hero_permanent_agility.get(&unit).copied().unwrap_or(0),
            intelligence: self
                .hero_permanent_intelligence
                .get(&unit)
                .copied()
                .unwrap_or(0),
            armor: 0,
            damage: 0,
            max_life: 0,
            max_mana: 0,
            life_regen: 0,
            mana_regen_fraction: 0.0,
            orb: None,
            spell_damage_taken: None,
            attack_speed: 0.0,
            move_speed_bonus: None,
            move_speed_refresh_skipped: false,
            reincarnation: None,
            life_steal: None,
            detector: None,
            spell_shield: None,
        };
        for (item, _) in self
            .executed_items()
            .filter(|(_, r)| r.held_by.is_some_and(|(owner, _)| owner == unit))
        {
            let passive = self.held_attributes(item)?;
            let overflow = || {
                self.inner.error(
                    "inventory",
                    Failure::UnitActivity("held hero attribute overflows".into()),
                )
            };
            bonus.strength = bonus
                .strength
                .checked_add(passive.strength)
                .ok_or_else(overflow)?;
            bonus.agility = bonus
                .agility
                .checked_add(passive.agility)
                .ok_or_else(overflow)?;
            bonus.intelligence = bonus
                .intelligence
                .checked_add(passive.intelligence)
                .ok_or_else(overflow)?;
            bonus.armor = bonus
                .armor
                .checked_add(passive.armor)
                .ok_or_else(overflow)?;
            bonus.damage = bonus
                .damage
                .checked_add(passive.damage)
                .ok_or_else(overflow)?;
            bonus.max_life = bonus
                .max_life
                .checked_add(passive.max_life)
                .ok_or_else(overflow)?;
            bonus.max_mana = bonus
                .max_mana
                .checked_add(passive.max_mana)
                .ok_or_else(overflow)?;
            bonus.life_regen = bonus
                .life_regen
                .checked_add(passive.life_regen)
                .ok_or_else(overflow)?;
            bonus.mana_regen_fraction += passive.mana_regen_fraction;
            if !bonus.mana_regen_fraction.is_finite() {
                return Err(overflow());
            }
            bonus.attack_speed += passive.attack_speed;
            if !bonus.attack_speed.is_finite() {
                return Err(overflow());
            }
            if let Some(taken) = passive.spell_damage_taken {
                bonus.spell_damage_taken = Some(bonus.spell_damage_taken.unwrap_or(1.0) * taken);
            }
            if let Some(shield) = passive.spell_shield {
                if bonus.spell_shield.is_some() {
                    return Err(self
                        .inner
                        .error("inventory", Failure::UnitActivity(TWO_SPELL_SHIELDS.into())));
                }
                bonus.spell_shield = Some(shield);
            }
            if let Some(value) = passive.move_speed_bonus {
                bonus.move_speed_bonus =
                    Some(bonus.move_speed_bonus.map_or(value, |v| v.max(value)));
                bonus.move_speed_refresh_skipped |= passive.move_speed_refresh_skipped;
            }
            if let Some(orb) = passive.orb {
                // The aggregate says whether an orb is held; the orb a hit arms is chosen per
                // hit. A spell orb is kept in preference, because its proc state is the one
                // that is per holder.
                // Each orb with `DataE1` nonzero adds to the owner's second-weapon counter
                // (`0xb1c6e0`), so the switch is on when any held orb has it.
                let air_switch = orb.air_switch || bonus.orb.is_some_and(|held| held.air_switch);
                bonus.orb = match bonus.orb {
                    Some(held) if matches!(held.kind, OrbKind::Spell(_)) => {
                        if matches!(orb.kind, OrbKind::Spell(_)) {
                            return Err(self
                                .inner
                                .error("inventory", Failure::UnitActivity(TWO_SPELL_ORBS.into())));
                        }
                        Some(held)
                    }
                    Some(held) if !matches!(orb.kind, OrbKind::Spell(_)) => Some(held),
                    _ => Some(orb),
                };
                if let Some(kept) = bonus.orb.as_mut() {
                    kept.air_switch = air_switch;
                }
            }
            if let Some(steal) = passive.life_steal {
                if bonus.life_steal.is_some() {
                    return Err(self.inner.error(
                        "inventory",
                        Failure::UnitActivity("two held life steals are unsupported".into()),
                    ));
                }
                bonus.life_steal = Some(steal);
            }
        }
        Ok(bonus)
    }

    /// Armor points from held passive items, added to the unit's armor by damage. Zero for units
    /// that hold no armor items, hero or not.
    pub(crate) fn held_armor_bonus(&self, unit: HandleId) -> Result<i32, Error> {
        Ok(self.unit_hero_bonus(unit)?.armor)
    }

    /// Current and maximum life and mana of any unit with vitals.
    fn unit_vital_pools(&self, unit: HandleId) -> Result<Option<VitalPools>, Error> {
        let record = self.executed_unit(unit)?;
        Ok(record.vitals.map(|vitals| VitalPools {
            life: vitals.life,
            max_life: vitals.max_life,
            mana: vitals.mana,
            max_mana: vitals.max_mana,
        }))
    }

    /// Removal delta for an authored passive amount, refusing a value whose negation is not
    /// representable instead of overflowing.
    fn removal_delta(&self, amount: i32, label: &'static str) -> Result<i32, Error> {
        amount.checked_neg().ok_or_else(|| {
            self.inner.error(
                "inventory",
                Failure::UnitActivity(format!("{label} removal delta overflows")),
            )
        })
    }

    fn strength_removal_delta(&self, strength: i32) -> Result<i32, Error> {
        self.removal_delta(strength, "strength")
    }

    fn max_life_removal_delta(&self, max_life: i32) -> Result<i32, Error> {
        self.removal_delta(max_life, "max-life")
    }

    fn max_mana_removal_delta(&self, max_mana: i32) -> Result<i32, Error> {
        self.removal_delta(max_mana, "max-mana")
    }

    fn intelligence_removal_delta(&self, intelligence: i32) -> Result<i32, Error> {
        self.removal_delta(intelligence, "intelligence")
    }

    /// Project `delta` strength onto already-selected life pools.
    fn project_strength_life(
        &self,
        pools: (f32, f32),
        delta: i32,
        health_handicap: f32,
    ) -> Result<(f32, f32), Error> {
        let life_per_strength = self.life_per_strength().ok_or_else(|| {
            self.inner.error(
                "inventory",
                Failure::UnitState("unit vitals required before strength changes"),
            )
        })?;
        reprice_life_scaled(
            pools.0,
            pools.1,
            life_per_strength,
            delta,
            health_handicap,
            self.health_rounding(),
        )
        .map_err(|e| self.inner.error("inventory", Failure::UnitActivity(e)))
    }

    /// Project `delta` maximum life onto already-selected life pools.
    fn project_max_life(&self, pools: (f32, f32), delta: i32) -> Result<(f32, f32), Error> {
        reprice_max_life(pools.0, pools.1, delta)
            .map_err(|e| self.inner.error("inventory", Failure::UnitActivity(e)))
    }

    /// Project `delta` intelligence onto already-selected mana pools.
    fn project_intelligence_mana(
        &self,
        pools: (f32, f32),
        delta: i32,
    ) -> Result<(f32, f32), Error> {
        let mana_per_intelligence = self.mana_per_intelligence().ok_or_else(|| {
            self.inner.error(
                "inventory",
                Failure::UnitState("unit vitals required before intelligence changes"),
            )
        })?;
        reprice_mana(pools.0, pools.1, mana_per_intelligence, delta)
            .map_err(|e| self.inner.error("inventory", Failure::UnitActivity(e)))
    }

    /// Project `delta` maximum mana onto already-selected mana pools.
    fn project_max_mana(&self, pools: (f32, f32), delta: i32) -> Result<(f32, f32), Error> {
        reprice_max_mana(pools.0, pools.1, delta)
            .map_err(|e| self.inner.error("inventory", Failure::UnitActivity(e)))
    }

    fn project_held_pools(
        &self,
        pools: VitalPools,
        is_hero: bool,
        dead: bool,
        delta: PassiveDelta,
    ) -> Result<VitalPools, Error> {
        let mut life = (pools.life, pools.max_life);
        let mut mana = (pools.mana, pools.max_mana);
        if delta.strength != 0 {
            if !is_hero {
                return Err(self.inner.error(
                    "inventory",
                    Failure::UnitActivity("passive strength requires a hero".into()),
                ));
            }
            life = self.project_strength_life(life, delta.strength, delta.health_handicap)?;
        }
        if delta.max_life != 0 {
            life = self.project_max_life(life, delta.max_life)?;
        }
        if delta.strength != 0 || delta.max_life != 0 {
            life = clamp_life_pools(life.0, life.1, dead);
        }
        // Intelligence is a hero attribute. A non-hero accepts the item but has no modeled
        // attribute or mana-pool effect, so its pools stay unchanged.
        if is_hero && delta.intelligence != 0 {
            mana = self.project_intelligence_mana(mana, delta.intelligence)?;
        }
        // Maximum mana is a pool change on any unit, not an attribute.
        if delta.max_mana != 0 {
            mana = self.project_max_mana(mana, delta.max_mana)?;
        }
        mana = clamp_mana_pools(mana.0, mana.1);
        Ok(VitalPools {
            life: life.0,
            max_life: life.1,
            mana: mana.0,
            max_mana: mana.1,
        })
    }

    /// Pools after passive strength, maximum-life and intelligence deltas, or `None` when all
    /// deltas are zero. A unit without vitals refuses a non-zero delta.
    fn held_pools(
        &self,
        unit: HandleId,
        strength: i32,
        max_life: i32,
        max_mana: i32,
        intelligence: i32,
    ) -> Result<Option<VitalPools>, Error> {
        if strength == 0 && max_life == 0 && max_mana == 0 && intelligence == 0 {
            return Ok(None);
        }
        let record = self.executed_unit(unit)?;
        let Some(vitals) = record.vitals else {
            return Err(self.inner.error(
                "inventory",
                Failure::UnitState("unit vitals required before passive pool changes"),
            ));
        };
        let is_hero = record.definition.rawcode[0].is_ascii_uppercase();
        let dead = record.combat.as_ref().is_some_and(|combat| combat.dead);
        self.project_held_pools(
            VitalPools {
                life: vitals.life,
                max_life: vitals.max_life,
                mana: vitals.mana,
                max_mana: vitals.max_mana,
            },
            is_hero,
            dead,
            PassiveDelta {
                strength,
                max_life,
                max_mana,
                intelligence,
                health_handicap: record.health_handicap,
            },
        )
        .map(Some)
    }

    /// Pools after removing an item's passive bonus from a unit.
    fn removed_item_pools(
        &self,
        unit: HandleId,
        passive: AttributeBonus,
    ) -> Result<Option<VitalPools>, Error> {
        let strength = if passive.strength == 0 {
            0
        } else {
            self.strength_removal_delta(passive.strength)?
        };
        let max_life = if passive.max_life == 0 {
            0
        } else {
            self.max_life_removal_delta(passive.max_life)?
        };
        let max_mana = if passive.max_mana == 0 {
            0
        } else {
            self.max_mana_removal_delta(passive.max_mana)?
        };
        let intelligence = if passive.intelligence == 0 {
            0
        } else {
            self.intelligence_removal_delta(passive.intelligence)?
        };
        self.held_pools(unit, strength, max_life, max_mana, intelligence)
    }

    fn set_vital_pools(&mut self, unit: HandleId, pools: Option<VitalPools>) -> Result<(), Error> {
        let Some(pools) = pools else {
            return Ok(());
        };
        if let Entry::Unit { record } = self.inner.entry_mut(unit)?
            && let Some(vitals) = &mut record.vitals
        {
            vitals.life = pools.life;
            vitals.max_life = pools.max_life;
            vitals.mana = pools.mana;
            vitals.max_mana = pools.max_mana;
        }
        Ok(())
    }

    fn require_passive_regen_projection(
        &self,
        unit: HandleId,
        life: i32,
        mana_fraction: f32,
        intelligence: i32,
    ) -> Result<(), Error> {
        let hero = self.executed_unit(unit)?.definition.rawcode[0].is_ascii_uppercase();
        if life != 0 || mana_fraction != 0.0 || (intelligence != 0 && hero) {
            let through = self
                .executed_unit(unit)?
                .vitals
                .map(|vitals| vitals.regen.through);
            if through.is_none() || through != self.timer_game_time() {
                return Err(self.inner.error("inventory", Failure::UnitActivity(
                    "passive regeneration changes require vitals projected through the current clock"
                        .into(),
                )));
            }
        }
        Ok(())
    }

    pub(crate) fn add_inventory_item(
        &mut self,
        unit: HandleId,
        item: HandleId,
    ) -> Result<bool, Error> {
        let policy = self.inventory_policy(unit)?;
        let Some(record) = self.live_item(item)? else {
            return Ok(false);
        };
        if record.held_by.is_some_and(|(owner, _)| owner == unit) {
            return Ok(true);
        }
        if record.claimed {
            return Ok(false);
        }
        if !policy.get_items
            || self
                .executed_unit(unit)?
                .combat
                .as_ref()
                .is_some_and(|c| c.dead)
        {
            return Ok(false);
        }
        if self.item_flag(item, "powerup")? {
            return self.activate_powerup(unit, item);
        }
        // Passive refusals and pool changes are staged before any slot, event or state write.
        let passive = self.held_attributes(item)?;
        let aura = self.item_aura(item)?;
        if aura.is_some() {
            self.require_aura_host(unit)?;
        }
        let pools = self.stage_held_passive(unit, passive)?;
        let Some(slot) = (0..policy.slots).find(|&s| self.held_slot(unit, s).is_none()) else {
            return Ok(false);
        };
        let holder = record.held_by;
        if let Some((owner, _)) = holder {
            self.require_passive_regen_projection(
                owner,
                passive.life_regen,
                passive.mana_regen_fraction,
                passive.intelligence,
            )?;
            // Stage the owner's pool result too, before any event or ownership write.
            self.removed_item_pools(owner, passive)?;
        }
        let mut changes = vec![(unit, true)];
        if let Some((owner, _)) = holder {
            changes.push((owner, false));
        }
        self.reserve_item_events(&changes)?;
        if let Some((owner, _)) = holder {
            // The owner's drop reprices its own pools with the same passive amount.
            self.drop_inventory_item(owner, item)?;
        }
        self.set_vital_pools(unit, pools)?;
        if let Entry::Item { record } = self.inner.entry_mut(item)? {
            record.held_by = Some((unit, slot));
        }
        self.orb_item_acquired(item);
        if let Some(bonus) = passive.move_speed_bonus {
            self.set_unit_speed_bonus(unit, item, Some(bonus))?;
        }
        if let Some(aura) = aura {
            self.start_item_aura(unit, item, aura)?;
        }
        self.item_event(unit, item, true)?;
        Ok(true)
    }
    /// Automatic powerup: the source effect, then the pickup event, then consumption once the
    /// pickup delivery finishes. Fallible reads and queueing run before the first write, so a
    /// refused grant changes nothing. A claimed item cannot be granted again.
    fn activate_powerup(&mut self, unit: HandleId, item: HandleId) -> Result<bool, Error> {
        let fail = |s: &'static str| self.inner.error("inventory", Failure::ItemState(s));
        let effect = {
            let state = self.inventory_state()?;
            let rules = state
                .attributes
                .as_ref()
                .ok_or_else(|| fail("automatic powerup effects are not admitted"))?;
            let definition = &self
                .live_item(item)?
                .ok_or_else(|| fail("powerup item is not live"))?
                .definition;
            rules
                .strength_effect(definition)
                .map_err(|e| self.inner.error("inventory", Failure::UnitActivity(e)))?
                .ok_or_else(|| fail("powerup flag disagrees with the source row"))?
        };
        let life_per_strength = self
            .life_per_strength()
            .ok_or_else(|| fail("unit vitals required before powerup grants"))?;
        let record = self.executed_unit(unit)?;
        if !record.definition.rawcode[0].is_ascii_uppercase() {
            return Err(fail("automatic strength powerups require a hero"));
        }
        let vitals = record
            .vitals
            .ok_or_else(|| fail("hero vitals missing for powerup grant"))?;
        let dead = record.combat.as_ref().is_some_and(|combat| combat.dead);
        // The grant updates retained strength, so the holder's combined bonus must fit before the
        // pickup event, life pools or consumption change.
        self.unit_hero_bonus(unit)?
            .strength
            .checked_add(effect.strength())
            .ok_or_else(|| {
                self.inner.error(
                    "inventory",
                    Failure::UnitActivity("powerup strength overflows combined hero bonus".into()),
                )
            })?;
        let grant = grant_strength(
            record.permanent_strength,
            vitals.life,
            vitals.max_life,
            life_per_strength,
            effect,
            dead,
            crate::inventory_powerup_host::HealthScale {
                handicap: record.health_handicap,
                rounding: self.health_rounding(),
            },
        )
        .map_err(|e| self.inner.error("inventory", Failure::UnitActivity(e)))?;
        // Queue the pickup before the first write: queueing is the only fallible step left.
        self.reserve_item_events(&[(unit, true)])?;
        self.item_event(unit, item, true)?;
        let Entry::Unit { record } = self.inner.entry_mut(unit)? else {
            return Err(self
                .inner
                .error("inventory", Failure::UnitState("unit entry changed")));
        };
        record.permanent_strength = grant.strength;
        if let Some(vitals) = &mut record.vitals {
            vitals.life = grant.life;
            vitals.max_life = grant.max_life;
        }
        let Entry::Item { record } = self.inner.entry_mut(item)? else {
            return Err(self.inner.error("inventory", Failure::WrongFamily));
        };
        record.held_by = None;
        record.claimed = true;
        self.settle_powerup_item(Some(item));
        Ok(true)
    }
    fn drop_inventory_item(&mut self, unit: HandleId, item: HandleId) -> Result<(), Error> {
        self.drop_inventory_item_at(unit, item, None)
    }
    /// Drops `item` from `unit` onto `at`, or at the unit's own position without one.
    fn drop_inventory_item_at(
        &mut self,
        unit: HandleId,
        item: HandleId,
        at: Option<[f32; 2]>,
    ) -> Result<(), Error> {
        let position = self.executed_unit(unit)?.position.ok_or_else(|| {
            self.inner
                .error("inventory", Failure::ItemState("unit position missing"))
        })?;
        let position = at.unwrap_or(position);
        if !self
            .live_item(item)?
            .is_some_and(|r| r.held_by.is_some_and(|(u, _)| u == unit))
        {
            return Ok(());
        }
        let passive = self.held_attributes(item)?;
        if passive.move_speed_bonus.is_some() && passive.move_speed_refresh_skipped {
            self.require_unit_not_walking(unit)?;
        }
        self.require_passive_regen_projection(
            unit,
            passive.life_regen,
            passive.mana_regen_fraction,
            passive.intelligence,
        )?;
        let pools = self.removed_item_pools(unit, passive)?;
        self.reserve_item_events(&[(unit, false)])?;
        self.set_vital_pools(unit, pools)?;
        let shown = self
            .items
            .as_ref()
            .and_then(|state| state.visibility.as_ref())
            .map(|r| r.initially_visible);
        if let Entry::Item { record } = self.inner.entry_mut(item)? {
            record.held_by = None;
            record.shown = shown;
            record.x = position[0];
            record.y = position[1];
        }
        if passive.move_speed_bonus.is_some() {
            self.set_unit_speed_bonus(unit, item, None)?;
        }
        self.stop_item_aura(item);
        self.item_event(unit, item, false)
    }
    pub(crate) fn forget_inventory_unit(
        &mut self,
        unit: HandleId,
        removed: bool,
    ) -> Result<(), Error> {
        if self
            .items
            .as_ref()
            .and_then(|state| state.inventory.as_ref())
            .is_none()
        {
            return Ok(());
        }
        self.executed_unit(unit)?;
        let candidates: Vec<_> = self
            .executed_items()
            .filter(|(_, record)| record.held_by.is_some_and(|(owner, _)| owner == unit))
            .map(|(item, _)| item)
            .collect();
        if candidates.is_empty() {
            self.cancel_inventory_order(unit);
            return Ok(());
        }
        let drop_all = removed || self.inventory_policy(unit)?.drop_on_death;
        let held = candidates
            .into_iter()
            .filter_map(|item| {
                if drop_all {
                    return Some(Ok(item));
                }
                match self.item_flag(item, "drop") {
                    Ok(true) => Some(Ok(item)),
                    Ok(false) => None,
                    Err(error) => Some(Err(error)),
                }
            })
            .collect::<Result<Vec<_>, Error>>()?;
        if !held.is_empty() {
            self.executed_unit(unit)?.position.ok_or_else(|| {
                self.inner
                    .error("inventory", Failure::ItemState("unit position missing"))
            })?;
            let (is_hero, dead, health_handicap) = {
                let record = self.executed_unit(unit)?;
                (
                    record.definition.rawcode[0].is_ascii_uppercase(),
                    record.combat.as_ref().is_some_and(|combat| combat.dead),
                    record.health_handicap,
                )
            };
            let mut pools = self.unit_vital_pools(unit)?;
            for &item in &held {
                let passive = self.held_attributes(item)?;
                self.require_passive_regen_projection(
                    unit,
                    passive.life_regen,
                    passive.mana_regen_fraction,
                    passive.intelligence,
                )?;
                let strength = if passive.strength == 0 {
                    0
                } else {
                    self.strength_removal_delta(passive.strength)?
                };
                let max_life = if passive.max_life == 0 {
                    0
                } else {
                    self.max_life_removal_delta(passive.max_life)?
                };
                let max_mana = if passive.max_mana == 0 {
                    0
                } else {
                    self.max_mana_removal_delta(passive.max_mana)?
                };
                let intelligence = if passive.intelligence == 0 {
                    0
                } else {
                    self.intelligence_removal_delta(passive.intelligence)?
                };
                if strength != 0 || max_life != 0 || max_mana != 0 || intelligence != 0 {
                    let Some(current) = pools else {
                        return Err(self.inner.error(
                            "inventory",
                            Failure::UnitState("unit vitals required before passive pool changes"),
                        ));
                    };
                    pools = Some(self.project_held_pools(
                        current,
                        is_hero,
                        dead,
                        PassiveDelta {
                            strength,
                            max_life,
                            max_mana,
                            intelligence,
                            health_handicap,
                        },
                    )?);
                }
            }
            self.reserve_item_events(&vec![(unit, false); held.len()])?;
        }
        self.cancel_inventory_order(unit);
        for item in held {
            self.drop_inventory_item(unit, item)?;
        }
        Ok(())
    }

    /// Pickup registrations for `unit`'s owner, with each boolexpr resolved.
    fn resolved_pickup_events(&self, unit: HandleId) -> Result<Vec<ResolvedPickup>, Error> {
        let owner = self.executed_unit(unit)?.owner;
        let enumerand = self.inventory_state()?.pickup;
        let mut events = Vec::new();
        for entry in &self.inner.arena {
            if let Entry::RegisteredPlayerUnitEvent(r) = entry
                && r.player == owner
                && r.enumerand == enumerand
            {
                events.push(ResolvedPickup {
                    trigger: r.trigger,
                    filter: self.resolve_event_filter(r.filter)?,
                    event: r.playerunitevent,
                    player: r.player,
                });
            }
        }
        Ok(events)
    }

    fn stage_held_passive(
        &self,
        unit: HandleId,
        passive: AttributeBonus,
    ) -> Result<Option<VitalPools>, Error> {
        let held = self.unit_hero_bonus(unit)?;
        for (current, incoming) in [
            (held.strength, passive.strength),
            (held.agility, passive.agility),
            (held.intelligence, passive.intelligence),
            (held.armor, passive.armor),
            (held.damage, passive.damage),
            (held.max_life, passive.max_life),
            (held.max_mana, passive.max_mana),
            (held.life_regen, passive.life_regen),
        ] {
            current.checked_add(incoming).ok_or_else(|| {
                self.inner.error(
                    "inventory",
                    Failure::UnitActivity("held passive bonus overflows".into()),
                )
            })?;
        }
        if !(held.mana_regen_fraction + passive.mana_regen_fraction).is_finite() {
            return Err(self.inner.error(
                "inventory",
                Failure::UnitActivity("held passive bonus overflows".into()),
            ));
        }
        if passive.move_speed_bonus.is_some() {
            self.require_speed_bonus_host(unit, passive.move_speed_refresh_skipped)?;
        }
        if held
            .orb
            .is_some_and(|orb| matches!(orb.kind, OrbKind::Spell(_)))
            && passive
                .orb
                .is_some_and(|orb| matches!(orb.kind, OrbKind::Spell(_)))
        {
            return Err(self
                .inner
                .error("inventory", Failure::UnitActivity(TWO_SPELL_ORBS.into())));
        }
        if (held.life_steal.is_some() && passive.life_steal.is_some())
            || ((held.life_steal.is_some() || passive.life_steal.is_some())
                && (held.orb.is_some() || passive.orb.is_some()))
        {
            return Err(self.inner.error(
                "inventory",
                Failure::UnitActivity(
                    "a vampiric attack with a second life steal or an orb on one holder is \
                     unsupported: the client arms one ability per attack in priority order \
                     (the vampiric attack 0xc, an orb [+0xa4] + 0x12) and the first wins"
                        .into(),
                ),
            ));
        }
        if (passive.strength != 0 || passive.agility != 0)
            && !self.executed_unit(unit)?.definition.rawcode[0].is_ascii_uppercase()
        {
            return Err(self.inner.error(
                "inventory",
                Failure::UnitActivity(
                    "passive strength or agility on a non-hero is unsupported".into(),
                ),
            ));
        }
        let pools = self.held_pools(
            unit,
            passive.strength,
            passive.max_life,
            passive.max_mana,
            passive.intelligence,
        )?;
        self.require_passive_regen_projection(
            unit,
            passive.life_regen,
            passive.mana_regen_fraction,
            passive.intelligence,
        )?;
        Ok(pools)
    }

    /// Reads the automatic strength grant. Refusal leaves the caller free to skip creation.
    fn prepare_powerup_grant(
        &self,
        unit: HandleId,
        definition: &pcx_sim::world::Definition,
    ) -> Result<crate::inventory_powerup_host::Grant, Error> {
        let fail = |detail: &'static str| self.inner.error("inventory", Failure::ItemState(detail));
        let rules = self
            .inventory_state()?
            .attributes
            .as_ref()
            .ok_or_else(|| fail("automatic powerup effects are not admitted"))?;
        let effect = rules
            .strength_effect(definition)
            .map_err(|e| self.inner.error("inventory", Failure::UnitActivity(e)))?
            .ok_or_else(|| fail("powerup flag disagrees with the source row"))?;
        let life_per_strength = self
            .life_per_strength()
            .ok_or_else(|| fail("unit vitals required before powerup grants"))?;
        let record = self.executed_unit(unit)?;
        if !record.definition.rawcode[0].is_ascii_uppercase() {
            return Err(fail("automatic strength powerups require a hero"));
        }
        let vitals = record
            .vitals
            .ok_or_else(|| fail("hero vitals missing for powerup grant"))?;
        let dead = record.combat.as_ref().is_some_and(|combat| combat.dead);
        self.unit_hero_bonus(unit)?
            .strength
            .checked_add(effect.strength())
            .ok_or_else(|| {
                self.inner.error(
                    "inventory",
                    Failure::UnitActivity("powerup strength overflows combined hero bonus".into()),
                )
            })?;
        grant_strength(
            record.permanent_strength,
            vitals.life,
            vitals.max_life,
            life_per_strength,
            effect,
            dead,
            crate::inventory_powerup_host::HealthScale {
                handicap: record.health_handicap,
                rounding: self.health_rounding(),
            },
        )
        .map_err(|e| self.inner.error("inventory", Failure::UnitActivity(e)))
    }

    fn commit_powerup_grant(
        &mut self,
        unit: HandleId,
        item: HandleId,
        grant: crate::inventory_powerup_host::Grant,
        events: Vec<ResolvedPickup>,
    ) -> Result<(), Error> {
        for event in &events {
            self.push_reserved_event(
                event.trigger,
                event.filter,
                EventSubject {
                    unit: Some(unit),
                    item: Some(item),
                    player: Some(event.player),
                    ..EventSubject::default()
                },
                Some(event.event),
            );
        }
        let Entry::Unit { record } = self.inner.entry_mut(unit)? else {
            return Err(self
                .inner
                .error("inventory", Failure::UnitState("unit entry changed")));
        };
        record.permanent_strength = grant.strength;
        if let Some(vitals) = &mut record.vitals {
            vitals.life = grant.life;
            vitals.max_life = grant.max_life;
        }
        let Entry::Item { record } = self.inner.entry_mut(item)? else {
            return Err(self.inner.error("inventory", Failure::WrongFamily));
        };
        record.held_by = None;
        record.claimed = true;
        self.settle_powerup_item(Some(item));
        Ok(())
    }

    fn deliver_pickup(&mut self, unit: HandleId, item: HandleId, events: &[ResolvedPickup]) {
        for event in events {
            self.push_reserved_event(
                event.trigger,
                event.filter,
                EventSubject {
                    unit: Some(unit),
                    item: Some(item),
                    player: Some(event.player),
                    ..EventSubject::default()
                },
                Some(event.event),
            );
        }
    }

    /// Creates `rawcode` at the unit's accepted position and inserts it into `slot`.
    ///
    /// The native constructs the item before the slot check. An out-of-range slot, an
    /// occupied slot, or a unit that cannot take items leaves that item unheld at the
    /// unit position and returns false. Catalog, budget, passive, and powerup refusals
    /// return before creation.
    ///
    /// An admitted automatic powerup uses the same grant as `UnitAddItem` and ignores
    /// `slot`.
    fn add_item_to_slot_by_id(
        &mut self,
        unit: HandleId,
        rawcode: i32,
        slot: i32,
    ) -> Result<bool, Error> {
        let name = "UnitAddItemToSlotById";
        let position = self.executed_unit(unit)?.position.ok_or_else(|| {
            self.inner
                .error(name, Failure::ItemState("unit position missing"))
        })?;
        let definition = self.item_definition(rawcode)?;
        let powerup = self.definition_flag(&definition, "powerup")?;
        let policy = self.inventory_policy(unit)?;
        let dead = self
            .executed_unit(unit)?
            .combat
            .as_ref()
            .is_some_and(|combat| combat.dead);
        if !policy.get_items || dead {
            self.create_item_record(rawcode, position[0], position[1], None)?;
            return Ok(false);
        }
        if powerup {
            let grant = self.prepare_powerup_grant(unit, &definition)?;
            let events = self.resolved_pickup_events(unit)?;
            self.reserve_event_delivery(events.len())?;
            let item = self.create_item_record(rawcode, position[0], position[1], None)?;
            self.commit_powerup_grant(unit, item, grant, events)?;
            return Ok(true);
        }
        let Some(index) = usize::try_from(slot)
            .ok()
            .filter(|index| *index < policy.slots)
        else {
            self.create_item_record(rawcode, position[0], position[1], None)?;
            return Ok(false);
        };
        if self.held_slot(unit, index).is_some() {
            self.create_item_record(rawcode, position[0], position[1], None)?;
            return Ok(false);
        }
        let passive = self.definition_passive(&definition)?;
        let pools = self.stage_held_passive(unit, passive)?;
        let events = self.resolved_pickup_events(unit)?;
        self.reserve_event_delivery(events.len())?;
        let item =
            self.create_item_record(rawcode, position[0], position[1], Some((unit, index)))?;
        self.set_vital_pools(unit, pools)?;
        self.deliver_pickup(unit, item, &events);
        Ok(true)
    }

    pub(crate) fn inventory_native(
        &mut self,
        name: &str,
        args: &[Value],
    ) -> Option<Result<Value, Error>> {
        self.items.as_ref()?.inventory.as_ref()?;
        self.inner.program.natives().get(name)?;
        if matches!(name, "IssueTargetOrder" | "IssueTargetOrderById") {
            return self.inventory_target_order(name, args);
        }
        if !CALLS.iter().any(|c| c.0 == name) {
            return None;
        }
        Some(self.inventory_call(name, args))
    }
    /// Input command from an inventory slot index: the slot's held item, if any, is activated by the
    /// local player through `player_activate_held_item`. A slot beyond the unit's policy capacity or
    /// an empty slot returns `false` with no write.
    pub fn player_activate_slot(
        &mut self,
        local_player: i32,
        unit: HandleId,
        slot: usize,
    ) -> Result<bool, Error> {
        let owner = self.executed_unit(unit)?.owner;
        if self.player_settings(owner)?.number != local_player {
            return Ok(false);
        }
        if slot >= self.inventory_policy(unit)?.slots {
            return Ok(false);
        }
        match self.held_slot(unit, slot) {
            Some(item) => self.player_activate_held_item(local_player, unit, item),
            None => Ok(false),
        }
    }

    /// Input command from an inventory slot: the local player activates an item held by one of its
    /// units. A unit owned by another player, a non-healing item and an item the unit does not hold
    /// return `false` with no write. An item whose authored target is not `_` needs a selected
    /// target; no target selection is qualified here, so it refuses with a diagnostic. Control,
    /// dialog and HUD ownership are checked by the input layer before this call.
    pub fn player_activate_held_item(
        &mut self,
        local_player: i32,
        unit: HandleId,
        item: HandleId,
    ) -> Result<bool, Error> {
        let owner = self.executed_unit(unit)?.owner;
        if self.player_settings(owner)?.number != local_player {
            return Ok(false);
        }
        let Some(record) = self.live_item(item)? else {
            return Ok(false);
        };
        let state = self.inventory_state()?;
        let rules = state.attributes.as_ref().ok_or_else(|| {
            self.inner.error(
                "inventory",
                Failure::ItemUse("healing rules are not admitted".into()),
            )
        })?;
        let is_use = rules
            .heal_effect(&record.definition)
            .map_err(|e| self.inner.error("inventory", Failure::UnitActivity(e)))?
            .is_some();
        if !is_use {
            return Ok(false);
        }
        let targeted = rules
            .heal_requires_target(&record.definition)
            .map_err(|e| self.inner.error("inventory", Failure::UnitActivity(e)))?;
        if targeted {
            return Err(self.inner.error(
                "inventory",
                Failure::ItemUse(
                    "targeted item use needs a selected target, which is not qualified".into(),
                ),
            ));
        }
        self.activate_held_item(unit, item)
    }

    /// Input command from an inventory drag: the item in `slot` of `unit` is released on `to`.
    /// The local player must own the unit. Two slots trade places at once and fire no event. A
    /// ground point or another unit sends the holder walking, and it drops or gives the item
    /// once within `DropItemRange` or `GiveItemRange` of the destination (distances between
    /// unit centres and the point). A dropped item lands on the clicked point. The client's
    /// drag orders were not decoded; these rules are the recreation's reading of the source
    /// ranges and `docs/re-notes/input-command-keys.md`. Control, dialog and HUD ownership are
    /// checked by the input layer.
    pub fn player_move_item(
        &mut self,
        local_player: i32,
        unit: HandleId,
        slot: usize,
        to: ItemDrop,
    ) -> Result<ItemCommand, Error> {
        use ItemCommand::Refused;
        let owner = self.executed_unit(unit)?.owner;
        if self.player_settings(owner)?.number != local_player {
            return Ok(Refused("that unit is not yours"));
        }
        let slots = self.inventory_policy(unit)?.slots;
        let Some(item) = (slot < slots).then(|| self.held_slot(unit, slot)).flatten() else {
            return Ok(Refused("there is no item in that slot"));
        };
        let record = self.executed_unit(unit)?;
        if record.combat.as_ref().is_some_and(|c| c.dead) || record.paused_since.is_some() {
            return Ok(Refused("the unit cannot act now"));
        }
        match to {
            ItemDrop::Slot(target) => self.trade_slots(unit, item, (slot, target), slots),
            ItemDrop::Ground(point) if !point.iter().all(|c| c.is_finite()) => {
                Ok(Refused("that is not a point on the map"))
            }
            ItemDrop::Ground(point) => self.start_transfer(unit, item, Destination::Ground(point)),
            ItemDrop::Unit(target) => self.start_transfer(unit, item, Destination::Unit(target)),
        }
    }

    /// Moves the item of `from` into `to`; an item already there takes `from`.
    fn trade_slots(
        &mut self,
        unit: HandleId,
        item: HandleId,
        (from, to): (usize, usize),
        slots: usize,
    ) -> Result<ItemCommand, Error> {
        if to >= slots {
            return Ok(ItemCommand::Refused("that slot does not exist"));
        }
        if to != from {
            let other = self.held_slot(unit, to);
            for (held, slot) in [(Some(item), to), (other, from)] {
                if let Some(held) = held
                    && let Entry::Item { record } = self.inner.entry_mut(held)?
                {
                    record.held_by = Some((unit, slot));
                }
            }
            self.orb_items_traded((item, to), other.map(|other| (other, from)));
        }
        Ok(ItemCommand::Done)
    }

    /// Why `unit` cannot give an item to `target`, if it cannot.
    fn give_refusal(
        &self,
        unit: HandleId,
        target: HandleId,
    ) -> Result<Option<&'static str>, Error> {
        if target == unit {
            return Ok(Some("the unit already holds that item"));
        }
        let record = self.executed_unit(target)?;
        if record.combat.as_ref().is_some_and(|c| c.dead) {
            return Ok(Some("that unit is dead"));
        }
        if record.owner != self.executed_unit(unit)?.owner && !self.is_ally(unit, target) {
            return Ok(Some("only allies can be given items"));
        }
        let policy = self.inventory_policy(target)?;
        if !policy.get_items {
            return Ok(Some("that unit cannot carry items"));
        }
        if (0..policy.slots).all(|slot| self.held_slot(target, slot).is_some()) {
            return Ok(Some("that unit's inventory is full"));
        }
        Ok(None)
    }

    /// Drops or gives now when the holder is in range, else sends it walking.
    fn start_transfer(
        &mut self,
        unit: HandleId,
        item: HandleId,
        to: Destination,
    ) -> Result<ItemCommand, Error> {
        let name = "inventory transfer";
        use ItemCommand::{Done, Refused, Walking};
        if !self.can_drop_inventory_item(unit, item)? {
            return Ok(Refused("that item cannot be dropped"));
        }
        let (goal, range) = match to {
            Destination::Ground(point) => (point, self.inventory_state()?.rules.drop_range),
            Destination::Unit(target) => {
                if let Some(why) = self.give_refusal(unit, target)? {
                    return Ok(Refused(why));
                }
                let goal = self.executed_unit(target)?.position.ok_or_else(|| {
                    self.inner
                        .error(name, Failure::ItemState("target position missing"))
                })?;
                (goal, self.inventory_state()?.rules.give_range)
            }
        };
        let position = self.executed_unit(unit)?.position.ok_or_else(|| {
            self.inner
                .error(name, Failure::ItemState("unit position missing"))
        })?;
        if gap(position, goal) <= range {
            self.steer_unit(unit, None, name)?;
            self.unit_ordered(unit);
            self.cancel_inventory_order(unit);
            self.clear_combat_target(unit);
            return Ok(if self.finish_transfer(unit, item, to)? {
                Done
            } else {
                Refused("the item could not be moved")
            });
        }
        let state = self.inventory_state()?;
        if state.pending.len() + state.transfers.len() >= state.budget.max_pending_orders
            && !state.transfers.iter().any(|t| t.holder == unit)
        {
            return Err(self
                .inner
                .error(name, Failure::Budget("pending item orders")));
        }
        self.items
            .as_mut()
            .expect("items")
            .inventory
            .as_mut()
            .expect("inventory")
            .transfers
            .try_reserve(1)
            .map_err(|_| self.inner.error(name, Failure::Capacity))?;
        if !self.steer_unit(unit, Some(goal), name)? {
            return Ok(Refused("the unit cannot walk there"));
        }
        self.unit_ordered(unit);
        self.cancel_inventory_order(unit);
        self.clear_combat_target(unit);
        self.items
            .as_mut()
            .expect("items")
            .inventory
            .as_mut()
            .expect("inventory")
            .transfers
            .push(PendingTransfer {
                holder: unit,
                item,
                to,
            });
        Ok(Walking)
    }

    /// Performs the drop or give. False when the target could not take the item.
    fn finish_transfer(
        &mut self,
        unit: HandleId,
        item: HandleId,
        to: Destination,
    ) -> Result<bool, Error> {
        match to {
            Destination::Ground(point) => {
                self.drop_inventory_item_at(unit, item, Some(point))?;
                Ok(true)
            }
            Destination::Unit(target) => self.add_inventory_item(target, item),
        }
    }

    /// Player activation of a held item on its holder. The command boundary is recreated here: the
    /// authored order id for inventory item use is not yet qualified from the client, so an input
    /// layer calls this directly rather than through an order. It shares the `UnitUseItem` path.
    pub fn activate_held_item(&mut self, unit: HandleId, item: HandleId) -> Result<bool, Error> {
        match self.unit_use_item("UnitUseItem", &[Value::Handle(unit), Value::Handle(item)])? {
            Value::Bool(used) => Ok(used),
            other => Err(self.inner.error(
                "UnitUseItem",
                Failure::ItemUse(format!("use returned {other:?}")),
            )),
        }
    }

    /// `UnitUseItem` and `UnitUseItemTarget` for a held usable healing item. Every check that can
    /// decline the use runs before any write and returns `false`, as the native reports a use that
    /// did not happen. Order: prepare (no writes), `check_item_use`, `commit_item_use` (charges and
    /// cooldown), then the heal and the perishable removal. A refusal leaves the state unchanged.
    /// Source-unqualified cases return `false` and are not fatal: dead targets, and targets beyond
    /// the source `Rng1` range (the native movement behavior is not modeled here).
    fn unit_use_item(&mut self, name: &str, args: &[Value]) -> Result<Value, Error> {
        let fail = |reason: String| self.inner.error(name, Failure::ItemUse(reason));
        let (unit, item, target_arg) = match args {
            [Value::Handle(u), Value::Handle(i)] => (*u, *i, None),
            [Value::Handle(u), Value::Handle(i), Value::Handle(t)] => (*u, *i, Some(*t)),
            _ => return Ok(Value::Bool(false)),
        };
        match self.inner.entry(unit)? {
            Entry::RemovedUnit { .. } => return Ok(Value::Bool(false)),
            Entry::Unit { .. } => {}
            _ => return Err(self.inner.error(name, Failure::WrongFamily)),
        }
        if self.executed_unit(unit)?.paused_since.is_some() {
            return Ok(Value::Bool(false));
        }
        let Some(record) = self.live_item(item)? else {
            return Ok(Value::Bool(false));
        };
        if record.held_by.map(|(owner, _)| owner) != Some(unit)
            || !self.inventory_policy(unit)?.use_items
        {
            return Ok(Value::Bool(false));
        }
        let state = self.inventory_state()?;
        let rules = state
            .attributes
            .as_ref()
            .ok_or_else(|| fail("healing rules are not admitted".into()))?;
        let Some(amount) = rules
            .heal_effect(&record.definition)
            .map_err(|e| self.inner.error(name, Failure::UnitActivity(e)))?
        else {
            return Ok(Value::Bool(false));
        };
        let range = match target_arg {
            Some(_) => Some(
                rules
                    .heal_range(&record.definition)
                    .map_err(|e| self.inner.error(name, Failure::UnitActivity(e)))?,
            ),
            None => None,
        };
        let target = match target_arg {
            None => unit,
            Some(t) => match self.inner.entry(t)? {
                Entry::RemovedUnit { .. } => return Ok(Value::Bool(false)),
                Entry::Unit { .. } => t,
                _ => return Err(self.inner.error(name, Failure::WrongFamily)),
            },
        };
        let target_record = self.executed_unit(target)?;
        if target_record.combat.as_ref().is_some_and(|c| c.dead) {
            return Ok(Value::Bool(false));
        }
        let vitals = target_record
            .vitals
            .ok_or_else(|| fail("target vitals are not admitted".into()))?;
        if let Some(range) = range {
            let from = self.executed_unit(unit)?.position;
            let to = self.executed_unit(target)?.position;
            let (Some(from), Some(to)) = (from, to) else {
                return Ok(Value::Bool(false));
            };
            if (from[0] - to[0]).hypot(from[1] - to[1]) > range {
                return Ok(Value::Bool(false));
            }
        }
        let life = heal_life(vitals.life, vitals.max_life, amount as f32)
            .map_err(|e| self.inner.error(name, Failure::UnitActivity(e)))?;
        let grant = match self.check_item_use(unit, item)? {
            UseCheck::Ready(grant) => grant,
            UseCheck::OnCooldown { .. } | UseCheck::NoCharges | UseCheck::NotHeld => {
                return Ok(Value::Bool(false));
            }
        };
        // Effect boundary. Everything that can refuse runs before `commit_item_use`, and the commit
        // refuses before any write. After the commit, queue capacity was reserved and every queued
        // trigger was validated, so the remaining steps cannot refuse.
        let (owner, use_events) = self.use_event_plan(unit)?;
        self.reserve_event_delivery(use_events.len())?;
        let commit = self.commit_item_use(grant)?;
        self.wake_natural_sleep(unit);
        if let Entry::Unit { record } = self.inner.entry_mut(target)?
            && let Some(vitals) = &mut record.vitals
        {
            vitals.life = life;
        }
        if commit.remove {
            *self.inner.entry_mut(item)? = Entry::RemovedItem;
        }
        // Queued last: a trigger that runs from the queue sees the healed life, the charge and the
        // removal. The queue only records the event here, so no trigger runs inside this call.
        for (trigger, filter, event) in use_events {
            let subject = EventSubject {
                unit: Some(unit),
                item: Some(item),
                player: Some(owner),
                ..EventSubject::default()
            };
            self.queue_event(trigger, filter, subject, Some(event))?;
        }
        Ok(Value::Bool(true))
    }

    /// Use-event registrations of the holder's player, as (trigger, filter, event). The owner
    /// comes from the unit's current player. Every filter is validated here, so queueing after
    /// the commit has no failing lookup.
    fn use_event_plan(&self, unit: HandleId) -> Result<(HandleId, UseEventPlan), Error> {
        let owner = self.executed_unit(unit)?.owner;
        let enumerand =
            self.source_constant_enumerand("EVENT_PLAYER_UNIT_USE_ITEM", "playerunitevent")?;
        let mut plan = Vec::new();
        for entry in &self.inner.arena {
            if let Entry::RegisteredPlayerUnitEvent(r) = entry
                && r.player == owner
                && r.enumerand == enumerand
            {
                if let Some(filter) = r.filter {
                    match self.inner.entry(filter)? {
                        Entry::Condition { .. } | Entry::Filter { .. } => {}
                        _ => return Err(self.inner.error("inventory", Failure::WrongFamily)),
                    }
                }
                plan.push((r.trigger, r.filter, r.playerunitevent));
            }
        }
        Ok((owner, plan))
    }

    /// `UnitUseItemPoint` (`0x4af9b0`): guards unit liveness/pause (`0x67ec60`), item liveness/
    /// ownership (`0x694150`), finite coordinates, and `use_items` policy. Point-targeted item
    /// ability effects are not yet decoded, so valid calls return `false`.
    fn unit_use_item_point(&self, args: &[Value]) -> Result<Value, Error> {
        let name = "UnitUseItemPoint";
        let [unit, item, Value::Real(x), Value::Real(y)] = args else {
            return Err(self.inner.error(name, Failure::Signature));
        };
        if !x.is_finite() || !y.is_finite() {
            return Err(self
                .inner
                .error(name, Failure::ItemUse("finite coordinates required".into())));
        }
        let unit = match unit {
            Value::Null => return Ok(Value::Bool(false)),
            Value::Handle(id) => *id,
            _ => return Err(self.inner.error(name, Failure::WrongFamily)),
        };
        match self.inner.entry(unit)? {
            Entry::RemovedUnit { .. } => return Ok(Value::Bool(false)),
            Entry::Unit { .. } => {}
            _ => return Err(self.inner.error(name, Failure::WrongFamily)),
        }
        if self.executed_unit(unit)?.paused_since.is_some() {
            return Ok(Value::Bool(false));
        }
        let item = match item {
            Value::Null => return Ok(Value::Bool(false)),
            Value::Handle(id) => *id,
            _ => return Err(self.inner.error(name, Failure::WrongFamily)),
        };
        let Some(record) = self.live_item(item)? else {
            return Ok(Value::Bool(false));
        };
        if record.held_by.map(|(owner, _)| owner) != Some(unit)
            || !self.inventory_policy(unit)?.use_items
        {
            return Ok(Value::Bool(false));
        }
        Ok(Value::Bool(false))
    }

    fn inventory_call(&mut self, name: &str, args: &[Value]) -> Result<Value, Error> {
        let fail = || self.inner.error(name, Failure::Signature);
        let spec = CALLS.iter().find(|c| c.0 == name).ok_or_else(fail)?;
        if args.len() != spec.1.len()
            || args.iter().zip(spec.1).any(|(value, kind)| match *kind {
                "unit" | "item" | "widget" => !matches!(value, Value::Handle(_) | Value::Null),
                "integer" => !matches!(value, Value::Int(_)),
                "boolean" => !matches!(value, Value::Bool(_)),
                "real" => !matches!(value, Value::Real(_)),
                _ => true,
            })
        {
            return Err(fail());
        }
        if matches!(name, "UnitUseItem" | "UnitUseItemTarget") {
            return self.unit_use_item(name, args);
        }
        if name == "UnitUseItemPoint" {
            return self.unit_use_item_point(args);
        }
        let null = || match name {
            "UnitHasItem" | "UnitAddItem" | "UnitAddItemToSlotById" | "IsItemInvulnerable" => {
                Value::Bool(false)
            }
            "UnitInventorySize" | "GetItemTypeId" => Value::Int(0),
            "GetItemX" | "GetItemY" => Value::Real(0.),
            _ => Value::Null,
        };
        let Some(first) = args.first() else {
            return Err(fail());
        };
        if *first == Value::Null {
            return Ok(null());
        }
        let Value::Handle(first) = first else {
            return Err(fail());
        };
        if name.starts_with("Unit") {
            match self.inner.entry(*first)? {
                Entry::RemovedUnit { .. } => return Ok(null()),
                Entry::Unit { .. } => {}
                _ => return Err(self.inner.error(name, Failure::WrongFamily)),
            }
            if name == "UnitAddItemToSlotById" {
                let [_, Value::Int(rawcode), Value::Int(slot)] = args else {
                    return Err(fail());
                };
                return self
                    .add_item_to_slot_by_id(*first, *rawcode, *slot)
                    .map(Value::Bool);
            }
            let policy = self.inventory_policy(*first)?;
            if name == "UnitInventorySize" && args.len() == 1 {
                return Ok(Value::Int(policy.slots as i32));
            }
            if matches!(name, "UnitItemInSlot" | "UnitRemoveItemFromSlot") {
                let [_, Value::Int(slot)] = args else {
                    return Err(fail());
                };
                let item = usize::try_from(*slot)
                    .ok()
                    .filter(|s| *s < policy.slots)
                    .and_then(|s| self.held_slot(*first, s));
                if name == "UnitRemoveItemFromSlot"
                    && let Some(item) = item
                {
                    self.drop_inventory_item(*first, item)?;
                }
                return Ok(item.map_or(Value::Null, Value::Handle));
            }
            let [_, second] = args else {
                return Err(fail());
            };
            if *second == Value::Null {
                return Ok(null());
            }
            let Value::Handle(item) = second else {
                return Err(fail());
            };
            let held = self
                .live_item(*item)?
                .is_some_and(|r| r.held_by.is_some_and(|(u, _)| u == *first));
            return match name {
                "UnitHasItem" => Ok(Value::Bool(held)),
                "UnitAddItem" => self.add_inventory_item(*first, *item).map(Value::Bool),
                "UnitRemoveItem" => {
                    self.drop_inventory_item(*first, *item)?;
                    Ok(Value::Null)
                }
                _ => Err(fail()),
            };
        }
        let Some(record) = self.live_item(*first)? else {
            return Ok(null());
        };
        match name {
            "GetItemTypeId" if args.len() == 1 => {
                Ok(Value::Int(i32::from_be_bytes(record.definition.rawcode)))
            }
            "GetItemX" | "GetItemY" if args.len() == 1 => Ok(Value::Real(if name == "GetItemX" {
                record.x
            } else {
                record.y
            })),
            "IsItemInvulnerable" if args.len() == 1 => {
                record.invulnerable.map(Value::Bool).ok_or_else(|| {
                    self.inner.error(
                        name,
                        Failure::ItemState("initial item invulnerability not derived"),
                    )
                })
            }
            "RemoveItem" if args.len() == 1 => {
                let holder = record.held_by;
                if let Some((unit, _)) = holder {
                    self.drop_inventory_item(unit, *first)?;
                }
                *self.inner.entry_mut(*first)? = Entry::RemovedItem;
                Ok(Value::Null)
            }
            "SetItemDroppable" | "SetItemInvulnerable" | "SetItemDropOnDeath" => {
                let [_, Value::Bool(value)] = args else {
                    return Err(fail());
                };
                if let Entry::Item { record } = self.inner.entry_mut(*first)? {
                    if name == "SetItemDropOnDeath" {
                        record.drop_on_death = Some(*value);
                    } else if name == "SetItemDroppable" {
                        record.droppable = Some(*value)
                    } else {
                        record.invulnerable = Some(*value)
                    }
                }
                Ok(Value::Null)
            }
            _ => Err(fail()),
        }
    }
    fn inventory_target_order(
        &mut self,
        name: &str,
        args: &[Value],
    ) -> Option<Result<Value, Error>> {
        let [Value::Handle(unit), order, target] = args else {
            return None;
        };
        let state = self.inventory_state().ok()?;
        let order = match (name, order) {
            ("IssueTargetOrder", Value::Str(s)) => self.order_registry.as_ref()?.id(s)?,
            ("IssueTargetOrderById", Value::Int(n)) => *n,
            _ => return None,
        };
        if order != state.rules.smart && order != state.rules.get {
            return None;
        }
        let Value::Handle(item) = target else {
            return Some(Ok(Value::Bool(false)));
        };
        if !matches!(
            self.inner.entry(*item),
            Ok(Entry::Item { .. } | Entry::RemovedItem)
        ) {
            return None;
        }
        Some(
            self.start_item_pickup(*unit, *item, order, name)
                .map(Value::Bool),
        )
    }
    fn start_item_pickup(
        &mut self,
        unit: HandleId,
        item: HandleId,
        order: i32,
        name: &str,
    ) -> Result<bool, Error> {
        if self.executed_unit(unit)?.paused_since.is_some() {
            return Ok(false);
        }
        let Some(record) = self.live_item(item)? else {
            return Ok(false);
        };
        if record.held_by.is_some()
            || record.visible() == Some(false)
            || record.claimed
            || self
                .executed_unit(unit)?
                .combat
                .as_ref()
                .is_some_and(|c| c.dead)
        {
            return Ok(false);
        }
        let destination = [record.x, record.y];
        // Automatic powerups bypass the slot check, so a full inventory still takes them.
        let powerup = self.item_flag(item, "powerup")?;
        let policy = self.inventory_policy(unit)?;
        if !policy.get_items
            || (!powerup && (0..policy.slots).all(|s| self.held_slot(unit, s).is_some()))
        {
            return Ok(false);
        }
        let position = self.executed_unit(unit)?.position.ok_or_else(|| {
            self.inner
                .error(name, Failure::ItemState("unit position missing"))
        })?;
        let range = self.inventory_state()?.rules.pickup_range;
        if (position[0] - destination[0]).hypot(position[1] - destination[1]) <= range {
            self.reserve_item_events(&[(unit, true)])?;
            self.steer_unit(unit, None, name)?;
            self.unit_ordered(unit);
            self.cancel_inventory_order(unit);
            self.clear_combat_target(unit);
            return self.add_inventory_item(unit, item);
        }
        let state = self.inventory_state()?;
        if state.pending.len() >= state.budget.max_pending_orders
            && !state.pending.iter().any(|(u, _, _)| *u == unit)
        {
            return Err(self
                .inner
                .error(name, Failure::Budget("pending item orders")));
        }
        self.items
            .as_mut()
            .expect("items")
            .inventory
            .as_mut()
            .expect("inventory")
            .pending
            .try_reserve(1)
            .map_err(|_| self.inner.error(name, Failure::Capacity))?;
        if !self.steer_unit(unit, Some(destination), name)? {
            return Ok(false);
        }
        self.unit_ordered(unit);
        self.cancel_inventory_order(unit);
        self.clear_combat_target(unit);
        self.items
            .as_mut()
            .expect("items")
            .inventory
            .as_mut()
            .expect("inventory")
            .pending
            .push((unit, item, order));
        Ok(true)
    }
    #[cfg_attr(
        feature = "profile-cpu",
        tracing::instrument(skip_all, target = "pcx_cpu", name = "simulation.inventory")
    )]
    pub(crate) fn advance_inventory(&mut self, work: &mut usize) -> Result<(), Error> {
        let Some(state) = self.items.as_ref().and_then(|s| s.inventory.as_ref()) else {
            return Ok(());
        };
        let mut pending = Vec::new();
        pending
            .try_reserve_exact(state.pending.len())
            .map_err(|_| self.inner.error("inventory", Failure::Capacity))?;
        pending.extend_from_slice(&state.pending);
        let range = state.rules.pickup_range;
        for (unit, item, _) in pending {
            *work = work.checked_sub(1).ok_or_else(|| {
                self.inner
                    .error("inventory", Failure::Budget("pickup tick work"))
            })?;
            if self
                .executed_unit(unit)
                .is_ok_and(|u| u.paused_since.is_some())
            {
                continue;
            }
            let Some(record) = self.live_item(item)? else {
                self.cancel_inventory_order(unit);
                continue;
            };
            if record.held_by.is_some() || record.claimed || record.visible() == Some(false) {
                self.cancel_inventory_order(unit);
                continue;
            }
            let position = match self.executed_unit(unit) {
                Ok(u) if u.combat.as_ref().is_none_or(|c| !c.dead) => u.position,
                _ => None,
            };
            let Some(position) = position else {
                self.cancel_inventory_order(unit);
                continue;
            };
            if (position[0] - record.x).hypot(position[1] - record.y) <= range {
                self.reserve_item_events(&[(unit, true)])?;
                self.cancel_inventory_order(unit);
                self.steer_unit(unit, None, "pickup")?;
                self.add_inventory_item(unit, item)?;
            }
        }
        self.advance_transfers(work)
    }

    /// Drops and gives of walking holders: acts on arrival, follows a target that moved, and
    /// forgets the transfer when the holder, the item or the target is no longer valid.
    fn advance_transfers(&mut self, work: &mut usize) -> Result<(), Error> {
        let name = "inventory transfer";
        let Some(state) = self.items.as_ref().and_then(|s| s.inventory.as_ref()) else {
            return Ok(());
        };
        let (drop_range, give_range) = (state.rules.drop_range, state.rules.give_range);
        let mut transfers = Vec::new();
        transfers
            .try_reserve_exact(state.transfers.len())
            .map_err(|_| self.inner.error("inventory", Failure::Capacity))?;
        transfers.extend_from_slice(&state.transfers);
        for PendingTransfer {
            holder: unit,
            item,
            to,
        } in transfers
        {
            *work = work.checked_sub(1).ok_or_else(|| {
                self.inner
                    .error("inventory", Failure::Budget("transfer tick work"))
            })?;
            let Ok(holder) = self.executed_unit(unit) else {
                self.cancel_inventory_order(unit);
                continue;
            };
            if holder.paused_since.is_some() {
                continue;
            }
            let position = holder
                .position
                .filter(|_| holder.combat.as_ref().is_none_or(|c| !c.dead));
            let held = self
                .live_item(item)?
                .is_some_and(|r| r.held_by.is_some_and(|(owner, _)| owner == unit));
            let goal = match to {
                Destination::Ground(point) => Some((point, drop_range)),
                Destination::Unit(target) => self
                    .executed_unit(target)
                    .ok()
                    .filter(|t| t.combat.as_ref().is_none_or(|c| !c.dead))
                    .and_then(|t| t.position)
                    .map(|goal| (goal, give_range)),
            };
            let (Some(position), true, Some((goal, range))) = (position, held, goal) else {
                self.cancel_inventory_order(unit);
                continue;
            };
            if gap(position, goal) <= range {
                self.cancel_inventory_order(unit);
                self.steer_unit(unit, None, name)?;
                self.finish_transfer(unit, item, to)?;
            } else if matches!(to, Destination::Unit(_))
                && !self.activity_moving(unit)?
                && !self.steer_unit(unit, Some(goal), name)?
            {
                self.cancel_inventory_order(unit);
            }
        }
        Ok(())
    }
}
