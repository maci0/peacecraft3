use super::*;

const EVENTS: &str = r#"
constant native GetUnitTypeId takes unit u returns integer
constant native SetPlayerHandicap takes player p, real factor returns nothing
constant native GetPlayerHandicap takes player p returns real
native SetUnitUseFood takes unit u, boolean enable returns nothing
constant native GetPlayerStructureCount takes player p, boolean includeIncomplete returns integer
constant native GetPlayerUnitCount takes player p, boolean includeIncomplete returns integer
constant native GetConstructingStructure takes nothing returns unit
constant native GetConstructedStructure takes nothing returns unit
constant native GetCancelledStructure takes nothing returns unit
constant native GetTrainedUnit takes nothing returns unit
constant native GetTrainedUnitType takes nothing returns integer
constant native SetPlayerTechMaxAllowed takes player p, integer kind, integer maximum returns nothing
constant native GetPlayerTechMaxAllowed takes player p, integer kind returns integer
constant native SetPlayerTechResearched takes player p, integer kind, integer level returns nothing
constant native GetPlayerTechResearched takes player p, integer kind, boolean specific returns boolean
constant native GetPlayerTechCount takes player p, integer kind, boolean specific returns integer
globals
constant unitevent EVENT_UNIT_CHANGE_OWNER=ConvertUnitEvent(266)
constant playerunitevent EVENT_PLAYER_UNIT_CHANGE_OWNER=ConvertPlayerUnitEvent(267)
constant real bj_UNIT_FACING=0.0
constant playerunitevent EVENT_PLAYER_UNIT_CONSTRUCT_START=ConvertPlayerUnitEvent(226)
constant playerunitevent EVENT_PLAYER_UNIT_CONSTRUCT_CANCEL=ConvertPlayerUnitEvent(227)
constant playerunitevent EVENT_PLAYER_UNIT_CONSTRUCT_FINISH=ConvertPlayerUnitEvent(228)
constant unitevent EVENT_UNIT_CONSTRUCT_CANCEL=ConvertUnitEvent(164)
constant unitevent EVENT_UNIT_CONSTRUCT_FINISH=ConvertUnitEvent(165)
constant unitevent EVENT_UNIT_TRAIN_START=ConvertUnitEvent(78)
constant unitevent EVENT_UNIT_TRAIN_FINISH=ConvertUnitEvent(79)
constant unitevent EVENT_UNIT_TRAIN_CANCEL=ConvertUnitEvent(80)
constant playerunitevent EVENT_PLAYER_UNIT_TRAIN_START=ConvertPlayerUnitEvent(178)
constant playerunitevent EVENT_PLAYER_UNIT_TRAIN_FINISH=ConvertPlayerUnitEvent(179)
constant playerunitevent EVENT_PLAYER_UNIT_TRAIN_CANCEL=ConvertPlayerUnitEvent(180)
constant playerunitevent EVENT_PLAYER_UNIT_PICKUP_ITEM=ConvertPlayerUnitEvent(-71)
constant playerunitevent EVENT_PLAYER_UNIT_DROP_ITEM=ConvertPlayerUnitEvent(99)
constant playerstate PLAYER_STATE_RESOURCE_HERO_TOKENS=ConvertPlayerState(17)
endglobals
"#;

fn profile_field(id: &[u8; 4], key: &str, declared: &str, text: &str) -> ([u8; 4], ObjectField) {
    let (id, mut field) = column(id, SlkId::UnitBalance, key, FieldKind::Token, text);
    let metadata = field.metadata.as_mut().unwrap();
    metadata.declared = declared.into();
    metadata.source = FieldSource::Profile {
        key: key.to_ascii_lowercase(),
        index: -1,
        slots: 1,
    };
    (id, field)
}

fn fixture() -> (Vm, HandleId, HandleId) {
    fixture_with(&[])
}

fn fixture_with(overrides: &[([u8; 4], ObjectField)]) -> (Vm, HandleId, HandleId) {
    fixture_with_capacity(overrides, 4)
}

fn fixture_with_capacity(
    overrides: &[([u8; 4], ObjectField)],
    capacity: usize,
) -> (Vm, HandleId, HandleId) {
    fixture_with_training(
        overrides,
        capacity,
        0.37,
        true,
        super::super::super::activity::rules(),
        false,
        EVENTS,
    )
}

fn fixture_with_training(
    overrides: &[([u8; 4], ObjectField)],
    capacity: usize,
    refund_rate: f32,
    admit_numeric: bool,
    orders: (
        std::sync::Arc<crate::order_registry::Registry>,
        crate::unit_activity::Rules,
    ),
    heroes: bool,
    script: &str,
) -> (Vm, HandleId, HandleId) {
    fixture_with_training_configured(
        overrides,
        capacity,
        refund_rate,
        admit_numeric,
        orders,
        heroes,
        (script, |host| host),
    )
}

fn fixture_with_training_configured(
    overrides: &[([u8; 4], ObjectField)],
    capacity: usize,
    refund_rate: f32,
    admit_numeric: bool,
    orders: (
        std::sync::Arc<crate::order_registry::Registry>,
        crate::unit_activity::Rules,
    ),
    heroes: bool,
    source: (&str, impl FnOnce(ObjectHost) -> ObjectHost),
) -> (Vm, HandleId, HandleId) {
    fixture_with_training_refunds_configured(
        overrides,
        capacity,
        (
            refund_rate,
            Some(refund_rate),
            Some(crate::training_rules::UpgradePolicy {
                refund_rate,
                relative_cost: true,
                damage_penalty: false,
                in_progress_id_change: false,
            }),
        ),
        admit_numeric,
        orders,
        heroes,
        source,
    )
}

fn fixture_with_training_refunds_configured(
    overrides: &[([u8; 4], ObjectField)],
    capacity: usize,
    refund_rates: (
        f32,
        Option<f32>,
        Option<crate::training_rules::UpgradePolicy>,
    ),
    admit_numeric: bool,
    orders: (
        std::sync::Arc<crate::order_registry::Registry>,
        crate::unit_activity::Rules,
    ),
    heroes: bool,
    source: (&str, impl FnOnce(ObjectHost) -> ObjectHost),
) -> (Vm, HandleId, HandleId) {
    let (script, configure) = source;
    let mut fields = vec![
        profile_field(b"T001", "Trains", "unitList", "u001"),
        profile_field(b"T002", "Requires", "techList", ""),
        requirement_amount(""),
        profile_field(b"T009", "Upgrade", "unitList", ""),
        profile_field(b"T010", "DependencyOr", "unitList", ""),
        column(
            b"T003",
            SlkId::UnitBalance,
            "goldcost",
            FieldKind::Int,
            "41",
        ),
        column(
            b"T004",
            SlkId::UnitBalance,
            "lumbercost",
            FieldKind::Int,
            "6",
        ),
        column(b"T005", SlkId::UnitBalance, "bldtm", FieldKind::Int, "9"),
        column(b"T006", SlkId::UnitBalance, "fused", FieldKind::Int, "3"),
        column(b"T007", SlkId::UnitBalance, "fmade", FieldKind::Int, "0"),
    ];
    fields.extend_from_slice(overrides);
    for (_, field) in &mut fields {
        if let Some(metadata) = &mut field.metadata
            && metadata.kind == FieldKind::Int
        {
            metadata.declared = "int".into();
        }
    }
    let (mut vm, actor, other) = guarded_configured_with_orders(
        (8., 16., 1.),
        None,
        (&fields, script),
        capacity,
        orders,
        |h| {
            let mut resources = crate::player_resources::fixture::rules();
            let (image, binding, budget) = crate::script_numeric::tests::fixture();
            let numeric =
                crate::script_numeric::NumericPolicy::read(&image, binding, budget, 64).unwrap();
            resources.image_sha256 = *numeric.image_sha256();
            let mut training = crate::training_rules::Rules::fixture_with_refunds(
                3,
                refund_rates.0,
                refund_rates.1,
            )
            .with_upgrade_fixture(refund_rates.2);
            training.image_sha256 = resources.image_sha256;
            training.ai_production = Ok(crate::campaign_production_rules::Rules::fixture(
                resources.image_sha256,
                5,
            ));
            resources.training = Ok(training);
            resources.unit_cost = Ok(crate::player_unit_cost::Policy::fixture(17, b'J', b'Q', 3));
            let construction = crate::construction_rules::Rules {
                origin: resources.origin.clone(),
                common_origin: resources.origin.clone(),
                image_sha256: resources.image_sha256,
                common_sha256: [7; 32],
                profile_sources: vec!["synthetic construction".into()],
                initial_life_fraction: 0.23,
                human_build_ability: *b"ZYX9",
                undead_build_ability: *b"ZYX8",
                repair_ability: *b"ZYX7",
                assistant_debit: 3,
                assistant_reconfigure_horizon: 7,
                refund_rate: 0.37,
                damage_refund_penalty: true,
                life_drain_rate: 4.25,
            };
            resources = resources.with_construction_rules(Ok(construction));
            let h = if admit_numeric {
                h.with_script_numeric(numeric)
            } else {
                h
            };
            let h = h
                .with_player_state_requests(crate::playercolor_host::PlayerStateRequestBudget {
                    max_records: 16,
                })
                .unwrap()
                .with_player_resources(resources)
                .unwrap()
                .with_player_tech_limits(crate::playercolor_host::TechLimitBudget {
                    max_records: 8,
                })
                .unwrap()
                .with_player_tech_researched(crate::playercolor_host::TechLimitBudget {
                    max_records: 8,
                })
                .unwrap();
            configure(if heroes { admit_fixture_heroes(h) } else { h })
        },
    );
    let h = &mut vm.host().inner;
    h.native("RemoveUnit", &[Value::Handle(other)]).unwrap();
    let owner = h.executed_unit(actor).unwrap().owner;
    let Value::Handle(producer) = h
        .native(
            "CreateUnit",
            &[
                Value::Handle(owner),
                Value::Int(i32::from_be_bytes(*b"b001")),
                Value::Real(112.),
                Value::Real(16.),
                Value::Real(0.),
            ],
        )
        .unwrap()
    else {
        panic!("producer")
    };
    h.native("RemoveGuardPosition", &[Value::Handle(producer)])
        .unwrap();
    let ctx = Arc::clone(h.player_context().unwrap());
    h.admit_campaign_mode(
        &ctx,
        crate::campaign_mode_policy::CampaignModePolicy::fixture(),
    )
    .unwrap();
    h.admit_campaign_targeting(
        &ctx,
        crate::campaign_targeting_policy::TargetingPolicy::fixture(),
    )
    .unwrap();
    h.activate_campaign_ai_player(4).unwrap();
    for (name, value) in [
        ("PLAYER_STATE_RESOURCE_GOLD", 90),
        ("PLAYER_STATE_RESOURCE_LUMBER", 80),
        ("PLAYER_STATE_RESOURCE_FOOD_CAP", 40),
        ("PLAYER_STATE_RESOURCE_FOOD_USED", 6),
    ] {
        let global = vm.global(name);
        vm.host()
            .inner
            .native(
                "SetPlayerState",
                &[Value::Handle(owner), global, Value::Int(value)],
            )
            .unwrap();
    }
    (vm, actor, producer)
}

fn requirement_amount(text: &str) -> ([u8; 4], ObjectField) {
    let mut field = profile_field(b"T008", "Requiresamount", "intList", text);
    field.1.metadata.as_mut().unwrap().kind = FieldKind::IntList;
    field
}

#[test]
fn unit_technology_queries_follow_owner_liveness_and_removal_retirement() {
    let (mut vm, actor, producer) = fixture();
    step(&mut vm, 1.);
    let h = &mut vm.host().inner;
    let owner = h.executed_unit(actor).unwrap().owner;
    let ctx = Arc::clone(h.player_context().unwrap());
    h.admit_upgrade_research(&ctx, crate::upgrade_research::fixture(&ctx.sources.catalog))
        .unwrap();
    let count = |h: &mut ObjectHost, owner, code| {
        h.native(
            "GetPlayerTechCount",
            &[
                Value::Handle(owner),
                Value::Int(i32::from_be_bytes(code)),
                Value::Bool(false),
            ],
        )
        .unwrap()
    };
    assert_eq!(count(h, owner, *b"u001"), Value::Int(1));
    h.native("ShowUnit", &[Value::Handle(actor), Value::Bool(false)])
        .unwrap();
    h.native("PauseUnit", &[Value::Handle(actor), Value::Bool(true)])
        .unwrap();
    assert_eq!(count(h, owner, *b"u001"), Value::Int(1));
    let Value::Handle(other) = h.native("Player", &[Value::Int(5)]).unwrap() else {
        panic!("owner")
    };
    h.native(
        "SetUnitOwner",
        &[
            Value::Handle(actor),
            Value::Handle(other),
            Value::Bool(false),
        ],
    )
    .unwrap();
    assert_eq!(count(h, owner, *b"u001"), Value::Int(0));
    assert_eq!(count(h, other, *b"u001"), Value::Int(1));
    h.native("KillUnit", &[Value::Handle(actor)]).unwrap();
    assert_eq!(count(h, other, *b"u001"), Value::Int(0));
    h.native("RemoveUnit", &[Value::Handle(producer)]).unwrap();
    assert_eq!(count(h, owner, *b"b001"), Value::Int(1));
    h.native("RemoveUnit", &[Value::Handle(producer)]).unwrap();
    assert_eq!(count(h, owner, *b"b001"), Value::Int(1));
    step(&mut vm, 2.);
    assert_eq!(count(&mut vm.host().inner, owner, *b"b001"), Value::Int(0));
}

#[test]
fn unit_technology_relationships_reach_public_queries_on_the_canonical_arena() {
    let (mut vm, actor, _) = fixture_with(&[
        profile_field(b"T009", "Upgrade", "unitList", "d001"),
        profile_field(b"T010", "DependencyOr", "unitList", "e001"),
    ]);
    step(&mut vm, 1.);
    let h = &mut vm.host().inner;
    let owner = h.executed_unit(actor).unwrap().owner;
    let ctx = Arc::clone(h.player_context().unwrap());
    h.admit_upgrade_research(&ctx, crate::upgrade_research::fixture(&ctx.sources.catalog))
        .unwrap();
    for (code, x) in [(*b"d001", 64.), (*b"e001", 80.)] {
        h.native(
            "CreateUnit",
            &[
                Value::Handle(owner),
                Value::Int(i32::from_be_bytes(code)),
                Value::Real(x),
                Value::Real(16.),
                Value::Real(0.),
            ],
        )
        .unwrap();
    }
    for (specific, expected) in [(false, 3), (true, 2)] {
        let args = [
            Value::Handle(owner),
            Value::Int(i32::from_be_bytes(*b"u001")),
            Value::Bool(specific),
        ];
        assert_eq!(
            h.native("GetPlayerTechCount", &args).unwrap(),
            Value::Int(expected)
        );
        assert_eq!(
            h.native("GetPlayerTechResearched", &args).unwrap(),
            Value::Bool(true)
        );
    }
}

#[test]
fn unit_prerequisites_count_canonical_providers_before_spending() {
    let (mut vm, actor, _) = fixture_with(&[
        profile_field(b"T002", "Requires", "techList", "d001"),
        requirement_amount("2"),
    ]);
    let h = &mut vm.host().inner;
    let owner = h.executed_unit(actor).unwrap().owner;
    let ctx = Arc::clone(h.player_context().unwrap());
    h.admit_upgrade_research(&ctx, crate::upgrade_research::fixture(&ctx.sources.catalog))
        .unwrap();
    h.set_ai_replacement_count(4, 4).unwrap();
    h.native("KillUnit", &[Value::Handle(actor)]).unwrap();
    for x in [64., 80.] {
        h.fill_ai_guard_posts(4).unwrap();
        assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 90);
        h.native(
            "CreateUnit",
            &[
                Value::Handle(owner),
                Value::Int(i32::from_be_bytes(*b"d001")),
                Value::Real(x),
                Value::Real(16.),
                Value::Real(0.),
            ],
        )
        .unwrap();
    }
    h.fill_ai_guard_posts(4).unwrap();
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 49);
    assert_eq!(
        h.ai_unit_count(4, i32::from_be_bytes(*b"u001"), false)
            .unwrap(),
        1
    );
}

#[test]
fn upgrade_prerequisite_waits_without_spending_then_trains_after_research() {
    for amount in ["", "1"] {
        let (mut vm, actor, producer) = fixture_with(&[
            profile_field(b"T002", "Requires", "techList", "Qtec"),
            requirement_amount(amount),
        ]);
        let h = &mut vm.host().inner;
        let owner = h.executed_unit(actor).unwrap().owner;
        let ctx = Arc::clone(h.player_context().unwrap());
        h.admit_upgrade_research(&ctx, crate::upgrade_research::fixture(&ctx.sources.catalog))
            .unwrap();
        h.set_ai_replacement_count(4, 4).unwrap();
        h.native("KillUnit", &[Value::Handle(actor)]).unwrap();
        for _ in 0..2 {
            h.fill_ai_guard_posts(4).unwrap();
            assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 90);
            assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_FOOD_USED"), 3);
            assert!(h.next_training_completion(100.).is_none());
            assert!(h.take_fired_event().is_none());
        }
        h.native(
            "SetPlayerTechResearched",
            &[
                Value::Handle(owner),
                Value::Int(i32::from_be_bytes(*b"Qtec")),
                Value::Int(1),
            ],
        )
        .unwrap();
        let trigger = h.native("CreateTrigger", &[]).unwrap();
        let event = vm.global("EVENT_PLAYER_UNIT_TRAIN_FINISH");
        let h = &mut vm.host().inner;
        h.native(
            "TriggerRegisterPlayerUnitEvent",
            &[trigger, Value::Handle(owner), event, Value::Null],
        )
        .unwrap();
        h.fill_ai_guard_posts(4).unwrap();
        assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 49);
        assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_FOOD_USED"), 6);
        step(&mut vm, 9.);
        let h = &mut vm.host().inner;
        assert_eq!(
            h.ai_unit_count(4, i32::from_be_bytes(*b"u001"), true)
                .unwrap(),
            1
        );
        let unit = h
            .executed_units()
            .find(|(_, r)| {
                r.definition.rawcode == *b"u001" && r.combat.as_ref().is_some_and(|c| !c.dead)
            })
            .map(|(id, _)| id)
            .unwrap();
        observe_event(h, producer, Some(unit));
        assert!(h.take_fired_event().is_none());
    }
}

#[test]
fn malformed_or_unqualified_requirements_preserve_resources_and_pending_jobs() {
    for (requires, amount) in [
        ("Qtec", "0"),
        ("Qtec", "-1"),
        ("Qtec", "1.5"),
        ("Qtec", "2147483648"),
        ("Qtec", "1,2"),
        ("Qtec,Qtec", "1"),
        ("Qtec,", ""),
        ("Qte", ""),
        ("Qtec,Rbadextra", "1,1"),
    ] {
        let (mut vm, actor, _) = fixture_with(&[
            profile_field(b"T002", "Requires", "techList", requires),
            requirement_amount(amount),
        ]);
        let h = &mut vm.host().inner;
        let ctx = Arc::clone(h.player_context().unwrap());
        h.admit_upgrade_research(&ctx, crate::upgrade_research::fixture(&ctx.sources.catalog))
            .unwrap();
        let owner = h.executed_unit(actor).unwrap().owner;
        h.set_ai_replacement_count(4, 4).unwrap();
        h.native("KillUnit", &[Value::Handle(actor)]).unwrap();
        assert!(h.fill_ai_guard_posts(4).is_err(), "{requires}/{amount}");
        assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 90);
        assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_FOOD_USED"), 3);
        assert!(h.next_training_completion(100.).is_none());
        assert!(h.take_fired_event().is_none());
    }
}

#[test]
fn prerequisite_uses_its_declared_amount_and_the_actual_producer_owner() {
    for (amount, researcher) in [("1", 5), ("2", 4)] {
        let (mut vm, actor, _) = fixture_with(&[
            profile_field(b"T002", "Requires", "techList", "Qtec"),
            requirement_amount(amount),
        ]);
        let h = &mut vm.host().inner;
        let ctx = Arc::clone(h.player_context().unwrap());
        h.admit_upgrade_research(&ctx, crate::upgrade_research::fixture(&ctx.sources.catalog))
            .unwrap();
        let owner = h.executed_unit(actor).unwrap().owner;
        let researcher = h.native("Player", &[Value::Int(researcher)]).unwrap();
        h.native(
            "SetPlayerTechResearched",
            &[
                researcher,
                Value::Int(i32::from_be_bytes(*b"Qtec")),
                Value::Int(1),
            ],
        )
        .unwrap();
        h.set_ai_replacement_count(4, 4).unwrap();
        h.native("KillUnit", &[Value::Handle(actor)]).unwrap();
        h.fill_ai_guard_posts(4).unwrap();
        assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 90);
        assert!(h.next_training_completion(100.).is_none());
        assert!(h.take_fired_event().is_none());
    }
}

fn bank(h: &ObjectHost, owner: HandleId, name: &str) -> i32 {
    h.player_resource_value(owner, name).unwrap().unwrap()
}

fn observe_event(h: &mut ObjectHost, producer: HandleId, unit: Option<HandleId>) {
    let event = h.take_fired_event().expect("training event");
    h.begin_fired_event(&event)
        .unwrap()
        .expect("enabled trigger");
    assert_eq!(
        h.native("GetTriggerUnit", &[]).unwrap(),
        Value::Handle(producer)
    );
    assert_eq!(
        h.native("GetTrainedUnit", &[]).unwrap(),
        unit.map_or(Value::Null, Value::Handle)
    );
    assert_eq!(
        h.native("GetTrainedUnitType", &[]).unwrap(),
        Value::Int(i32::from_be_bytes(*b"u001"))
    );
    h.finish_fired_event();
    assert!(h.take_fired_event().is_none());
}

#[test]
fn guard_training_reserves_cost_food_and_counts_then_creates_and_routes_once() {
    let (mut vm, actor, producer) = fixture();
    let start = vm.global("EVENT_PLAYER_UNIT_TRAIN_START");
    let finish = vm.global("EVENT_PLAYER_UNIT_TRAIN_FINISH");
    let h = &mut vm.host().inner;
    let owner = h.executed_unit(actor).unwrap().owner;
    h.fill_ai_guard_posts(4).unwrap(); // Occupied posts do not require a guessed limit.
    h.set_ai_replacement_count(4, 4).unwrap();
    let trigger = h.native("CreateTrigger", &[]).unwrap();
    for event in [start, finish] {
        h.native(
            "TriggerRegisterPlayerUnitEvent",
            &[trigger.clone(), Value::Handle(owner), event, Value::Null],
        )
        .unwrap();
    }
    h.native("KillUnit", &[Value::Handle(actor)]).unwrap();
    let handles = h.inner().handles();
    let kind = i32::from_be_bytes(*b"u001");
    h.fill_ai_guard_posts(4).unwrap();
    assert_eq!(h.inner().handles(), handles);
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 49);
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_LUMBER"), 74);
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_FOOD_USED"), 6);
    assert_eq!(h.ai_unit_count(4, kind, false).unwrap(), 1);
    assert_eq!(h.ai_unit_count(4, kind, true).unwrap(), 0);
    assert_eq!(h.ai_player_unit_type_count(Some(owner), kind).unwrap(), 1);
    assert_eq!(
        h.native("GetUnitCurrentOrder", &[Value::Handle(producer)])
            .unwrap(),
        Value::Int(0)
    );
    observe_event(h, producer, None);
    for _ in 0..5 {
        h.fill_ai_guard_posts(4).unwrap();
    }
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 49);
    step(&mut vm, 8.);
    assert_eq!(vm.host().inner.ai_unit_count(4, kind, true).unwrap(), 0);
    step(&mut vm, 9.);
    let h = &mut vm.host().inner;
    let unit = h
        .executed_units()
        .find(|(id, r)| *id != actor && r.definition.rawcode == *b"u001")
        .unwrap()
        .0;
    assert_ne!(unit, actor);
    assert!(!h.executed_unit(unit).unwrap().summoned);
    assert_eq!(h.ai_unit_count(4, kind, true).unwrap(), 1);
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_FOOD_USED"), 6);
    assert_eq!(h.guard_state().unwrap().get(unit).unwrap().home, [16., 16.]);
    assert!(
        h.executed_unit(unit)
            .unwrap()
            .activity
            .as_ref()
            .unwrap()
            .moving()
    );
    let attack = h.native("OrderId", &[Value::Str("alpha".into())]).unwrap();
    assert_eq!(
        h.native("GetUnitCurrentOrder", &[Value::Handle(unit)])
            .unwrap(),
        attack
    );
    observe_event(h, producer, Some(unit));
    step(&mut vm, 30.);
    let h = &mut vm.host().inner;
    assert_eq!(h.executed_unit(unit).unwrap().position.unwrap(), [16., 16.]);
    h.native("KillUnit", &[Value::Handle(unit)]).unwrap();
    h.fill_ai_guard_posts(4).unwrap(); // Nonstock initial 3 + two bindings exceeds limit 4.
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 49);
    assert_eq!(h.ai_unit_count(4, kind, false).unwrap(), 0);
}

#[test]
fn released_posts_and_insufficient_resources_do_not_queue_or_spend() {
    for release in [false, true] {
        let (mut vm, actor, _) = fixture();
        let gold = vm.global("PLAYER_STATE_RESOURCE_GOLD");
        let h = &mut vm.host().inner;
        let owner = h.executed_unit(actor).unwrap().owner;
        h.set_ai_replacement_count(4, 4).unwrap();
        if release {
            h.native("RemoveGuardPosition", &[Value::Handle(actor)])
                .unwrap();
        } else {
            h.native(
                "SetPlayerState",
                &[Value::Handle(owner), gold, Value::Int(40)],
            )
            .unwrap();
        }
        h.native("KillUnit", &[Value::Handle(actor)]).unwrap();
        let before = bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD");
        h.fill_ai_guard_posts(4).unwrap();
        assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), before);
        assert_eq!(
            h.ai_unit_count(4, i32::from_be_bytes(*b"u001"), false)
                .unwrap(),
            0
        );
        assert!(h.take_fired_event().is_none());
        step(&mut vm, 20.);
        assert_eq!(
            vm.host()
                .inner
                .ai_unit_count(4, i32::from_be_bytes(*b"u001"), false)
                .unwrap(),
            0
        );
    }
}

#[test]
fn failed_completion_keeps_the_job_and_retry_cannot_duplicate_a_unit() {
    let (mut vm, actor, _) = fixture();
    let h = &mut vm.host().inner;
    let owner = h.executed_unit(actor).unwrap().owner;
    h.set_ai_replacement_count(4, 4).unwrap();
    h.native("KillUnit", &[Value::Handle(actor)]).unwrap();
    h.fill_ai_guard_posts(4).unwrap();
    h.test_set_route_work(0);
    let handles = h.inner().handles();
    h.next_timer_expiry(9., &mut 100).unwrap();
    assert!(h.advance_unit_activity(9., &mut 65536).is_err());
    assert_eq!(h.inner().handles(), handles);
    assert_eq!(
        h.ai_unit_count(4, i32::from_be_bytes(*b"u001"), true)
            .unwrap(),
        0
    );
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_FOOD_USED"), 6);
    h.test_set_route_work(65536);
    h.advance_unit_activity(9., &mut 65536).unwrap();
    let count = h.executed_units().count();
    h.advance_unit_activity(9., &mut 65536).unwrap();
    assert_eq!(h.executed_units().count(), count);
    assert_eq!(
        h.ai_unit_count(4, i32::from_be_bytes(*b"u001"), true)
            .unwrap(),
        1
    );
}

#[test]
fn source_release_counter_is_a_signed_limit_and_food_shortage_is_not_a_free_unit() {
    let (mut vm, actor, _) = fixture();
    let cap = vm.global("PLAYER_STATE_RESOURCE_FOOD_CAP");
    let h = &mut vm.host().inner;
    let owner = h.executed_unit(actor).unwrap().owner;
    h.set_ai_replacement_count(4, 909).unwrap();
    h.native("RemoveGuardPosition", &[Value::Handle(actor)])
        .unwrap();
    h.native("KillUnit", &[Value::Handle(actor)]).unwrap();
    h.fill_ai_guard_posts(4).unwrap();
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 90);
    h.set_ai_replacement_count(4, 910).unwrap();
    h.native(
        "SetPlayerState",
        &[Value::Handle(owner), cap.clone(), Value::Int(3)],
    )
    .unwrap();
    h.fill_ai_guard_posts(4).unwrap();
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 90);
    h.native(
        "SetPlayerState",
        &[Value::Handle(owner), cap, Value::Int(6)],
    )
    .unwrap();
    h.fill_ai_guard_posts(4).unwrap();
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 49);
    step(&mut vm, 9.);
    assert_eq!(
        vm.host()
            .inner
            .ai_unit_count(4, i32::from_be_bytes(*b"u001"), true)
            .unwrap(),
        1
    );
}

#[test]
fn pausing_a_producer_retains_reserved_food_and_remaining_training_time() {
    let (mut vm, actor, producer) = fixture();
    let h = &mut vm.host().inner;
    let owner = h.executed_unit(actor).unwrap().owner;
    h.set_ai_replacement_count(4, 4).unwrap();
    h.native("KillUnit", &[Value::Handle(actor)]).unwrap();
    h.fill_ai_guard_posts(4).unwrap();
    step(&mut vm, 4.);
    vm.host()
        .inner
        .native("PauseUnit", &[Value::Handle(producer), Value::Bool(true)])
        .unwrap();
    step(&mut vm, 9.);
    let h = &mut vm.host().inner;
    assert_eq!(
        h.ai_unit_count(4, i32::from_be_bytes(*b"u001"), true)
            .unwrap(),
        0
    );
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_FOOD_USED"), 6);
    assert!(h.next_training_completion(100.).is_none());
    h.native("PauseUnit", &[Value::Handle(producer), Value::Bool(false)])
        .unwrap();
    assert_eq!(h.next_training_completion(100.), Some(14.));
    step(&mut vm, 14.);
    assert_eq!(
        vm.host()
            .inner
            .ai_unit_count(4, i32::from_be_bytes(*b"u001"), true)
            .unwrap(),
        1
    );
}

#[test]
fn production_finishes_even_when_the_trained_unit_cannot_start_motion() {
    let speed = column(b"S001", SlkId::UnitBalance, "spd", FieldKind::Real, "0");
    let (mut vm, actor, _) = fixture_with(&[speed]);
    let h = &mut vm.host().inner;
    let owner = h.executed_unit(actor).unwrap().owner;
    h.set_ai_replacement_count(4, 4).unwrap();
    h.native("KillUnit", &[Value::Handle(actor)]).unwrap();
    h.fill_ai_guard_posts(4).unwrap();
    step(&mut vm, 9.);
    let h = &mut vm.host().inner;
    assert_eq!(
        h.ai_unit_count(4, i32::from_be_bytes(*b"u001"), true)
            .unwrap(),
        1
    );
    let (new, record) = h
        .executed_units()
        .find(|(id, r)| *id != actor && r.definition.rawcode == *b"u001")
        .unwrap();
    assert!(!record.activity.as_ref().unwrap().moving());
    assert_eq!(h.guard_state().unwrap().get(new).unwrap().home, [16., 16.]);
    h.fill_ai_guard_posts(4).unwrap();
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 49);
}

#[test]
fn authored_unit_limits_prevent_requests_before_any_resource_debit() {
    let (mut vm, actor, _) = fixture();
    let h = &mut vm.host().inner;
    let owner = h.executed_unit(actor).unwrap().owner;
    let kind = i32::from_be_bytes(*b"u001");
    h.set_ai_replacement_count(4, 4).unwrap();
    h.native("KillUnit", &[Value::Handle(actor)]).unwrap();
    h.native(
        "SetPlayerTechMaxAllowed",
        &[Value::Handle(owner), Value::Int(kind), Value::Int(0)],
    )
    .unwrap();
    h.fill_ai_guard_posts(4).unwrap();
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 90);
    assert_eq!(h.ai_unit_count(4, kind, false).unwrap(), 0);
    h.native(
        "SetPlayerTechMaxAllowed",
        &[Value::Handle(owner), Value::Int(kind), Value::Int(1)],
    )
    .unwrap();
    h.fill_ai_guard_posts(4).unwrap();
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 49);
    assert_eq!(h.ai_unit_count(4, kind, false).unwrap(), 1);
    step(&mut vm, 9.);
    assert_eq!(vm.host().inner.ai_unit_count(4, kind, true).unwrap(), 1);
}

#[test]
fn malformed_train_profiles_and_unsupported_prerequisites_preserve_the_world() {
    let mut foreign = profile_field(b"T001", "Trains", "unitList", "u001");
    foreign.1.metadata.as_mut().unwrap().from = SlkId::ItemData;
    let mut indexed = profile_field(b"T001", "Trains", "unitList", "u001");
    indexed.1.metadata.as_mut().unwrap().index = 0;
    let mut malformed = profile_field(b"T001", "Trains", "unitList", "u001");
    malformed.1.value = Ok(FieldValue::Override(pcx_objects::Value::Str(vec![0xff])));
    for replacement in [
        foreign,
        indexed,
        malformed,
        profile_field(b"T001", "Trains", "abilityList", "u001"),
        profile_field(b"T002", "Requires", "techList", "R001"),
    ] {
        let (mut vm, actor, _) = fixture_with(&[replacement]);
        let h = &mut vm.host().inner;
        let owner = h.executed_unit(actor).unwrap().owner;
        h.set_ai_replacement_count(4, 4).unwrap();
        h.native("KillUnit", &[Value::Handle(actor)]).unwrap();
        let handles = h.inner().handles();
        assert!(h.fill_ai_guard_posts(4).is_err());
        assert_eq!(h.inner().handles(), handles);
        assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 90);
        assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_FOOD_USED"), 3);
        assert_eq!(
            h.ai_unit_count(4, i32::from_be_bytes(*b"u001"), false)
                .unwrap(),
            0
        );
        assert!(h.take_fired_event().is_none());
    }
}

#[test]
fn training_deadline_does_not_drift_with_timer_partition() {
    for divided in [false, true] {
        let (mut vm, actor, _) = fixture();
        let h = &mut vm.host().inner;
        h.set_ai_replacement_count(4, 4).unwrap();
        h.native("KillUnit", &[Value::Handle(actor)]).unwrap();
        h.fill_ai_guard_posts(4).unwrap();
        let steps = if divided { 90 } else { 1 };
        for step in 1..=steps {
            let now = 9. * f64::from(step) / f64::from(steps);
            h.next_timer_expiry(now, &mut 100).unwrap();
            h.advance_unit_activity(now, &mut 65536).unwrap();
        }
        assert_eq!(
            h.ai_unit_count(4, i32::from_be_bytes(*b"u001"), true)
                .unwrap(),
            1
        );
        assert!(h.next_training_completion(10.).is_none());
    }
}

#[test]
fn player_orders_share_a_paid_fifo_with_one_active_food_reservation() {
    let (mut vm, actor, producer) = fixture_with_capacity(
        &[column(
            b"T003",
            SlkId::UnitBalance,
            "goldcost",
            FieldKind::Int,
            "13",
        )],
        8,
    );
    let gold = vm.global("PLAYER_STATE_RESOURCE_GOLD");
    let start = vm.global("EVENT_PLAYER_UNIT_TRAIN_START");
    let finish = vm.global("EVENT_PLAYER_UNIT_TRAIN_FINISH");
    let h = &mut vm.host().inner;
    let owner = h.executed_unit(actor).unwrap().owner;
    let ctx = Arc::clone(h.player_context().unwrap());
    h.admit_upgrade_research(&ctx, crate::upgrade_research::fixture(&ctx.sources.catalog))
        .unwrap();

    h.native(
        "SetPlayerState",
        &[Value::Handle(owner), gold, Value::Int(90)],
    )
    .unwrap();
    let trigger = h.native("CreateTrigger", &[]).unwrap();
    for event in [start, finish] {
        h.native(
            "TriggerRegisterPlayerUnitEvent",
            &[trigger.clone(), Value::Handle(owner), event, Value::Null],
        )
        .unwrap();
    }
    let order = [
        Value::Handle(producer),
        Value::Int(i32::from_be_bytes(*b"u001")),
    ];
    for _ in 0..3 {
        assert_eq!(
            h.native("IssueImmediateOrderById", &order).unwrap(),
            Value::Bool(true)
        );
    }
    assert_eq!(
        h.native("IssueImmediateOrderById", &order).unwrap(),
        Value::Bool(false)
    );
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 51);
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_LUMBER"), 62);
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_FOOD_USED"), 9);
    assert_eq!(h.unit_training_queue(producer).unwrap().len(), 3);
    assert_eq!(
        h.native("GetUnitCurrentOrder", &[Value::Handle(producer)])
            .unwrap(),
        Value::Int(0)
    );
    observe_event(h, producer, None);
    assert_eq!(
        h.native(
            "GetPlayerTechCount",
            &[
                Value::Handle(owner),
                Value::Int(i32::from_be_bytes(*b"u001")),
                Value::Bool(false)
            ]
        )
        .unwrap(),
        Value::Int(1)
    );
    step(&mut vm, 9.);
    let h = &mut vm.host().inner;
    assert_eq!(h.unit_training_queue(producer).unwrap().len(), 2);
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_FOOD_USED"), 12);
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 51);
    let mut finished = 0;
    let mut started = 0;
    while let Some(event) = h.take_fired_event() {
        assert_eq!(event.subject.unit, Some(producer));
        assert_eq!(
            event.subject.trained_type,
            Some(i32::from_be_bytes(*b"u001"))
        );
        if event.subject.trained.is_some() {
            finished += 1;
        } else {
            started += 1;
        }
    }
    assert_eq!((finished, started), (1, 1));
    step(&mut vm, 18.);
    step(&mut vm, 27.);
    let h = &mut vm.host().inner;
    assert_eq!(h.unit_training_queue(producer).unwrap().len(), 0);
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_FOOD_USED"), 15);
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 51);
}

#[test]
fn paid_pending_head_waits_for_food_without_another_money_debit() {
    let (mut vm, actor, producer) = fixture_with_capacity(
        &[column(
            b"T003",
            SlkId::UnitBalance,
            "goldcost",
            FieldKind::Int,
            "13",
        )],
        8,
    );
    let cap = vm.global("PLAYER_STATE_RESOURCE_FOOD_CAP");
    let h = &mut vm.host().inner;
    let owner = h.executed_unit(actor).unwrap().owner;
    let order = [
        Value::Handle(producer),
        Value::Int(i32::from_be_bytes(*b"u001")),
    ];
    for _ in 0..2 {
        assert_eq!(
            h.native("IssueImmediateOrderById", &order).unwrap(),
            Value::Bool(true)
        );
    }
    h.native(
        "SetPlayerState",
        &[Value::Handle(owner), cap.clone(), Value::Int(9)],
    )
    .unwrap();
    step(&mut vm, 9.);
    let h = &mut vm.host().inner;
    assert_eq!(
        h.unit_training_queue(producer).unwrap(),
        vec![(i32::from_be_bytes(*b"u001"), None)]
    );
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_FOOD_USED"), 9);
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 64);
    step(&mut vm, 18.);
    let h = &mut vm.host().inner;
    assert_eq!(h.unit_training_queue(producer).unwrap()[0].1, None);
    h.native(
        "SetPlayerState",
        &[Value::Handle(owner), cap, Value::Int(40)],
    )
    .unwrap();
    step(&mut vm, 19.);
    let h = &mut vm.host().inner;
    assert!(h.unit_training_queue(producer).unwrap()[0].1.is_some());
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_FOOD_USED"), 12);
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 64);
    step(&mut vm, 28.);
    let h = &mut vm.host().inner;
    assert!(h.unit_training_queue(producer).unwrap().is_empty());
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_FOOD_USED"), 12);
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 64);
}

#[test]
fn cancelling_pending_and_active_entries_refunds_once_and_preserves_the_head_rules() {
    let (mut vm, actor, producer) = fixture_with_capacity(
        &[column(
            b"T003",
            SlkId::UnitBalance,
            "goldcost",
            FieldKind::Int,
            "13",
        )],
        8,
    );
    let start = vm.global("EVENT_PLAYER_UNIT_TRAIN_START");
    let cancel = vm.global("EVENT_PLAYER_UNIT_TRAIN_CANCEL");
    let h = &mut vm.host().inner;
    let owner = h.executed_unit(actor).unwrap().owner;
    let trigger = h.native("CreateTrigger", &[]).unwrap();
    for event in [start, cancel] {
        h.native(
            "TriggerRegisterPlayerUnitEvent",
            &[trigger.clone(), Value::Handle(owner), event, Value::Null],
        )
        .unwrap();
    }
    for _ in 0..3 {
        assert_eq!(
            h.native(
                "IssueImmediateOrderById",
                &[
                    Value::Handle(producer),
                    Value::Int(i32::from_be_bytes(*b"u001"))
                ]
            )
            .unwrap(),
            Value::Bool(true)
        );
    }
    observe_event(h, producer, None);
    let original_head = h.unit_training_queue(producer).unwrap()[0];
    assert!(!h.cancel_unit_training(producer, 3).unwrap());
    assert!(h.cancel_unit_training(producer, 2).unwrap());
    assert_eq!(h.unit_training_queue(producer).unwrap()[0], original_head);
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 55);
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_LUMBER"), 64);
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_FOOD_USED"), 9);
    observe_event(h, producer, None);
    step(&mut vm, 2.);
    let h = &mut vm.host().inner;
    assert!(h.cancel_unit_training(producer, 0).unwrap());
    assert_eq!(h.unit_training_queue(producer).unwrap()[0].1, Some(11.));
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 59);
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_LUMBER"), 66);
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_FOOD_USED"), 9);
    let mut events = 0;
    while let Some(event) = h.take_fired_event() {
        assert_eq!(event.subject.unit, Some(producer));
        assert_eq!(
            event.subject.trained_type,
            Some(i32::from_be_bytes(*b"u001"))
        );
        events += 1;
    }
    assert_eq!(events, 2);
    step(&mut vm, 11.);
    let h = &mut vm.host().inner;
    assert!(h.unit_training_queue(producer).unwrap().is_empty());
    assert!(!h.cancel_unit_training(producer, 0).unwrap());
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 59);
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_FOOD_USED"), 9);
}

#[test]
fn producer_death_refunds_each_entry_and_releases_food_without_cancel_events() {
    let (mut vm, actor, producer) = fixture_with_capacity(
        &[column(
            b"T003",
            SlkId::UnitBalance,
            "goldcost",
            FieldKind::Int,
            "13",
        )],
        8,
    );
    let cancel = vm.global("EVENT_PLAYER_UNIT_TRAIN_CANCEL");
    let h = &mut vm.host().inner;
    let owner = h.executed_unit(actor).unwrap().owner;
    let trigger = h.native("CreateTrigger", &[]).unwrap();
    h.native(
        "TriggerRegisterPlayerUnitEvent",
        &[trigger, Value::Handle(owner), cancel, Value::Null],
    )
    .unwrap();
    for _ in 0..3 {
        assert_eq!(
            h.native(
                "IssueImmediateOrderById",
                &[
                    Value::Handle(producer),
                    Value::Int(i32::from_be_bytes(*b"u001"))
                ]
            )
            .unwrap(),
            Value::Bool(true)
        );
    }
    h.native("KillUnit", &[Value::Handle(producer)]).unwrap();
    assert!(h.unit_training_queue(producer).unwrap().is_empty());
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 63);
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_LUMBER"), 68);
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_FOOD_USED"), 3);
    assert!(h.take_fired_event().is_none());
    h.native("KillUnit", &[Value::Handle(producer)]).unwrap();
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 63);
    step(&mut vm, 30.);
    assert_eq!(
        bank(&vm.host().inner, owner, "PLAYER_STATE_RESOURCE_GOLD"),
        63
    );
}

#[test]
fn missing_refund_math_refuses_cancel_and_death_before_world_changes() {
    let (mut vm, actor, producer) = fixture_with_training(
        &[],
        8,
        0.37,
        false,
        super::super::super::activity::rules(),
        false,
        EVENTS,
    );
    let h = &mut vm.host().inner;
    let owner = h.executed_unit(actor).unwrap().owner;
    assert_eq!(
        h.native(
            "IssueImmediateOrderById",
            &[
                Value::Handle(producer),
                Value::Int(i32::from_be_bytes(*b"u001"))
            ]
        )
        .unwrap(),
        Value::Bool(true)
    );
    let queue = h.unit_training_queue(producer).unwrap();
    let life = h.executed_unit(producer).unwrap().vitals.unwrap().life;
    assert!(
        h.cancel_unit_training(producer, 0)
            .unwrap_err()
            .to_string()
            .contains("numeric")
    );
    assert!(
        h.native("KillUnit", &[Value::Handle(producer)])
            .unwrap_err()
            .contains("numeric")
    );
    assert_eq!(h.unit_training_queue(producer).unwrap(), queue);
    assert_eq!(
        h.executed_unit(producer).unwrap().vitals.unwrap().life,
        life
    );
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 49);
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_FOOD_USED"), 9);
}

#[test]
fn cancelling_head_with_blocked_food_leaves_the_paid_successor_pending() {
    let (mut vm, actor, producer) = fixture_with_capacity(
        &[column(
            b"T003",
            SlkId::UnitBalance,
            "goldcost",
            FieldKind::Int,
            "13",
        )],
        8,
    );
    let cap = vm.global("PLAYER_STATE_RESOURCE_FOOD_CAP");
    let h = &mut vm.host().inner;
    let owner = h.executed_unit(actor).unwrap().owner;
    for _ in 0..2 {
        assert_eq!(
            h.native(
                "IssueImmediateOrderById",
                &[
                    Value::Handle(producer),
                    Value::Int(i32::from_be_bytes(*b"u001"))
                ]
            )
            .unwrap(),
            Value::Bool(true)
        );
    }
    h.native(
        "SetPlayerState",
        &[Value::Handle(owner), cap, Value::Int(6)],
    )
    .unwrap();
    assert!(h.cancel_unit_training(producer, 0).unwrap());
    assert_eq!(
        h.unit_training_queue(producer).unwrap(),
        vec![(i32::from_be_bytes(*b"u001"), None)]
    );
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_FOOD_USED"), 6);
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 68);
    step(&mut vm, 12.);
    assert_eq!(
        vm.host().inner.unit_training_queue(producer).unwrap()[0].1,
        None
    );
}

#[test]
fn source_classified_hero_training_refuses_before_payment_or_queue_changes() {
    let (mut vm, actor, producer) =
        fixture_with(&[profile_field(b"T001", "Trains", "unitList", "J001")]);
    let h = &mut vm.host().inner;
    let owner = h.executed_unit(actor).unwrap().owner;
    let error = h
        .native(
            "IssueImmediateOrderById",
            &[
                Value::Handle(producer),
                Value::Int(i32::from_be_bytes(*b"J001")),
            ],
        )
        .unwrap_err();
    assert!(error.contains("hero training"), "{error}");
    assert!(h.unit_training_queue(producer).unwrap().is_empty());
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 90);
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_FOOD_USED"), 6);
}

#[test]
fn a_trained_unit_moves_to_the_producer_rally() {
    let (mut vm, actor, producer) = fixture_with_training(
        &[],
        4,
        0.37,
        true,
        super::super::super::activity::rules_with_setrally(),
        false,
        EVENTS,
    );
    let rally = [48., 16.];
    let h = &mut vm.host().inner;
    assert_eq!(
        h.native(
            "IssuePointOrder",
            &[
                Value::Handle(producer),
                Value::Str("setrally".into()),
                Value::Real(rally[0]),
                Value::Real(rally[1]),
            ],
        )
        .unwrap(),
        Value::Bool(true)
    );
    h.fill_ai_guard_posts(4).unwrap();
    h.set_ai_replacement_count(4, 4).unwrap();
    h.native("KillUnit", &[Value::Handle(actor)]).unwrap();
    h.fill_ai_guard_posts(4).unwrap();
    // Fixture build time is 9. One second later the trainee's route is the rally.
    step(&mut vm, 10.);
    let h = &mut vm.host().inner;
    let unit = h
        .executed_units()
        .find(|(id, record)| *id != actor && record.definition.rawcode == *b"u001")
        .unwrap()
        .0;
    assert_eq!(
        h.executed_unit(unit)
            .unwrap()
            .activity
            .as_ref()
            .unwrap()
            .destination(),
        Some(rally)
    );
    assert_eq!(
        h.executed_unit(producer)
            .unwrap()
            .activity
            .as_ref()
            .unwrap()
            .rally,
        Some(rally)
    );
    // This fixture's guard-post trip has finished by t=47. The explicit rally
    // move settles on the rally instead of continuing to the post.
    step(&mut vm, 47.);
    let h = &mut vm.host().inner;
    assert_eq!(h.executed_unit(unit).unwrap().position.unwrap(), rally);
    assert!(
        !h.executed_unit(unit)
            .unwrap()
            .activity
            .as_ref()
            .unwrap()
            .moving()
    );
}

const CACHE: &str = r#"
type gamecache extends agent
native InitGameCache takes string filename returns gamecache
native StoreUnit takes gamecache cache, string mission, string key, unit u returns boolean
native RestoreUnit takes gamecache cache, string mission, string key, player p, real x, real y, real facing returns unit
"#;

fn empty_ability_list() -> ([u8; 4], ObjectField) {
    (
        *b"uabi",
        super::super::super::ability_field("abilList", "_"),
    )
}

fn admit_fixture_heroes(h: ObjectHost) -> ObjectHost {
    let (rules, _) = super::super::hero_rules();
    let origin = crate::scripts::AssetIdentity {
        source: super::super::super::source().install,
        edition: "fixture".into(),
        version: "fixture".into(),
    };
    let tables = pcx_objects::editor::defaults::DefaultTables::from_bytes(
        pcx_objects::editor::defaults::Identity {
            install: origin.source.clone(),
            edition_version: origin.version.clone(),
        },
        &[("Units\\AbilityMetaData.slk", b"ID;PWXL;N;E\r\nB;Y3;X9\r\nC;X1;Y1;K\"ID\"\r\nC;X2;Y1;K\"field\"\r\nC;X3;Y1;K\"slk\"\r\nC;X4;Y1;K\"index\"\r\nC;X5;Y1;K\"type\"\r\nC;X6;Y1;K\"category\"\r\nC;X7;Y1;K\"repeat\"\r\nC;X8;Y1;K\"appendIndex\"\r\nC;X9;Y1;K\"data\"\r\nC;X1;Y2;K\"Mpx1\"\r\nC;X2;Y2;K\"Buttonpos\"\r\nC;X3;Y2;K\"Profile\"\r\nC;X4;Y2;K\"0\"\r\nC;X5;Y2;K\"int\"\r\nC;X6;Y2;K\"art\"\r\nC;X7;Y2;K\"0\"\r\nC;X8;Y2;K\"0\"\r\nC;X9;Y2;K\"\"\r\nC;X1;Y3;K\"Mpy1\"\r\nC;X2;Y3;K\"Buttonpos\"\r\nC;X3;Y3;K\"Profile\"\r\nC;X4;Y3;K\"1\"\r\nC;X5;Y3;K\"int\"\r\nC;X6;Y3;K\"art\"\r\nC;X7;Y3;K\"0\"\r\nC;X8;Y3;K\"0\"\r\nC;X9;Y3;K\"\"\r\nE\r\n"), ("Units\\AbilityData.slk", b"ID;PWXL;N;E\r\nB;Y3;X2\r\nC;X1;Y1;K\"alias\"\r\nC;X2;K\"race\"\r\nC;X1;Y2;K\"ZYX9\"\r\nC;X2;K\"fixture\"\r\nC;X1;Y3;K\"ZYX8\"\r\nC;X2;K\"other-fixture\"\r\nE\r\n")],
        &[("Units\\HumanAbilityFunc.txt", b"[ZYX9]\nArt=fixture/menu.blp\nButtonpos=3,1\nHotkey=W\nTip=Source menu\nUbertip=Source description\n")],
        pcx_objects::editor::EditorReadLimits {
            max_listed_paths: 3,
            max_asset_bytes: 4 << 10,
            max_aggregate_input_bytes: 4 << 10,
        },
    )
    .unwrap();
    h.with_hero_skills(
        tables,
        origin,
        Default::default(),
        rules,
        crate::playercolor_host::HeroBudget {
            abilities_per_unit: 8,
            overlay_objects: 0,
            modifications_per_ability: 0,
        },
    )
    .unwrap()
}

#[test]
fn a_restored_producer_keeps_its_rally_and_trains_toward_it() {
    let script = format!("{EVENTS}\n{CACHE}");
    let (mut vm, actor, producer) = fixture_with_training(
        &[empty_ability_list()],
        4,
        0.37,
        true,
        super::super::super::activity::rules_with_setrally(),
        true,
        &script,
    );
    let rally = [48., 16.];
    let store = std::sync::Arc::new(crate::game_cache::tests::Memory::default());
    let h = &mut vm.host().inner;
    h.admit_game_caches(
        store,
        crate::game_cache::Budget {
            caches: 4,
            entries: 16,
            text_bytes: 4096,
            storage_bytes: 8192,
            handle_bytes: 256,
        },
    )
    .unwrap();
    let owner = h.executed_unit(producer).unwrap().owner;
    assert_eq!(
        h.native(
            "IssuePointOrder",
            &[
                Value::Handle(producer),
                Value::Str("setrally".into()),
                Value::Real(rally[0]),
                Value::Real(rally[1]),
            ],
        )
        .unwrap(),
        Value::Bool(true)
    );
    let cache = h
        .native("InitGameCache", &[Value::Str("campaign".into())])
        .unwrap();
    assert_eq!(
        h.native(
            "StoreUnit",
            &[
                cache.clone(),
                Value::Str("mission".into()),
                Value::Str("hall".into()),
                Value::Handle(producer),
            ],
        )
        .unwrap(),
        Value::Bool(true)
    );
    h.native("RemoveUnit", &[Value::Handle(producer)]).unwrap();
    let Value::Handle(restored) = h
        .native(
            "RestoreUnit",
            &[
                cache,
                Value::Str("mission".into()),
                Value::Str("hall".into()),
                Value::Handle(owner),
                Value::Real(112.),
                Value::Real(16.),
                Value::Real(0.),
            ],
        )
        .unwrap()
    else {
        panic!("restored producer");
    };
    let activity = h
        .executed_unit(restored)
        .unwrap()
        .activity
        .as_ref()
        .unwrap();
    assert_eq!(activity.rally, Some(rally));
    assert!(!activity.moving());
    assert_eq!(
        h.native("GetUnitCurrentOrder", &[Value::Handle(restored)])
            .unwrap(),
        Value::Int(0)
    );
    h.fill_ai_guard_posts(4).unwrap();
    h.set_ai_replacement_count(4, 4).unwrap();
    h.native("KillUnit", &[Value::Handle(actor)]).unwrap();
    h.fill_ai_guard_posts(4).unwrap();
    step(&mut vm, 10.);
    let h = &mut vm.host().inner;
    let unit = h
        .executed_units()
        .find(|(id, record)| {
            *id != actor && *id != restored && record.definition.rawcode == *b"u001"
        })
        .unwrap()
        .0;
    assert_eq!(
        h.executed_unit(unit)
            .unwrap()
            .activity
            .as_ref()
            .unwrap()
            .destination(),
        Some(rally)
    );
    assert_eq!(
        h.executed_unit(restored)
            .unwrap()
            .activity
            .as_ref()
            .unwrap()
            .rally,
        Some(rally)
    );
}

#[path = "unit_construction_tests.rs"]
mod construction;

struct AiProductionCatalog(Arc<dyn pcx_sim::world::ObjectCatalog + Send + Sync>);
impl pcx_sim::world::ObjectCatalog for AiProductionCatalog {
    fn resolve(&self, code: [u8; 4]) -> Result<Definition, pcx_sim::world::ResolutionProblem> {
        let mut definition = self.0.resolve(code)?;
        if code != *b"b001" {
            definition.fields.get_mut(b"T001").unwrap().value = Ok(FieldValue::Cell("".into()));
            if let Some(field) = definition.fields.get_mut(b"T011") {
                field.value = Ok(FieldValue::Cell("".into()));
            }
        }
        definition.fields.get_mut(b"F001").unwrap().value = Ok(FieldValue::Cell(
            if code == *b"b001" { "1" } else { "0" }.into(),
        ));
        Ok(definition)
    }
}
fn ai_production_fixture() -> (Vm, HandleId, HandleId) {
    ai_production_fixture_with(&[])
}
fn ai_production_fixture_with(overrides: &[([u8; 4], ObjectField)]) -> (Vm, HandleId, HandleId) {
    ai_production_fixture_with_refund(overrides, Some(0.37))
}

fn ai_production_fixture_with_refund(
    overrides: &[([u8; 4], ObjectField)],
    research_rate: Option<f32>,
) -> (Vm, HandleId, HandleId) {
    fixture_with_training_refunds_configured(
        overrides,
        4,
        (
            0.37,
            research_rate,
            Some(crate::training_rules::UpgradePolicy {
                refund_rate: 0.37,
                relative_cost: true,
                damage_penalty: false,
                in_progress_id_change: false,
            }),
        ),
        true,
        super::super::super::activity::rules(),
        false,
        (EVENTS, |mut host| {
            let catalog = host.unit_catalog().unwrap();
            host.construction_test_catalog(Arc::new(AiProductionCatalog(catalog)));
            host
        }),
    )
}

#[test]
fn ai_production_uses_paid_canonical_queue_and_preserves_partial_acceptance() {
    let (mut vm, actor, producer) = ai_production_fixture();
    let start = vm.global("EVENT_PLAYER_UNIT_TRAIN_START");
    let finish = vm.global("EVENT_PLAYER_UNIT_TRAIN_FINISH");
    let h = &mut vm.host().inner;
    let owner = h.executed_unit(actor).unwrap().owner;
    let trigger = h.native("CreateTrigger", &[]).unwrap();
    for event in [start, finish] {
        h.native(
            "TriggerRegisterPlayerUnitEvent",
            &[trigger.clone(), Value::Handle(owner), event, Value::Null],
        )
        .unwrap();
    }
    let kind = i32::from_be_bytes(*b"u001");
    let handles = h.inner().handles();
    assert!(!h.set_ai_produce(4, 3, kind, -1).unwrap());
    assert_eq!(h.inner().handles(), handles);
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 8);
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_LUMBER"), 68);
    assert_eq!(h.ai_unit_count(4, kind, false).unwrap(), 3);
    assert_eq!(h.ai_unit_count(4, kind, true).unwrap(), 1);
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_FOOD_USED"), 9);
    observe_event(h, producer, None);
    step(&mut vm, 9.);
    let h = &mut vm.host().inner;
    let trained = h
        .executed_units()
        .find(|(id, r)| *id != actor && r.definition.rawcode == *b"u001")
        .unwrap()
        .0;
    assert_eq!(h.executed_unit(trained).unwrap().owner, owner);
    // Completion and activation publish two events; both refer to the same producer.
    let mut events = 0;
    while let Some(event) = h.take_fired_event() {
        h.begin_fired_event(&event).unwrap();
        assert_eq!(
            h.native("GetTriggerUnit", &[]).unwrap(),
            Value::Handle(producer)
        );
        h.finish_fired_event();
        events += 1;
    }
    assert_eq!(events, 2);
    assert_eq!(h.ai_unit_count(4, kind, true).unwrap(), 2);
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 8);
}

#[test]
fn ai_production_rejects_invalid_quantity_and_unsupported_requests_without_spending() {
    let (mut vm, actor, _) = ai_production_fixture();
    let h = &mut vm.host().inner;
    let owner = h.executed_unit(actor).unwrap().owner;
    let kind = i32::from_be_bytes(*b"u001");
    for quantity in [-1, 0, 6] {
        assert!(!h.set_ai_produce(4, quantity, kind, -1).unwrap());
    }
    assert!(h.set_ai_produce(4, 1, kind, 0).is_err());
    assert!(
        !h.set_ai_produce(4, 1, i32::from_be_bytes(*b"b001"), -1)
            .unwrap(),
        "a structure with no builder answers false"
    );
    assert!(
        h.set_ai_produce(4, 1, i32::from_be_bytes(*b"J001"), -1)
            .is_err()
    );
    assert!(h.set_ai_produce(3, 1, kind, -1).is_err());
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 90);
    assert!(h.next_training_completion(100.).is_none());
}

#[test]
fn ai_registration_tracks_creation_transfer_and_death() {
    let (mut vm, actor, producer) = ai_production_fixture_with(&[column(
        b"F002",
        SlkId::UnitBalance,
        "type",
        FieldKind::Token,
        "peon",
    )]);
    let h = &mut vm.host().inner;
    let owner = h.executed_unit(actor).unwrap().owner;
    let first = h.town_registration_sequence(actor).unwrap().unwrap();
    let second = h.town_registration_sequence(producer).unwrap().unwrap();
    assert!(first < second);
    assert_eq!(h.ai_town_reference(owner).unwrap(), Some(producer));
    h.native("ShowUnit", &[Value::Handle(producer), Value::Bool(false)])
        .unwrap();
    assert_eq!(h.ai_town_reference(owner).unwrap(), Some(actor));
    h.native("ShowUnit", &[Value::Handle(producer), Value::Bool(true)])
        .unwrap();
    let other = h.native("Player", &[Value::Int(3)]).unwrap();
    let controller = h
        .native("GetPlayerController", &[Value::Handle(owner)])
        .unwrap();
    h.native("SetPlayerController", &[other.clone(), controller])
        .unwrap();
    h.native(
        "SetUnitOwner",
        &[Value::Handle(actor), other, Value::Bool(false)],
    )
    .unwrap();
    let moved = h.town_registration_sequence(actor).unwrap().unwrap();
    assert!(moved > second);
    h.native(
        "SetUnitOwner",
        &[
            Value::Handle(actor),
            Value::Handle(owner),
            Value::Bool(false),
        ],
    )
    .unwrap();
    let returned = h.town_registration_sequence(actor).unwrap().unwrap();
    assert!(returned > moved);
    assert_eq!(h.ai_town_reference(owner).unwrap(), Some(actor));
    h.native("KillUnit", &[Value::Handle(actor)]).unwrap();
    assert_eq!(h.town_registration_sequence(actor).unwrap(), None);
    assert_eq!(h.ai_town_reference(owner).unwrap(), Some(producer));
    h.native("RemoveUnit", &[Value::Handle(producer)]).unwrap();
    assert_eq!(h.town_registration_sequence(producer).unwrap(), None);
    assert_eq!(h.ai_town_reference(owner).unwrap(), None);
}

#[test]
fn ai_town_reference_refuses_unqualified_structure_fallback() {
    let (mut vm, actor, producer) = ai_production_fixture_with(&[column(
        b"F001",
        SlkId::UnitBalance,
        "isbldg",
        FieldKind::Bool,
        "1",
    )]);
    let h = &mut vm.host().inner;
    let owner = h.executed_unit(actor).unwrap().owner;
    let error = h.ai_town_reference(owner).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("town structure root-ability state")
    );
    h.fixture_gathering_class(actor, "peon");
    assert_eq!(h.ai_town_reference(owner).unwrap(), Some(actor));
    h.native("ShowUnit", &[Value::Handle(actor), Value::Bool(false)])
        .unwrap();
    assert!(h.ai_town_reference(owner).is_err());
    h.native("ShowUnit", &[Value::Handle(actor), Value::Bool(true)])
        .unwrap();
    h.fixture_gathering_class(producer, "peon");
    assert_eq!(h.ai_town_reference(owner).unwrap(), Some(producer));
    h.native("ShowUnit", &[Value::Handle(producer), Value::Bool(false)])
        .unwrap();
    assert_eq!(h.ai_town_reference(owner).unwrap(), Some(actor));
    h.native("ShowUnit", &[Value::Handle(actor), Value::Bool(false)])
        .unwrap();
    assert_eq!(h.ai_town_reference(owner).unwrap(), None);
    h.native("ShowUnit", &[Value::Handle(producer), Value::Bool(true)])
        .unwrap();
    assert_eq!(h.ai_town_reference(owner).unwrap(), Some(producer));
}

#[test]
fn ai_production_skips_paused_dead_and_foreign_producers() {
    let (mut vm, actor, producer) = ai_production_fixture();
    let h = &mut vm.host().inner;
    let owner = h.executed_unit(actor).unwrap().owner;
    let kind = i32::from_be_bytes(*b"u001");
    h.native("PauseUnit", &[Value::Handle(producer), Value::Bool(true)])
        .unwrap();
    assert!(!h.set_ai_produce(4, 1, kind, -1).unwrap());
    h.native("PauseUnit", &[Value::Handle(producer), Value::Bool(false)])
        .unwrap();
    let other = h.native("Player", &[Value::Int(3)]).unwrap();
    let controller = h
        .native("GetPlayerController", &[Value::Handle(owner)])
        .unwrap();
    h.native("SetPlayerController", &[other.clone(), controller])
        .unwrap();
    h.native(
        "SetUnitOwner",
        &[Value::Handle(producer), other, Value::Bool(false)],
    )
    .unwrap();
    assert!(!h.set_ai_produce(4, 1, kind, -1).unwrap());
    h.native(
        "SetUnitOwner",
        &[
            Value::Handle(producer),
            Value::Handle(owner),
            Value::Bool(false),
        ],
    )
    .unwrap();
    h.native("KillUnit", &[Value::Handle(producer)]).unwrap();
    assert!(!h.set_ai_produce(4, 1, kind, -1).unwrap());
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 90);
}

#[test]
fn ai_production_full_queue_preserves_accepted_prefix_and_tech_food_refusals() {
    let (mut vm, actor, _) = ai_production_fixture_with(&[column(
        b"T003",
        SlkId::UnitBalance,
        "goldcost",
        FieldKind::Int,
        "10",
    )]);
    let food = vm.global("PLAYER_STATE_RESOURCE_FOOD_CAP");
    let gold = vm.global("PLAYER_STATE_RESOURCE_GOLD");
    let h = &mut vm.host().inner;
    let owner = h.executed_unit(actor).unwrap().owner;
    let kind = i32::from_be_bytes(*b"u001");
    h.native(
        "SetPlayerTechMaxAllowed",
        &[Value::Handle(owner), Value::Int(kind), Value::Int(0)],
    )
    .unwrap();
    assert!(!h.set_ai_produce(4, 1, kind, -1).unwrap());
    h.native(
        "SetPlayerTechMaxAllowed",
        &[Value::Handle(owner), Value::Int(kind), Value::Int(9)],
    )
    .unwrap();
    h.native(
        "SetPlayerState",
        &[Value::Handle(owner), food.clone(), Value::Int(6)],
    )
    .unwrap();
    assert!(!h.set_ai_produce(4, 1, kind, -1).unwrap());
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 90);
    h.native(
        "SetPlayerState",
        &[Value::Handle(owner), food, Value::Int(40)],
    )
    .unwrap();
    h.native(
        "SetPlayerState",
        &[Value::Handle(owner), gold, Value::Int(1000)],
    )
    .unwrap();
    assert!(!h.set_ai_produce(4, 4, kind, -1).unwrap());
    assert_eq!(h.ai_unit_count(4, kind, false).unwrap(), 4);
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 70);
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_FOOD_USED"), 9);
}

#[test]
fn intermediate_optional_routing_cannot_starve_later_guard_training_projection() {
    let run = |mandatory_first| {
        let (mut vm, actor, producer) = fixture();
        let start = vm.global("EVENT_PLAYER_UNIT_TRAIN_START");
        let finish = vm.global("EVENT_PLAYER_UNIT_TRAIN_FINISH");
        let host = &mut vm.host().inner;
        let owner = host.executed_unit(actor).unwrap().owner;
        let trigger = host.native("CreateTrigger", &[]).unwrap();
        for event in [start, finish] {
            host.native(
                "TriggerRegisterPlayerUnitEvent",
                &[trigger.clone(), Value::Handle(owner), event, Value::Null],
            )
            .unwrap();
        }
        host.set_ai_replacement_count(4, 4).unwrap();
        host.native(
            "IssuePointOrder",
            &[
                Value::Handle(producer),
                Value::Str("gamma".into()),
                Value::Real(16.),
                Value::Real(16.),
            ],
        )
        .unwrap();
        host.native(
            "CreateUnit",
            &[
                Value::Handle(owner),
                Value::Int(i32::from_be_bytes(*b"d001")),
                Value::Real(80.),
                Value::Real(16.),
                Value::Real(0.),
            ],
        )
        .unwrap();
        host.next_timer_expiry(10., &mut 1000).unwrap();
        let mut work = 128;
        if mandatory_first {
            host.advance_unit_activity_mandatory(10., &mut work)
                .unwrap();
            assert!(work > 0, "intermediate optional search must wait");
        } else {
            host.advance_unit_activity(10., &mut work).unwrap();
            assert_eq!(
                work, 0,
                "the previous schedule spends the shared allowance early"
            );
        }
        let after_first = work;
        // The intervening AI wake removes a post occupant and enqueues actual paid
        // guard replacement training; no constructor or ready-made replacement.
        host.native("KillUnit", &[Value::Handle(actor)]).unwrap();
        host.fill_ai_guard_posts(4).unwrap();
        let paid = [
            bank(host, owner, "PLAYER_STATE_RESOURCE_GOLD"),
            bank(host, owner, "PLAYER_STATE_RESOURCE_LUMBER"),
        ];
        assert_eq!(paid, [49, 74]);
        observe_event(host, producer, None);
        host.next_timer_expiry(10.125, &mut 1000).unwrap();
        let later = host.advance_unit_activity_mandatory(10.125, &mut work);
        if !mandatory_first {
            assert!(
                later
                    .unwrap_err()
                    .to_string()
                    .contains("training work budget")
            );
            return (after_first, work, None);
        }
        later.unwrap();
        assert_eq!(host.unit_training_queue(producer).unwrap().len(), 1);
        let before_optional = work;
        host.flush_unit_activity_routes(10.125, &mut work).unwrap();
        assert!(work <= before_optional);
        let after_optional = work;
        host.flush_unit_activity_routes(10.125, &mut work).unwrap();
        assert_eq!(work, after_optional, "deferred witnesses are consumed once");
        host.fill_ai_guard_posts(4).unwrap();
        assert_eq!(
            [
                bank(host, owner, "PLAYER_STATE_RESOURCE_GOLD"),
                bank(host, owner, "PLAYER_STATE_RESOURCE_LUMBER")
            ],
            paid
        );
        step(&mut vm, 19.);
        let host = &mut vm.host().inner;
        let unit = host
            .executed_units()
            .find_map(|(unit, record)| {
                (unit != actor && record.definition.rawcode == *b"u001").then_some(unit)
            })
            .expect("canonical training creates the replacement");
        assert!(host.unit_training_queue(producer).unwrap().is_empty());
        assert_eq!(
            [
                bank(host, owner, "PLAYER_STATE_RESOURCE_GOLD"),
                bank(host, owner, "PLAYER_STATE_RESOURCE_LUMBER")
            ],
            paid
        );
        observe_event(host, producer, Some(unit));
        assert!(
            host.take_fired_event().is_none(),
            "START and FINISH each occur once"
        );
        (
            after_first,
            after_optional,
            host.executed_unit(unit).unwrap().position,
        )
    };
    run(false);
    assert_eq!(
        run(true),
        run(true),
        "shared work, paid completion and placement are deterministic"
    );
}

#[test]
fn mandatory_training_still_refuses_a_genuinely_undersized_shared_allowance() {
    let (mut vm, actor, producer) = fixture();
    let host = &mut vm.host().inner;
    let owner = host.executed_unit(actor).unwrap().owner;
    host.set_ai_replacement_count(4, 4).unwrap();
    host.native("KillUnit", &[Value::Handle(actor)]).unwrap();
    host.fill_ai_guard_posts(4).unwrap();
    let queue = host.unit_training_queue(producer).unwrap();
    let handles = host.inner().handles();
    host.next_timer_expiry(1., &mut 1000).unwrap();
    let error = host
        .advance_unit_activity_mandatory(1., &mut 0)
        .unwrap_err();
    assert!(error.to_string().contains("training work budget"));
    assert_eq!(host.unit_training_queue(producer).unwrap(), queue);
    assert_eq!(host.inner().handles(), handles);
    assert_eq!(bank(host, owner, "PLAYER_STATE_RESOURCE_GOLD"), 49);
    assert_eq!(bank(host, owner, "PLAYER_STATE_RESOURCE_LUMBER"), 74);
}

#[test]
fn deferred_route_witness_does_not_override_an_intervening_manual_stop() {
    let (mut vm, actor, producer) = fixture();
    let host = &mut vm.host().inner;
    let owner = host.executed_unit(actor).unwrap().owner;
    host.native(
        "IssuePointOrder",
        &[
            Value::Handle(producer),
            Value::Str("gamma".into()),
            Value::Real(16.),
            Value::Real(16.),
        ],
    )
    .unwrap();
    host.native(
        "CreateUnit",
        &[
            Value::Handle(owner),
            Value::Int(i32::from_be_bytes(*b"d001")),
            Value::Real(80.),
            Value::Real(16.),
            Value::Real(0.),
        ],
    )
    .unwrap();
    host.next_timer_expiry(10., &mut 1000).unwrap();
    let mut work = 128;
    host.advance_unit_activity_mandatory(10., &mut work)
        .unwrap();
    assert_eq!(
        host.native(
            "IssueImmediateOrderById",
            &[Value::Handle(producer), Value::Int(744)]
        )
        .unwrap(),
        Value::Bool(true)
    );
    let before = work;
    host.flush_unit_activity_routes(10., &mut work).unwrap();
    assert_eq!(
        work, before,
        "stale motion witness must not start another search"
    );
    assert_eq!(
        host.native("GetUnitCurrentOrder", &[Value::Handle(producer)])
            .unwrap(),
        Value::Int(0)
    );
    assert!(
        !host
            .executed_unit(producer)
            .unwrap()
            .activity
            .as_ref()
            .unwrap()
            .moving()
    );
    assert_eq!(bank(host, owner, "PLAYER_STATE_RESOURCE_GOLD"), 90);
}

#[test]
fn repeated_subwake_witnesses_are_bounded_and_a_later_fault_discards_them() {
    let (mut vm, actor, producer) = fixture();
    let host = &mut vm.host().inner;
    let owner = host.executed_unit(actor).unwrap().owner;
    host.native(
        "IssuePointOrder",
        &[
            Value::Handle(producer),
            Value::Str("gamma".into()),
            Value::Real(16.),
            Value::Real(16.),
        ],
    )
    .unwrap();
    host.native(
        "CreateUnit",
        &[
            Value::Handle(owner),
            Value::Int(i32::from_be_bytes(*b"d001")),
            Value::Real(80.),
            Value::Real(16.),
            Value::Real(0.),
        ],
    )
    .unwrap();
    let mut work = 128;
    for tick in 80..=88 {
        let now = f64::from(tick) / 8.;
        host.next_timer_expiry(now, &mut 1000).unwrap();
        host.advance_unit_activity_mandatory(now, &mut work)
            .unwrap();
        assert_eq!(
            host.deferred_unit_activity_route_count(),
            1,
            "repeated queued units replace their witness rather than accumulate"
        );
        assert!(host.deferred_unit_activity_route_count() <= host.inner().handles());
    }
    host.set_ai_replacement_count(4, 4).unwrap();
    host.native("KillUnit", &[Value::Handle(actor)]).unwrap();
    host.fill_ai_guard_posts(4).unwrap();
    let queue = host.unit_training_queue(producer).unwrap();
    host.next_timer_expiry(11.125, &mut 1000).unwrap();
    assert!(
        host.advance_unit_activity_mandatory(11.125, &mut 0)
            .unwrap_err()
            .to_string()
            .contains("training work budget")
    );
    assert_eq!(
        host.deferred_unit_activity_route_count(),
        0,
        "failed projection must not leave optional work for a later retry"
    );
    assert_eq!(
        host.unit_training_queue(producer).unwrap(),
        queue,
        "cleanup discards witnesses, not committed training effects"
    );
    assert_eq!(bank(host, owner, "PLAYER_STATE_RESOURCE_GOLD"), 49);
}

#[test]
fn guard_posts_fill_with_the_contexts_initial_replacement_limit_when_no_script_sets_one() {
    let (mut vm, actor, _) = fixture_with(&[
        profile_field(b"T002", "Requires", "techList", "d001"),
        requirement_amount("2"),
    ]);
    let h = &mut vm.host().inner;
    let owner = h.executed_unit(actor).unwrap().owner;
    let ctx = Arc::clone(h.player_context().unwrap());
    h.admit_upgrade_research(&ctx, crate::upgrade_research::fixture(&ctx.sources.catalog))
        .unwrap();
    assert_eq!(h.campaign_replacement_count(owner).unwrap(), None);
    assert_eq!(h.campaign_mode_policy().unwrap().default_replacement, 5);
    h.native("KillUnit", &[Value::Handle(actor)]).unwrap();
    // No `SetReplacementCount` ran: the policy's initializer value bounds the fill, no refusal.
    h.fill_ai_guard_posts(4).unwrap();
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 90);
}

const RESEARCHED: [u8; 4] = *b"R001";
const GATED: [u8; 4] = *b"R002";

/// `R001` has two levels (gold 50 + 25 n, lumber 20 + 10 n, seconds 7 + 3 n) and needs a
/// `u001` for level 2; `R002` needs a `d001` nobody owns. Only `b001` researches them.
fn research_fixture() -> (Vm, HandleId, HandleId) {
    research_fixture_with_refund(Some(0.61))
}

fn research_fixture_with_refund(rate: Option<f32>) -> (Vm, HandleId, HandleId) {
    let (mut vm, actor, producer) = ai_production_fixture_with_refund(
        &[profile_field(
            b"T011",
            "Researches",
            "upgradeList",
            "R001,R002",
        )],
        rate,
    );
    step(&mut vm, 1.);
    let h = &mut vm.host().inner;
    let ctx = Arc::clone(h.player_context().unwrap());
    let rules = crate::upgrade_research::fixture_with_research(
        &ctx.sources.catalog,
        vec![
            (
                i32::from_be_bytes(RESEARCHED),
                2,
                [50, 25, 20, 10, 7, 3],
                vec![vec![], vec![*b"u001"]],
            ),
            (
                i32::from_be_bytes(GATED),
                1,
                [5, 0, 5, 0, 4, 0],
                vec![vec![*b"d001"]],
            ),
        ],
    );
    h.admit_upgrade_research(&ctx, rules).unwrap();
    (vm, actor, producer)
}

fn tech_level(h: &mut ObjectHost, owner: HandleId, upgrade: [u8; 4]) -> i32 {
    match h
        .native(
            "GetPlayerTechCount",
            &[
                Value::Handle(owner),
                Value::Int(i32::from_be_bytes(upgrade)),
                Value::Bool(true),
            ],
        )
        .unwrap()
    {
        Value::Int(level) => level,
        other => panic!("{other:?}"),
    }
}

fn fund(vm: &mut Vm, owner: HandleId, gold: i32, lumber: i32) {
    for (state, value) in [
        ("PLAYER_STATE_RESOURCE_GOLD", gold),
        ("PLAYER_STATE_RESOURCE_LUMBER", lumber),
    ] {
        let state = vm.global(state);
        vm.host()
            .inner
            .native(
                "SetPlayerState",
                &[Value::Handle(owner), state, Value::Int(value)],
            )
            .unwrap();
    }
}

#[test]
fn ai_research_pays_the_level_cost_runs_the_level_time_and_raises_the_level() {
    let (mut vm, actor, producer) = research_fixture();
    let owner = vm.host().inner.executed_unit(actor).unwrap().owner;
    fund(&mut vm, owner, 100, 100);
    let h = &mut vm.host().inner;
    let upgrade = i32::from_be_bytes(RESEARCHED);
    assert_eq!(h.ai_upgrade_level(owner, upgrade).unwrap(), 0);
    assert_eq!(h.ai_upgrade_cost(owner, upgrade, false).unwrap(), 50);
    assert_eq!(h.ai_upgrade_cost(owner, upgrade, true).unwrap(), 20);
    h.set_ai_upgrade(4, upgrade).unwrap();
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 50);
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_LUMBER"), 80);
    // Queued or running research counts as a level for the AI, and prices the next one.
    assert_eq!(h.ai_upgrade_level(owner, upgrade).unwrap(), 1);
    assert_eq!(h.ai_upgrade_cost(owner, upgrade, false).unwrap(), 75);
    assert_eq!(h.ai_upgrade_cost(owner, upgrade, true).unwrap(), 30);
    assert_eq!(tech_level(h, owner, RESEARCHED), 0);
    assert_eq!(h.unit_training_queue(producer).unwrap().len(), 1);
    assert!(h.set_ai_upgrade(4, upgrade).is_err(), "already running");
    step(&mut vm, 1. + 6.);
    let h = &mut vm.host().inner;
    assert_eq!(tech_level(h, owner, RESEARCHED), 0, "7 s of research");
    step(&mut vm, 1. + 7.5);
    let h = &mut vm.host().inner;
    assert_eq!(tech_level(h, owner, RESEARCHED), 1);
    assert_eq!(h.ai_upgrade_level(owner, upgrade).unwrap(), 1);
    assert!(h.unit_training_queue(producer).unwrap().is_empty());
    fund(&mut vm, owner, 100, 100);
    let h = &mut vm.host().inner;
    h.set_ai_upgrade(4, upgrade).unwrap();
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 25);
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_LUMBER"), 70);
    step(&mut vm, 1. + 7.5 + 10.5);
    let h = &mut vm.host().inner;
    assert_eq!(tech_level(h, owner, RESEARCHED), 2, "10 s for level 2");
    assert!(
        h.set_ai_upgrade(4, upgrade).is_err(),
        "a level beyond the upgrade's levels is refused loudly"
    );
}

#[test]
fn ai_research_waits_for_funds_requirements_a_researcher_and_an_idle_queue() {
    let (mut vm, actor, producer) = research_fixture();
    let owner = vm.host().inner.executed_unit(actor).unwrap().owner;
    let upgrade = i32::from_be_bytes(RESEARCHED);
    fund(&mut vm, owner, 49, 80);
    let h = &mut vm.host().inner;
    h.set_ai_upgrade(4, upgrade).unwrap();
    assert!(h.unit_training_queue(producer).unwrap().is_empty(), "gold");
    fund(&mut vm, owner, 90, 19);
    let h = &mut vm.host().inner;
    h.set_ai_upgrade(4, upgrade).unwrap();
    assert!(
        h.unit_training_queue(producer).unwrap().is_empty(),
        "lumber"
    );
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 90);
    fund(&mut vm, owner, 90, 80);
    let h = &mut vm.host().inner;
    h.set_ai_upgrade(4, i32::from_be_bytes(GATED)).unwrap();
    assert!(
        h.unit_training_queue(producer).unwrap().is_empty(),
        "requires d001"
    );
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 90);
    // A queued unit keeps the building busy.
    assert!(
        h.set_ai_produce(4, 1, i32::from_be_bytes(*b"u001"), -1)
            .unwrap()
    );
    let gold = bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD");
    h.set_ai_upgrade(4, upgrade).unwrap();
    assert_eq!(h.unit_training_queue(producer).unwrap().len(), 1);
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), gold);
    // An upgrade no building lists, and one the rules do not know.
    assert!(h.set_ai_upgrade(4, i32::from_be_bytes(*b"R009")).is_err());
    assert!(h.set_ai_upgrade(3, upgrade).is_err(), "inactive player");
}

#[test]
fn research_cancel_and_death_use_the_research_rate_once_without_awarding_a_level() {
    for death in [false, true] {
        let (mut vm, actor, producer) = research_fixture();
        let owner = vm.host().inner.executed_unit(actor).unwrap().owner;
        fund(&mut vm, owner, 100, 100);
        let h = &mut vm.host().inner;
        let upgrade = i32::from_be_bytes(RESEARCHED);
        h.set_ai_upgrade(4, upgrade).unwrap();
        let details = h.unit_training_details(producer).unwrap();
        assert_eq!(details[0].refund_gold, 30);
        assert_eq!(details[0].refund_lumber, 12);
        if death {
            h.native("KillUnit", &[Value::Handle(producer)]).unwrap();
        } else {
            assert!(h.cancel_unit_training(producer, 0).unwrap());
        }
        assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 80);
        assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_LUMBER"), 92);
        assert!(h.unit_training_queue(producer).unwrap().is_empty());
        assert_eq!(h.ai_upgrade_level(owner, upgrade).unwrap(), 0);
        if death {
            h.native("KillUnit", &[Value::Handle(producer)]).unwrap();
        } else {
            assert!(!h.cancel_unit_training(producer, 0).unwrap());
        }
        assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 80);
        step(&mut vm, 20.);
        assert_eq!(tech_level(&mut vm.host().inner, owner, RESEARCHED), 0);
    }
}

#[test]
fn research_refund_uses_the_paid_level_price_after_an_earlier_level_completes() {
    let (mut vm, actor, producer) = research_fixture();
    let owner = vm.host().inner.executed_unit(actor).unwrap().owner;
    fund(&mut vm, owner, 100, 100);
    vm.host()
        .inner
        .set_ai_upgrade(4, i32::from_be_bytes(RESEARCHED))
        .unwrap();
    step(&mut vm, 9.);
    assert_eq!(tech_level(&mut vm.host().inner, owner, RESEARCHED), 1);
    fund(&mut vm, owner, 100, 100);
    let h = &mut vm.host().inner;
    h.set_ai_upgrade(4, i32::from_be_bytes(RESEARCHED)).unwrap();
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 25);
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_LUMBER"), 70);
    assert!(h.cancel_unit_training(producer, 0).unwrap());
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 70);
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_LUMBER"), 88);
    assert_eq!(tech_level(h, owner, RESEARCHED), 1);
}

#[test]
fn missing_research_refund_refuses_cancel_and_death_before_mutation() {
    let (mut vm, actor, producer) = research_fixture_with_refund(None);
    let owner = vm.host().inner.executed_unit(actor).unwrap().owner;
    fund(&mut vm, owner, 100, 100);
    let h = &mut vm.host().inner;
    h.set_ai_upgrade(4, i32::from_be_bytes(RESEARCHED)).unwrap();
    let queue = h.unit_training_queue(producer).unwrap();
    let life = h.executed_unit(producer).unwrap().vitals.unwrap().life;
    assert!(
        h.cancel_unit_training(producer, 0)
            .unwrap_err()
            .to_string()
            .contains("ResearchRefundRate")
    );
    assert!(
        h.native("KillUnit", &[Value::Handle(producer)])
            .unwrap_err()
            .contains("ResearchRefundRate")
    );
    assert_eq!(h.unit_training_queue(producer).unwrap(), queue);
    assert_eq!(
        h.executed_unit(producer).unwrap().vitals.unwrap().life,
        life
    );
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 50);
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_LUMBER"), 80);
    step(&mut vm, 9.);
    assert_eq!(tech_level(&mut vm.host().inner, owner, RESEARCHED), 1);
}

/// The second fixture gives every unit a `Builds` list with `b001`.
#[test]
fn ai_structure_requests_answer_false_without_a_builder_and_refuse_missing_placement_data() {
    let structure = i32::from_be_bytes(*b"b001");
    let (mut vm, actor, producer) = ai_production_fixture();
    let h = &mut vm.host().inner;
    let owner = h.executed_unit(actor).unwrap().owner;
    assert!(!h.set_ai_produce(4, 1, structure, -1).unwrap());
    assert!(!h.set_ai_produce(4, 3, structure, -1).unwrap());
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 90);
    assert!(h.unit_training_queue(producer).unwrap().is_empty());

    let (mut vm, actor, _) =
        ai_production_fixture_with(&[profile_field(b"T012", "Builds", "unitList", "b001")]);
    let h = &mut vm.host().inner;
    let owner = h.executed_unit(actor).unwrap().owner;
    let error = h.set_ai_produce(4, 1, structure, -1).unwrap_err();
    assert!(
        error.to_string().contains("AI placement buffType: Missing"),
        "{error}"
    );
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 90);
    // No builder: an idle unit whose Upgrade list names the kind pays the target
    // and becomes that kind when `bldtm` elapses (exe `0xac3070`).
    let (mut vm, actor, _) =
        ai_production_fixture_with(&[profile_field(b"T009", "Upgrade", "unitList", "b001")]);
    let owner = vm.host().inner.executed_unit(actor).unwrap().owner;
    assert!(vm.host().inner.set_ai_produce(4, 1, structure, -1).unwrap());
    assert_eq!(
        bank(&vm.host().inner, owner, "PLAYER_STATE_RESOURCE_GOLD"),
        49
    );
    assert_eq!(
        bank(&vm.host().inner, owner, "PLAYER_STATE_RESOURCE_LUMBER"),
        74
    );
    let ids: Vec<_> = vm.host().inner.executed_units().map(|(id, _)| id).collect();
    let queued: Vec<_> = ids
        .into_iter()
        .filter(|id| !vm.host().inner.unit_training_queue(*id).unwrap().is_empty())
        .collect();
    assert_eq!(queued.len(), 1);
    let upgraded = queued[0];
    let revision = vm
        .host()
        .inner
        .executed_unit(upgraded)
        .unwrap()
        .definition_revision;
    step(&mut vm, 9.);
    let h = &mut vm.host().inner;
    assert!(h.unit_training_queue(upgraded).unwrap().is_empty());
    assert_eq!(
        h.executed_unit(upgraded).unwrap().definition.rawcode,
        *b"b001"
    );
    assert!(h.executed_unit(upgraded).unwrap().definition_revision > revision);
    let (mut vm, actor, _) =
        ai_production_fixture_with(&[profile_field(b"T012", "Builds", "unitList", "b001")]);
    let h = &mut vm.host().inner;
    let _ = actor;
    // Dead units are not builders.
    for unit in h.executed_units().map(|(id, _)| id).collect::<Vec<_>>() {
        h.native("KillUnit", &[Value::Handle(unit)]).unwrap();
    }
    assert!(!h.set_ai_produce(4, 1, structure, -1).unwrap());
}

fn player_count(h: &mut ObjectHost, name: &str, owner: HandleId, incomplete: bool) -> i32 {
    let Value::Int(count) = h
        .native(name, &[Value::Handle(owner), Value::Bool(incomplete)])
        .unwrap()
    else {
        panic!("{name} returns an integer")
    };
    count
}

/// Counts as `(completed, with incomplete)` for the unit and structure natives while three
/// `u001` slots are queued, one finishes, and the actor dies. `isbldg` is 0 for every type of
/// the fixture catalog, so the actor, the producer and the queued type are all units.
fn queued_counts() -> Vec<[(i32, i32); 2]> {
    let (mut vm, actor, producer) = fixture_with_capacity(
        &[
            column(b"F001", SlkId::UnitBalance, "isbldg", FieldKind::Bool, "0"),
            column(
                b"T003",
                SlkId::UnitBalance,
                "goldcost",
                FieldKind::Int,
                "13",
            ),
        ],
        8,
    );
    let h = &mut vm.host().inner;
    let owner = h.executed_unit(actor).unwrap().owner;
    let ctx = Arc::clone(h.player_context().unwrap());
    h.admit_upgrade_research(&ctx, crate::upgrade_research::fixture(&ctx.sources.catalog))
        .unwrap();
    let observe = |h: &mut ObjectHost| {
        ["GetPlayerUnitCount", "GetPlayerStructureCount"].map(|n| {
            (
                player_count(h, n, owner, false),
                player_count(h, n, owner, true),
            )
        })
    };
    let mut seen = vec![observe(h)];
    let order = [
        Value::Handle(producer),
        Value::Int(i32::from_be_bytes(*b"u001")),
    ];
    for _ in 0..3 {
        assert_eq!(
            h.native("IssueImmediateOrderById", &order).unwrap(),
            Value::Bool(true)
        );
    }
    seen.push(observe(h));
    step(&mut vm, 9.);
    let h = &mut vm.host().inner;
    seen.push(observe(h));
    h.native("KillUnit", &[Value::Handle(actor)]).unwrap();
    seen.push(observe(h));
    assert_eq!(
        h.native("GetPlayerUnitCount", &[Value::Null, Value::Bool(true)])
            .unwrap(),
        Value::Int(0)
    );
    assert!(
        h.native(
            "GetPlayerUnitCount",
            &[Value::Handle(actor), Value::Bool(true)]
        )
        .is_err()
    );
    assert!(
        h.native("GetPlayerUnitCount", &[Value::Handle(owner), Value::Int(1)])
            .is_err()
    );
    seen
}

#[test]
fn queued_slots_are_incomplete_units_until_they_finish() {
    // Actor and producer are units; every queued slot adds one incomplete unit.
    assert_eq!(
        queued_counts(),
        [
            [(2, 2), (0, 0)],
            [(2, 5), (0, 0)],
            [(3, 5), (0, 0)],
            [(2, 4), (0, 0)]
        ]
    );
}

struct UpgradeCatalog(Arc<dyn pcx_sim::world::ObjectCatalog + Send + Sync>);
impl pcx_sim::world::ObjectCatalog for UpgradeCatalog {
    fn resolve(&self, code: [u8; 4]) -> Result<Definition, pcx_sim::world::ResolutionProblem> {
        let mut definition = self.0.resolve(code)?;
        definition.fields.get_mut(b"T009").unwrap().value = Ok(FieldValue::Cell(
            if code == *b"b001" { "d001" } else { "" }.into(),
        ));
        if code == *b"b001" || code == *b"d001" {
            definition.fields.get_mut(b"F001").unwrap().value = Ok(FieldValue::Cell("1".into()));
            let (id, field) = column(b"L009", SlkId::UnitBalance, "level", FieldKind::Int, "0");
            definition.fields.insert(id, field);
            for (id, value) in [
                (b"T003", if code == *b"b001" { "31" } else { "74" }),
                (b"T004", if code == *b"b001" { "7" } else { "23" }),
            ] {
                definition.fields.get_mut(id).unwrap().value = Ok(FieldValue::Cell(value.into()));
            }
        }
        Ok(definition)
    }
}

fn upgrade_fixture(
    policy: Option<crate::training_rules::UpgradePolicy>,
) -> (Vm, HandleId, HandleId) {
    upgrade_fixture_configured(policy, |host| host)
}

fn upgrade_fixture_configured(
    policy: Option<crate::training_rules::UpgradePolicy>,
    configure: impl FnOnce(ObjectHost) -> ObjectHost,
) -> (Vm, HandleId, HandleId) {
    fixture_with_training_refunds_configured(
        &[profile_field(b"T009", "Upgrade", "unitList", "")],
        4,
        (0.37, Some(0.61), policy),
        true,
        super::super::super::activity::rules(),
        false,
        (EVENTS, |mut host| {
            let catalog = host.unit_catalog().unwrap();
            host.construction_test_catalog(Arc::new(UpgradeCatalog(catalog)));
            configure(host)
        }),
    )
}

#[test]
fn structure_upgrade_source_cost_mode_and_rate_survive_pause_cancel_and_death_once() {
    for relative_cost in [false, true] {
        for death in [false, true] {
            let policy = crate::training_rules::UpgradePolicy {
                refund_rate: 0.23,
                relative_cost,
                damage_penalty: false,
                in_progress_id_change: false,
            };
            let (mut vm, actor, producer) = upgrade_fixture(Some(policy));
            let owner = vm.host().inner.executed_unit(actor).unwrap().owner;
            fund(&mut vm, owner, 100, 100);
            let h = &mut vm.host().inner;
            assert!(
                h.set_ai_produce(4, 1, i32::from_be_bytes(*b"d001"), -1)
                    .unwrap()
            );
            let (gold, lumber, refund_gold, refund_lumber) = if relative_cost {
                (74, 23, 17, 5)
            } else {
                (43, 16, 9, 3)
            };
            assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 100 - gold);
            assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_LUMBER"), 100 - lumber);
            let detail = h.unit_training_details(producer).unwrap();
            assert_eq!((detail[0].gold, detail[0].lumber), (gold, lumber));
            assert_eq!(
                (detail[0].refund_gold, detail[0].refund_lumber),
                (refund_gold, refund_lumber)
            );
            step(&mut vm, 2.);
            let life_state = vm.global("UNIT_STATE_LIFE");
            let h = &mut vm.host().inner;
            assert_eq!(
                h.executed_unit(producer).unwrap().definition.rawcode,
                *b"b001"
            );
            let life = h.executed_unit(producer).unwrap().vitals.unwrap().life;
            h.native(
                "SetUnitState",
                &[Value::Handle(producer), life_state, Value::Real(life * 0.5)],
            )
            .unwrap();
            h.native("PauseUnit", &[Value::Handle(producer), Value::Bool(true)])
                .unwrap();
            if death {
                h.native("KillUnit", &[Value::Handle(producer)]).unwrap();
                h.native("KillUnit", &[Value::Handle(producer)]).unwrap();
            } else {
                assert!(h.cancel_unit_training(producer, 0).unwrap());
                assert!(!h.cancel_unit_training(producer, 0).unwrap());
            }
            assert_eq!(
                bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"),
                100 - gold + if death { 0 } else { refund_gold }
            );
            assert_eq!(
                bank(h, owner, "PLAYER_STATE_RESOURCE_LUMBER"),
                100 - lumber + if death { 0 } else { refund_lumber }
            );
            assert!(h.unit_training_queue(producer).unwrap().is_empty());
            step(&mut vm, 20.);
            assert_eq!(
                vm.host()
                    .inner
                    .executed_unit(producer)
                    .unwrap()
                    .definition
                    .rawcode,
                if death { *b"d001" } else { *b"b001" }
            );
        }
    }
}

#[test]
fn structure_upgrade_missing_policy_and_unqualified_damage_refuse_before_debit() {
    for policy in [
        None,
        Some(crate::training_rules::UpgradePolicy {
            refund_rate: 0.23,
            relative_cost: false,
            damage_penalty: true,
            in_progress_id_change: false,
        }),
    ] {
        let (mut vm, actor, producer) = upgrade_fixture(policy);
        let owner = vm.host().inner.executed_unit(actor).unwrap().owner;
        fund(&mut vm, owner, 100, 100);
        let h = &mut vm.host().inner;
        let error = h
            .set_ai_produce(4, 1, i32::from_be_bytes(*b"d001"), -1)
            .unwrap_err()
            .to_string();
        assert!(error.contains("upgrade"), "{error}");
        assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 100);
        assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_LUMBER"), 100);
        assert!(h.unit_training_queue(producer).unwrap().is_empty());
        assert_eq!(
            h.executed_unit(producer).unwrap().definition.rawcode,
            *b"b001"
        );
    }
}

#[test]
fn structure_upgrade_checks_the_derived_delta_for_funds_and_completes_after_source_time() {
    let policy = crate::training_rules::UpgradePolicy {
        refund_rate: 0.23,
        relative_cost: false,
        damage_penalty: false,
        in_progress_id_change: false,
    };
    let (mut vm, actor, producer) = upgrade_fixture(Some(policy));
    let owner = vm.host().inner.executed_unit(actor).unwrap().owner;
    fund(&mut vm, owner, 42, 100);
    let h = &mut vm.host().inner;
    assert!(
        !h.set_ai_produce(4, 1, i32::from_be_bytes(*b"d001"), -1)
            .unwrap()
    );
    assert!(h.unit_training_queue(producer).unwrap().is_empty());
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 42);
    fund(&mut vm, owner, 43, 16);
    assert!(
        vm.host()
            .inner
            .set_ai_produce(4, 1, i32::from_be_bytes(*b"d001"), -1)
            .unwrap()
    );
    step(&mut vm, 8.);
    assert_eq!(
        vm.host()
            .inner
            .executed_unit(producer)
            .unwrap()
            .definition
            .rawcode,
        *b"b001"
    );
    step(&mut vm, 10.);
    let h = &mut vm.host().inner;
    assert_eq!(
        h.executed_unit(producer).unwrap().definition.rawcode,
        *b"d001"
    );
    assert!(h.unit_training_queue(producer).unwrap().is_empty());
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 0);
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_LUMBER"), 0);
}

struct UpgradePoolCatalog {
    inner: Arc<dyn pcx_sim::world::ObjectCatalog + Send + Sync>,
    edits: Arc<std::sync::Mutex<UpgradePoolEdits>>,
}
#[derive(Clone, Copy)]
struct UpgradePoolEdits {
    hp: &'static str,
    collision: Option<&'static str>,
}
impl pcx_sim::world::ObjectCatalog for UpgradePoolCatalog {
    fn resolve(&self, code: [u8; 4]) -> Result<Definition, pcx_sim::world::ResolutionProblem> {
        let mut definition = self.inner.resolve(code)?;
        if code == *b"d001" {
            let edits = *self.edits.lock().unwrap();
            definition.fields.get_mut(b"H001").unwrap().value =
                Ok(FieldValue::Cell(edits.hp.into()));
            if let Some(collision) = edits.collision {
                let field = definition.fields.values_mut().find(|f| f.metadata.as_ref().is_some_and(|m| matches!(&m.source, FieldSource::Column { column, .. } if column=="collision"))).unwrap();
                field.value = Ok(FieldValue::Cell(collision.into()));
            }
        }
        Ok(definition)
    }
}

fn upgrade_pool_fixture() -> (Vm, HandleId, HandleId) {
    upgrade_pool_fixture_with_edits(Arc::new(std::sync::Mutex::new(UpgradePoolEdits {
        hp: "53",
        collision: None,
    })))
}

fn upgrade_pool_fixture_with_edits(
    edits: Arc<std::sync::Mutex<UpgradePoolEdits>>,
) -> (Vm, HandleId, HandleId) {
    upgrade_pool_fixture_with_mode(edits, false)
}

fn upgrade_pool_fixture_with_mode(
    edits: Arc<std::sync::Mutex<UpgradePoolEdits>>,
    in_progress_id_change: bool,
) -> (Vm, HandleId, HandleId) {
    upgrade_pool_fixture_configured(edits, in_progress_id_change, |host| host)
}

fn upgrade_pool_fixture_configured(
    edits: Arc<std::sync::Mutex<UpgradePoolEdits>>,
    in_progress_id_change: bool,
    configure: impl FnOnce(ObjectHost) -> ObjectHost,
) -> (Vm, HandleId, HandleId) {
    let (mut vm, actor, producer) = upgrade_fixture_configured(
        Some(crate::training_rules::UpgradePolicy {
            refund_rate: 0.23,
            relative_cost: false,
            damage_penalty: false,
            in_progress_id_change,
        }),
        |mut host| {
            // Synthetic source rounder; production reads this policy from the selected image.
            let (health, numeric) = crate::player_handicap::tests::health_rules_with_bias(0.13);
            host.training_health_fixture(health, numeric);
            let catalog = host.unit_catalog().unwrap();
            host.construction_test_catalog(Arc::new(UpgradePoolCatalog {
                inner: catalog,
                edits,
            }));
            configure(host)
        },
    );
    let owner = vm.host().inner.executed_unit(actor).unwrap().owner;
    fund(&mut vm, owner, 100, 100);
    (vm, actor, producer)
}

#[test]
fn structure_upgrade_preserves_damaged_life_percentage_with_source_rounding_after_pause() {
    let (mut vm, _, producer) = upgrade_pool_fixture();
    let life = vm.global("UNIT_STATE_LIFE");
    let h = &mut vm.host().inner;
    h.native(
        "SetUnitState",
        &[Value::Handle(producer), life, Value::Real(9.)],
    )
    .unwrap();
    assert!(
        h.set_ai_produce(4, 1, i32::from_be_bytes(*b"d001"), -1)
            .unwrap()
    );
    step(&mut vm, 4.);
    vm.host()
        .inner
        .native("PauseUnit", &[Value::Handle(producer), Value::Bool(true)])
        .unwrap();
    step(&mut vm, 8.);
    let h = &mut vm.host().inner;
    assert_eq!(h.executed_unit(producer).unwrap().vitals.unwrap().life, 9.);
    h.native("PauseUnit", &[Value::Handle(producer), Value::Bool(false)])
        .unwrap();
    step(&mut vm, 12.);
    assert_eq!(
        vm.host()
            .inner
            .executed_unit(producer)
            .unwrap()
            .definition
            .rawcode,
        *b"b001"
    );
    step(&mut vm, 13.);
    let record = vm.host().inner.executed_unit(producer).unwrap();
    assert_eq!(record.definition.rawcode, *b"d001");
    let pools = record.vitals.unwrap();
    assert_eq!((pools.life, pools.max_life), (23., 53.));
    assert!(
        vm.host()
            .inner
            .unit_training_queue(producer)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn structure_upgrade_transfer_keeps_the_paid_job_and_refunds_only_an_explicit_recipient_cancel() {
    for cancel in [false, true] {
        let (mut vm, actor, producer) = upgrade_pool_fixture();
        let h = &mut vm.host().inner;
        let owner = h.executed_unit(actor).unwrap().owner;
        let Value::Handle(recipient) = h.native("Player", &[Value::Int(5)]).unwrap() else {
            panic!("player")
        };
        fund(&mut vm, recipient, 37, 41);
        let h = &mut vm.host().inner;
        assert!(
            h.set_ai_produce(4, 1, i32::from_be_bytes(*b"d001"), -1)
                .unwrap()
        );
        let queue = h.unit_training_queue(producer).unwrap();
        step(&mut vm, 3.);
        let h = &mut vm.host().inner;
        for _ in 0..2 {
            h.native(
                "SetUnitOwner",
                &[
                    Value::Handle(producer),
                    Value::Handle(recipient),
                    Value::Bool(false),
                ],
            )
            .unwrap();
        }
        assert_eq!(h.unit_training_queue(producer).unwrap(), queue);
        assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 57);
        assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_LUMBER"), 84);
        assert_eq!(bank(h, recipient, "PLAYER_STATE_RESOURCE_GOLD"), 37);
        assert_eq!(bank(h, recipient, "PLAYER_STATE_RESOURCE_LUMBER"), 41);
        if cancel {
            assert!(h.cancel_unit_training(producer, 0).unwrap());
            assert!(!h.cancel_unit_training(producer, 0).unwrap());
            assert_eq!(bank(h, recipient, "PLAYER_STATE_RESOURCE_GOLD"), 46);
            assert_eq!(bank(h, recipient, "PLAYER_STATE_RESOURCE_LUMBER"), 44);
        }
        step(&mut vm, 9.);
        let h = &mut vm.host().inner;
        assert_eq!(
            h.executed_unit(producer).unwrap().definition.rawcode,
            if cancel { *b"b001" } else { *b"d001" }
        );
        assert!(h.unit_training_queue(producer).unwrap().is_empty());
        assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 57);
    }
}

#[test]
fn structure_upgrade_removal_discards_work_without_a_refund_or_later_completion() {
    let (mut vm, actor, producer) = upgrade_pool_fixture();
    let owner = vm.host().inner.executed_unit(actor).unwrap().owner;
    assert!(
        vm.host()
            .inner
            .set_ai_produce(4, 1, i32::from_be_bytes(*b"d001"), -1)
            .unwrap()
    );
    step(&mut vm, 2.);
    let h = &mut vm.host().inner;
    h.native("RemoveUnit", &[Value::Handle(producer)]).unwrap();
    h.native("RemoveUnit", &[Value::Handle(producer)]).unwrap();
    assert!(!h.producer_has_training(producer));
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 57);
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_LUMBER"), 84);
    step(&mut vm, 20.);
    let h = &mut vm.host().inner;
    assert!(!h.producer_has_training(producer));
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 57);
    assert!(
        h.native("GetUnitTypeId", &[Value::Handle(producer)])
            .is_err()
    );
}

#[test]
fn structure_upgrade_death_publishes_the_target_kind_and_maximum_without_refunding() {
    let (mut vm, actor, producer) = upgrade_pool_fixture();
    let owner = vm.host().inner.executed_unit(actor).unwrap().owner;
    let event = vm.global("EVENT_UNIT_DEATH");
    let maximum = vm.global("UNIT_STATE_MAX_LIFE");
    let h = &mut vm.host().inner;
    let trigger = h.native("CreateTrigger", &[]).unwrap();
    h.native(
        "TriggerRegisterUnitEvent",
        &[trigger, Value::Handle(producer), event],
    )
    .unwrap();
    assert!(
        h.set_ai_produce(4, 1, i32::from_be_bytes(*b"d001"), -1)
            .unwrap()
    );
    step(&mut vm, 2.);
    let h = &mut vm.host().inner;
    h.native("KillUnit", &[Value::Handle(producer)]).unwrap();
    h.native("KillUnit", &[Value::Handle(producer)]).unwrap();
    let fired = h.take_fired_event().expect("canonical death callback");
    assert_eq!(fired.subject.unit, Some(producer));
    h.begin_fired_event(&fired)
        .unwrap()
        .expect("enabled death trigger");
    assert_eq!(
        h.native("GetTriggerUnit", &[]).unwrap(),
        Value::Handle(producer)
    );
    assert_eq!(
        h.native("GetUnitTypeId", &[Value::Handle(producer)])
            .unwrap(),
        Value::Int(i32::from_be_bytes(*b"d001"))
    );
    assert_eq!(
        h.native("GetUnitState", &[Value::Handle(producer), maximum])
            .unwrap(),
        Value::Real(53.)
    );
    let pools = h.executed_unit(producer).unwrap().vitals.unwrap();
    assert_eq!((pools.life, pools.max_life), (0., 53.));
    h.finish_fired_event();
    assert!(h.take_fired_event().is_none());
    assert!(h.unit_training_queue(producer).unwrap().is_empty());
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 57);
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_LUMBER"), 84);
}

#[test]
fn structure_upgrade_bad_target_pool_or_placement_refuses_death_before_cleanup_and_retries_once() {
    for (hp, collision) in [("broken", None), ("53", Some("NaN"))] {
        let edits = Arc::new(std::sync::Mutex::new(UpgradePoolEdits {
            hp: "53",
            collision: None,
        }));
        let (mut vm, actor, producer) = upgrade_pool_fixture_with_edits(Arc::clone(&edits));
        let h = &mut vm.host().inner;
        let owner = h.executed_unit(actor).unwrap().owner;
        assert!(
            h.set_ai_produce(4, 1, i32::from_be_bytes(*b"d001"), -1)
                .unwrap()
        );
        let queue = h.unit_training_queue(producer).unwrap();
        let record = h.executed_unit(producer).unwrap().clone();
        let random = h.script_random_state().cloned();
        let calls = h.script_random_calls().map(<[_]>::to_vec);
        #[cfg(feature = "test-fixtures")]
        let occupancy = h
            .diagnostic_placement()
            .unwrap()
            .diagnostic_cell_state(record.position.unwrap())
            .unwrap();
        *edits.lock().unwrap() = UpgradePoolEdits { hp, collision };
        for _ in 0..2 {
            assert!(h.native("KillUnit", &[Value::Handle(producer)]).is_err());
            assert_eq!(h.unit_training_queue(producer).unwrap(), queue);
            let current = h.executed_unit(producer).unwrap();
            assert_eq!(current.definition, record.definition);
            assert_eq!(current.vitals, record.vitals);
            assert_eq!(current.combat, record.combat);
            assert_eq!(current.position, record.position);
            assert_eq!(h.script_random_state(), random.as_ref());
            assert_eq!(h.script_random_calls(), calls.as_deref());
            #[cfg(feature = "test-fixtures")]
            assert_eq!(
                h.diagnostic_placement()
                    .unwrap()
                    .diagnostic_cell_state(record.position.unwrap())
                    .unwrap(),
                occupancy
            );
            assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 57);
            assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_LUMBER"), 84);
        }
        *edits.lock().unwrap() = UpgradePoolEdits {
            hp: "53",
            collision: None,
        };
        h.native("KillUnit", &[Value::Handle(producer)]).unwrap();
        assert!(!h.producer_has_training(producer));
        assert_eq!(
            h.executed_unit(producer).unwrap().definition.rawcode,
            *b"d001"
        );
        assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 57);
    }
}

#[test]
fn structure_upgrade_refuses_a_mixed_training_queue_before_spending() {
    let (mut vm, actor, producer) = upgrade_pool_fixture();
    let h = &mut vm.host().inner;
    let owner = h.executed_unit(actor).unwrap().owner;
    assert!(
        h.set_ai_produce(4, 1, i32::from_be_bytes(*b"d001"), -1)
            .unwrap()
    );
    let queue = h.unit_training_queue(producer).unwrap();
    let food = bank(h, owner, "PLAYER_STATE_RESOURCE_FOOD_USED");
    let error = h
        .native(
            "IssueImmediateOrderById",
            &[
                Value::Handle(producer),
                Value::Int(i32::from_be_bytes(*b"u001")),
            ],
        )
        .unwrap_err();
    assert!(
        error.contains("training during a structure upgrade"),
        "{error}"
    );
    assert!(h.unit_train_options(producer).is_err());
    assert_eq!(h.unit_training_queue(producer).unwrap(), queue);
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_FOOD_USED"), food);
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 57);
}

struct UpgradeAwardCatalog(Arc<dyn pcx_sim::world::ObjectCatalog + Send + Sync>, bool);
impl pcx_sim::world::ObjectCatalog for UpgradeAwardCatalog {
    fn resolve(&self, code: [u8; 4]) -> Result<Definition, pcx_sim::world::ResolutionProblem> {
        let mut definition = self.0.resolve(code)?;
        if code == *b"d001" {
            if self.1 {
                let field = definition.fields.values_mut().find(|f| f.metadata.as_ref().is_some_and(|m| matches!(&m.source, FieldSource::Column { column, .. } if column=="movetp"))).unwrap();
                field.value = Ok(FieldValue::Cell("fly".into()));
            } else {
                definition.fields.get_mut(b"L009").unwrap().value =
                    Ok(FieldValue::Cell("47".into()));
            }
        }
        Ok(definition)
    }
}

#[test]
fn structure_upgrade_changed_death_award_or_flight_class_refuses_before_queue_or_life_mutation() {
    for flying in [false, true] {
        let (mut vm, actor, producer) = upgrade_fixture_configured(
            Some(crate::training_rules::UpgradePolicy {
                refund_rate: 0.23,
                relative_cost: false,
                damage_penalty: false,
                in_progress_id_change: false,
            }),
            |mut host| {
                let catalog = host.unit_catalog().unwrap();
                host.construction_test_catalog(Arc::new(UpgradeAwardCatalog(catalog, flying)));
                host
            },
        );
        let h = &mut vm.host().inner;
        let owner = h.executed_unit(actor).unwrap().owner;
        assert!(
            h.set_ai_produce(4, 1, i32::from_be_bytes(*b"d001"), -1)
                .unwrap()
        );
        let queue = h.unit_training_queue(producer).unwrap();
        let record = h.executed_unit(producer).unwrap().clone();
        let error = h
            .native("KillUnit", &[Value::Handle(producer)])
            .unwrap_err();
        assert!(
            error.contains("unqualified award, ability or movement class"),
            "{error}"
        );
        assert_eq!(h.unit_training_queue(producer).unwrap(), queue);
        assert_eq!(h.executed_unit(producer).unwrap(), &record);
        assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 47);
        assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_LUMBER"), 64);
    }
}

struct UpgradeCreditCatalog(Arc<dyn pcx_sim::world::ObjectCatalog + Send + Sync>);
impl pcx_sim::world::ObjectCatalog for UpgradeCreditCatalog {
    fn resolve(&self, code: [u8; 4]) -> Result<Definition, pcx_sim::world::ResolutionProblem> {
        let mut definition = self.0.resolve(code)?;
        if code == *b"b001" {
            definition.fields.get_mut(b"T003").unwrap().value = Ok(FieldValue::Cell("117".into()));
        }
        Ok(definition)
    }
}

fn upgrade_credit_fixture() -> (Vm, HandleId, HandleId) {
    upgrade_fixture_configured(
        Some(crate::training_rules::UpgradePolicy {
            refund_rate: 0.23,
            relative_cost: false,
            damage_penalty: false,
            in_progress_id_change: false,
        }),
        |mut host| {
            let catalog = host.unit_catalog().unwrap();
            host.construction_test_catalog(Arc::new(UpgradeCreditCatalog(catalog)));
            host
        },
    )
}

#[test]
fn structure_upgrade_signed_credit_checks_both_banks_and_clamps_source_ceiling() {
    let (mut vm, actor, producer) = upgrade_credit_fixture();
    let owner = vm.host().inner.executed_unit(actor).unwrap().owner;
    vm.host().inner.training_money_fixture(3, 301);
    fund(&mut vm, owner, 83, 15);
    let h = &mut vm.host().inner;
    let before = h.executed_unit(producer).unwrap().clone();
    assert!(
        !h.set_ai_produce(4, 1, i32::from_be_bytes(*b"d001"), -1)
            .unwrap()
    );
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 83);
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_LUMBER"), 15);
    assert_eq!(h.executed_unit(producer).unwrap(), &before);
    assert!(h.unit_training_queue(producer).unwrap().is_empty());
    fund(&mut vm, owner, 83, 16);
    let h = &mut vm.host().inner;
    assert!(
        h.set_ai_produce(4, 1, i32::from_be_bytes(*b"d001"), -1)
            .unwrap()
    );
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 100);
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_LUMBER"), 0);
    let detail = h.unit_training_details(producer).unwrap();
    assert_eq!((detail[0].gold, detail[0].lumber), (-43, 16));
    assert_eq!((detail[0].refund_gold, detail[0].refund_lumber), (-9, 3));
    assert!(h.cancel_unit_training(producer, 0).unwrap());
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 91);
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_LUMBER"), 3);
}

#[test]
fn structure_upgrade_signed_cancel_underfunded_recipient_clamps_once_and_keeps_paid_identity() {
    let (mut vm, actor, producer) = upgrade_credit_fixture();
    let owner = vm.host().inner.executed_unit(actor).unwrap().owner;
    fund(&mut vm, owner, 0, 16);
    let h = &mut vm.host().inner;
    assert!(
        h.set_ai_produce(4, 1, i32::from_be_bytes(*b"d001"), -1)
            .unwrap()
    );
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 43);
    let Value::Handle(recipient) = h.native("Player", &[Value::Int(5)]).unwrap() else {
        panic!("player")
    };
    fund(&mut vm, recipient, 4, 7);
    let h = &mut vm.host().inner;
    h.native(
        "SetUnitOwner",
        &[
            Value::Handle(producer),
            Value::Handle(recipient),
            Value::Bool(false),
        ],
    )
    .unwrap();
    let detail = h.unit_training_details(producer).unwrap();
    assert_eq!((detail[0].gold, detail[0].lumber), (-43, 16));
    assert_eq!(bank(h, recipient, "PLAYER_STATE_RESOURCE_GOLD"), 4);
    assert!(h.cancel_unit_training(producer, 0).unwrap());
    assert!(!h.cancel_unit_training(producer, 0).unwrap());
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 43);
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_LUMBER"), 0);
    assert_eq!(bank(h, recipient, "PLAYER_STATE_RESOURCE_GOLD"), 0);
    assert_eq!(bank(h, recipient, "PLAYER_STATE_RESOURCE_LUMBER"), 10);
    step(&mut vm, 20.);
    assert_eq!(
        vm.host()
            .inner
            .executed_unit(producer)
            .unwrap()
            .definition
            .rawcode,
        *b"b001"
    );
}

#[test]
fn structure_upgrade_signed_credit_survives_completion_death_and_removal_without_refund() {
    for action in ["complete", "KillUnit", "RemoveUnit"] {
        let (mut vm, actor, producer) = upgrade_credit_fixture();
        let owner = vm.host().inner.executed_unit(actor).unwrap().owner;
        fund(&mut vm, owner, 0, 16);
        let h = &mut vm.host().inner;
        assert!(
            h.set_ai_produce(4, 1, i32::from_be_bytes(*b"d001"), -1)
                .unwrap()
        );
        if action != "complete" {
            h.native(action, &[Value::Handle(producer)]).unwrap();
            h.native(action, &[Value::Handle(producer)]).unwrap();
        }
        step(&mut vm, 20.);
        let h = &mut vm.host().inner;
        assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 43);
        assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_LUMBER"), 0);
        assert!(!h.producer_has_training(producer));
        if action != "RemoveUnit" {
            assert_eq!(
                h.executed_unit(producer).unwrap().definition.rawcode,
                *b"d001"
            );
        }
    }
}

#[test]
fn structure_upgrade_signed_credit_missing_numeric_or_bounds_and_overflow_are_atomic() {
    for mode in ["overflow", "bounds", "numeric"] {
        let (mut vm, actor, producer) = upgrade_credit_fixture();
        let owner = vm.host().inner.executed_unit(actor).unwrap().owner;
        fund(&mut vm, owner, 0, 16);
        let h = &mut vm.host().inner;
        if mode == "numeric" {
            assert!(
                h.set_ai_produce(4, 1, i32::from_be_bytes(*b"d001"), -1)
                    .unwrap()
            );
            h.training_clear_numeric_fixture();
        } else if mode == "overflow" {
            h.training_money_fixture(i32::MAX, i32::MAX);
        } else {
            h.training_money_fixture(1, -1);
        }
        let before = h.executed_unit(producer).unwrap().clone();
        let queue = h.unit_training_queue(producer).unwrap();
        let gold = bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD");
        let lumber = bank(h, owner, "PLAYER_STATE_RESOURCE_LUMBER");
        let error = if mode == "numeric" {
            h.cancel_unit_training(producer, 0).unwrap_err()
        } else {
            h.set_ai_produce(4, 1, i32::from_be_bytes(*b"d001"), -1)
                .unwrap_err()
        };
        assert!(
            error.to_string().contains(if mode == "numeric" {
                "numeric"
            } else if mode == "overflow" {
                "overflow"
            } else {
                "bounds"
            }),
            "{error}"
        );
        assert_eq!(h.executed_unit(producer).unwrap(), &before);
        assert_eq!(h.unit_training_queue(producer).unwrap(), queue);
        assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), gold);
        assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_LUMBER"), lumber);
    }
}

#[test]
fn structure_upgrade_mode1_missing_health_rounder_refuses_before_credit_or_queue_mutation() {
    let (mut vm, actor, producer) = upgrade_fixture_configured(
        Some(crate::training_rules::UpgradePolicy {
            refund_rate: 0.23,
            relative_cost: false,
            damage_penalty: false,
            in_progress_id_change: true,
        }),
        |mut host| {
            let catalog = host.unit_catalog().unwrap();
            host.construction_test_catalog(Arc::new(UpgradeCreditCatalog(catalog)));
            host
        },
    );
    let owner = vm.host().inner.executed_unit(actor).unwrap().owner;
    fund(&mut vm, owner, 0, 16);
    let h = &mut vm.host().inner;
    let before = h.executed_unit(producer).unwrap().clone();
    let error = h
        .set_ai_produce(4, 1, i32::from_be_bytes(*b"d001"), -1)
        .unwrap_err();
    assert!(error.to_string().contains("health rounding"), "{error}");
    assert_eq!(h.executed_unit(producer).unwrap(), &before);
    assert!(h.unit_training_queue(producer).unwrap().is_empty());
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 0);
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_LUMBER"), 16);
}

#[test]
fn malformed_upgrade_profiles_preserve_public_training_and_research_and_refuse_upgrades_atomically()
{
    for key in [
        "UpgradeRefundRate",
        "RelativeUpgradeCost",
        "UpgradeDamageRefundPenalty",
        "UpgradeInProgressIdChange",
    ] {
        for value in ["bogus", "NaN", "1,0"] {
            let profile =
                format!("[Misc]\nTrainRefundRate=.37\nResearchRefundRate=.61\n{key}={value}\n");
            let parsed = || {
                crate::training_rules::tests::fixture_from_profiles(&[(
                    "invalid upgrade only",
                    profile.as_bytes(),
                )])
                .unwrap()
            };
            let (mut vm, actor, producer) = fixture();
            let owner = vm.host().inner.executed_unit(actor).unwrap().owner;
            fund(&mut vm, owner, 100, 100);
            let h = &mut vm.host().inner;
            h.training_policy_fixture(parsed());
            h.set_ai_replacement_count(4, 4).unwrap();
            h.native("KillUnit", &[Value::Handle(actor)]).unwrap();
            h.fill_ai_guard_posts(4).unwrap();
            assert_eq!(
                h.unit_training_queue(producer).unwrap().len(),
                1,
                "{key}={value}"
            );
            assert!(h.cancel_unit_training(producer, 0).unwrap());
            assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 74);
            assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_LUMBER"), 96);

            let (mut vm, actor, producer) = research_fixture();
            let owner = vm.host().inner.executed_unit(actor).unwrap().owner;
            fund(&mut vm, owner, 100, 100);
            let h = &mut vm.host().inner;
            h.training_policy_fixture(parsed());
            h.set_ai_upgrade(4, i32::from_be_bytes(RESEARCHED)).unwrap();
            assert_eq!(
                h.unit_training_queue(producer).unwrap().len(),
                1,
                "{key}={value}"
            );
            assert!(h.cancel_unit_training(producer, 0).unwrap());
            assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 80);
            assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_LUMBER"), 92);

            let (mut vm, actor, producer) = upgrade_credit_fixture();
            let owner = vm.host().inner.executed_unit(actor).unwrap().owner;
            fund(&mut vm, owner, 0, 16);
            let h = &mut vm.host().inner;
            h.training_policy_fixture(parsed());
            let record = h.executed_unit(producer).unwrap().clone();
            let random = h.script_random_state().cloned();
            let handles = h.inner().handles();
            let error = h
                .set_ai_produce(4, 1, i32::from_be_bytes(*b"d001"), -1)
                .unwrap_err();
            assert!(error.to_string().contains(key), "{key}={value}: {error}");
            assert_eq!(h.executed_unit(producer).unwrap(), &record);
            assert_eq!(h.script_random_state(), random.as_ref());
            assert_eq!(h.inner().handles(), handles);
            assert!(h.unit_training_queue(producer).unwrap().is_empty());
            assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 0);
            assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_LUMBER"), 16);
        }
    }
}

#[test]
fn structure_upgrade_mode1_publishes_pending_type_and_finishes_by_life_delta_after_pause() {
    let (mut vm, _, producer) = upgrade_pool_fixture_with_mode(
        Arc::new(std::sync::Mutex::new(UpgradePoolEdits {
            hp: "53",
            collision: None,
        })),
        true,
    );
    let life = vm.global("UNIT_STATE_LIFE");
    let h = &mut vm.host().inner;
    let old_max = h.executed_unit(producer).unwrap().vitals.unwrap().max_life;
    let old_life = old_max * 0.5;
    h.native(
        "SetUnitState",
        &[Value::Handle(producer), life, Value::Real(old_life)],
    )
    .unwrap();
    assert!(
        h.set_ai_produce(4, 1, i32::from_be_bytes(*b"d001"), -1)
            .unwrap()
    );
    let record = h.executed_unit(producer).unwrap();
    assert_eq!(record.definition.rawcode, *b"d001");
    assert_eq!(
        (record.vitals.unwrap().life, record.vitals.unwrap().max_life),
        (old_life, old_max)
    );
    step(&mut vm, 3.);
    vm.host()
        .inner
        .native("PauseUnit", &[Value::Handle(producer), Value::Bool(true)])
        .unwrap();
    step(&mut vm, 13.);
    vm.host()
        .inner
        .native("PauseUnit", &[Value::Handle(producer), Value::Bool(false)])
        .unwrap();
    step(&mut vm, 18.);
    assert!(vm.host().inner.producer_has_training(producer));
    step(&mut vm, 20.);
    let h = &mut vm.host().inner;
    let record = h.executed_unit(producer).unwrap();
    assert_eq!(record.definition.rawcode, *b"d001");
    assert_eq!(record.vitals.unwrap().max_life, 53.);
    assert_eq!(record.vitals.unwrap().life, old_life + 53. - old_max);
    assert!(!h.producer_has_training(producer));
}

fn mode1_fixture() -> (Vm, HandleId, HandleId) {
    upgrade_pool_fixture_with_mode(
        Arc::new(std::sync::Mutex::new(UpgradePoolEdits {
            hp: "53",
            collision: None,
        })),
        true,
    )
}

#[test]
fn structure_upgrade_mode1_cancel_restores_original_type_and_recipient_refund_without_resetting_pools()
 {
    let (mut vm, actor, producer) = mode1_fixture();
    let owner = vm.host().inner.executed_unit(actor).unwrap().owner;
    let life = vm.global("UNIT_STATE_LIFE");
    let h = &mut vm.host().inner;
    assert!(
        h.set_ai_produce(4, 1, i32::from_be_bytes(*b"d001"), -1)
            .unwrap()
    );
    h.native(
        "SetUnitState",
        &[Value::Handle(producer), life, Value::Real(7.25)],
    )
    .unwrap();
    let old_max = h.executed_unit(producer).unwrap().vitals.unwrap().max_life;
    let Value::Handle(recipient) = h.native("Player", &[Value::Int(5)]).unwrap() else {
        panic!("player")
    };
    fund(&mut vm, recipient, 37, 41);
    let h = &mut vm.host().inner;
    h.native(
        "SetUnitOwner",
        &[
            Value::Handle(producer),
            Value::Handle(recipient),
            Value::Bool(false),
        ],
    )
    .unwrap();
    h.native("PauseUnit", &[Value::Handle(producer), Value::Bool(true)])
        .unwrap();
    assert_eq!(
        h.executed_unit(producer).unwrap().definition.rawcode,
        *b"d001"
    );
    assert!(h.cancel_unit_training(producer, 0).unwrap());
    assert!(!h.cancel_unit_training(producer, 0).unwrap());
    let record = h.executed_unit(producer).unwrap();
    assert_eq!(record.definition.rawcode, *b"b001");
    assert_eq!(
        (record.vitals.unwrap().life, record.vitals.unwrap().max_life),
        (7.25, old_max)
    );
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 57);
    assert_eq!(bank(h, recipient, "PLAYER_STATE_RESOURCE_GOLD"), 46);
    assert_eq!(bank(h, recipient, "PLAYER_STATE_RESOURCE_LUMBER"), 44);
    step(&mut vm, 20.);
    assert_eq!(
        vm.host()
            .inner
            .executed_unit(producer)
            .unwrap()
            .definition
            .rawcode,
        *b"b001"
    );
}

#[test]
fn structure_upgrade_mode1_death_and_removal_keep_the_pending_type_and_maximum_without_refund() {
    for action in ["KillUnit", "RemoveUnit"] {
        let (mut vm, actor, producer) = mode1_fixture();
        let owner = vm.host().inner.executed_unit(actor).unwrap().owner;
        let event = vm.global("EVENT_UNIT_DEATH");
        let h = &mut vm.host().inner;
        let trigger = h.native("CreateTrigger", &[]).unwrap();
        h.native(
            "TriggerRegisterUnitEvent",
            &[trigger, Value::Handle(producer), event],
        )
        .unwrap();
        let old_max = h.executed_unit(producer).unwrap().vitals.unwrap().max_life;
        assert!(
            h.set_ai_produce(4, 1, i32::from_be_bytes(*b"d001"), -1)
                .unwrap()
        );
        h.native(action, &[Value::Handle(producer)]).unwrap();
        h.native(action, &[Value::Handle(producer)]).unwrap();
        assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 57);
        assert!(!h.producer_has_training(producer));
        if action == "KillUnit" {
            let fired = h.take_fired_event().expect("death callback");
            h.begin_fired_event(&fired).unwrap().unwrap();
            assert_eq!(
                h.native("GetUnitTypeId", &[Value::Handle(producer)])
                    .unwrap(),
                Value::Int(i32::from_be_bytes(*b"d001"))
            );
            let pools = h.executed_unit(producer).unwrap().vitals.unwrap();
            assert_eq!((pools.life, pools.max_life), (0., old_max));
            h.finish_fired_event();
        }
        assert!(h.take_fired_event().is_none());
        step(&mut vm, 20.);
        assert!(!vm.host().inner.producer_has_training(producer));
    }
}

#[test]
fn structure_upgrade_mode1_transfer_preserves_job_and_compatible_owner_completion() {
    let (mut vm, actor, producer) = mode1_fixture();
    let owner = vm.host().inner.executed_unit(actor).unwrap().owner;
    let h = &mut vm.host().inner;
    assert!(
        h.set_ai_produce(4, 1, i32::from_be_bytes(*b"d001"), -1)
            .unwrap()
    );
    let queue = h.unit_training_queue(producer).unwrap();
    let Value::Handle(recipient) = h.native("Player", &[Value::Int(5)]).unwrap() else {
        panic!("player")
    };
    h.training_owner_health_fixture(recipient, 0.75);
    let before = h.executed_unit(producer).unwrap().clone();
    assert!(
        h.native(
            "SetUnitOwner",
            &[
                Value::Handle(producer),
                Value::Handle(recipient),
                Value::Bool(false)
            ]
        )
        .unwrap_err()
        .to_string()
        .contains("health-factor")
    );
    assert_eq!(h.executed_unit(producer).unwrap(), &before);
    assert_eq!(h.unit_training_queue(producer).unwrap(), queue);
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 57);
    h.training_owner_health_fixture(recipient, before.health_handicap);
    h.native(
        "SetUnitOwner",
        &[
            Value::Handle(producer),
            Value::Handle(recipient),
            Value::Bool(false),
        ],
    )
    .unwrap();
    assert_eq!(h.unit_training_queue(producer).unwrap(), queue);
    step(&mut vm, 10.);
    let h = &mut vm.host().inner;
    let record = h.executed_unit(producer).unwrap();
    assert_eq!(record.owner, recipient);
    assert_eq!(record.definition.rawcode, *b"d001");
    assert_eq!(
        (record.vitals.unwrap().life, record.vitals.unwrap().max_life),
        (53., 53.)
    );
    assert!(!h.producer_has_training(producer));
}

#[test]
fn structure_upgrade_mode1_negative_pool_bonus_and_mana_classes_refuse_before_payment() {
    for (hp, life_bonus, mana_bonus, expected) in [
        ("7", 0., 0., "negative"),
        ("53", 3., 0., "bonuses"),
        ("53", 0., 2., "mana"),
    ] {
        let (mut vm, actor, producer) = upgrade_pool_fixture_with_mode(
            Arc::new(std::sync::Mutex::new(UpgradePoolEdits {
                hp,
                collision: None,
            })),
            true,
        );
        let owner = vm.host().inner.executed_unit(actor).unwrap().owner;
        let h = &mut vm.host().inner;
        h.training_pool_bonus_fixture(producer, life_bonus, mana_bonus);
        let before = h.executed_unit(producer).unwrap().clone();
        let random = h.script_random_state().cloned();
        let handles = h.inner().handles();
        let error = h
            .set_ai_produce(4, 1, i32::from_be_bytes(*b"d001"), -1)
            .unwrap_err();
        assert!(error.to_string().contains(expected), "{error}");
        assert_eq!(h.executed_unit(producer).unwrap(), &before);
        assert_eq!(h.script_random_state(), random.as_ref());
        assert_eq!(h.inner().handles(), handles);
        assert!(h.unit_training_queue(producer).unwrap().is_empty());
        assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 100);
        assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_LUMBER"), 100);
    }
}

struct Mode1OriginalFailureCatalog {
    inner: Arc<dyn pcx_sim::world::ObjectCatalog + Send + Sync>,
    broken: Arc<std::sync::atomic::AtomicBool>,
}
impl pcx_sim::world::ObjectCatalog for Mode1OriginalFailureCatalog {
    fn resolve(&self, code: [u8; 4]) -> Result<Definition, pcx_sim::world::ResolutionProblem> {
        let mut definition = self.inner.resolve(code)?;
        if code == *b"b001" && self.broken.load(std::sync::atomic::Ordering::Relaxed) {
            definition.fields.get_mut(b"H001").unwrap().value =
                Ok(FieldValue::Cell("broken".into()));
        }
        Ok(definition)
    }
}

#[test]
fn structure_upgrade_mode1_low_funds_and_bad_placement_leave_original_form_and_queue_unchanged() {
    for collision in [None, Some("NaN")] {
        let (mut vm, actor, producer) = upgrade_pool_fixture_with_mode(
            Arc::new(std::sync::Mutex::new(UpgradePoolEdits {
                hp: "53",
                collision,
            })),
            true,
        );
        let owner = vm.host().inner.executed_unit(actor).unwrap().owner;
        if collision.is_none() {
            fund(&mut vm, owner, 0, 0);
        }
        let h = &mut vm.host().inner;
        let before = h.executed_unit(producer).unwrap().clone();
        let random = h.script_random_state().cloned();
        let handles = h.inner().handles();
        let result = h.set_ai_produce(4, 1, i32::from_be_bytes(*b"d001"), -1);
        if collision.is_none() {
            assert!(!result.unwrap());
        } else {
            assert!(result.is_err());
        }
        assert_eq!(h.executed_unit(producer).unwrap(), &before);
        assert_eq!(h.script_random_state(), random.as_ref());
        assert_eq!(h.inner().handles(), handles);
        assert!(h.unit_training_queue(producer).unwrap().is_empty());
        assert_eq!(
            bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"),
            if collision.is_none() { 0 } else { 100 }
        );
    }
}

#[test]
fn structure_upgrade_mode1_cancel_rebinds_retained_original_before_any_refund_and_retries_once() {
    let broken = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (mut vm, actor, producer) = upgrade_pool_fixture_configured(
        Arc::new(std::sync::Mutex::new(UpgradePoolEdits {
            hp: "53",
            collision: None,
        })),
        true,
        |mut host| {
            let catalog = host.unit_catalog().unwrap();
            host.construction_test_catalog(Arc::new(Mode1OriginalFailureCatalog {
                inner: catalog,
                broken: Arc::clone(&broken),
            }));
            host
        },
    );
    let h = &mut vm.host().inner;
    let owner = h.executed_unit(actor).unwrap().owner;
    assert!(
        h.set_ai_produce(4, 1, i32::from_be_bytes(*b"d001"), -1)
            .unwrap()
    );
    let before = h.executed_unit(producer).unwrap().clone();
    let queue = h.unit_training_queue(producer).unwrap();
    let random = h.script_random_state().cloned();
    broken.store(true, std::sync::atomic::Ordering::Relaxed);
    assert!(h.cancel_unit_training(producer, 0).is_err());
    assert_eq!(h.executed_unit(producer).unwrap(), &before);
    assert_eq!(h.unit_training_queue(producer).unwrap(), queue);
    assert_eq!(h.script_random_state(), random.as_ref());
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 57);
    broken.store(false, std::sync::atomic::Ordering::Relaxed);
    assert!(h.cancel_unit_training(producer, 0).unwrap());
    assert!(!h.cancel_unit_training(producer, 0).unwrap());
    assert_eq!(
        h.executed_unit(producer).unwrap().definition.rawcode,
        *b"b001"
    );
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 66);
}

#[test]
fn structure_upgrade_mode1_signed_price_keeps_paid_identity_through_transfer_and_cancel() {
    let (mut vm, actor, producer) = upgrade_pool_fixture_configured(
        Arc::new(std::sync::Mutex::new(UpgradePoolEdits {
            hp: "53",
            collision: None,
        })),
        true,
        |mut host| {
            let catalog = host.unit_catalog().unwrap();
            host.construction_test_catalog(Arc::new(UpgradeCreditCatalog(catalog)));
            host
        },
    );
    let owner = vm.host().inner.executed_unit(actor).unwrap().owner;
    fund(&mut vm, owner, 0, 16);
    let h = &mut vm.host().inner;
    assert!(
        h.set_ai_produce(4, 1, i32::from_be_bytes(*b"d001"), -1)
            .unwrap()
    );
    assert_eq!(
        h.executed_unit(producer).unwrap().definition.rawcode,
        *b"d001"
    );
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 43);
    let Value::Handle(recipient) = h.native("Player", &[Value::Int(5)]).unwrap() else {
        panic!("player")
    };
    fund(&mut vm, recipient, 4, 7);
    let h = &mut vm.host().inner;
    h.native(
        "SetUnitOwner",
        &[
            Value::Handle(producer),
            Value::Handle(recipient),
            Value::Bool(false),
        ],
    )
    .unwrap();
    let detail = h.unit_training_details(producer).unwrap();
    assert_eq!((detail[0].gold, detail[0].lumber), (-43, 16));
    assert_eq!((detail[0].refund_gold, detail[0].refund_lumber), (-9, 3));
    assert!(h.cancel_unit_training(producer, 0).unwrap());
    assert!(!h.cancel_unit_training(producer, 0).unwrap());
    assert_eq!(
        h.executed_unit(producer).unwrap().definition.rawcode,
        *b"b001"
    );
    assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 43);
    assert_eq!(bank(h, recipient, "PLAYER_STATE_RESOURCE_GOLD"), 0);
    assert_eq!(bank(h, recipient, "PLAYER_STATE_RESOURCE_LUMBER"), 10);
}

struct Mode1ResearchCatalog(Arc<dyn pcx_sim::world::ObjectCatalog + Send + Sync>);
impl pcx_sim::world::ObjectCatalog for Mode1ResearchCatalog {
    fn resolve(&self, code: [u8; 4]) -> Result<Definition, pcx_sim::world::ResolutionProblem> {
        let mut definition = self.0.resolve(code)?;
        let (id, field) = column(
            b"PMUP",
            SlkId::UnitBalance,
            "upgrades",
            FieldKind::Token,
            "Qm05",
        );
        definition.fields.insert(id, field);
        Ok(definition)
    }
}

#[test]
fn structure_upgrade_mode1_research_and_transfer_pool_changes_refuse_atomically_and_recover() {
    for effect in [*b"rhpx", *b"rmnx", *b"rmnr"] {
        for transfer in [false, true] {
            for cancel in [false, true] {
                let (mut vm, actor, producer) = upgrade_pool_fixture_configured(
                    Arc::new(std::sync::Mutex::new(UpgradePoolEdits {
                        hp: "53",
                        collision: None,
                    })),
                    true,
                    |mut host| {
                        let catalog = host.unit_catalog().unwrap();
                        host.construction_test_catalog(Arc::new(Mode1ResearchCatalog(catalog)));
                        host
                    },
                );
                let h = &mut vm.host().inner;
                let owner = h.executed_unit(actor).unwrap().owner;
                let Value::Handle(recipient) = h.native("Player", &[Value::Int(5)]).unwrap() else {
                    panic!("player")
                };
                let ctx = Arc::clone(h.player_context().unwrap());
                let upgrade = i32::from_be_bytes(*b"Qm05");
                let table = crate::upgrade_effects::Table::synthetic(
                    &[effect],
                    vec![(
                        upgrade,
                        vec![crate::upgrade_effects::Slot {
                            number: 1,
                            effect,
                            base: 3.,
                            modifier: 0.,
                            code: String::new(),
                        }],
                    )],
                );
                h.admit_upgrade_research(
                    &ctx,
                    crate::upgrade_research::fixture_with_effects(&ctx.sources.catalog, table),
                )
                .unwrap();
                if transfer {
                    h.native(
                        "SetPlayerTechResearched",
                        &[Value::Handle(recipient), Value::Int(upgrade), Value::Int(1)],
                    )
                    .unwrap();
                }
                assert!(
                    h.set_ai_produce(4, 1, i32::from_be_bytes(*b"d001"), -1)
                        .unwrap()
                );
                let before: Vec<_> = h
                    .executed_units()
                    .map(|(id, record)| (id, record.clone()))
                    .collect();
                let owner_levels = h.player_settings(owner).unwrap().research_levels.clone();
                let recipient_levels = h
                    .player_settings(recipient)
                    .unwrap()
                    .research_levels
                    .clone();
                let queue = h.unit_training_queue(producer).unwrap();
                let handles = h.inner().handles();
                let random = h.script_random_state().cloned();
                let error = if transfer {
                    h.native(
                        "SetUnitOwner",
                        &[
                            Value::Handle(producer),
                            Value::Handle(recipient),
                            Value::Bool(false),
                        ],
                    )
                } else {
                    h.native(
                        "SetPlayerTechResearched",
                        &[Value::Handle(owner), Value::Int(upgrade), Value::Int(1)],
                    )
                }
                .unwrap_err();
                assert!(
                    error.contains("mode1 upgrade changed pool bonuses"),
                    "{effect:?} transfer={transfer}: {error}"
                );
                assert_eq!(
                    h.executed_units()
                        .map(|(id, record)| (id, record.clone()))
                        .collect::<Vec<_>>(),
                    before
                );
                assert_eq!(h.unit_training_queue(producer).unwrap(), queue);
                assert_eq!(
                    h.player_settings(owner).unwrap().research_levels,
                    owner_levels
                );
                assert_eq!(
                    h.player_settings(recipient).unwrap().research_levels,
                    recipient_levels
                );
                assert_eq!(h.inner().handles(), handles);
                assert_eq!(h.script_random_state(), random.as_ref());
                assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 57);
                assert!(h.take_fired_event().is_none());
                if cancel {
                    assert!(h.cancel_unit_training(producer, 0).unwrap());
                } else {
                    step(&mut vm, 20.);
                }
                let h = &mut vm.host().inner;
                assert!(!h.producer_has_training(producer));
                assert_eq!(
                    h.executed_unit(producer).unwrap().definition.rawcode,
                    if cancel { *b"b001" } else { *b"d001" }
                );
            }
        }
    }
}

#[test]
fn structure_upgrade_mode1_handicap_change_refuses_all_units_and_owner_row_before_mutation() {
    for cancel in [false, true] {
        let (mut vm, actor, producer) = mode1_fixture();
        let h = &mut vm.host().inner;
        let owner = h.executed_unit(actor).unwrap().owner;
        h.training_owner_health_fixture(owner, 1.);
        assert!(
            h.set_ai_produce(4, 1, i32::from_be_bytes(*b"d001"), -1)
                .unwrap()
        );
        h.native(
            "SetPlayerHandicap",
            &[Value::Handle(owner), Value::Real(1.)],
        )
        .unwrap();
        let before: Vec<_> = h
            .executed_units()
            .map(|(id, record)| (id, record.clone()))
            .collect();
        let handicap = h
            .native("GetPlayerHandicap", &[Value::Handle(owner)])
            .unwrap();
        let queue = h.unit_training_queue(producer).unwrap();
        let error = h
            .native(
                "SetPlayerHandicap",
                &[Value::Handle(owner), Value::Real(0.75)],
            )
            .unwrap_err();
        assert!(
            error.contains("mode1 upgrade changes the health-factor class"),
            "{error}"
        );
        assert_eq!(
            h.native("GetPlayerHandicap", &[Value::Handle(owner)])
                .unwrap(),
            handicap
        );
        assert_eq!(
            h.executed_units()
                .map(|(id, record)| (id, record.clone()))
                .collect::<Vec<_>>(),
            before
        );
        assert_eq!(h.unit_training_queue(producer).unwrap(), queue);
        assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 57);
        assert!(h.take_fired_event().is_none());
        if cancel {
            assert!(h.cancel_unit_training(producer, 0).unwrap());
        } else {
            step(&mut vm, 20.);
        }
        assert!(!vm.host().inner.producer_has_training(producer));
    }
}

struct Mode1AbilityCatalog {
    inner: Arc<dyn pcx_sim::world::ObjectCatalog + Send + Sync>,
    alias: &'static str,
}
impl pcx_sim::world::ObjectCatalog for Mode1AbilityCatalog {
    fn resolve(&self, code: [u8; 4]) -> Result<Definition, pcx_sim::world::ResolutionProblem> {
        let mut definition = self.inner.resolve(code)?;
        definition.fields.insert(
            *b"uabi",
            super::super::super::ability_field("abilList", self.alias),
        );
        Ok(definition)
    }
}

fn mode1_capability_tables(
    slots: &str,
    ordinary: bool,
) -> Arc<pcx_objects::editor::defaults::DefaultTables> {
    let inventory_row = ["Zm05", "Xinv", "1", "0", "0", slots, "0", "0", "1", "0"];
    let ordinary_row = ["Za05", "Xother", "1", "0", "0", "0", "0", "0", "0", "0"];
    let mut rows = vec![inventory_row.as_slice()];
    if ordinary {
        rows.push(ordinary_row.as_slice());
    }
    let data = super::super::super::sylk(
        &[
            "alias",
            "code",
            "levels",
            "reqLevel",
            "levelSkip",
            "DataA1",
            "DataB1",
            "DataC1",
            "DataD1",
            "DataE1",
        ],
        &rows,
    );
    let metadata = super::super::super::sylk(
        &[
            "ID",
            "field",
            "slk",
            "index",
            "type",
            "category",
            "data",
            "useSpecific",
            "maxVal",
        ],
        &[
            &[
                "alev",
                "levels",
                "AbilityData",
                "-1",
                "int",
                "data",
                "0",
                "",
                "1",
            ],
            &[
                "inv1",
                "Data",
                "AbilityData",
                "-1",
                "int",
                "data",
                "1",
                "Zm05",
                "9",
            ],
            &[
                "inv2",
                "Data",
                "AbilityData",
                "-1",
                "bool",
                "data",
                "2",
                "",
                "1",
            ],
            &[
                "inv3",
                "Data",
                "AbilityData",
                "-1",
                "bool",
                "data",
                "3",
                "",
                "1",
            ],
            &[
                "inv4",
                "Data",
                "AbilityData",
                "-1",
                "bool",
                "data",
                "4",
                "",
                "1",
            ],
            &[
                "inv5",
                "Data",
                "AbilityData",
                "-1",
                "bool",
                "data",
                "5",
                "",
                "1",
            ],
        ],
    );
    Arc::new(
        pcx_objects::editor::defaults::DefaultTables::from_bytes(
            pcx_objects::editor::defaults::Identity {
                install: super::super::super::source().install,
                edition_version: "synthetic capability".into(),
            },
            &[
                (SlkId::AbilityData.path(), &data),
                (SlkId::AbilityMetaData.path(), &metadata),
            ],
            &[],
            pcx_objects::editor::EditorReadLimits {
                max_listed_paths: 2,
                max_asset_bytes: 16384,
                max_aggregate_input_bytes: 32768,
            },
        )
        .unwrap(),
    )
}

fn mode1_capability_fixture(
    alias: &'static str,
    inventory: Option<&str>,
    mode1: bool,
) -> (Vm, HandleId, HandleId) {
    let script = format!(
        "{EVENTS}\ntype item extends widget\nnative CreateItem takes integer kind, real x, real y returns item\nnative UnitAddItem takes unit u, item i returns boolean\nnative UnitAddAbility takes unit u, integer a returns boolean\nnative UnitRemoveAbility takes unit u, integer a returns boolean\n"
    );
    let orders = super::super::super::inventory::order_inputs();
    let registry = Arc::clone(&orders.0);
    fixture_with_training_refunds_configured(
        &[profile_field(b"T009", "Upgrade", "unitList", "")],
        4,
        (
            0.37,
            Some(0.61),
            Some(crate::training_rules::UpgradePolicy {
                refund_rate: 0.23,
                relative_cost: false,
                damage_penalty: false,
                in_progress_id_change: mode1,
            }),
        ),
        true,
        orders,
        false,
        (&script, |mut host| {
            let (health, numeric) = crate::player_handicap::tests::health_rules_with_bias(0.13);
            host.training_health_fixture(health, numeric);
            let catalog = host.unit_catalog().unwrap();
            host.construction_test_catalog(Arc::new(Mode1AbilityCatalog {
                inner: Arc::new(UpgradePoolCatalog {
                    inner: Arc::new(UpgradeCatalog(catalog)),
                    edits: Arc::new(std::sync::Mutex::new(UpgradePoolEdits {
                        hp: "53",
                        collision: None,
                    })),
                }),
                alias,
            }));
            let tables = mode1_capability_tables("2", true);
            let origin = crate::scripts::AssetIdentity {
                source: tables.identity().install.clone(),
                edition: "synthetic".into(),
                version: "synthetic".into(),
            };
            host = host
                .with_hero_skills(
                    tables,
                    origin,
                    Default::default(),
                    super::super::hero_rules().0,
                    crate::playercolor_host::HeroBudget {
                        abilities_per_unit: 8,
                        overlay_objects: 0,
                        modifications_per_ability: 0,
                    },
                )
                .unwrap();
            if let Some(slots) = inventory {
                let tables = mode1_capability_tables(
                    if slots == "missing" { "2" } else { slots },
                    slots != "missing",
                );
                let rules = crate::inventory::Rules::read(
                    tables,
                    Default::default(),
                    Arc::clone(&registry),
                    &[(
                        "synthetic capability ranges",
                        b"[Misc]\nPickupItemRange=5\nDropItemRange=7\nGiveItemRange=9",
                    )],
                    1024,
                )
                .unwrap();
                let catalog = host.unit_catalog().unwrap();
                host = host
                    .with_item_catalog(
                        catalog,
                        super::super::super::source(),
                        crate::playercolor_host::ItemBudget {
                            max_records: 8,
                            max_retained_fields: 16,
                            max_modifications: 0,
                        },
                    )
                    .unwrap()
                    .with_inventory(
                        rules,
                        crate::inventory::InventoryBudget {
                            max_slots_per_unit: 9,
                            max_pending_orders: 4,
                        },
                    )
                    .unwrap();
            }
            host
        }),
    )
}

#[test]
fn structure_upgrade_mode1_ability_changes_refuse_before_mutation_but_noops_and_mode0_remain_valid()
{
    for mode1 in [true, false] {
        for adding in [true, false] {
            let (mut vm, actor, producer) = mode1_capability_fixture("Za05", Some("2"), mode1);
            let owner = vm.host().inner.executed_unit(actor).unwrap().owner;
            fund(&mut vm, owner, 100, 100);
            let h = &mut vm.host().inner;
            assert!(
                h.set_ai_produce(4, 1, i32::from_be_bytes(*b"d001"), -1)
                    .unwrap()
            );
            assert_eq!(
                h.native(
                    "UnitAddAbility",
                    &[
                        Value::Handle(producer),
                        Value::Int(i32::from_be_bytes(*b"Za05"))
                    ]
                )
                .unwrap(),
                Value::Bool(false)
            );
            assert_eq!(
                h.native(
                    "UnitRemoveAbility",
                    &[
                        Value::Handle(producer),
                        Value::Int(i32::from_be_bytes(*b"Zm05"))
                    ]
                )
                .unwrap(),
                Value::Bool(false)
            );
            let before = h.executed_unit(producer).unwrap().clone();
            let queue = h.unit_training_queue(producer).unwrap();
            let result = h.native(
                if adding {
                    "UnitAddAbility"
                } else {
                    "UnitRemoveAbility"
                },
                &[
                    Value::Handle(producer),
                    Value::Int(i32::from_be_bytes(if adding { *b"Zm05" } else { *b"Za05" })),
                ],
            );
            if mode1 {
                assert!(
                    result
                        .unwrap_err()
                        .contains("mode1 upgrade ability changes")
                );
                assert_eq!(h.executed_unit(producer).unwrap(), &before);
                assert_eq!(h.unit_training_queue(producer).unwrap(), queue);
                assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 57);
                assert!(h.cancel_unit_training(producer, 0).unwrap());
            } else {
                assert_eq!(result.unwrap(), Value::Bool(true));
            }
        }
    }
}

#[test]
fn structure_upgrade_mode1_inventory_source_capability_and_errors_refuse_before_debit() {
    for (alias, inventory) in [("Zm05", "2"), ("Zm05", "bogus"), ("Za05", "missing")] {
        let (mut vm, actor, producer) = mode1_capability_fixture(alias, Some(inventory), true);
        let owner = vm.host().inner.executed_unit(actor).unwrap().owner;
        fund(&mut vm, owner, 100, 100);
        let h = &mut vm.host().inner;
        let before = h.executed_unit(producer).unwrap().clone();
        let handles = h.inner().handles();
        let random = h.script_random_state().cloned();
        assert!(
            h.set_ai_produce(4, 1, i32::from_be_bytes(*b"d001"), -1)
                .is_err(),
            "{alias} {inventory}"
        );
        assert_eq!(h.executed_unit(producer).unwrap(), &before);
        assert!(h.unit_training_queue(producer).unwrap().is_empty());
        assert_eq!(h.inner().handles(), handles);
        assert_eq!(h.script_random_state(), random.as_ref());
        assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 100);
    }
}

#[test]
fn structure_upgrade_mode1_unadmitted_inventory_family_keeps_item_mutations_unavailable() {
    let (mut vm, actor, producer) = mode1_capability_fixture("Zm05", None, true);
    let owner = vm.host().inner.executed_unit(actor).unwrap().owner;
    fund(&mut vm, owner, 100, 100);
    let h = &mut vm.host().inner;
    assert!(
        h.set_ai_produce(4, 1, i32::from_be_bytes(*b"d001"), -1)
            .unwrap()
    );
    let before = h.executed_unit(producer).unwrap().clone();
    assert!(
        h.native("UnitAddItem", &[Value::Handle(producer), Value::Null])
            .is_err()
    );
    assert_eq!(h.executed_unit(producer).unwrap(), &before);
    assert!(h.cancel_unit_training(producer, 0).unwrap());
}

#[test]
fn structure_upgrade_counts_use_pending_target_without_unlocking_its_own_technology_in_either_mode()
{
    for mode1 in [false, true] {
        for action in [
            "finish",
            "cancel",
            "KillUnit",
            "RemoveUnit",
            "transfer",
            "transfer-remove",
        ] {
            let (mut vm, actor, producer) = upgrade_pool_fixture_with_mode(
                Arc::new(std::sync::Mutex::new(UpgradePoolEdits {
                    hp: "53",
                    collision: None,
                })),
                mode1,
            );
            let h = &mut vm.host().inner;
            let owner = h.executed_unit(actor).unwrap().owner;
            let Value::Handle(recipient) = h.native("Player", &[Value::Int(5)]).unwrap() else {
                panic!("player")
            };
            let ctx = Arc::clone(h.player_context().unwrap());
            h.admit_upgrade_research(&ctx, crate::upgrade_research::fixture(&ctx.sources.catalog))
                .unwrap();
            let count = |h: &mut ObjectHost, player, code, specific| {
                h.native(
                    "GetPlayerTechCount",
                    &[
                        Value::Handle(player),
                        Value::Int(i32::from_be_bytes(code)),
                        Value::Bool(specific),
                    ],
                )
                .unwrap()
            };
            assert_eq!(count(h, owner, *b"b001", true), Value::Int(1));
            assert!(
                h.set_ai_produce(4, 1, i32::from_be_bytes(*b"d001"), -1)
                    .unwrap()
            );
            assert_eq!(count(h, owner, *b"b001", true), Value::Int(0));
            assert_eq!(count(h, owner, *b"b001", false), Value::Int(1));
            assert_eq!(count(h, owner, *b"d001", true), Value::Int(0));
            assert_eq!(count(h, owner, *b"d001", false), Value::Int(0));
            assert_eq!(
                h.native(
                    "GetPlayerTechResearched",
                    &[
                        Value::Handle(owner),
                        Value::Int(i32::from_be_bytes(*b"d001")),
                        Value::Bool(false)
                    ]
                )
                .unwrap(),
                Value::Bool(false)
            );
            assert_eq!(
                h.native(
                    "GetPlayerTechResearched",
                    &[
                        Value::Handle(owner),
                        Value::Int(i32::from_be_bytes(*b"b001")),
                        Value::Bool(false)
                    ]
                )
                .unwrap(),
                Value::Bool(true)
            );
            assert_eq!(player_count(h, "GetPlayerStructureCount", owner, false), 0);
            assert_eq!(player_count(h, "GetPlayerStructureCount", owner, true), 1);
            match action {
                "cancel" => {
                    assert!(h.cancel_unit_training(producer, 0).unwrap());
                }
                "KillUnit" | "RemoveUnit" => {
                    h.native(action, &[Value::Handle(producer)]).unwrap();
                }
                "transfer" | "transfer-remove" => {
                    h.native(
                        "SetUnitOwner",
                        &[
                            Value::Handle(producer),
                            Value::Handle(recipient),
                            Value::Bool(false),
                        ],
                    )
                    .unwrap();
                    assert_eq!(count(h, owner, *b"b001", false), Value::Int(0));
                    assert_eq!(count(h, recipient, *b"b001", false), Value::Int(1));
                    assert_eq!(count(h, recipient, *b"d001", false), Value::Int(0));
                }
                "finish" => {}
                _ => unreachable!(),
            }
            let current_owner = if action.starts_with("transfer") {
                recipient
            } else {
                owner
            };
            if action == "transfer-remove" {
                h.native("RemoveUnit", &[Value::Handle(producer)]).unwrap();
            }
            if matches!(action, "RemoveUnit" | "transfer-remove") {
                assert_eq!(count(h, current_owner, *b"b001", true), Value::Int(0));
                assert_eq!(count(h, current_owner, *b"b001", false), Value::Int(1));
                assert_eq!(count(h, current_owner, *b"d001", true), Value::Int(0));
                assert_eq!(count(h, current_owner, *b"d001", false), Value::Int(0));
                assert_eq!(
                    player_count(h, "GetPlayerStructureCount", current_owner, false),
                    0
                );
                assert_eq!(
                    player_count(h, "GetPlayerStructureCount", current_owner, true),
                    1
                );
            }
            if action == "KillUnit" {
                assert_eq!(count(h, owner, *b"b001", false), Value::Int(0));
                assert_eq!(player_count(h, "GetPlayerStructureCount", owner, true), 0);
            }
            step(&mut vm, 20.);
            let h = &mut vm.host().inner;
            let final_owner = if action.starts_with("transfer") {
                recipient
            } else {
                owner
            };
            let completed = matches!(action, "finish" | "transfer");
            let cancelled = action == "cancel";
            assert_eq!(
                count(h, final_owner, *b"d001", true),
                Value::Int(i32::from(completed))
            );
            assert_eq!(
                count(h, final_owner, *b"b001", true),
                Value::Int(i32::from(cancelled))
            );
            assert_eq!(
                count(h, final_owner, *b"b001", false),
                Value::Int(i32::from(completed || cancelled))
            );
            assert_eq!(
                player_count(h, "GetPlayerStructureCount", final_owner, false),
                i32::from(completed || cancelled)
            );
            assert_eq!(
                player_count(h, "GetPlayerStructureCount", final_owner, true),
                i32::from(completed || cancelled)
            );
        }
    }
}

#[test]
fn structure_upgrade_mode1_later_inventory_admission_cannot_change_its_source_capability_class() {
    let (mut vm, _, producer) = mode1_capability_fixture("Zm05", None, true);
    let h = &mut vm.host().inner;
    let owner = h.executed_unit(producer).unwrap().owner;
    let ctx = Arc::clone(h.player_context().unwrap());
    fund(&mut vm, owner, 100, 100);
    let h = &mut vm.host().inner;
    assert!(
        h.set_ai_produce(4, 1, i32::from_be_bytes(*b"d001"), -1)
            .unwrap()
    );
    let catalog = h.unit_catalog().unwrap();
    let h = std::mem::replace(h, super::super::super::object(&ctx, 64));
    let rules = crate::inventory::Rules::read(
        mode1_capability_tables("2", true),
        Default::default(),
        super::super::super::inventory::order_inputs().0,
        &[(
            "synthetic ranges",
            b"[Misc]\nPickupItemRange=5\nDropItemRange=7\nGiveItemRange=9",
        )],
        1024,
    )
    .unwrap();
    let result = h
        .with_item_catalog(
            catalog,
            super::super::super::source(),
            crate::playercolor_host::ItemBudget {
                max_records: 8,
                max_retained_fields: 16,
                max_modifications: 0,
            },
        )
        .unwrap()
        .with_inventory(
            rules,
            crate::inventory::InventoryBudget {
                max_slots_per_unit: 9,
                max_pending_orders: 4,
            },
        );
    match result {
        Ok(_) => panic!("pending inventory source class changed"),
        Err(error) => assert!(
            error
                .to_string()
                .contains("mode1 upgrade inventory capability"),
            "{error}"
        ),
    }
}

struct UpgradeRequirementCatalog(Arc<dyn pcx_sim::world::ObjectCatalog + Send + Sync>);
impl pcx_sim::world::ObjectCatalog for UpgradeRequirementCatalog {
    fn resolve(&self, code: [u8; 4]) -> Result<Definition, pcx_sim::world::ResolutionProblem> {
        let mut definition = self.0.resolve(code)?;
        if code == *b"u001" {
            definition.fields.get_mut(b"T002").unwrap().value = Ok(FieldValue::Cell("d001".into()));
        }
        Ok(definition)
    }
}

#[test]
fn structure_upgrade_pending_target_cannot_supply_training_requirement_until_completion() {
    for mode1 in [false, true] {
        let (mut vm, actor, producer) = upgrade_pool_fixture_configured(
            Arc::new(std::sync::Mutex::new(UpgradePoolEdits {
                hp: "53",
                collision: None,
            })),
            mode1,
            |mut host| {
                let catalog = host.unit_catalog().unwrap();
                host.construction_test_catalog(Arc::new(UpgradeRequirementCatalog(catalog)));
                host
            },
        );
        let owner = vm.host().inner.executed_unit(actor).unwrap().owner;
        fund(&mut vm, owner, 1000, 1000);
        let h = &mut vm.host().inner;
        let ctx = Arc::clone(h.player_context().unwrap());
        h.admit_upgrade_research(&ctx, crate::upgrade_research::fixture(&ctx.sources.catalog))
            .unwrap();
        let idle = h
            .native(
                "CreateUnit",
                &[
                    Value::Handle(owner),
                    Value::Int(i32::from_be_bytes(*b"b001")),
                    Value::Real(48.),
                    Value::Real(48.),
                    Value::Real(0.),
                ],
            )
            .unwrap();
        let order = [idle.clone(), Value::Int(i32::from_be_bytes(*b"u001"))];
        assert_eq!(
            h.native("IssueImmediateOrderById", &order).unwrap(),
            Value::Bool(false)
        );
        assert!(
            h.set_ai_produce(4, 1, i32::from_be_bytes(*b"d001"), -1)
                .unwrap()
        );
        assert!(h.producer_has_training(producer));
        let bank_before = bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD");
        assert_eq!(
            h.native("IssueImmediateOrderById", &order).unwrap(),
            Value::Bool(false)
        );
        assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), bank_before);
        step(&mut vm, 20.);
        let h = &mut vm.host().inner;
        assert_eq!(
            h.native("IssueImmediateOrderById", &order).unwrap(),
            Value::Bool(true)
        );
        let Value::Handle(idle) = idle else {
            panic!("unit")
        };
        assert_eq!(h.unit_training_queue(idle).unwrap().len(), 1);
        assert!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD") < bank_before);
    }
}

#[test]
fn technology_removed_unknown_category_retires_before_any_missing_liveness_error() {
    let (mut vm, actor, _) = fixture();
    let h = &mut vm.host().inner;
    let owner = h.executed_unit(actor).unwrap().owner;
    let ctx = Arc::clone(h.player_context().unwrap());
    h.admit_upgrade_research(&ctx, crate::upgrade_research::fixture(&ctx.sources.catalog))
        .unwrap();
    // Synthetic partial admission: this unit has neither liveness subsystem.
    h.training_unadmitted_liveness_fixture(actor);
    h.native("RemoveUnit", &[Value::Handle(actor)]).unwrap();
    let query = |h: &mut ObjectHost| {
        h.native(
            "GetPlayerTechCount",
            &[
                Value::Handle(owner),
                Value::Int(i32::from_be_bytes(*b"u001")),
                Value::Bool(true),
            ],
        )
    };
    assert!(
        query(h)
            .unwrap_err()
            .contains("removed technology liveness is not admitted")
    );
    step(&mut vm, 1.);
    let h = &mut vm.host().inner;
    assert_eq!(
        query(h),
        Ok(Value::Int(0)),
        "retired unknown unit must no longer poison the query"
    );
    h.native(
        "CreateUnit",
        &[
            Value::Handle(owner),
            Value::Int(i32::from_be_bytes(*b"u001")),
            Value::Real(48.),
            Value::Real(48.),
            Value::Real(0.),
        ],
    )
    .unwrap();
    assert_eq!(
        query(h),
        Ok(Value::Int(1)),
        "other living providers remain countable"
    );
}

struct UpgradeFoodCatalog {
    inner: Arc<dyn pcx_sim::world::ObjectCatalog + Send + Sync>,
    target_used: &'static str,
    target_cap: &'static str,
    broken: Arc<std::sync::Mutex<Option<&'static str>>>,
    actor_cap: &'static str,
}
impl pcx_sim::world::ObjectCatalog for UpgradeFoodCatalog {
    fn resolve(&self, code: [u8; 4]) -> Result<Definition, pcx_sim::world::ResolutionProblem> {
        let mut definition = self.inner.resolve(code)?;
        if code == *b"b001" || code == *b"d001" {
            for (id, value) in [
                (
                    b"T006",
                    if code == *b"b001" {
                        "2"
                    } else {
                        self.target_used
                    },
                ),
                (
                    b"T007",
                    if code == *b"b001" {
                        "13"
                    } else {
                        self.target_cap
                    },
                ),
            ] {
                definition.fields.get_mut(id).unwrap().value = Ok(FieldValue::Cell(value.into()));
            }
            if code == *b"d001"
                && let Some(column) = *self.broken.lock().unwrap()
            {
                let id = if column == "fused" { b"T006" } else { b"T007" };
                definition.fields.get_mut(id).unwrap().value =
                    Ok(FieldValue::Cell("broken".into()));
            }
        } else if code == *b"u001" {
            definition.fields.get_mut(b"T007").unwrap().value =
                Ok(FieldValue::Cell(self.actor_cap.into()));
        }
        Ok(definition)
    }
}

fn upgrade_food_fixture(
    mode1: bool,
    used: &'static str,
    cap: &'static str,
    actor_cap: &'static str,
    broken: Arc<std::sync::Mutex<Option<&'static str>>>,
) -> (Vm, HandleId, HandleId) {
    let (mut vm, actor, producer) = upgrade_pool_fixture_configured(
        Arc::new(std::sync::Mutex::new(UpgradePoolEdits {
            hp: "53",
            collision: None,
        })),
        mode1,
        |mut host| {
            let catalog = host.unit_catalog().unwrap();
            host.construction_test_catalog(Arc::new(UpgradeFoodCatalog {
                inner: catalog,
                target_used: used,
                target_cap: cap,
                actor_cap,
                broken,
            }));
            host.with_unit_food_use(8).unwrap()
        },
    );
    let owner = vm.host().inner.executed_unit(actor).unwrap().owner;
    for (name, column) in [
        ("PLAYER_STATE_RESOURCE_FOOD_USED", "fused"),
        ("PLAYER_STATE_RESOURCE_FOOD_CAP", "fmade"),
    ] {
        let state = vm.global(name);
        let h = &mut vm.host().inner;
        let current = h.test_live_food(owner, column).unwrap();
        h.native(
            "SetPlayerState",
            &[Value::Handle(owner), state, Value::Int(current)],
        )
        .unwrap();
    }
    (vm, actor, producer)
}

#[test]
fn structure_upgrade_food_uses_target_cost_original_capacity_and_source_reenrollment() {
    for mode1 in [false, true] {
        for used in ["2", "5"] {
            for cancel in [false, true] {
                let (mut vm, actor, producer) = upgrade_food_fixture(
                    mode1,
                    used,
                    "21",
                    "0",
                    Arc::new(std::sync::Mutex::new(None)),
                );
                let owner = vm.host().inner.executed_unit(actor).unwrap().owner;
                let used_state = vm.global("PLAYER_STATE_RESOURCE_FOOD_USED");
                let cap_state = vm.global("PLAYER_STATE_RESOURCE_FOOD_CAP");
                let food = |h: &mut ObjectHost| {
                    [used_state.clone(), cap_state.clone()].map(|state| {
                        h.native("GetPlayerState", &[Value::Handle(owner), state])
                            .unwrap()
                    })
                };
                let h = &mut vm.host().inner;
                assert_eq!(food(h), [Value::Int(5), Value::Int(13)]);
                h.native(
                    "SetUnitUseFood",
                    &[Value::Handle(producer), Value::Bool(false)],
                )
                .unwrap();
                assert_eq!(food(h), [Value::Int(3), Value::Int(13)]);
                assert!(
                    h.set_ai_produce(4, 1, i32::from_be_bytes(*b"d001"), -1)
                        .unwrap()
                );
                let pending_used = 3 + used.parse::<i32>().unwrap();
                assert_eq!(food(h), [Value::Int(pending_used), Value::Int(13)]);
                h.native("PauseUnit", &[Value::Handle(producer), Value::Bool(true)])
                    .unwrap();
                step(&mut vm, 3.);
                let h = &mut vm.host().inner;
                assert_eq!(food(h), [Value::Int(pending_used), Value::Int(13)]);
                h.native(
                    "SetUnitUseFood",
                    &[Value::Handle(producer), Value::Bool(true)],
                )
                .unwrap();
                let disable = h.native(
                    "SetUnitUseFood",
                    &[Value::Handle(producer), Value::Bool(false)],
                );
                let safely_disabled = mode1 || used == "2";
                if safely_disabled {
                    disable.unwrap();
                    assert_eq!(food(h), [Value::Int(3), Value::Int(13)]);
                } else {
                    assert!(
                        disable
                            .unwrap_err()
                            .contains("mode0 changed-food pending toggle")
                    );
                    assert_eq!(food(h), [Value::Int(pending_used), Value::Int(13)]);
                }
                if cancel {
                    assert!(h.cancel_unit_training(producer, 0).unwrap());
                } else {
                    h.native("PauseUnit", &[Value::Handle(producer), Value::Bool(false)])
                        .unwrap();
                }
                step(&mut vm, 20.);
                let h = &mut vm.host().inner;
                assert_eq!(
                    food(h),
                    if cancel {
                        [Value::Int(5), Value::Int(13)]
                    } else {
                        [
                            Value::Int(if safely_disabled { 3 } else { pending_used }),
                            Value::Int(21),
                        ]
                    }
                );
                assert!(!h.producer_has_training(producer));
            }
        }
    }
}

#[test]
fn structure_upgrade_changed_food_transfer_refuses_before_owner_finance_and_keeps_recovery() {
    for mode1 in [false, true] {
        for cancel in [false, true] {
            let (mut vm, actor, producer) =
                upgrade_food_fixture(mode1, "5", "21", "0", Arc::new(std::sync::Mutex::new(None)));
            let owner = vm.host().inner.executed_unit(actor).unwrap().owner;
            let h = &mut vm.host().inner;
            let Value::Handle(recipient) = h.native("Player", &[Value::Int(5)]).unwrap() else {
                panic!("player")
            };
            assert!(
                h.set_ai_produce(4, 1, i32::from_be_bytes(*b"d001"), -1)
                    .unwrap()
            );
            let before: Vec<_> = h
                .executed_units()
                .map(|(id, record)| (id, record.clone()))
                .collect();
            let queue = h.unit_training_queue(producer).unwrap();
            let banks = [owner, recipient].map(|player| {
                [
                    bank(h, player, "PLAYER_STATE_RESOURCE_GOLD"),
                    bank(h, player, "PLAYER_STATE_RESOURCE_LUMBER"),
                ]
            });
            h.native(
                "SetUnitOwner",
                &[
                    Value::Handle(producer),
                    Value::Handle(owner),
                    Value::Bool(false),
                ],
            )
            .unwrap();
            let error = h
                .native(
                    "SetUnitOwner",
                    &[
                        Value::Handle(producer),
                        Value::Handle(recipient),
                        Value::Bool(false),
                    ],
                )
                .unwrap_err();
            assert!(
                error.contains("changed-food upgrade ownership transfer"),
                "{error}"
            );
            assert_eq!(
                h.executed_units()
                    .map(|(id, record)| (id, record.clone()))
                    .collect::<Vec<_>>(),
                before
            );
            assert_eq!(h.unit_training_queue(producer).unwrap(), queue);
            assert_eq!(
                [owner, recipient].map(|player| [
                    bank(h, player, "PLAYER_STATE_RESOURCE_GOLD"),
                    bank(h, player, "PLAYER_STATE_RESOURCE_LUMBER")
                ]),
                banks
            );
            assert!(h.take_fired_event().is_none());
            if cancel {
                assert!(h.cancel_unit_training(producer, 0).unwrap());
            } else {
                step(&mut vm, 20.);
            }
            assert!(!vm.host().inner.producer_has_training(producer));
        }
    }
}

#[test]
fn structure_upgrade_food_source_errors_and_future_capacity_overflow_are_atomic() {
    for mode1 in [false, true] {
        for column in ["fused", "fmade"] {
            for stage in ["start", "cancel", "owner"] {
                let broken = Arc::new(std::sync::Mutex::new(None));
                let (mut vm, actor, producer) =
                    upgrade_food_fixture(mode1, "2", "13", "0", Arc::clone(&broken));
                let h = &mut vm.host().inner;
                let owner = h.executed_unit(actor).unwrap().owner;
                let Value::Handle(recipient) = h.native("Player", &[Value::Int(5)]).unwrap() else {
                    panic!("player")
                };
                if stage != "start" {
                    assert!(
                        h.set_ai_produce(4, 1, i32::from_be_bytes(*b"d001"), -1)
                            .unwrap()
                    );
                }
                let before = h.executed_unit(producer).unwrap().clone();
                let queue = h.unit_training_queue(producer).unwrap();
                let money = bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD");
                let handles = h.inner().handles();
                let random = h.script_random_state().cloned();
                *broken.lock().unwrap() = Some(column);
                let refused = match stage {
                    "start" => h
                        .set_ai_produce(4, 1, i32::from_be_bytes(*b"d001"), -1)
                        .is_err(),
                    "cancel" => h.cancel_unit_training(producer, 0).is_err(),
                    "owner" => h
                        .native(
                            "SetUnitOwner",
                            &[
                                Value::Handle(producer),
                                Value::Handle(recipient),
                                Value::Bool(false),
                            ],
                        )
                        .is_err(),
                    _ => unreachable!(),
                };
                assert!(refused, "{mode1} {column} {stage}");
                assert_eq!(h.executed_unit(producer).unwrap(), &before);
                assert_eq!(h.unit_training_queue(producer).unwrap(), queue);
                assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), money);
                assert_eq!(h.inner().handles(), handles);
                assert_eq!(h.script_random_state(), random.as_ref());
                *broken.lock().unwrap() = None;
                if stage != "start" {
                    assert!(h.cancel_unit_training(producer, 0).unwrap());
                }
            }
        }
        let (mut vm, actor, producer) = upgrade_food_fixture(
            mode1,
            "5",
            "2147483647",
            "3",
            Arc::new(std::sync::Mutex::new(None)),
        );
        let h = &mut vm.host().inner;
        let owner = h.executed_unit(actor).unwrap().owner;
        let before = h.executed_unit(producer).unwrap().clone();
        let error = h
            .set_ai_produce(4, 1, i32::from_be_bytes(*b"d001"), -1)
            .unwrap_err();
        assert!(
            error.to_string().contains("upgrade food counter overflow"),
            "{error}"
        );
        assert_eq!(h.executed_unit(producer).unwrap(), &before);
        assert!(h.unit_training_queue(producer).unwrap().is_empty());
        assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 100);
    }
}

#[test]
fn structure_upgrade_food_death_and_equal_food_transfer_keep_canonical_owners_without_refund() {
    for mode1 in [false, true] {
        for transfer in [false, true] {
            let (mut vm, actor, producer) =
                upgrade_food_fixture(mode1, "2", "13", "0", Arc::new(std::sync::Mutex::new(None)));
            let h = &mut vm.host().inner;
            let owner = h.executed_unit(actor).unwrap().owner;
            let Value::Handle(recipient) = h.native("Player", &[Value::Int(5)]).unwrap() else {
                panic!("player")
            };
            let prior_recipient = [
                bank(h, recipient, "PLAYER_STATE_RESOURCE_FOOD_USED"),
                bank(h, recipient, "PLAYER_STATE_RESOURCE_FOOD_CAP"),
            ];
            assert!(
                h.set_ai_produce(4, 1, i32::from_be_bytes(*b"d001"), -1)
                    .unwrap()
            );
            if transfer {
                h.native(
                    "SetUnitOwner",
                    &[
                        Value::Handle(producer),
                        Value::Handle(recipient),
                        Value::Bool(false),
                    ],
                )
                .unwrap();
                assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_FOOD_USED"), 3);
                assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_FOOD_CAP"), 0);
                assert_eq!(
                    bank(h, recipient, "PLAYER_STATE_RESOURCE_FOOD_USED"),
                    prior_recipient[0] + 2
                );
                assert_eq!(
                    bank(h, recipient, "PLAYER_STATE_RESOURCE_FOOD_CAP"),
                    prior_recipient[1] + 13
                );
            } else {
                h.native("KillUnit", &[Value::Handle(producer)]).unwrap();
                h.native("KillUnit", &[Value::Handle(producer)]).unwrap();
                assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_FOOD_USED"), 3);
                assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_FOOD_CAP"), 0);
            }
            assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 57);
            step(&mut vm, 20.);
            let h = &mut vm.host().inner;
            assert!(!h.producer_has_training(producer));
            assert_eq!(bank(h, owner, "PLAYER_STATE_RESOURCE_GOLD"), 57);
        }
    }
}

fn timed_heading_production_fixture(mode1: bool) -> (Vm, HandleId, HandleId) {
    let (image, origin, numeric, budget) =
        crate::unit_activity::heading::tests::selected_numeric_image();
    let registry = crate::campaign_client::order_registry(&image, origin.clone()).unwrap();
    let admitted = crate::campaign_client::unit_activity(&image, origin, &registry)
        .unwrap()
        .with_heading(&image, &numeric, budget)
        .unwrap();
    let heading = admitted.heading_rules().unwrap().clone();
    let properties = heading.profile.as_ref().unwrap();
    let fields = vec![
        column(b"W001", SlkId::UnitWeapons, "weapsOn", FieldKind::Int, "0"),
        profile_field(b"T011", "Researches", "upgradeList", "R001"),
        column(
            b"Shtr",
            SlkId::UnitData,
            &properties.turn_column,
            FieldKind::Real,
            "0.5",
        ),
        column(
            b"Shwi",
            SlkId::UnitData,
            &properties.window_column,
            FieldKind::Real,
            "53",
        ),
        column(
            b"Shsi",
            SlkId::UnitData,
            &properties.selector_column,
            FieldKind::Int,
            "5",
        ),
    ];
    let (registry, mut activity) = super::super::super::activity::rules();
    activity.heading = Some(heading);
    let script =
        format!("native SetUnitFacingTimed takes unit u, real a, real d returns nothing\n{EVENTS}");
    let (mut vm, actor, producer) = fixture_with_training_refunds_configured(
        &fields,
        4,
        (
            0.37,
            Some(0.61),
            Some(crate::training_rules::UpgradePolicy {
                refund_rate: 0.23,
                relative_cost: false,
                damage_penalty: false,
                in_progress_id_change: mode1,
            }),
        ),
        true,
        (registry, activity),
        false,
        (&script, |mut host| {
            let (health, rounding) = crate::player_handicap::tests::health_rules_with_bias(0.13);
            host.training_health_fixture(health, rounding);
            let catalog = host.unit_catalog().unwrap();
            host.construction_test_catalog(Arc::new(UpgradePoolCatalog {
                inner: Arc::new(UpgradeCatalog(Arc::new(AiProductionCatalog(catalog)))),
                edits: Arc::new(std::sync::Mutex::new(UpgradePoolEdits {
                    hp: "53",
                    collision: None,
                })),
            }));
            host.with_script_numeric(numeric)
        }),
    );
    let h = &mut vm.host().inner;
    let context = Arc::clone(h.player_context().unwrap());
    h.admit_upgrade_research(
        &context,
        crate::upgrade_research::fixture_with_research(
            &context.sources.catalog,
            vec![(
                i32::from_be_bytes(RESEARCHED),
                1,
                [20, 0, 10, 0, 7, 0],
                vec![vec![]],
            )],
        ),
    )
    .unwrap();
    h.admit_native_game_clock().unwrap();
    assert!(
        h.pace_native_game_clock(std::time::Duration::ZERO, &mut 100)
            .unwrap()
    );
    (vm, actor, producer)
}

#[test]
#[ignore = "requires PCX_WAR3_EXE; internal AI production paths during a source-bound static heading"]
fn timed_controller_internal_ai_training_research_and_both_upgrade_modes_refuse_atomically_and_recover()
 {
    for mode1 in [false, true] {
        for route in 0..3 {
            let (mut vm, actor, producer) = timed_heading_production_fixture(mode1);
            let owner = vm.host().inner.executed_unit(actor).unwrap().owner;
            fund(&mut vm, owner, 100, 100);
            let h = &mut vm.host().inner;
            h.native(
                "SetUnitFacingTimed",
                &[Value::Handle(producer), Value::Real(135.), Value::Real(1.)],
            )
            .unwrap();
            let units = h
                .executed_units()
                .map(|(id, r)| (id, r.clone()))
                .collect::<Vec<_>>();
            let queue = h.unit_training_queue(producer).unwrap();
            let bank_before = [
                "PLAYER_STATE_RESOURCE_GOLD",
                "PLAYER_STATE_RESOURCE_LUMBER",
                "PLAYER_STATE_RESOURCE_FOOD_USED",
            ]
            .map(|key| bank(h, owner, key));
            let clock = format!("{:?}", h.test_native_clock_state());
            let request = |h: &mut ObjectHost| match route {
                0 => h
                    .set_ai_produce(4, 1, i32::from_be_bytes(*b"u001"), -1)
                    .map(|_| ()),
                1 => h.set_ai_upgrade(4, i32::from_be_bytes(RESEARCHED)),
                _ => h
                    .set_ai_produce(4, 1, i32::from_be_bytes(*b"d001"), -1)
                    .map(|_| ()),
            };
            let error = request(h).unwrap_err().to_string();
            assert!(
                error.contains("static timed-facing relation"),
                "mode1={mode1} route={route}: {error}"
            );
            assert_eq!(
                h.executed_units()
                    .map(|(id, r)| (id, r.clone()))
                    .collect::<Vec<_>>(),
                units
            );
            assert_eq!(h.unit_training_queue(producer).unwrap(), queue);
            assert_eq!(
                [
                    "PLAYER_STATE_RESOURCE_GOLD",
                    "PLAYER_STATE_RESOURCE_LUMBER",
                    "PLAYER_STATE_RESOURCE_FOOD_USED"
                ]
                .map(|key| bank(h, owner, key)),
                bank_before
            );
            assert_eq!(format!("{:?}", h.test_native_clock_state()), clock);
            assert!(h.take_fired_event().is_none());
            let stop = h
                .standard_command_order(producer, crate::standard_command::Kind::Stop)
                .unwrap()
                .unwrap();
            assert_eq!(
                h.native(
                    "IssueImmediateOrderById",
                    &[Value::Handle(producer), Value::Int(stop)]
                )
                .unwrap(),
                Value::Bool(true)
            );
            request(h).unwrap();
            assert!(
                !h.unit_training_queue(producer).unwrap().is_empty(),
                "mode1={mode1} route={route}"
            );
            let before = h.executed_unit(producer).unwrap().clone();
            let queue = h.unit_training_queue(producer).unwrap();
            // Native SetUnitFacingTimed (0x4ab450..0x4ab594 -> 0x800140) does not refuse
            // active producers; the host skips installing a stale Target::Static while training.
            assert_eq!(
                h.native(
                    "SetUnitFacingTimed",
                    &[Value::Handle(producer), Value::Real(270.), Value::Real(1.)],
                )
                .unwrap(),
                Value::Null
            );
            assert!(h.require_no_static_heading(producer, "probe").is_ok());
            assert_eq!(h.executed_unit(producer).unwrap(), &before);
            assert_eq!(h.unit_training_queue(producer).unwrap(), queue);
        }
    }
}
