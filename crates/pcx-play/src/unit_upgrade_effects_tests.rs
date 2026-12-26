//! Upgrade effects on synthetic non-stock numbers: the slot values below are fixtures, not the
//! install's rows.
use super::*;
use crate::upgrade_effects::{Slot, Table, Unapplied};
use pcx_objects::editor::{FieldKind, SlkId};
use pcx_script::{HandleId, Value};

const UNIT_LIFE: &str = "100";
const UNIT_MANA: &str = "200";
const UNIT_START_MANA: &str = "50";
/// Level-1 and per-level values of the fixture upgrade `Qeff`.
const MANA_BASE: f32 = 100.0;
const MANA_STEP: f32 = 50.0;
const LIFE_BASE: f32 = 40.0;
const LIFE_STEP: f32 = 20.0;

fn code(text: &[u8; 4]) -> i32 {
    i32::from_be_bytes(*text)
}

fn slot(number: u8, effect: &[u8; 4], base: f32, modifier: f32) -> Slot {
    Slot {
        number,
        effect: *effect,
        base,
        modifier,
        code: String::new(),
    }
}

fn set(fields: &mut [([u8; 4], ObjectField)], id: &[u8; 4], value: &str) {
    let field = fields
        .iter_mut()
        .find(|(name, _)| name == id)
        .expect("fixture field");
    field.1.value = Ok(FieldValue::Cell(value.into()));
}

/// Fixture upgrades: `Qeff` (mana, life, a zero attack-dice slot), `Qpen` (effects the host does
/// not apply), `Qneg` (a life decrease that would end the pool) and `Qoth` (not in any unit list).
fn table() -> Table {
    Table::synthetic(
        &[*b"rmnx", *b"rhpx", *b"ratd", *b"rtma", *b"rmnr"],
        vec![
            (
                code(b"Qeff"),
                vec![
                    slot(1, b"rmnx", MANA_BASE, MANA_STEP),
                    slot(2, b"rhpx", LIFE_BASE, LIFE_STEP),
                    slot(3, b"ratd", 0.0, 0.0),
                ],
            ),
            (
                code(b"Qpen"),
                vec![
                    slot(1, b"ratd", 2.0, 1.0),
                    slot(2, b"rtma", 1.0, 0.0),
                    slot(3, b"rmnr", 0.0, 0.0),
                    slot(4, b"zzzz", 1.0, 0.0),
                ],
            ),
            (code(b"Qneg"), vec![slot(1, b"rhpx", -150.0, 0.0)]),
            (code(b"Qoth"), vec![slot(1, b"rmnx", 500.0, 0.0)]),
            (code(b"Qzer"), vec![slot(1, b"ratd", 0.0, 0.0)]),
        ],
    )
}

fn open_with(table: Table, upgrades: &str) -> (Vm, HandleId, HandleId) {
    let mut fields = armed("64", "normal");
    set(&mut fields, b"H001", UNIT_LIFE);
    set(&mut fields, b"H002", UNIT_MANA);
    set(&mut fields, b"H003", UNIT_START_MANA);
    fields.push(column(
        b"U002",
        SlkId::UnitBalance,
        "upgrades",
        FieldKind::Token,
        upgrades,
    ));
    let (mut vm, a, b) = open_fixture_with(
        &fields,
        None,
        rules(),
        false,
        None,
        None,
        None,
        None,
        None,
        None,
    );
    let h = &mut vm.host().inner;
    let ctx = Arc::clone(h.player_context().unwrap());
    h.admit_upgrade_research(
        &ctx,
        crate::upgrade_research::fixture_with_effects(&ctx.sources.catalog, table),
    )
    .unwrap();
    (vm, a, b)
}

fn open() -> (Vm, HandleId, HandleId) {
    open_with(table(), "Qeff,Qpen,Qneg")
}

fn owner(vm: &mut Vm, unit: HandleId) -> HandleId {
    vm.host().inner.executed_unit(unit).unwrap().owner
}

fn research(vm: &mut Vm, player: HandleId, upgrade: &[u8; 4], level: i32) -> Result<Value, String> {
    vm.host().native(
        "SetPlayerTechResearched",
        &[
            Value::Handle(player),
            Value::Int(code(upgrade)),
            Value::Int(level),
        ],
    )
}

fn pools(vm: &mut Vm, unit: HandleId) -> [f32; 4] {
    let v = vm.host().inner.unit_vitals(unit).unwrap().unwrap();
    [v.life, v.max_life, v.mana, v.max_mana]
}

#[test]
fn ownership_inherits_research_and_updates_the_recipients_other_units() {
    let table = table().synthetic_flags(code(b"Qeff"), true, false);
    let (mut vm, a, b) = open_with(table, "Qeff");
    let old = owner(&mut vm, a);
    let new = owner(&mut vm, b);
    research(&mut vm, old, b"Qeff", 2).unwrap();
    vm.host()
        .inner
        .native(
            "SetUnitOwner",
            &[Value::Handle(a), Value::Handle(new), Value::Bool(false)],
        )
        .unwrap();
    assert_eq!(owner(&mut vm, a), new);
    assert_eq!(pools(&mut vm, a), [160.0, 160.0, 88.0, 350.0]);
    assert_eq!(pools(&mut vm, b), [160.0, 160.0, 88.0, 350.0]);
    let settings = vm.host().inner.player_settings(new).unwrap();
    assert!(settings.research_levels.contains(&(code(b"Qeff"), 2)));
    assert!(
        settings
            .tech_researched
            .iter()
            .all(|(id, _)| *id != code(b"Qeff"))
    );
    research(&mut vm, new, b"Qeff", 3).unwrap();
    assert_eq!(pools(&mut vm, b)[1], 180.0);
    assert_eq!(
        vm.host()
            .inner
            .player_settings(new)
            .unwrap()
            .research_levels
            .iter()
            .filter(|(id, _)| *id == code(b"Qeff"))
            .count(),
        1
    );
}

#[test]
fn ownership_without_inheritance_removes_old_and_applies_new_levels() {
    let (mut vm, a, b) = open_with(table(), "Qeff");
    let old = owner(&mut vm, a);
    let new = owner(&mut vm, b);
    research(&mut vm, old, b"Qeff", 2).unwrap();
    research(&mut vm, new, b"Qeff", 1).unwrap();
    vm.host()
        .inner
        .native(
            "SetUnitOwner",
            &[Value::Handle(a), Value::Handle(new), Value::Bool(false)],
        )
        .unwrap();
    assert_eq!(pools(&mut vm, a), [140.0, 140.0, 75.0, 300.0]);
    assert_eq!(pools(&mut vm, b), [140.0, 140.0, 75.0, 300.0]);
}

#[test]
fn refused_ownership_projection_leaves_research_and_units_unchanged() {
    let table = table().synthetic_flags(code(b"Qeff"), true, false);
    let (mut vm, a, b) = open_with(table, "Qeff");
    let old = owner(&mut vm, a);
    let new = owner(&mut vm, b);
    research(&mut vm, old, b"Qeff", 2).unwrap();
    let mana = vm.global("UNIT_STATE_MANA");
    vm.host()
        .inner
        .native("SetUnitState", &[Value::Handle(a), mana, Value::Real(0.0)])
        .unwrap();
    vm.host().inner.set_test_maximum(a, None, Some(1.0));
    let before = pools(&mut vm, b);
    let error = vm
        .host()
        .inner
        .native(
            "SetUnitOwner",
            &[Value::Handle(a), Value::Handle(new), Value::Bool(false)],
        )
        .unwrap_err();
    assert!(error.to_string().contains("maximum mana"));
    assert_eq!(owner(&mut vm, a), old);
    assert_eq!(pools(&mut vm, b), before);
    assert!(
        vm.host()
            .inner
            .player_settings(new)
            .unwrap()
            .research_levels
            .is_empty()
    );
}

#[test]
fn a_global_upgrade_visits_no_unit_and_its_other_effects_do_nothing() {
    // The player-level routine of every effect class except `rtma` is a no-op (`0x6a4da0`).
    let table = table().synthetic_flags(code(b"Qeff"), false, true);
    let (mut vm, a, _) = open_with(table, "Qeff");
    let player = owner(&mut vm, a);
    let before = pools(&mut vm, a);
    research(&mut vm, player, b"Qeff", 1).unwrap();
    assert_eq!(pools(&mut vm, a), before);
    assert!(vm.host().inner.unapplied_upgrade_effects().is_empty());
    assert!(
        vm.host()
            .inner
            .player_settings(player)
            .unwrap()
            .research_levels
            .contains(&(code(b"Qeff"), 1))
    );
}

#[test]
fn global_upgrade_whose_slots_do_not_move_researches_without_refusal() {
    let table = table().synthetic_flags(code(b"Qzer"), false, true);
    let (mut vm, a, _) = open_with(table, "Qeff");
    let player = owner(&mut vm, a);
    research(&mut vm, player, b"Qzer", 1).unwrap();
    assert_eq!(pools(&mut vm, a), [100.0, 100.0, 50.0, 200.0]);
    assert!(
        vm.host()
            .inner
            .player_settings(player)
            .unwrap()
            .research_levels
            .contains(&(code(b"Qzer"), 1))
    );
}

#[test]
fn research_applies_the_level_delta_to_existing_listed_units_keeping_pool_ratios() {
    let (mut vm, a, b) = open();
    let player = owner(&mut vm, a);
    // Start: 100/100 life, 50 of 200 mana (a quarter).
    assert_eq!(pools(&mut vm, a), [100.0, 100.0, 50.0, 200.0]);
    research(&mut vm, player, b"Qeff", 1).unwrap();
    assert_eq!(
        pools(&mut vm, a),
        [140.0, 140.0, 75.0, 300.0],
        "level 1 adds the base values; mana keeps its quarter"
    );
    research(&mut vm, player, b"Qeff", 3).unwrap();
    assert_eq!(
        pools(&mut vm, a),
        [180.0, 180.0, 101.0, 400.0],
        "each level rounds its own pool change"
    );
    research(&mut vm, player, b"Qeff", 0).unwrap();
    assert_eq!(pools(&mut vm, a), [100.0, 100.0, 50.0, 200.0]);
    assert_eq!(
        pools(&mut vm, b),
        [100.0, 100.0, 50.0, 200.0],
        "another player's unit is untouched"
    );
}

#[test]
fn a_level_jump_rounds_each_step_and_undoes_each_step() {
    let table = Table::synthetic(
        &[*b"rmnx"],
        vec![(code(b"Qeff"), vec![slot(1, b"rmnx", 100.0, 50.0)])],
    );
    let (mut vm, unit, _) = open_with(table, "Qeff");
    let player = owner(&mut vm, unit);
    let mana = vm.global("UNIT_STATE_MANA");
    vm.host()
        .inner
        .native(
            "SetUnitState",
            &[Value::Handle(unit), mana, Value::Real(71.0)],
        )
        .unwrap();
    research(&mut vm, player, b"Qeff", 2).unwrap();
    assert_eq!(pools(&mut vm, unit)[2..], [125.0, 350.0]);
    research(&mut vm, player, b"Qeff", 0).unwrap();
    assert_eq!(pools(&mut vm, unit)[2..], [71.0, 200.0]);
}

#[test]
fn a_zero_net_change_still_applies_intermediate_levels() {
    let table = Table::synthetic(
        &[*b"rmnx"],
        vec![(code(b"Qeff"), vec![slot(1, b"rmnx", -100.0, 100.0)])],
    );
    let (mut vm, unit, _) = open_with(table, "Qeff");
    let player = owner(&mut vm, unit);
    let mana = vm.global("UNIT_STATE_MANA");
    vm.host()
        .inner
        .native(
            "SetUnitState",
            &[Value::Handle(unit), mana, Value::Real(73.0)],
        )
        .unwrap();
    research(&mut vm, player, b"Qeff", 2).unwrap();
    assert_eq!(pools(&mut vm, unit)[2..], [74.0, 200.0]);
}

#[test]
fn mana_regeneration_upgrade_applies_to_existing_and_new_units_and_is_removed() {
    let table = Table::synthetic(
        &[*b"rmnr"],
        vec![(code(b"Qeff"), vec![slot(1, b"rmnr", 0.3, 0.4)])],
    );
    let (mut vm, unit, _) = open_with(table, "Qeff");
    let player = owner(&mut vm, unit);
    let base = vm
        .host()
        .inner
        .unit_vitals(unit)
        .unwrap()
        .unwrap()
        .regen
        .mana_per_second;
    research(&mut vm, player, b"Qeff", 2).unwrap();
    let upgraded = vm.host().inner.unit_vitals(unit).unwrap().unwrap();
    assert!((upgraded.regen.mana_per_second - base - 0.7).abs() < 0.00001);
    vm.host().inner.next_timer_expiry(3.0, &mut 1000).unwrap();
    vm.host()
        .inner
        .advance_unit_activity(3.0, &mut 65536)
        .unwrap();
    let after = vm.host().inner.unit_vitals(unit).unwrap().unwrap();
    assert!((after.mana - upgraded.mana - 3.0 * upgraded.regen.mana_per_second).abs() < 0.0001);
    let Value::Handle(created) = vm
        .host()
        .native(
            "CreateUnit",
            &[
                Value::Handle(player),
                Value::Int(code(b"u001")),
                Value::Real(80.0),
                Value::Real(16.0),
                Value::Real(0.0),
            ],
        )
        .unwrap()
    else {
        panic!("created unit")
    };
    let created_rate = vm
        .host()
        .inner
        .unit_vitals(created)
        .unwrap()
        .unwrap()
        .regen
        .mana_per_second;
    assert!((created_rate - base - 0.7).abs() < 0.00001);
    research(&mut vm, player, b"Qeff", 0).unwrap();
    for unit in [unit, created] {
        let rate = vm
            .host()
            .inner
            .unit_vitals(unit)
            .unwrap()
            .unwrap()
            .regen
            .mana_per_second;
        assert!((rate - base).abs() < 0.00001);
    }
}

#[test]
fn negative_mana_regeneration_refuses_without_changing_the_level() {
    let table = Table::synthetic(
        &[*b"rmnr"],
        vec![(code(b"Qeff"), vec![slot(1, b"rmnr", -1000.0, 0.0)])],
    );
    let (mut vm, unit, _) = open_with(table, "Qeff");
    let player = owner(&mut vm, unit);
    let before = vm.host().inner.unit_vitals(unit).unwrap();
    assert!(
        research(&mut vm, player, b"Qeff", 1)
            .unwrap_err()
            .contains("mana regeneration")
    );
    assert_eq!(vm.host().inner.unit_vitals(unit).unwrap(), before);
    assert!(
        vm.host()
            .inner
            .player_settings(player)
            .unwrap()
            .research_levels
            .iter()
            .all(|(id, _)| *id != code(b"Qeff"))
    );
}

#[test]
fn a_wounded_unit_keeps_its_life_ratio_and_a_living_floor() {
    let (mut vm, a, _) = open();
    let player = owner(&mut vm, a);
    vm.host().inner.set_test_life(a, 50.0);
    research(&mut vm, player, b"Qeff", 1).unwrap();
    assert_eq!(pools(&mut vm, a)[..2], [70.0, 140.0]);
    vm.host().inner.set_test_life(a, 1.0);
    research(&mut vm, player, b"Qeff", 2).unwrap();
    let [life, max_life, ..] = pools(&mut vm, a);
    assert_eq!(max_life, 160.0);
    assert_eq!(life, 1.0, "a living unit keeps one hit point");
}

#[test]
fn a_unit_created_afterwards_gets_the_current_levels_from_its_creation_pools() {
    let (mut vm, a, _) = open();
    let player = owner(&mut vm, a);
    research(&mut vm, player, b"Qeff", 2).unwrap();
    let Value::Handle(unit) = vm
        .host()
        .native(
            "CreateUnit",
            &[
                Value::Handle(player),
                Value::Int(code(b"u001")),
                Value::Real(80.0),
                Value::Real(16.0),
                Value::Real(0.0),
            ],
        )
        .unwrap()
    else {
        panic!("created unit");
    };
    // Level 2: mana +150, life +60 on the creation pools (50 of 200 mana, full life).
    assert_eq!(pools(&mut vm, unit), [160.0, 160.0, 88.0, 350.0]);
    assert_eq!(pools(&mut vm, a), [160.0, 160.0, 88.0, 350.0]);
}

#[test]
fn a_unit_whose_type_does_not_list_the_upgrade_is_not_changed() {
    let (mut vm, a, _) = open();
    let player = owner(&mut vm, a);
    research(&mut vm, player, b"Qoth", 1).unwrap();
    assert_eq!(pools(&mut vm, a), [100.0, 100.0, 50.0, 200.0]);
    assert!(vm.host().inner.unapplied_upgrade_effects().is_empty());
}

#[test]
fn unestablished_effects_are_recorded_with_reasons_and_cleared_at_level_zero() {
    let (mut vm, a, _) = open();
    let player = owner(&mut vm, a);
    research(&mut vm, player, b"Qpen", 2).unwrap();
    let number = 4;
    let list: Vec<(u8, [u8; 4], i32, i32)> = vm
        .host()
        .inner
        .unapplied_upgrade_effects()
        .iter()
        .map(|u: &Unapplied| (u.slot, u.effect, u.from, u.to))
        .collect();
    // The zero-delta `rmnr` slot is a no-op of a decoded additive routine and is not listed.
    // The `rtma` slot of a non-global upgrade is a no-op at the unit level (`0x6a4d50`).
    assert_eq!(list, [(1, *b"ratd", 0, 2), (4, *b"zzzz", 0, 2)]);
    assert!(
        vm.host()
            .inner
            .unapplied_upgrade_effects()
            .iter()
            .all(|u| u.player == number && u.upgrade == code(b"Qpen") && !u.reason.is_empty())
    );
    assert_eq!(pools(&mut vm, a), [100.0, 100.0, 50.0, 200.0]);
    research(&mut vm, player, b"Qpen", 0).unwrap();
    assert!(vm.host().inner.unapplied_upgrade_effects().is_empty());
}

#[test]
fn a_refused_projection_leaves_the_level_and_every_pool_unchanged() {
    let (mut vm, a, _) = open();
    let player = owner(&mut vm, a);
    let error = research(&mut vm, player, b"Qneg", 1).unwrap_err();
    assert!(error.contains("Qneg"), "{error}");
    assert_eq!(pools(&mut vm, a), [100.0, 100.0, 50.0, 200.0]);
    let levels = vm
        .host()
        .inner
        .player_settings(player)
        .unwrap()
        .research_levels
        .clone();
    assert!(levels.iter().all(|(id, _)| *id != code(b"Qneg")));
}

#[test]
fn a_decrease_on_a_unit_without_maximum_mana_is_skipped_as_the_original_does() {
    let mut fields = armed("64", "normal");
    set(&mut fields, b"H001", UNIT_LIFE);
    fields.push(column(
        b"U002",
        SlkId::UnitBalance,
        "upgrades",
        FieldKind::Token,
        "Qdwn",
    ));
    let table = Table::synthetic(
        &[*b"rmnx"],
        vec![(code(b"Qdwn"), vec![slot(1, b"rmnx", 30.0, 0.0)])],
    );
    let (mut vm, a, _) = open_fixture_with(
        &fields,
        None,
        rules(),
        false,
        None,
        None,
        None,
        None,
        None,
        None,
    );
    let h = &mut vm.host().inner;
    let ctx = Arc::clone(h.player_context().unwrap());
    h.admit_upgrade_research(
        &ctx,
        crate::upgrade_research::fixture_with_effects(&ctx.sources.catalog, table),
    )
    .unwrap();
    let player = owner(&mut vm, a);
    // Increase on a unit with no mana: the maximum grows, the current stays zero.
    research(&mut vm, player, b"Qdwn", 1).unwrap();
    assert_eq!(pools(&mut vm, a), [100.0, 100.0, 0.0, 30.0]);
    research(&mut vm, player, b"Qdwn", 0).unwrap();
    assert_eq!(pools(&mut vm, a), [100.0, 100.0, 0.0, 0.0]);
    // A decrease on a unit whose maximum mana is zero is skipped, not refused.
    research(&mut vm, player, b"Qdwn", 1).unwrap();
    vm.host().inner.set_test_maximum(a, None, Some(0.0));
    research(&mut vm, player, b"Qdwn", 0).unwrap();
    assert_eq!(pools(&mut vm, a), [100.0, 100.0, 0.0, 0.0]);
}

#[test]
fn an_id_with_no_upgrade_row_stores_its_level_without_effect_or_error() {
    let (mut vm, a, _) = open();
    let player = owner(&mut vm, a);
    let before = pools(&mut vm, a);
    research(&mut vm, player, b"Qzzz", 3).unwrap();
    let settings = vm.host().inner.player_settings(player).unwrap();
    assert!(settings.tech_researched.contains(&(code(b"Qzzz"), 3)));
    assert!(
        settings
            .research_levels
            .iter()
            .all(|(id, _)| *id != code(b"Qzzz"))
    );
    assert_eq!(pools(&mut vm, a), before);
}

/// Fixture unit types the `rtma` slots name, and the global upgrade that closes the first and
/// opens the second (the shape of the stock `Robk` and `Rhrt` rows, with synthetic ids).
const CLOSED: &[u8; 4] = b"Zold";
const OPENED: &[u8; 4] = b"Znew";

fn tech_slot(number: u8, base: f32, modifier: f32, unit: &str) -> Slot {
    Slot {
        code: unit.into(),
        ..slot(number, b"rtma", base, modifier)
    }
}

fn swap_table(global: bool, inherit: bool) -> Table {
    Table::synthetic(
        &[*b"rmnx", *b"rtma"],
        vec![(
            code(b"Qswp"),
            vec![
                tech_slot(1, 1.0, 0.0, "Zold"),
                tech_slot(2, -1.0, 0.0, "Znew"),
            ],
        )],
    )
    .synthetic_flags(code(b"Qswp"), inherit, global)
}

fn tech_max(vm: &mut Vm, player: HandleId, unit: &[u8; 4]) -> Option<i32> {
    vm.host()
        .inner
        .player_settings(player)
        .unwrap()
        .tech_max
        .iter()
        .find(|(id, _)| *id == code(unit))
        .map(|(_, count)| *count)
}

fn set_tech_max(vm: &mut Vm, player: HandleId, unit: &[u8; 4], count: i32) {
    vm.host()
        .native(
            "SetPlayerTechMaxAllowed",
            &[
                Value::Handle(player),
                Value::Int(code(unit)),
                Value::Int(count),
            ],
        )
        .unwrap();
}

#[test]
fn a_global_rtma_upgrade_closes_one_type_and_opens_the_other_for_its_player_only() {
    let (mut vm, a, b) = open_with(swap_table(true, false), "Qswp");
    let (player, other) = (owner(&mut vm, a), owner(&mut vm, b));
    // The opened type was closed beforehand, as a map or the rules close a locked type.
    set_tech_max(&mut vm, player, OPENED, 0);
    let before = pools(&mut vm, a);
    research(&mut vm, player, b"Qswp", 1).unwrap();
    // No record means unlimited: +1 gives 0. A closed type with -1 becomes unlimited.
    assert_eq!(tech_max(&mut vm, player, CLOSED), Some(0));
    assert_eq!(tech_max(&mut vm, player, OPENED), Some(i32::MAX));
    assert_eq!(tech_max(&mut vm, other, CLOSED), None);
    assert_eq!(tech_max(&mut vm, other, OPENED), None);
    // No unit is converted or changed: the effect is a player-level count.
    assert_eq!(pools(&mut vm, a), before);
    assert!(vm.host().inner.unapplied_upgrade_effects().is_empty());
    // Removing the level undoes both: 0 with -1 is unlimited, unlimited with +1 is 0.
    research(&mut vm, player, b"Qswp", 0).unwrap();
    assert_eq!(tech_max(&mut vm, player, CLOSED), Some(i32::MAX));
    assert_eq!(tech_max(&mut vm, player, OPENED), Some(0));
}

#[test]
fn an_rtma_decrease_on_a_type_without_a_record_writes_delta_minus_one() {
    let (mut vm, a, _) = open_with(swap_table(true, false), "Qswp");
    let player = owner(&mut vm, a);
    research(&mut vm, player, b"Qswp", 1).unwrap();
    assert_eq!(tech_max(&mut vm, player, OPENED), Some(-2));
    // A count that is neither unlimited nor zero-with--1 is written back unchanged.
    research(&mut vm, player, b"Qswp", 0).unwrap();
    assert_eq!(tech_max(&mut vm, player, OPENED), Some(-2));
    assert_eq!(tech_max(&mut vm, player, CLOSED), Some(i32::MAX));
}

#[test]
fn an_rtma_level_jump_dispatches_each_level_step() {
    // Level values 2 and 1: the steps are +2 then -1, not one step of +1.
    let table = Table::synthetic(
        &[*b"rtma"],
        vec![(code(b"Qjmp"), vec![tech_slot(1, 2.0, -1.0, "Zold")])],
    )
    .synthetic_flags(code(b"Qjmp"), false, true);
    let (mut vm, a, _) = open_with(table, "Qjmp");
    let player = owner(&mut vm, a);
    research(&mut vm, player, b"Qjmp", 2).unwrap();
    assert_eq!(tech_max(&mut vm, player, CLOSED), Some(1));
}

#[test]
fn a_fractional_rtma_delta_truncates_toward_zero() {
    let table = Table::synthetic(
        &[*b"rtma"],
        vec![(code(b"Qfrc"), vec![tech_slot(1, 1.9, 0.0, "Zold")])],
    )
    .synthetic_flags(code(b"Qfrc"), false, true);
    let (mut vm, a, _) = open_with(table, "Qfrc");
    let player = owner(&mut vm, a);
    research(&mut vm, player, b"Qfrc", 1).unwrap();
    assert_eq!(tech_max(&mut vm, player, CLOSED), Some(0));
}

#[test]
fn a_non_global_rtma_slot_changes_no_count_and_is_not_listed() {
    let (mut vm, a, _) = open_with(swap_table(false, false), "Qswp");
    let player = owner(&mut vm, a);
    research(&mut vm, player, b"Qswp", 1).unwrap();
    assert_eq!(tech_max(&mut vm, player, CLOSED), None);
    assert_eq!(tech_max(&mut vm, player, OPENED), None);
    assert!(vm.host().inner.unapplied_upgrade_effects().is_empty());
}

#[test]
fn an_inherited_global_rtma_level_reaches_the_receiving_player() {
    let (mut vm, a, b) = open_with(swap_table(true, true), "Qswp");
    let (old, new) = (owner(&mut vm, a), owner(&mut vm, b));
    research(&mut vm, old, b"Qswp", 1).unwrap();
    assert_eq!(tech_max(&mut vm, new, CLOSED), None);
    vm.host()
        .inner
        .native(
            "SetUnitOwner",
            &[Value::Handle(a), Value::Handle(new), Value::Bool(false)],
        )
        .unwrap();
    assert_eq!(tech_max(&mut vm, new, CLOSED), Some(0));
    assert_eq!(tech_max(&mut vm, new, OPENED), Some(-2));
    // The old owner keeps its level and counts.
    assert_eq!(tech_max(&mut vm, old, CLOSED), Some(0));
}

#[test]
fn an_unreadable_rtma_slot_refuses_and_leaves_level_and_counts_unchanged() {
    let table = Table::synthetic(
        &[*b"rtma"],
        vec![
            (code(b"Qbad"), vec![tech_slot(1, 1.0, 0.0, "Zo")]),
            (code(b"Qhug"), vec![tech_slot(1, 3.0e9, 0.0, "Zold")]),
        ],
    )
    .synthetic_flags(code(b"Qbad"), false, true)
    .synthetic_flags(code(b"Qhug"), false, true);
    let (mut vm, a, _) = open_with(table, "Qbad");
    let player = owner(&mut vm, a);
    for (upgrade, reason) in [(b"Qbad", "four-byte"), (b"Qhug", "integer count")] {
        let error = research(&mut vm, player, upgrade, 1).unwrap_err();
        assert!(error.contains(reason), "{error}");
    }
    assert_eq!(tech_max(&mut vm, player, CLOSED), None);
    assert!(
        vm.host()
            .inner
            .player_settings(player)
            .unwrap()
            .research_levels
            .is_empty()
    );
}

#[test]
fn rtma_refuses_when_the_new_records_exceed_the_tech_limit_budget() {
    // The fixture admits 8 records; fill all but one with unrelated types.
    let (mut vm, a, _) = open_with(swap_table(true, false), "Qswp");
    let player = owner(&mut vm, a);
    for index in 0..7 {
        set_tech_max(&mut vm, player, &[b'Y', b'0', b'0', b'0' + index], 5);
    }
    // One free record, two needed.
    let error = research(&mut vm, player, b"Qswp", 1).unwrap_err();
    assert!(error.contains("record budget"), "{error}");
    assert_eq!(tech_max(&mut vm, player, CLOSED), None);
    assert!(
        vm.host()
            .inner
            .player_settings(player)
            .unwrap()
            .research_levels
            .is_empty()
    );
}

#[test]
fn rhpo_and_rman_scale_owner_base_life_and_mana_across_levels_and_creation() {
    let table = Table::synthetic(
        &[*b"rhpo", *b"rman"],
        vec![(
            code(b"Qpct"),
            vec![slot(1, b"rhpo", 0.25, 0.15), slot(2, b"rman", 0.5, 0.25)],
        )],
    );
    let (mut vm, a, _) = open_with(table, "Qpct");
    let player = owner(&mut vm, a);
    // Damage life to half (50/100); mana starts at 50/200.
    vm.host().inner.set_test_life(a, 50.0);
    // Level 1: rhpo +25% of 100 = +25 (max 125, life 63 half-up from 62.5);
    // rman +50% of 200 = +100 (max 300, mana 75).
    research(&mut vm, player, b"Qpct", 1).unwrap();
    assert_eq!(pools(&mut vm, a), [63.0, 125.0, 75.0, 300.0]);
    assert!(vm.host().inner.unapplied_upgrade_effects().is_empty());
    // Level 2: rhpo +15% of 100 = +15 (max 140, life 71 from 63/125*140=70.56);
    // rman +25% of 200 = +50 (max 350, mana 88 from 75/300*350=87.5).
    research(&mut vm, player, b"Qpct", 2).unwrap();
    assert_eq!(pools(&mut vm, a), [71.0, 140.0, 88.0, 350.0]);
    // Unit created while level 2 is researched gets delta(0, 2) = +40% HP (+40) and +75% mana (+150).
    let Value::Handle(created) = vm
        .host()
        .native(
            "CreateUnit",
            &[
                Value::Handle(player),
                Value::Int(code(b"u001")),
                Value::Real(80.0),
                Value::Real(16.0),
                Value::Real(0.0),
            ],
        )
        .unwrap()
    else {
        panic!("created unit");
    };
    assert_eq!(pools(&mut vm, created), [140.0, 140.0, 88.0, 350.0]);
    // Reverting to level 0 returns the created unit to base maxima.
    research(&mut vm, player, b"Qpct", 0).unwrap();
    assert_eq!(pools(&mut vm, created)[1], 100.0);
    assert_eq!(pools(&mut vm, created)[3], 200.0);
}

#[test]
fn rhpr_applies_to_existing_and_new_units_and_refuses_negative_rate() {
    let table = Table::synthetic(
        &[*b"rhpr"],
        vec![
            (code(b"Qreg"), vec![slot(1, b"rhpr", 1.5, 0.5)]),
            (code(b"Qbdr"), vec![slot(1, b"rhpr", -1000.0, 0.0)]),
        ],
    );
    let mut fields = armed("64", "normal");
    set(&mut fields, b"H001", UNIT_LIFE);
    set(&mut fields, b"H002", UNIT_MANA);
    set(&mut fields, b"H003", UNIT_START_MANA);
    set(&mut fields, b"H008", "always");
    fields.push(column(
        b"U002",
        SlkId::UnitBalance,
        "upgrades",
        FieldKind::Token,
        "Qreg,Qbdr",
    ));
    let (mut vm, unit, _) = open_fixture_with(
        &fields,
        None,
        rules(),
        false,
        None,
        None,
        None,
        None,
        None,
        None,
    );
    let h = &mut vm.host().inner;
    let ctx = Arc::clone(h.player_context().unwrap());
    h.admit_upgrade_research(
        &ctx,
        crate::upgrade_research::fixture_with_effects(&ctx.sources.catalog, table),
    )
    .unwrap();
    let player = owner(&mut vm, unit);
    let base = vm
        .host()
        .inner
        .unit_vitals(unit)
        .unwrap()
        .unwrap()
        .regen
        .life_per_second;
    vm.host().inner.set_test_life(unit, 20.0);
    research(&mut vm, player, b"Qreg", 2).unwrap();
    let upgraded = vm.host().inner.unit_vitals(unit).unwrap().unwrap();
    assert!((upgraded.regen.life_per_second - base - 2.0).abs() < 0.00001);
    assert!(vm.host().inner.unapplied_upgrade_effects().is_empty());
    vm.host().inner.next_timer_expiry(3.0, &mut 1000).unwrap();
    vm.host()
        .inner
        .advance_unit_activity(3.0, &mut 65536)
        .unwrap();
    let after = vm.host().inner.unit_vitals(unit).unwrap().unwrap();
    assert!((after.life - upgraded.life - 3.0 * upgraded.regen.life_per_second).abs() < 0.0001);
    let Value::Handle(created) = vm
        .host()
        .native(
            "CreateUnit",
            &[
                Value::Handle(player),
                Value::Int(code(b"u001")),
                Value::Real(80.0),
                Value::Real(16.0),
                Value::Real(0.0),
            ],
        )
        .unwrap()
    else {
        panic!("created unit");
    };
    let created_rate = vm
        .host()
        .inner
        .unit_vitals(created)
        .unwrap()
        .unwrap()
        .regen
        .life_per_second;
    assert!((created_rate - base - 2.0).abs() < 0.00001);
    // Negative resulting rate refuses atomically without changing research level or regen rate.
    let err = research(&mut vm, player, b"Qbdr", 1).unwrap_err();
    assert!(err.contains("life regeneration"), "{err}");
    assert!(
        (vm.host()
            .inner
            .unit_vitals(unit)
            .unwrap()
            .unwrap()
            .regen
            .life_per_second
            - base
            - 2.0)
            .abs()
            < 0.00001
    );
    assert!(
        vm.host()
            .inner
            .player_settings(player)
            .unwrap()
            .research_levels
            .iter()
            .all(|(id, _)| *id != code(b"Qbdr"))
    );
    research(&mut vm, player, b"Qreg", 0).unwrap();
    for u in [unit, created] {
        let rate = vm
            .host()
            .inner
            .unit_vitals(u)
            .unwrap()
            .unwrap()
            .regen
            .life_per_second;
        assert!((rate - base).abs() < 0.00001);
    }
}
