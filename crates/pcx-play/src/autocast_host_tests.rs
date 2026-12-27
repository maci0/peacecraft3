use super::*;

const SCRIPT: &str = r#"
globals
unit U=null
integer Seen=0
integer Issued=0
integer Current=0
unit Response=null
integer CallbackMode=0
endglobals
function main takes nothing returns nothing
set U=CreateUnit(Player(4),'u001',16.,16.,0.)
endfunction
function observe takes nothing returns nothing
set Seen=Seen+1
set Issued=GetIssuedOrderId()
set Current=GetUnitCurrentOrder(U)
set Response=GetTriggerUnit()
if CallbackMode==1 then
call IssuePointOrder(U,"gamma",72.,16.)
elseif CallbackMode==2 then
call IssueImmediateOrder(U,"beta")
elseif CallbackMode==3 then
call SetUnitMoveSpeed(U,-1.)
elseif CallbackMode==4 then
call PauseUnit(U,true)
endif
endfunction
function listen takes nothing returns nothing
local trigger t=CreateTrigger()
call TriggerRegisterUnitEvent(t,U,EVENT_UNIT_ISSUED_ORDER)
call TriggerAddAction(t,function observe)
set t=CreateTrigger()
call TriggerRegisterPlayerUnitEvent(t,Player(4),EVENT_PLAYER_UNIT_ISSUED_ORDER,null)
call TriggerAddAction(t,function observe)
endfunction
function listen_player takes nothing returns nothing
local trigger t=CreateTrigger()
call TriggerRegisterPlayerUnitEvent(t,Player(4),EVENT_PLAYER_UNIT_ISSUED_ORDER,null)
call TriggerAddAction(t,function observe)
endfunction
function off takes nothing returns boolean
return IssueImmediateOrder(U,"delta")
endfunction
function on takes nothing returns boolean
return IssueImmediateOrder(U,"repair")
endfunction
function onpeer takes nothing returns boolean
return IssueImmediateOrder(U,"gamma")
endfunction
function offid takes nothing returns boolean
return IssueImmediateOrderById(U,OrderId("delta"))
endfunction
function move takes nothing returns boolean
return IssuePointOrder(U,"gamma",72.,16.)
endfunction
function override_move takes nothing returns nothing
set CallbackMode=1
endfunction
function override_stop takes nothing returns nothing
set CallbackMode=2
endfunction
function callback_fault takes nothing returns nothing
set CallbackMode=3
endfunction
function callback_pause takes nothing returns nothing
set CallbackMode=4
endfunction
"#;
const PROFILE: &[u8] = b"[X002]\nOrderon=repair\nOrderoff=delta\n";
/// Same-group peer ability `X004` of class `X003`, toggled by `gamma`/`beta`.
const PEER_PROFILE: &[u8] =
    b"[X002]\nOrderon=repair\nOrderoff=delta\n[X004]\nOrderon=gamma\nOrderoff=beta\n";
const FIRST_TICK: f32 = 0.5;
const GROUP: u32 = 1;
fn enable() -> Option<crate::autocast_rules::Enable> {
    Some(crate::autocast_rules::Enable {
        group: GROUP,
        first_tick: FIRST_TICK,
    })
}
fn open(default: &str, present: bool) -> (Vm, HandleId) {
    open_with_profile(default, present, PROFILE)
}
fn open_with_profile(default: &str, present: bool, profile: &[u8]) -> (Vm, HandleId) {
    open_setup(
        default,
        if present { "X002" } else { "_" },
        profile,
        enable(),
    )
}
fn open_setup(
    default: &str,
    abilities: &str,
    profile: &[u8],
    enable: Option<crate::autocast_rules::Enable>,
) -> (Vm, HandleId) {
    let mut vm = open_setup_vm(default, abilities, profile, enable);
    vm.call("main", &[]).unwrap();
    let Value::Handle(unit) = vm.global("U") else {
        panic!("unit")
    };
    (vm, unit)
}
fn open_setup_vm(
    default: &str,
    abilities: &str,
    profile: &[u8],
    enable: Option<crate::autocast_rules::Enable>,
) -> Vm {
    open_setup_vm_with_code(default, abilities, profile, enable, *b"X001")
}
fn open_setup_vm_with_code(
    default: &str,
    abilities: &str,
    profile: &[u8],
    enable: Option<crate::autocast_rules::Enable>,
    code: [u8; 4],
) -> Vm {
    let mut fields = hero_fields("STR");
    fields.retain(|(id, _)| id != b"A008");
    fields.push(column(
        b"A008",
        SlkId::UnitAbilities,
        "abilList",
        FieldKind::Token,
        abilities,
    ));
    fields.push(column(
        b"A010",
        SlkId::UnitAbilities,
        "auto",
        FieldKind::Token,
        default,
    ));
    let (registry, activity) = super::super::activity::rules_with_repair();
    let class = |code: &[u8; 4], on: &str, off: &str| crate::autocast_rules::Class {
        code: *code,
        on: registry.id(on).unwrap(),
        off: registry.id(off).unwrap(),
        enable,
        tick: None,
        negative_filter: None,
        cooldown_pad: None,
        min_life_ratio: None,
    };
    let autocast = crate::autocast_rules::Rules {
        origin: registry.binding().origin.clone(),
        image_sha256: registry.binding().image_sha256,
        classes: [
            Some(class(&code, "repair", "delta")),
            // The peer class is registered only when a unit carries it: `gamma` and `beta` are
            // ordinary orders in the other tests.
            abilities
                .contains("X004")
                .then(|| class(b"X003", "gamma", "beta")),
        ]
        .into_iter()
        .flatten()
        .collect(),
        groups: vec![(code, GROUP), (*b"X003", GROUP)],
        alarm_code: Some(*b"X005"),
        mana_minimum: None,
        min_repair_time: None,
        clock: None,
        slow: None,
    };
    let mut rules = hero_rules().0;
    rules.binding.image_sha256 = autocast.image_sha256;
    let rules = rules.with_autocast(Ok(autocast));
    let data = sylk(
        &["alias", "code", "levels", "reqLevel", "levelSkip", "hero"],
        &[
            &[
                "X002",
                std::str::from_utf8(&code).unwrap(),
                "1",
                "0",
                "0",
                "0",
            ],
            &["X004", "X003", "1", "0", "0", "0"],
            &["X006", "X005", "1", "0", "0", "0"],
        ],
    );
    let tables = DefaultTables::from_bytes(
        Identity {
            install: source().install,
            edition_version: "fixture".into(),
        },
        &[(SlkId::AbilityData.path(), &data)],
        &[("Units\\HumanAbilityFunc.txt", profile)],
        pcx_objects::editor::EditorReadLimits {
            max_listed_paths: 4,
            max_asset_bytes: 65536,
            max_aggregate_input_bytes: 131072,
        },
    )
    .unwrap();
    let extra = format!(
        "{}\n{}\ntype playerunitevent extends eventid\nconstant native ConvertPlayerUnitEvent takes integer i returns playerunitevent\nnative RemoveUnit takes unit u returns nothing\nnative UnitIgnoreAlarm takes unit whichUnit, boolean flag returns boolean\nnative UnitIgnoreAlarmToggled takes unit whichUnit returns boolean\ntype gamecache extends agent\nnative InitGameCache takes string file returns gamecache\nnative StoreUnit takes gamecache c, string m, string k, unit u returns boolean\nconstant native GetIssuedOrderId takes nothing returns integer\nnative TriggerRegisterUnitEvent takes trigger t, unit u, unitevent e returns event\nnative TriggerRegisterPlayerUnitEvent takes trigger t, player p, playerunitevent e, boolexpr f returns event\nglobals\nconstant unitevent EVENT_UNIT_ISSUED_ORDER=ConvertUnitEvent(123)\nconstant playerunitevent EVENT_PLAYER_UNIT_ISSUED_ORDER=ConvertPlayerUnitEvent(-456)\nendglobals\n",
        enumeration::TRIGGERS,
        super::super::activity::ORDERS
    );
    let h = position_host_admitting(1000, 16, SCRIPT, &extra, &fields, |h| h)
        .with_order_registry(registry)
        .unwrap()
        .with_player_unit_events(8)
        .unwrap()
        .with_hero_skills(
            tables,
            crate::scripts::AssetIdentity {
                source: source().install,
                edition: "fixture".into(),
                version: "fixture".into(),
            },
            Default::default(),
            rules,
            crate::playercolor_host::HeroBudget {
                abilities_per_unit: 8,
                overlay_objects: 0,
                modifications_per_ability: 0,
            },
        )
        .unwrap();
    let mut h = h;
    h.admit_unit_activity(activity, 65536).unwrap();
    let context = Arc::clone(h.player_context().unwrap());
    context.scripts.clone().owned_vm(h)
}
#[test]
fn source_default_off_and_missing_ability_are_strict_non_mutating_false() {
    for (default, present) in [("_", true), ("X001", false)] {
        let (mut vm, u) = open(default, present);
        vm.call("listen", &[]).unwrap();
        vm.call("move", &[]).unwrap();
        let before = vm.host().inner.executed_unit(u).unwrap().clone();
        let handles = vm.host().inner.inner().handles();
        assert_eq!(vm.call("off", &[]).unwrap(), Value::Bool(false));
        assert_eq!(vm.call("offid", &[]).unwrap(), Value::Bool(false));
        assert_eq!(vm.global("Seen"), Value::Int(0));
        assert_eq!(vm.host().inner.executed_unit(u).unwrap(), &before);
        assert_eq!(vm.host().inner.inner().handles(), handles);
    }
}
#[test]
fn changed_off_interrupts_motion_and_all_callbacks_observe_ephemeral_order() {
    let (mut vm, u) = open("X001", true);
    vm.call("listen", &[]).unwrap();
    assert_eq!(vm.call("move", &[]).unwrap(), Value::Bool(true));
    assert_eq!(vm.call("off", &[]).unwrap(), Value::Bool(true));
    assert_eq!(vm.global("Seen"), Value::Int(2));
    let off = order(&mut vm, "delta");
    assert_eq!(vm.global("Issued"), Value::Int(off));
    assert_eq!(vm.global("Current"), Value::Int(off));
    assert_eq!(vm.global("Response"), Value::Handle(u));
    assert_eq!(current(&mut vm, u), 0);
    assert_eq!(
        vm.host().inner.unit_autocast_enabled(u, *b"X002").unwrap(),
        Some(false)
    );
    let before = vm.host().inner.executed_unit(u).unwrap().clone();
    assert_eq!(vm.call("offid", &[]).unwrap(), Value::Bool(false));
    assert_eq!(vm.global("Seen"), Value::Int(2));
    assert_eq!(vm.host().inner.executed_unit(u).unwrap(), &before);
}
#[test]
fn callback_new_move_or_stop_survives_off_settlement() {
    for mode in ["override_move", "override_stop"] {
        let (mut vm, u) = open("X001", true);
        vm.call("listen", &[]).unwrap();
        vm.call(mode, &[]).unwrap();
        assert_eq!(vm.call("offid", &[]).unwrap(), Value::Bool(true));
        let expected = if mode == "override_move" {
            order(&mut vm, "gamma")
        } else {
            0
        };
        assert_eq!(current(&mut vm, u), expected);
    }
}

fn order(vm: &mut Vm, name: &str) -> i32 {
    let Value::Int(n) = vm
        .host()
        .inner
        .native("OrderId", &[Value::Str(name.into())])
        .unwrap()
    else {
        panic!("order")
    };
    n
}
fn current(vm: &mut Vm, u: HandleId) -> i32 {
    let Value::Int(n) = vm
        .host()
        .inner
        .native("GetUnitCurrentOrder", &[Value::Handle(u)])
        .unwrap()
    else {
        panic!("current")
    };
    n
}

#[test]
fn frame_preflight_refusal_and_no_change_paths_do_not_mutate_units_or_events() {
    let (mut vm, u) = open("X001", true);
    vm.call("listen", &[]).unwrap();
    vm.call("move", &[]).unwrap();
    let before = vm.host().inner.executed_unit(u).unwrap().clone();
    let handles = vm.host().inner.inner().handles();
    let capacity = vm.host().inner.event_queue_capacity();
    vm.host().inner.test_synchronous_frame_limit();
    assert!(
        vm.call("off", &[])
            .unwrap_err()
            .message
            .contains("nested synchronous callbacks")
    );
    assert_eq!(vm.host().inner.executed_unit(u).unwrap(), &before);
    assert_eq!(vm.host().inner.inner().handles(), handles);
    assert_eq!(vm.host().inner.event_queue_capacity(), capacity);
    assert_eq!(vm.global("Seen"), Value::Int(0));
    let (mut vm, u) = open("_", true);
    vm.host().inner.test_synchronous_frame_limit();
    assert_eq!(vm.call("off", &[]).unwrap(), Value::Bool(false));
    assert_eq!(
        vm.host().inner.unit_autocast_enabled(u, *b"X002").unwrap(),
        Some(false)
    );
}
#[test]
fn undecoded_enable_refuses_and_pause_or_retirement_preserves_typed_contracts() {
    let (mut vm, u) = open_setup("_", "X002", PROFILE, None);
    let before = vm.host().inner.executed_unit(u).unwrap().clone();
    let error = vm
        .host()
        .inner
        .native(
            "IssueImmediateOrder",
            &[Value::Handle(u), Value::Str("repair".into())],
        )
        .unwrap_err();
    assert!(error.contains("enabling of"), "{error}");
    assert_eq!(vm.host().inner.executed_unit(u).unwrap(), &before);
    let (mut vm, u) = open("X001", true);
    vm.host()
        .inner
        .native("PauseUnit", &[Value::Handle(u), Value::Bool(true)])
        .unwrap();
    assert_eq!(vm.call("off", &[]).unwrap(), Value::Bool(false));
    assert_eq!(
        vm.host().inner.unit_autocast_enabled(u, *b"X002").unwrap(),
        Some(true)
    );
    vm.host()
        .inner
        .native("RemoveUnit", &[Value::Handle(u)])
        .unwrap();
    assert_eq!(vm.call("offid", &[]).unwrap(), Value::Bool(false));
    assert!(
        vm.host()
            .inner
            .native(
                "IssueImmediateOrder",
                &[
                    Value::Handle(HandleId::new(std::num::NonZeroU64::new(999999).unwrap())),
                    Value::Str("delta".into())
                ]
            )
            .is_err()
    );
}

#[test]
fn callback_abort_drops_pending_off_context_and_pause_is_not_restored() {
    let (mut vm, u) = open("X001", true);
    vm.call("listen", &[]).unwrap();
    vm.call("callback_fault", &[]).unwrap();
    assert!(vm.call("off", &[]).is_err());
    assert_eq!(current(&mut vm, u), 0);
    assert_eq!(
        vm.host().inner.unit_autocast_enabled(u, *b"X002").unwrap(),
        Some(false)
    );
    let (mut vm, u) = open("X001", true);
    vm.call("listen", &[]).unwrap();
    vm.call("callback_pause", &[]).unwrap();
    assert_eq!(vm.call("off", &[]).unwrap(), Value::Bool(true));
    assert_eq!(current(&mut vm, u), 0);
    assert_eq!(
        vm.host()
            .inner
            .native("IsUnitPaused", &[Value::Handle(u)])
            .unwrap(),
        Value::Bool(true)
    );
}

#[test]
fn changed_state_cache_refusal_is_atomic_and_malformed_defaults_are_not_false() {
    let (mut vm, u) = open("X001", true);
    assert_eq!(vm.call("off", &[]).unwrap(), Value::Bool(true));
    let h = &mut vm.host().inner;
    let memory = Arc::new(crate::game_cache::tests::Memory::default());
    h.admit_game_caches(memory.clone(), crate::game_cache::tests::budget())
        .unwrap();
    let cache = h
        .native("InitGameCache", &[Value::Str("fixture".into())])
        .unwrap();
    let before = h.executed_unit(u).unwrap().clone();
    let handles = h.inner().handles();
    let error = h
        .native(
            "StoreUnit",
            &[
                cache,
                Value::Str("mission".into()),
                Value::Str("hero".into()),
                Value::Handle(u),
            ],
        )
        .unwrap_err();
    assert!(
        error.contains("does not encode altered autocast state"),
        "{error}"
    );
    assert_eq!(h.executed_unit(u).unwrap(), &before);
    assert_eq!(h.inner().handles(), handles);
    assert!(memory.bytes.lock().unwrap().is_none());
    let mut vm = open_setup_vm("bad", "X002", PROFILE, enable());
    assert!(vm.call("main", &[]).is_err());
    assert_eq!(vm.host().inner.executed_units().count(), 0);
}

#[test]
fn toggle_keys_fall_back_to_order_unorder_when_no_orderoff_is_authored() {
    let profile = b"[X002]\nOrder=repair\nUnorder=delta\n";
    let (mut vm, u) = open_with_profile("_", true, profile);
    vm.call("listen", &[]).unwrap();
    let before = vm.host().inner.executed_unit(u).unwrap().clone();
    assert_eq!(vm.call("off", &[]).unwrap(), Value::Bool(false));
    assert_eq!(vm.host().inner.executed_unit(u).unwrap(), &before);
    assert_eq!(vm.global("Seen"), Value::Int(0));
    let (mut vm, u) = open_with_profile("X001", true, profile);
    vm.call("listen", &[]).unwrap();
    assert_eq!(vm.call("off", &[]).unwrap(), Value::Bool(true));
    assert_eq!(
        vm.host().inner.unit_autocast_enabled(u, *b"X002").unwrap(),
        Some(false)
    );
}

#[test]
fn toggle_ids_come_from_the_class_when_only_a_cast_order_is_authored() {
    // The Mana Battery authors `Order=recharge` and no Orderon, Orderoff or Unorder.
    let profile = b"[X002]\nOrder=repair\n";
    let (mut vm, u) = open_with_profile("X001", true, profile);
    vm.call("listen", &[]).unwrap();
    assert_eq!(vm.call("off", &[]).unwrap(), Value::Bool(true));
    assert_eq!(
        vm.host().inner.unit_autocast_enabled(u, *b"X002").unwrap(),
        Some(false)
    );
}

#[test]
fn enable_on_a_unit_without_the_ability_issues_nothing() {
    // The unit lacks the class ability, so the order is not issued rather than
    // refused as an unmodelled enable.
    let (mut vm, u) = open("_", false);
    let issued = vm
        .host()
        .inner
        .native(
            "IssueImmediateOrder",
            &[Value::Handle(u), Value::Str("repair".into())],
        )
        .unwrap();
    assert_eq!(issued, Value::Bool(false));
}

fn state(vm: &mut Vm, u: HandleId, alias: &[u8; 4]) -> Option<bool> {
    vm.host().inner.unit_autocast_enabled(u, *alias).unwrap()
}
fn advance(vm: &mut Vm, now: f64) -> Result<usize, String> {
    let h = &mut vm.host().inner;
    assert!(h.next_timer_expiry(now, &mut 1000).unwrap().is_none());
    h.advance_unit_activity(now, &mut 65536)
        .map_err(|e| format!("{e:?}"))
}
#[test]
fn default_activation_uses_class_code_and_due_boundary_without_an_order() {
    let mut vm = open_setup_vm("X001", "X002", PROFILE, enable());
    vm.call("listen_player", &[]).unwrap();
    vm.call("main", &[]).unwrap();
    let Value::Handle(u) = vm.global("U") else {
        panic!("unit")
    };
    assert_eq!(vm.global("Seen"), Value::Int(0));
    let start = vm.host().inner.timer_game_time().unwrap();
    assert_eq!(state(&mut vm, u, b"X002"), Some(true));
    assert!(!modified(&mut vm, u));
    vm.call("listen", &[]).unwrap();
    let due = start + f64::from(FIRST_TICK);
    advance(&mut vm, due.next_down()).unwrap();
    assert_eq!(vm.call("on", &[]).unwrap(), Value::Bool(false));
    assert_eq!(vm.global("Seen"), Value::Int(0));
    assert_eq!(current(&mut vm, u), 0);
    let before = vm.host().inner.executed_unit(u).unwrap().clone();
    let random = vm.host().inner.script_random_state().cloned();
    let error = advance(&mut vm, due).unwrap_err();
    assert!(error.contains("automatic cast of X002"), "{error}");
    assert_eq!(vm.host().inner.executed_unit(u).unwrap(), &before);
    assert_eq!(vm.host().inner.script_random_state().cloned(), random);
    assert!(
        advance(&mut vm, due)
            .unwrap_err()
            .contains("automatic cast of X002")
    );
    assert_eq!(vm.host().inner.executed_unit(u).unwrap(), &before);
}
#[test]
fn default_activation_delay_starts_at_creation_in_an_advanced_session() {
    let mut vm = open_setup_vm("X001", "X002", PROFILE, enable());
    let created_at = vm.host().inner.timer_game_time().unwrap() + 7.;
    advance(&mut vm, created_at).unwrap();
    vm.call("main", &[]).unwrap();
    let due = created_at + f64::from(FIRST_TICK);
    advance(&mut vm, due.next_down()).unwrap();
    assert!(
        advance(&mut vm, due)
            .unwrap_err()
            .contains("automatic cast of X002")
    );
}
fn selected_original_rules() -> crate::autocast_rules::Rules {
    use std::io::Read;
    const IMAGE_BUDGET: usize = 32 << 20;
    let mut image = Vec::new();
    std::fs::File::open(std::env::var_os("PCX_WAR3_EXE").expect("PCX_WAR3_EXE"))
        .unwrap()
        .take(IMAGE_BUDGET as u64 + 1)
        .read_to_end(&mut image)
        .unwrap();
    assert!(
        image.len() <= IMAGE_BUDGET,
        "selected image exceeds test budget"
    );
    crate::autocast_rules::Rules::read(
        &image,
        crate::scripts::AssetIdentity {
            source: "explicit selected Legacy image".into(),
            edition: "classic".into(),
            version: "1.29.2.9231".into(),
        },
    )
    .unwrap()
}
#[test]
#[ignore = "requires PCX_WAR3_EXE pointing to the reviewed local client"]
fn selected_original_neutral_heal_activation_reaches_the_default_evaluation() {
    let rules = selected_original_rules();
    let class = rules
        .classes
        .iter()
        .find(|c| c.code == *b"Anhe")
        .expect("Neutral Heal class");
    let enable = class.enable.expect("Neutral Heal activation");
    let default = std::str::from_utf8(&class.code).unwrap();
    let mut vm = open_setup_vm_with_code(default, "X002", PROFILE, Some(enable), class.code);
    let created_at = vm.host().inner.timer_game_time().unwrap() + 7.;
    advance(&mut vm, created_at).unwrap();
    vm.call("main", &[]).unwrap();
    let Value::Handle(unit) = vm.global("U") else {
        panic!("unit")
    };
    assert_eq!(state(&mut vm, unit, b"X002"), Some(true));
    let due = created_at + f64::from(enable.first_tick);
    advance(&mut vm, due.next_down()).unwrap();
    let before = vm.host().inner.executed_unit(unit).unwrap().clone();
    assert!(
        advance(&mut vm, due)
            .unwrap_err()
            .contains("automatic cast of X002")
    );
    assert_eq!(vm.host().inner.executed_unit(unit).unwrap(), &before);
}
#[test]
fn default_activation_off_and_removal_disarm_and_reenable_restarts_delay() {
    let (mut vm, _) = open("X001", true);
    let start = vm.host().inner.timer_game_time().unwrap();
    assert_eq!(vm.call("off", &[]).unwrap(), Value::Bool(true));
    advance(&mut vm, start + 2.).unwrap();
    assert_eq!(vm.call("on", &[]).unwrap(), Value::Bool(true));
    advance(&mut vm, start + 2. + f64::from(FIRST_TICK) / 2.).unwrap();
    assert!(advance(&mut vm, start + 2. + f64::from(FIRST_TICK)).is_err());

    let (mut vm, u) = open("X001", true);
    vm.host()
        .inner
        .native("RemoveUnit", &[Value::Handle(u)])
        .unwrap();
    advance(&mut vm, start + 10.).unwrap();
}
#[test]
fn undecoded_or_invalid_default_activation_refuses_before_unit_allocation() {
    for rule in [
        None,
        Some(crate::autocast_rules::Enable {
            group: GROUP,
            first_tick: f32::NAN,
        }),
    ] {
        let mut vm = open_setup_vm("X001", "X002", PROFILE, rule);
        assert!(vm.call("main", &[]).is_err());
        assert_eq!(vm.host().inner.executed_units().count(), 0);
        let start = vm.host().inner.timer_game_time().unwrap();
        advance(&mut vm, start + 10.).unwrap();
    }
    for (default, present) in [("X001", false), ("X002", true)] {
        let (mut vm, _) = open(default, present);
        let start = vm.host().inner.timer_game_time().unwrap();
        advance(&mut vm, start + 10.).unwrap();
    }
}
fn modified(vm: &mut Vm, u: HandleId) -> bool {
    let record = vm.host().inner.executed_unit(u).unwrap();
    record.abilities.as_ref().unwrap().autocast_modified()
}
#[test]
fn enable_flips_state_emits_the_order_callbacks_and_reports_false_when_repeated() {
    let (mut vm, u) = open("_", true);
    vm.call("listen", &[]).unwrap();
    assert_eq!(vm.call("on", &[]).unwrap(), Value::Bool(true));
    assert_eq!(vm.global("Seen"), Value::Int(2));
    let on = order(&mut vm, "repair");
    assert_eq!(vm.global("Issued"), Value::Int(on));
    assert_eq!(vm.global("Current"), Value::Int(on));
    assert_eq!(vm.global("Response"), Value::Handle(u));
    assert_eq!(current(&mut vm, u), 0);
    assert_eq!(state(&mut vm, u, b"X002"), Some(true));
    let before = vm.host().inner.executed_unit(u).unwrap().clone();
    assert_eq!(vm.call("on", &[]).unwrap(), Value::Bool(false));
    assert_eq!(vm.global("Seen"), Value::Int(2));
    assert_eq!(vm.host().inner.executed_unit(u).unwrap(), &before);
    assert_eq!(vm.call("off", &[]).unwrap(), Value::Bool(true));
    assert_eq!(state(&mut vm, u, b"X002"), Some(false));
    assert!(!modified(&mut vm, u));
}
#[test]
fn enable_after_off_restores_the_authored_default_without_a_state_override() {
    let (mut vm, u) = open("X001", true);
    assert_eq!(vm.call("off", &[]).unwrap(), Value::Bool(true));
    assert_eq!(state(&mut vm, u, b"X002"), Some(false));
    assert_eq!(vm.call("on", &[]).unwrap(), Value::Bool(true));
    assert_eq!(state(&mut vm, u, b"X002"), Some(true));
    assert!(!modified(&mut vm, u));
}
#[test]
fn enable_interrupts_motion_like_off() {
    let (mut vm, u) = open("_", true);
    assert_eq!(vm.call("move", &[]).unwrap(), Value::Bool(true));
    assert_ne!(current(&mut vm, u), 0);
    assert_eq!(vm.call("on", &[]).unwrap(), Value::Bool(true));
    assert_eq!(current(&mut vm, u), 0);
}
#[test]
fn armed_first_tick_refuses_when_game_time_reaches_it() {
    let (mut vm, _) = open("_", true);
    let start = vm.host().inner.timer_game_time().unwrap();
    assert_eq!(vm.call("on", &[]).unwrap(), Value::Bool(true));
    advance(&mut vm, start + f64::from(FIRST_TICK) / 2.).unwrap();
    let error = advance(&mut vm, start + f64::from(FIRST_TICK)).unwrap_err();
    assert!(error.contains("automatic cast"), "{error}");
    assert!(error.contains("not implemented"), "{error}");
}
#[test]
fn off_or_removal_before_the_first_tick_disarms_it() {
    let (mut vm, u) = open("_", true);
    let start = vm.host().inner.timer_game_time().unwrap();
    assert_eq!(vm.call("on", &[]).unwrap(), Value::Bool(true));
    assert_eq!(vm.call("off", &[]).unwrap(), Value::Bool(true));
    advance(&mut vm, start + 10.).unwrap();
    assert_eq!(state(&mut vm, u, b"X002"), Some(false));
    let (mut vm, u) = open("_", true);
    let start = vm.host().inner.timer_game_time().unwrap();
    assert_eq!(vm.call("on", &[]).unwrap(), Value::Bool(true));
    vm.host()
        .inner
        .native("RemoveUnit", &[Value::Handle(u)])
        .unwrap();
    advance(&mut vm, start + 10.).unwrap();
}
#[test]
fn enable_switches_same_group_peers_off_without_their_own_events() {
    let (mut vm, u) = open_setup("X003", "X002,X004", PEER_PROFILE, enable());
    vm.call("listen", &[]).unwrap();
    assert_eq!(state(&mut vm, u, b"X002"), Some(false));
    assert_eq!(state(&mut vm, u, b"X004"), Some(true));
    assert_eq!(vm.call("on", &[]).unwrap(), Value::Bool(true));
    assert_eq!(vm.global("Seen"), Value::Int(2));
    assert_eq!(state(&mut vm, u, b"X002"), Some(true));
    assert_eq!(state(&mut vm, u, b"X004"), Some(false));
    // Enabling the peer switches the first ability off and restores the peer's authored default.
    assert_eq!(vm.call("onpeer", &[]).unwrap(), Value::Bool(true));
    assert_eq!(vm.global("Seen"), Value::Int(4));
    assert_eq!(state(&mut vm, u, b"X002"), Some(false));
    assert_eq!(state(&mut vm, u, b"X004"), Some(true));
    assert!(!modified(&mut vm, u));
}
#[test]
fn enable_of_a_switched_off_peer_is_disarmed() {
    let (mut vm, _) = open_setup("X003", "X002,X004", PEER_PROFILE, enable());
    let start = vm.host().inner.timer_game_time().unwrap();
    assert_eq!(vm.call("on", &[]).unwrap(), Value::Bool(true));
    assert_eq!(vm.call("onpeer", &[]).unwrap(), Value::Bool(true));
    // The second ON re-armed the peer; the first ability's tick is gone with its OFF.
    let error = advance(&mut vm, start + f64::from(FIRST_TICK)).unwrap_err();
    assert!(error.contains("X004"), "{error}");
}
#[test]
fn enabled_state_is_refused_by_the_cache_like_disabled_state() {
    let (mut vm, u) = open("_", true);
    assert_eq!(vm.call("on", &[]).unwrap(), Value::Bool(true));
    let h = &mut vm.host().inner;
    let memory = Arc::new(crate::game_cache::tests::Memory::default());
    h.admit_game_caches(memory.clone(), crate::game_cache::tests::budget())
        .unwrap();
    let cache = h
        .native("InitGameCache", &[Value::Str("fixture".into())])
        .unwrap();
    let error = h
        .native(
            "StoreUnit",
            &[
                cache,
                Value::Str("mission".into()),
                Value::Str("hero".into()),
                Value::Handle(u),
            ],
        )
        .unwrap_err();
    assert!(
        error.contains("does not encode altered autocast state"),
        "{error}"
    );
}

fn alarm(vm: &mut Vm, name: &str, args: &[Value]) -> Value {
    vm.host().inner.native(name, args).unwrap()
}
#[test]
fn ignore_alarm_sets_and_reads_the_bit_of_the_alarm_class_ability() {
    // X006 has the alarm class code (X005); X002 is an unrelated ability listed before it.
    let (mut vm, u) = open_setup("_", "X002,X006", PROFILE, enable());
    let unit = Value::Handle(u);
    assert_eq!(
        alarm(
            &mut vm,
            "UnitIgnoreAlarmToggled",
            std::slice::from_ref(&unit)
        ),
        Value::Bool(false)
    );
    assert_eq!(
        alarm(
            &mut vm,
            "UnitIgnoreAlarm",
            &[unit.clone(), Value::Bool(true)]
        ),
        Value::Bool(true)
    );
    assert_eq!(
        alarm(
            &mut vm,
            "UnitIgnoreAlarmToggled",
            std::slice::from_ref(&unit)
        ),
        Value::Bool(true)
    );
    assert!(modified_alarm(&mut vm, u));
    assert_eq!(
        alarm(
            &mut vm,
            "UnitIgnoreAlarm",
            &[unit.clone(), Value::Bool(false)]
        ),
        Value::Bool(true)
    );
    assert_eq!(
        alarm(&mut vm, "UnitIgnoreAlarmToggled", &[unit]),
        Value::Bool(false)
    );
    assert!(!modified_alarm(&mut vm, u));
    for (name, args) in [
        ("UnitIgnoreAlarm", vec![Value::Null, Value::Bool(true)]),
        ("UnitIgnoreAlarmToggled", vec![Value::Null]),
    ] {
        assert_eq!(alarm(&mut vm, name, &args), Value::Bool(false));
    }
}
#[test]
fn ignore_alarm_on_a_unit_without_the_alarm_ability_returns_false_and_changes_nothing() {
    let (mut vm, u) = open("_", true);
    let unit = Value::Handle(u);
    assert_eq!(
        alarm(
            &mut vm,
            "UnitIgnoreAlarm",
            &[unit.clone(), Value::Bool(true)]
        ),
        Value::Bool(false)
    );
    assert_eq!(
        alarm(&mut vm, "UnitIgnoreAlarmToggled", &[unit]),
        Value::Bool(false)
    );
    assert!(!modified_alarm(&mut vm, u));
}
fn modified_alarm(vm: &mut Vm, u: HandleId) -> bool {
    let record = vm.host().inner.executed_unit(u).unwrap();
    record.abilities.as_ref().unwrap().alarm_modified()
}

#[test]
fn default_autocast_deadline_bounds_large_clock_advances_and_survives_refusal() {
    let (mut vm, unit) = open("X001", true);
    let now = vm.host().inner.timer_game_time().unwrap();
    let due = now + f64::from(FIRST_TICK);
    let horizon = due + 20.;
    assert_eq!(
        vm.host()
            .inner
            .next_timer_activity_boundary(due.next_down()),
        None
    );
    assert_eq!(
        vm.host().inner.next_timer_activity_boundary(horizon),
        Some(due)
    );
    let before = vm.host().inner.executed_unit(unit).unwrap().clone();
    assert!(
        advance(&mut vm, due)
            .unwrap_err()
            .contains("automatic cast of X002")
    );
    assert_eq!(vm.host().inner.timer_game_time(), Some(due));
    assert_eq!(vm.host().inner.executed_unit(unit).unwrap(), &before);
    assert_eq!(
        vm.host().inner.next_timer_activity_boundary(horizon),
        Some(due)
    );
    assert_eq!(vm.call("off", &[]).unwrap(), Value::Bool(true));
    assert_eq!(vm.host().inner.next_timer_activity_boundary(horizon), None);
}

#[test]
fn removed_autocast_unit_does_not_force_a_clock_boundary() {
    let (mut vm, unit) = open("X001", true);
    let now = vm.host().inner.timer_game_time().unwrap();
    assert_eq!(
        vm.host().inner.next_timer_activity_boundary(now + 20.),
        Some(now + f64::from(FIRST_TICK))
    );
    vm.host()
        .inner
        .native("RemoveUnit", &[Value::Handle(unit)])
        .unwrap();
    assert_eq!(
        vm.host().inner.next_timer_activity_boundary(now + 20.),
        None
    );
}

fn check_selected_default_boundary(class: &crate::autocast_rules::Class) {
    let code = class.code;
    let activation = class.enable.expect("source-bound activation");
    let default = std::str::from_utf8(&class.code).unwrap();
    // Toggle names and X002 are synthetic; the class code and delay come from the image.
    let mut vm = open_setup_vm_with_code(default, "X002", PROFILE, Some(activation), class.code);
    let created_at = vm.host().inner.timer_game_time().unwrap() + 7.;
    advance(&mut vm, created_at).unwrap();
    vm.call("listen_player", &[]).unwrap();
    vm.call("main", &[]).unwrap();
    let Value::Handle(unit) = vm.global("U") else {
        panic!("unit")
    };
    assert_ne!(class.code, *b"X002");
    assert_eq!(state(&mut vm, unit, b"X002"), Some(true));
    assert!(!modified(&mut vm, unit));
    assert_eq!(vm.global("Seen"), Value::Int(0));
    assert_eq!(current(&mut vm, unit), 0);
    let due = created_at + f64::from(activation.first_tick);
    advance(&mut vm, due.next_down()).unwrap();
    let before = vm.host().inner.executed_unit(unit).unwrap().clone();
    let random = vm.host().inner.script_random_state().cloned();
    let handles = vm.host().inner.inner().handles();
    for _ in 0..2 {
        let error = advance(&mut vm, due).unwrap_err();
        assert!(
            error.contains("automatic cast of X002"),
            "{code:?}: {error}"
        );
        assert_eq!(vm.host().inner.executed_unit(unit).unwrap(), &before);
        assert_eq!(vm.host().inner.script_random_state().cloned(), random);
        assert_eq!(vm.host().inner.inner().handles(), handles);
        assert_eq!(vm.global("Seen"), Value::Int(0));
    }
}

#[test]
#[ignore = "requires PCX_WAR3_EXE pointing to the reviewed local client"]
fn selected_original_spell_steal_and_orb_defaults_reach_the_exact_first_boundary() {
    let rules = selected_original_rules();
    for code in [b"Asps", b"Afak"] {
        let class = rules
            .classes
            .iter()
            .find(|class| class.code == *code)
            .unwrap();
        check_selected_default_boundary(class);
    }
}

fn check_selected_default_disarming(class: &crate::autocast_rules::Class) {
    let activation = class.enable.expect("source-bound activation");
    let default = std::str::from_utf8(&class.code).unwrap();
    for remove in [false, true] {
        let mut vm =
            open_setup_vm_with_code(default, "X002", PROFILE, Some(activation), class.code);
        let created_at = vm.host().inner.timer_game_time().unwrap() + 11.;
        advance(&mut vm, created_at).unwrap();
        vm.call("main", &[]).unwrap();
        let Value::Handle(unit) = vm.global("U") else {
            panic!("unit")
        };
        if remove {
            vm.host()
                .inner
                .native("RemoveUnit", &[Value::Handle(unit)])
                .unwrap();
        } else {
            assert_eq!(vm.call("off", &[]).unwrap(), Value::Bool(true));
            assert_eq!(state(&mut vm, unit, b"X002"), Some(false));
        }
        advance(&mut vm, created_at + f64::from(activation.first_tick)).unwrap();
        advance(&mut vm, created_at + 2.).unwrap();
    }
}

#[test]
#[ignore = "requires PCX_WAR3_EXE pointing to the reviewed local client"]
fn selected_original_spell_steal_and_orb_default_off_and_removal_disarm() {
    let rules = selected_original_rules();
    for code in [b"Asps", b"Afak"] {
        let class = rules
            .classes
            .iter()
            .find(|class| class.code == *code)
            .unwrap();
        check_selected_default_disarming(class);
    }
}

#[test]
#[ignore = "requires PCX_WAR3_EXE pointing to the reviewed local client"]
fn selected_original_parasite_default_activation_reaches_boundary_and_disarms() {
    let rules = selected_original_rules();
    let class = rules
        .classes
        .iter()
        .find(|class| class.code == *b"ANpa")
        .unwrap();
    check_selected_default_boundary(class);
    check_selected_default_disarming(class);
}

fn open_autocast_combat_vm(
    filter: crate::autocast_rules::NegativeFilter,
    data_b: Option<&str>,
) -> (Vm, HandleId, HandleId) {
    open_autocast_combat_vm_with_targs(filter, data_b, None, "foot")
}

fn open_autocast_combat_vm_with_targs(
    filter: crate::autocast_rules::NegativeFilter,
    data_b: Option<&str>,
    targs: Option<&str>,
    movetp: &str,
) -> (Vm, HandleId, HandleId) {
    let mut fields = armed("64", "normal");
    fields.push(column(
        b"M001",
        SlkId::UnitData,
        "movetp",
        FieldKind::Token,
        movetp,
    ));
    fields.push(column(
        b"A008",
        SlkId::UnitAbilities,
        "abilList",
        FieldKind::Token,
        "X002",
    ));
    fields.push(column(
        b"A010",
        SlkId::UnitAbilities,
        "auto",
        FieldKind::Token,
        "X001",
    ));
    let (registry, activity) = super::super::activity::rules_with_repair();
    let autocast = crate::autocast_rules::Rules {
        origin: registry.binding().origin.clone(),
        image_sha256: registry.binding().image_sha256,
        classes: vec![crate::autocast_rules::Class {
            code: *b"X001",
            on: registry.id("repair").unwrap(),
            off: registry.id("delta").unwrap(),
            enable: enable(),
            tick: Some(crate::autocast_rules::TickTiming {
                retry: 3.0,
                minimum_after_cast: 1.0,
            }),
            negative_filter: Some(filter),
            cooldown_pad: None,
            min_life_ratio: None,
        }],
        groups: vec![(*b"X001", GROUP)],
        alarm_code: Some(*b"X005"),
        mana_minimum: Some(0.0),
        min_repair_time: None,
        clock: None,
        slow: None,
    };
    let mut hero = hero_rules().0;
    hero.binding.image_sha256 = autocast.image_sha256;
    let hero = hero.with_autocast(Ok(autocast));
    let data = if let Some(targs) = targs {
        sylk(
            &[
                "alias",
                "code",
                "levels",
                "reqLevel",
                "levelSkip",
                "hero",
                "Rng1",
                "targs1",
            ],
            &[&["X002", "X001", "1", "0", "0", "0", "50", targs]],
        )
    } else if let Some(value) = data_b {
        sylk(
            &[
                "alias",
                "code",
                "levels",
                "reqLevel",
                "levelSkip",
                "hero",
                "DataB1",
            ],
            &[&["X002", "X001", "1", "0", "0", "0", value]],
        )
    } else {
        sylk(
            &["alias", "code", "levels", "reqLevel", "levelSkip", "hero"],
            &[&["X002", "X001", "1", "0", "0", "0"]],
        )
    };
    let tables = DefaultTables::from_bytes(
        Identity {
            install: source().install,
            edition_version: "fixture".into(),
        },
        &[(SlkId::AbilityData.path(), &data)],
        &[("Units\\HumanAbilityFunc.txt", PROFILE)],
        pcx_objects::editor::EditorReadLimits {
            max_listed_paths: 4,
            max_asset_bytes: 65536,
            max_aggregate_input_bytes: 131072,
        },
    )
    .unwrap();
    let script = r#"
globals
unit A=null
unit B=null
endglobals
function main takes nothing returns nothing
set A=CreateUnit(Player(4),'u001',16.,16.,0.)
set B=CreateUnit(Player(5),'u001',120.,16.,0.)
endfunction
"#;
    let extra = format!(
        "{}\n{}{DECLARATIONS}\nnative SetUnitPosition takes unit u, real x, real y returns nothing\nnative ShowUnit takes unit u, boolean shown returns nothing\nglobals\nconstant unitevent EVENT_UNIT_ISSUED_ORDER=ConvertUnitEvent(123)\nconstant playerunitevent EVENT_PLAYER_UNIT_ISSUED_ORDER=ConvertPlayerUnitEvent(-456)\nendglobals\n",
        enumeration::TRIGGERS,
        super::super::activity::ORDERS
    );
    let mut h = position_host_admitting(1000, 16, script, &extra, &fields, |h| h)
        .with_locations()
        .unwrap()
        .with_player_unit_events(8)
        .unwrap()
        .with_unit_states(crate::playercolor_host::UnitStateBudget { max_records: 8 })
        .unwrap()
        .with_player_alliances(crate::playercolor_host::PlayerAllianceBudget { max_records: 8 })
        .unwrap()
        .with_unit_explosions(8)
        .unwrap()
        .with_player_scores()
        .unwrap()
        .with_order_registry(registry)
        .unwrap()
        .with_script_random(Arc::new(crate::script_random::profile::fixture()), 64)
        .unwrap()
        .with_hero_skills(
            tables,
            crate::scripts::AssetIdentity {
                source: source().install,
                edition: "fixture".into(),
                version: "fixture".into(),
            },
            Default::default(),
            hero,
            crate::playercolor_host::HeroBudget {
                abilities_per_unit: 8,
                overlay_objects: 0,
                modifications_per_ability: 0,
            },
        )
        .unwrap();
    h.admit_unit_activity(activity, 65536).unwrap();
    h.admit_unit_vitals(HeroVitals {
        life_per_strength: 25.0,
        mana_per_intelligence: 15.0,
        life_regen_per_strength: 0.0,
        mana_regen_per_intelligence: 0.0,
    })
    .unwrap();
    h.admit_combat(rules(), "alpha").unwrap();
    h.set_neutral_passive(15);
    let context = Arc::clone(h.player_context().unwrap());
    let mut vm = context.scripts.clone().owned_vm(h);
    vm.call("main", &[]).unwrap();
    let (Value::Handle(a), Value::Handle(b)) = (vm.global("A"), vm.global("B")) else {
        panic!("units");
    };
    (vm, a, b)
}

#[test]
fn never_selects_and_reactive_only_filters_rearm_at_retry_cadence() {
    for filter in [
        crate::autocast_rules::NegativeFilter::NeverSelects,
        crate::autocast_rules::NegativeFilter::ReactiveOnly,
    ] {
        let (mut vm, _, _) = open_autocast_combat_vm(filter, None);
        let start = vm.host().inner.timer_game_time().unwrap();
        let first = start + f64::from(FIRST_TICK);
        assert_eq!(
            vm.host().inner.next_timer_activity_boundary(start + 10.0),
            Some(first)
        );
        advance(&mut vm, first).unwrap();
        assert_eq!(
            vm.host().inner.next_timer_activity_boundary(start + 10.0),
            Some(first + 3.0)
        );
        advance(&mut vm, first + 3.0).unwrap();
        assert_eq!(
            vm.host().inner.next_timer_activity_boundary(start + 10.0),
            Some(first + 6.0)
        );
    }
}

#[test]
fn wounded_unit_filter_retries_at_full_health_and_refuses_atomically_when_wounded() {
    let (mut vm, a, b) = open_autocast_combat_vm(
        crate::autocast_rules::NegativeFilter::WoundedUnit {
            threshold: 1.0,
            skip_under_construction: false,
            reject_dead: false,
        },
        None,
    );
    let start = vm.host().inner.timer_game_time().unwrap();
    let first = start + f64::from(FIRST_TICK);
    advance(&mut vm, first).unwrap();
    assert_eq!(
        vm.host().inner.next_timer_activity_boundary(start + 10.0),
        Some(first + 3.0)
    );
    // Sub-threshold damage (0.5 < 1.0) still retries without casting.
    vm.host().inner.set_test_life(b, 19.5);
    advance(&mut vm, first + 3.0).unwrap();
    assert_eq!(
        vm.host().inner.next_timer_activity_boundary(start + 10.0),
        Some(first + 6.0)
    );
    // Wounded by >= 1.0 refuses atomically without advancing the tick deadline.
    vm.host().inner.set_test_life(a, 18.0);
    let err = advance(&mut vm, first + 6.0).unwrap_err();
    assert!(err.contains("wounded candidate present"), "{err}");
    assert_eq!(
        vm.host().inner.next_timer_activity_boundary(start + 10.0),
        Some(first + 6.0)
    );
}

#[test]
fn attacking_unit_filter_retries_when_idle_and_refuses_when_attacking_or_gate_nonzero() {
    let (mut vm, a, b) = open_autocast_combat_vm(
        crate::autocast_rules::NegativeFilter::AttackingUnit {
            data_gate: Some(("DataB".into(), 0.0)),
            help_response_alliance: None,
        },
        Some("0"),
    );
    let start = vm.host().inner.timer_game_time().unwrap();
    let first = start + f64::from(FIRST_TICK);
    advance(&mut vm, first).unwrap();
    assert_eq!(
        vm.host().inner.next_timer_activity_boundary(start + 10.0),
        Some(first + 3.0)
    );
    assert_eq!(
        vm.host()
            .inner
            .native(
                "IssueTargetOrder",
                &[
                    Value::Handle(b),
                    Value::Str("alpha".into()),
                    Value::Handle(a)
                ]
            )
            .unwrap(),
        Value::Bool(true)
    );
    let err = advance(&mut vm, first + 3.0).unwrap_err();
    assert!(err.contains("attacking candidate present"), "{err}");

    let (mut vm, _, _) = open_autocast_combat_vm(
        crate::autocast_rules::NegativeFilter::AttackingUnit {
            data_gate: Some(("DataB".into(), 0.0)),
            help_response_alliance: None,
        },
        Some("1"),
    );
    let first = vm.host().inner.timer_game_time().unwrap() + f64::from(FIRST_TICK);
    let err = advance(&mut vm, first).unwrap_err();
    assert!(err.contains("attack-target gate is inactive"), "{err}");
}

#[test]
fn corpse_target_filter_retries_while_all_alive_and_refuses_once_dead() {
    let (mut vm, _, b) =
        open_autocast_combat_vm(crate::autocast_rules::NegativeFilter::CorpseTarget, None);
    let start = vm.host().inner.timer_game_time().unwrap();
    let first = start + f64::from(FIRST_TICK);
    advance(&mut vm, first).unwrap();
    assert_eq!(
        vm.host().inner.next_timer_activity_boundary(start + 10.0),
        Some(first + 3.0)
    );
    vm.host()
        .inner
        .native("KillUnit", &[Value::Handle(b)])
        .unwrap();
    let err = advance(&mut vm, first + 3.0).unwrap_err();
    assert!(err.contains("corpse candidate present"), "{err}");
}

#[test]
fn corpse_target_filter_skips_non_raisable_and_dying_dead_units() {
    let (mut vm, _, b) =
        open_autocast_combat_vm(crate::autocast_rules::NegativeFilter::CorpseTarget, None);
    let start = vm.host().inner.timer_game_time().unwrap();
    let first = start + f64::from(FIRST_TICK);
    vm.host()
        .inner
        .native("KillUnit", &[Value::Handle(b)])
        .unwrap();
    vm.host().inner.set_test_decay(
        b,
        Some(crate::unit_decay::State {
            kind: crate::unit_decay::Kind::Hero,
            death: 1.0,
            raises: false,
            decays: false,
            phase: crate::unit_decay::Phase::Bone,
            deadline: None,
            remaining: 0.0,
            suspended: false,
        }),
    );
    advance(&mut vm, first).unwrap();
    assert_eq!(
        vm.host().inner.next_timer_activity_boundary(start + 10.0),
        Some(first + 3.0)
    );
    vm.host().inner.set_test_decay(
        b,
        Some(crate::unit_decay::State {
            kind: crate::unit_decay::Kind::Unit,
            death: 1.0,
            raises: true,
            decays: true,
            phase: crate::unit_decay::Phase::Dying,
            deadline: None,
            remaining: 1.0,
            suspended: false,
        }),
    );
    advance(&mut vm, first + 3.0).unwrap();
    assert_eq!(
        vm.host().inner.next_timer_activity_boundary(start + 10.0),
        Some(first + 6.0)
    );
    vm.host().inner.set_test_decay(
        b,
        Some(crate::unit_decay::State {
            kind: crate::unit_decay::Kind::Unit,
            death: 1.0,
            raises: true,
            decays: true,
            phase: crate::unit_decay::Phase::Flesh,
            deadline: None,
            remaining: 1.0,
            suspended: false,
        }),
    );
    let err = advance(&mut vm, first + 6.0).unwrap_err();
    assert!(err.contains("corpse candidate present"), "{err}");
}

#[test]
fn repair_autocast_skips_ineligible_construction_sites_and_refuses_unadmitted_active() {
    let (mut vm, a, b) = open_autocast_combat_vm_with_targs(
        crate::autocast_rules::NegativeFilter::WoundedUnit {
            threshold: 1.0,
            skip_under_construction: true,
            reject_dead: true,
        },
        None,
        Some("air,ground,organic,mechanical,structure,friend,self,neutral"),
        "foot",
    );
    assert_eq!(
        vm.host()
            .inner
            .native(
                "IssueImmediateOrder",
                &[Value::Handle(b), Value::Str("delta".into())]
            )
            .unwrap(),
        Value::Bool(true)
    );
    vm.host()
        .inner
        .native(
            "SetUnitPosition",
            &[Value::Handle(b), Value::Real(40.0), Value::Real(16.0)],
        )
        .unwrap();
    let start = vm.host().inner.timer_game_time().unwrap();
    let first = start + f64::from(FIRST_TICK);
    // Different owner site (`b` is Player(5), `a` is Player(4)) skips cleanly.
    vm.host()
        .inner
        .set_test_construction_site(b, None, false, false, false);
    vm.host().inner.test_advance_autocast(first).unwrap();
    assert_eq!(
        vm.host().inner.next_timer_activity_boundary(start + 10.0),
        Some(first + 3.0)
    );
    // Same-owner canceled site, autonomous site, and site already built by `a` all skip cleanly.
    vm.host()
        .inner
        .set_test_construction_site(a, None, true, false, false);
    vm.host().inner.test_advance_autocast(first + 3.0).unwrap();
    assert_eq!(
        vm.host().inner.next_timer_activity_boundary(start + 10.0),
        Some(first + 6.0)
    );
    vm.host()
        .inner
        .set_test_construction_site(a, None, false, true, false);
    vm.host().inner.test_advance_autocast(first + 6.0).unwrap();
    assert_eq!(
        vm.host().inner.next_timer_activity_boundary(start + 15.0),
        Some(first + 9.0)
    );
    vm.host()
        .inner
        .set_test_construction_site(a, Some(a), false, false, false);
    vm.host().inner.test_advance_autocast(first + 9.0).unwrap();
    assert_eq!(
        vm.host().inner.next_timer_activity_boundary(start + 15.0),
        Some(first + 12.0)
    );
    // Active same-owner site with unadmitted construction rules still refuses cleanly.
    vm.host()
        .inner
        .set_test_construction_site(a, None, false, false, false);
    let err = format!(
        "{:?}",
        vm.host()
            .inner
            .test_advance_autocast(first + 12.0)
            .unwrap_err()
    );
    assert!(err.contains("construction candidate present"), "{err}");
}

#[test]
fn repair_autocast_walks_toward_out_of_range_completed_unit() {
    let (mut vm, a, b) = open_autocast_combat_vm_with_targs(
        crate::autocast_rules::NegativeFilter::WoundedUnit {
            threshold: 1.0,
            skip_under_construction: true,
            reject_dead: true,
        },
        None,
        Some("air,ground,organic,mechanical,structure,friend,enemy,self,neutral"),
        "foot",
    );
    let a_pos = vm.host().inner.executed_unit(a).unwrap().position.unwrap();
    let a_col = vm.host().inner.test_collision_radius(a);
    let b_col = vm.host().inner.test_collision_radius(b);
    assert_eq!(
        vm.host()
            .inner
            .native(
                "IssueImmediateOrder",
                &[Value::Handle(b), Value::Str("delta".into())]
            )
            .unwrap(),
        Value::Bool(true)
    );
    // Place `b` 0.5u outside cast range (Rng1=50 + a_col + b_col) so it stays inside scan range (+1.0u).
    let offset = 50.0 + a_col + b_col + 0.5;
    vm.host()
        .inner
        .native(
            "SetUnitPosition",
            &[
                Value::Handle(b),
                Value::Real(a_pos[0] + offset),
                Value::Real(a_pos[1]),
            ],
        )
        .unwrap();
    vm.host().inner.set_test_life(b, 10.0);
    let start = vm.host().inner.timer_game_time().unwrap();
    let first = start + f64::from(FIRST_TICK);
    advance(&mut vm, first).unwrap();
    // Should commit a walk-to-repair route and rearm at `minimum_after_cast` (1.0s) instead of refusing.
    assert_eq!(
        vm.host().inner.next_timer_activity_boundary(start + 10.0),
        Some(first + 1.0)
    );
}

#[test]
fn air_unit_filter_retries_when_ground_only_and_refuses_for_flyer_or_ground_targs() {
    let (mut vm, _, _) = open_autocast_combat_vm_with_targs(
        crate::autocast_rules::NegativeFilter::AirUnit,
        None,
        Some("air,enemy,neutral,organic"),
        "foot",
    );
    let start = vm.host().inner.timer_game_time().unwrap();
    let first = start + f64::from(FIRST_TICK);
    advance(&mut vm, first).unwrap();
    assert_eq!(
        vm.host().inner.next_timer_activity_boundary(start + 10.0),
        Some(first + 3.0)
    );

    // Enemy-only Web skips same-owner `a` and out-of-range `b` (distance 104 > 55) even when flyers.
    let (mut vm, _, _) = open_autocast_combat_vm_with_targs(
        crate::autocast_rules::NegativeFilter::AirUnit,
        None,
        Some("air,enemy,neutral,organic"),
        "fly",
    );
    let start = vm.host().inner.timer_game_time().unwrap();
    let first = start + f64::from(FIRST_TICK);
    advance(&mut vm, first).unwrap();
    assert_eq!(
        vm.host().inner.next_timer_activity_boundary(start + 10.0),
        Some(first + 3.0)
    );

    // Allowing friendly flyers makes same-owner `a` (distance 0) a qualifying candidate.
    let (mut vm, _, _) = open_autocast_combat_vm_with_targs(
        crate::autocast_rules::NegativeFilter::AirUnit,
        None,
        Some("air,friend,enemy,neutral,organic"),
        "fly",
    );
    let first = vm.host().inner.timer_game_time().unwrap() + f64::from(FIRST_TICK);
    let err = advance(&mut vm, first).unwrap_err();
    assert!(err.contains("air candidate present"), "{err}");

    let (mut vm, _, _) = open_autocast_combat_vm_with_targs(
        crate::autocast_rules::NegativeFilter::AirUnit,
        None,
        Some("air,ground,enemy"),
        "foot",
    );
    let first = vm.host().inner.timer_game_time().unwrap() + f64::from(FIRST_TICK);
    let err = advance(&mut vm, first).unwrap_err();
    assert!(err.contains("Web targs is not air-only"), "{err}");
}

#[test]
fn dispellable_buff_filter_retries_when_clear() {
    let (mut vm, _, _) =
        open_autocast_combat_vm(crate::autocast_rules::NegativeFilter::DispellableBuff, None);
    let start = vm.host().inner.timer_game_time().unwrap();
    let first = start + f64::from(FIRST_TICK);
    advance(&mut vm, first).unwrap();
    assert_eq!(
        vm.host().inner.next_timer_activity_boundary(start + 10.0),
        Some(first + 3.0)
    );
}

#[test]
fn dispellable_buff_filter_ignores_aura_buffs_and_refuses_non_aura_buffs() {
    let (mut vm, _, b) =
        open_autocast_combat_vm(crate::autocast_rules::NegativeFilter::DispellableBuff, None);
    let aura = crate::playercolor_host::BuffTraits {
        positive: true,
        aura: true,
        auto_dispellable: false,
        ..crate::playercolor_host::BuffTraits::default()
    };
    vm.host()
        .inner
        .attach_unit_buff(b, crate::playercolor_host::ActiveBuff::new(*b"BHad", aura))
        .unwrap();
    let start = vm.host().inner.timer_game_time().unwrap();
    let first = start + f64::from(FIRST_TICK);
    advance(&mut vm, first).unwrap();
    assert_eq!(
        vm.host().inner.next_timer_activity_boundary(start + 10.0),
        Some(first + 3.0)
    );
    let magic = crate::playercolor_host::BuffTraits {
        positive: true,
        magic: true,
        magic_decoded: true,
        auto_dispellable: true,
        ..crate::playercolor_host::BuffTraits::default()
    };
    vm.host()
        .inner
        .attach_unit_buff(b, crate::playercolor_host::ActiveBuff::new(*b"Bblo", magic))
        .unwrap();
    let err = advance(&mut vm, first + 3.0).unwrap_err();
    assert!(err.contains("active buff or timed unit present"), "{err}");
    assert!(vm.host().inner.detach_unit_buff(b, *b"Bblo"));
    advance(&mut vm, first + 3.0).unwrap();
    assert_eq!(
        vm.host().inner.next_timer_activity_boundary(start + 10.0),
        Some(first + 6.0)
    );
}

#[test]
fn wounded_unit_filter_skips_dead_and_out_of_scan_range_candidates() {
    let (mut vm, a, b) = open_autocast_combat_vm_with_targs(
        crate::autocast_rules::NegativeFilter::WoundedUnit {
            threshold: 1.0,
            skip_under_construction: false,
            reject_dead: false,
        },
        None,
        Some("ground,friend"),
        "foot",
    );
    let start = vm.host().inner.timer_game_time().unwrap();
    let first = start + f64::from(FIRST_TICK);
    // Disable `b`'s own autocast so only `a` evaluates the wounded out-of-range `b`.
    assert_eq!(
        vm.host()
            .inner
            .native(
                "IssueImmediateOrder",
                &[Value::Handle(b), Value::Str("delta".into())]
            )
            .unwrap(),
        Value::Bool(true)
    );
    // `b` is at x=120 vs `a` at x=16 (distance 104 > Rng1=50 + 2*collision(2) + 1), so wounding `b` still retries.
    vm.host().inner.set_test_life(b, 10.0);
    advance(&mut vm, first).unwrap();
    assert_eq!(
        vm.host().inner.next_timer_activity_boundary(start + 10.0),
        Some(first + 3.0)
    );
    // Killing `b` also does not block retry.
    vm.host()
        .inner
        .native("KillUnit", &[Value::Handle(b)])
        .unwrap();
    advance(&mut vm, first + 3.0).unwrap();
    assert_eq!(
        vm.host().inner.next_timer_activity_boundary(start + 10.0),
        Some(first + 6.0)
    );
    // Wounding `a` (distance 0, in range) refuses atomically.
    vm.host().inner.set_test_life(a, 18.0);
    let err = advance(&mut vm, first + 6.0).unwrap_err();
    assert!(err.contains("wounded candidate present"), "{err}");
}

#[test]
fn wounded_unit_filter_skips_buildings_and_mechanical_when_targs_is_organic() {
    for (col_id, col_name, kind, value) in [
        (b"B001", "isbldg", FieldKind::Bool, "1"),
        (b"T001", "type", FieldKind::Token, "mechanical"),
    ] {
        let mut fields = armed("64", "normal");
        fields.push(column(col_id, SlkId::UnitBalance, col_name, kind, value));
        fields.push(column(
            b"M001",
            SlkId::UnitData,
            "movetp",
            FieldKind::Token,
            "foot",
        ));
        fields.push(column(
            b"A008",
            SlkId::UnitAbilities,
            "abilList",
            FieldKind::Token,
            "X002",
        ));
        fields.push(column(
            b"A010",
            SlkId::UnitAbilities,
            "auto",
            FieldKind::Token,
            "X001",
        ));
        let (registry, activity) = super::super::activity::rules_with_repair();
        let autocast = crate::autocast_rules::Rules {
            origin: registry.binding().origin.clone(),
            image_sha256: registry.binding().image_sha256,
            classes: vec![crate::autocast_rules::Class {
                code: *b"X001",
                on: registry.id("repair").unwrap(),
                off: registry.id("delta").unwrap(),
                enable: enable(),
                tick: Some(crate::autocast_rules::TickTiming {
                    retry: 3.0,
                    minimum_after_cast: 1.0,
                }),
                negative_filter: Some(crate::autocast_rules::NegativeFilter::WoundedUnit {
                    threshold: 1.0,
                    skip_under_construction: false,
                    reject_dead: false,
                }),
                cooldown_pad: None,
                min_life_ratio: None,
            }],
            groups: vec![(*b"X001", GROUP)],
            alarm_code: Some(*b"X005"),
            mana_minimum: Some(0.0),
            min_repair_time: None,
            clock: None,
            slow: None,
        };
        let mut hero = hero_rules().0;
        hero.binding.image_sha256 = autocast.image_sha256;
        let hero = hero.with_autocast(Ok(autocast));
        let data = sylk(
            &[
                "alias",
                "code",
                "levels",
                "reqLevel",
                "levelSkip",
                "hero",
                "Rng1",
                "targs1",
            ],
            &[&[
                "X002",
                "X001",
                "1",
                "0",
                "0",
                "0",
                "50",
                "air,ground,friend,organic,self",
            ]],
        );
        let tables = DefaultTables::from_bytes(
            Identity {
                install: source().install,
                edition_version: "fixture".into(),
            },
            &[(SlkId::AbilityData.path(), &data)],
            &[("Units\\HumanAbilityFunc.txt", PROFILE)],
            pcx_objects::editor::EditorReadLimits {
                max_listed_paths: 4,
                max_asset_bytes: 65536,
                max_aggregate_input_bytes: 131072,
            },
        )
        .unwrap();
        let script = r#"
globals
unit A=null
endglobals
function main takes nothing returns nothing
set A=CreateUnit(Player(4),'u001',16.,16.,0.)
endfunction
"#;
        let extra = format!(
            "{}\n{}{DECLARATIONS}",
            enumeration::TRIGGERS,
            super::super::activity::ORDERS
        );
        let mut h = position_host_admitting(1000, 16, script, &extra, &fields, |h| h)
            .with_locations()
            .unwrap()
            .with_player_unit_events(8)
            .unwrap()
            .with_unit_states(crate::playercolor_host::UnitStateBudget { max_records: 8 })
            .unwrap()
            .with_player_alliances(crate::playercolor_host::PlayerAllianceBudget { max_records: 8 })
            .unwrap()
            .with_unit_explosions(8)
            .unwrap()
            .with_player_scores()
            .unwrap()
            .with_order_registry(registry)
            .unwrap()
            .with_script_random(Arc::new(crate::script_random::profile::fixture()), 64)
            .unwrap()
            .with_hero_skills(
                tables,
                crate::scripts::AssetIdentity {
                    source: source().install,
                    edition: "fixture".into(),
                    version: "fixture".into(),
                },
                Default::default(),
                hero,
                crate::playercolor_host::HeroBudget {
                    abilities_per_unit: 8,
                    overlay_objects: 0,
                    modifications_per_ability: 0,
                },
            )
            .unwrap();
        h.admit_unit_activity(activity, 65536).unwrap();
        h.admit_unit_vitals(HeroVitals {
            life_per_strength: 25.0,
            mana_per_intelligence: 15.0,
            life_regen_per_strength: 0.0,
            mana_regen_per_intelligence: 0.0,
        })
        .unwrap();
        h.admit_combat(rules(), "alpha").unwrap();
        h.set_neutral_passive(15);
        let context = Arc::clone(h.player_context().unwrap());
        let mut vm = context.scripts.clone().owned_vm(h);
        vm.call("main", &[]).unwrap();
        let Value::Handle(a) = vm.global("A") else {
            panic!("unit");
        };
        let start = vm.host().inner.timer_game_time().unwrap();
        let first = start + f64::from(FIRST_TICK);
        vm.host().inner.set_test_life(a, 10.0);
        advance(&mut vm, first).unwrap();
        assert_eq!(
            vm.host().inner.next_timer_activity_boundary(start + 10.0),
            Some(first + 3.0)
        );
    }
}

#[test]
fn repair_wounded_filter_skips_organic_units_when_targs_is_mechanical_or_structure() {
    let mut fields = armed("64", "normal");
    fields.push(column(
        b"M001",
        SlkId::UnitData,
        "movetp",
        FieldKind::Token,
        "foot",
    ));
    fields.push(column(
        b"A008",
        SlkId::UnitAbilities,
        "abilList",
        FieldKind::Token,
        "X002",
    ));
    fields.push(column(
        b"A010",
        SlkId::UnitAbilities,
        "auto",
        FieldKind::Token,
        "X001",
    ));
    let (registry, activity) = super::super::activity::rules_with_repair();
    let autocast = crate::autocast_rules::Rules {
        origin: registry.binding().origin.clone(),
        image_sha256: registry.binding().image_sha256,
        classes: vec![crate::autocast_rules::Class {
            code: *b"X001",
            on: registry.id("repair").unwrap(),
            off: registry.id("delta").unwrap(),
            enable: enable(),
            tick: Some(crate::autocast_rules::TickTiming {
                retry: 3.0,
                minimum_after_cast: 1.0,
            }),
            negative_filter: Some(crate::autocast_rules::NegativeFilter::WoundedUnit {
                threshold: 1.0,
                skip_under_construction: true,
                reject_dead: true,
            }),
            cooldown_pad: None,
            min_life_ratio: None,
        }],
        groups: vec![(*b"X001", GROUP)],
        alarm_code: Some(*b"X005"),
        mana_minimum: Some(0.0),
        min_repair_time: None,
        clock: None,
        slow: None,
    };
    let mut hero = hero_rules().0;
    hero.binding.image_sha256 = autocast.image_sha256;
    let hero = hero.with_autocast(Ok(autocast));
    let data = sylk(
        &[
            "alias",
            "code",
            "levels",
            "reqLevel",
            "levelSkip",
            "hero",
            "Rng1",
            "targs1",
        ],
        &[&[
            "X002",
            "X001",
            "1",
            "0",
            "0",
            "0",
            "50",
            "air,ground,mechanical,structure,friend,self,neutral,vuln,invu",
        ]],
    );
    let tables = DefaultTables::from_bytes(
        Identity {
            install: source().install,
            edition_version: "fixture".into(),
        },
        &[(SlkId::AbilityData.path(), &data)],
        &[("Units\\HumanAbilityFunc.txt", PROFILE)],
        pcx_objects::editor::EditorReadLimits {
            max_listed_paths: 4,
            max_asset_bytes: 65536,
            max_aggregate_input_bytes: 131072,
        },
    )
    .unwrap();
    let script = r#"
globals
unit A=null
endglobals
function main takes nothing returns nothing
set A=CreateUnit(Player(4),'u001',16.,16.,0.)
endfunction
"#;
    let extra = format!(
        "{}\n{}{DECLARATIONS}",
        enumeration::TRIGGERS,
        super::super::activity::ORDERS
    );
    let mut h = position_host_admitting(1000, 16, script, &extra, &fields, |h| h)
        .with_locations()
        .unwrap()
        .with_player_unit_events(8)
        .unwrap()
        .with_unit_states(crate::playercolor_host::UnitStateBudget { max_records: 8 })
        .unwrap()
        .with_player_alliances(crate::playercolor_host::PlayerAllianceBudget { max_records: 8 })
        .unwrap()
        .with_unit_explosions(8)
        .unwrap()
        .with_player_scores()
        .unwrap()
        .with_order_registry(registry)
        .unwrap()
        .with_script_random(Arc::new(crate::script_random::profile::fixture()), 64)
        .unwrap()
        .with_hero_skills(
            tables,
            crate::scripts::AssetIdentity {
                source: source().install,
                edition: "fixture".into(),
                version: "fixture".into(),
            },
            Default::default(),
            hero,
            crate::playercolor_host::HeroBudget {
                abilities_per_unit: 8,
                overlay_objects: 0,
                modifications_per_ability: 0,
            },
        )
        .unwrap();
    h.admit_unit_activity(activity, 65536).unwrap();
    h.admit_unit_vitals(HeroVitals {
        life_per_strength: 25.0,
        mana_per_intelligence: 15.0,
        life_regen_per_strength: 0.0,
        mana_regen_per_intelligence: 0.0,
    })
    .unwrap();
    h.admit_combat(rules(), "alpha").unwrap();
    h.set_neutral_passive(15);
    let context = Arc::clone(h.player_context().unwrap());
    let mut vm = context.scripts.clone().owned_vm(h);
    vm.call("main", &[]).unwrap();
    let Value::Handle(a) = vm.global("A") else {
        panic!("unit");
    };
    let start = vm.host().inner.timer_game_time().unwrap();
    let first = start + f64::from(FIRST_TICK);
    vm.host().inner.set_test_life(a, 10.0);
    advance(&mut vm, first).unwrap();
    assert_eq!(
        vm.host().inner.next_timer_activity_boundary(start + 10.0),
        Some(first + 3.0)
    );
}

#[test]
fn unready_caster_lifecycle_rearms_at_retry_cadence() {
    let (mut vm, a, b) = open_autocast_combat_vm(
        crate::autocast_rules::NegativeFilter::WoundedUnit {
            threshold: 1.0,
            skip_under_construction: false,
            reject_dead: false,
        },
        None,
    );
    let start = vm.host().inner.timer_game_time().unwrap();
    let first = start + f64::from(FIRST_TICK);
    // Kill `a`, disable `b`'s autocast, and wound `b`: dead `a` skips acquisition and rearms at retry cadence.
    vm.host()
        .inner
        .native("KillUnit", &[Value::Handle(a)])
        .unwrap();
    assert_eq!(
        vm.host()
            .inner
            .native(
                "IssueImmediateOrder",
                &[Value::Handle(b), Value::Str("delta".into())]
            )
            .unwrap(),
        Value::Bool(true)
    );
    vm.host().inner.set_test_life(b, 10.0);
    advance(&mut vm, first).unwrap();
    assert_eq!(
        vm.host().inner.next_timer_activity_boundary(start + 10.0),
        Some(first + 3.0)
    );
}

#[test]
fn parasite_target_filter_skips_same_owner_and_out_of_range_and_refuses_in_range() {
    let (mut vm, _, _) = open_autocast_combat_vm_with_targs(
        crate::autocast_rules::NegativeFilter::ParasiteTarget,
        None,
        Some("air,ground,enemy,neutral,organic"),
        "foot",
    );
    let start = vm.host().inner.timer_game_time().unwrap();
    let first = start + f64::from(FIRST_TICK);
    // `a` at x=16 and `b` at x=120 (distance 104 > Rng1=50 + 2*collision(2) + 1): both skip same-owner and out-of-range.
    advance(&mut vm, first).unwrap();
    assert_eq!(
        vm.host().inner.next_timer_activity_boundary(start + 10.0),
        Some(first + 3.0)
    );
}

#[test]
fn dispellable_buff_filter_respects_range_polarity_magic_and_auto_dispel() {
    // `targs = Some(...)` enables `Rng1 = 50`; `b` at x=120 is out of scan range of `a` at x=16.
    let (mut vm, a, b) = open_autocast_combat_vm_with_targs(
        crate::autocast_rules::NegativeFilter::DispellableBuff,
        None,
        Some("air,ground,friend,enemy,neutral"),
        "foot",
    );
    let pos_magic = crate::playercolor_host::BuffTraits {
        positive: true,
        magic: true,
        magic_decoded: true,
        auto_dispellable: true,
        ..crate::playercolor_host::BuffTraits::default()
    };
    let neg_magic = crate::playercolor_host::BuffTraits {
        negative: true,
        magic: true,
        magic_decoded: true,
        auto_dispellable: true,
        ..crate::playercolor_host::BuffTraits::default()
    };
    let non_magic = crate::playercolor_host::BuffTraits {
        positive: true,
        magic: false,
        magic_decoded: true,
        auto_dispellable: true,
        ..crate::playercolor_host::BuffTraits::default()
    };
    let non_auto = crate::playercolor_host::BuffTraits {
        positive: true,
        magic: true,
        magic_decoded: true,
        auto_dispellable: false,
        ..crate::playercolor_host::BuffTraits::default()
    };
    // Disable `b`'s autocast so we test `a`'s perspective exclusively.
    assert_eq!(
        vm.host()
            .inner
            .native(
                "IssueImmediateOrder",
                &[Value::Handle(b), Value::Str("delta".into())]
            )
            .unwrap(),
        Value::Bool(true)
    );
    // Out-of-range enemy with positive magic auto-dispellable buff retries.
    vm.host()
        .inner
        .attach_unit_buff(
            b,
            crate::playercolor_host::ActiveBuff::new(*b"Bblo", pos_magic),
        )
        .unwrap();
    let start = vm.host().inner.timer_game_time().unwrap();
    let first = start + f64::from(FIRST_TICK);
    advance(&mut vm, first).unwrap();
    assert_eq!(
        vm.host().inner.next_timer_activity_boundary(start + 10.0),
        Some(first + 3.0)
    );
    // Same-owner `a` carrying positive magic buff (`Bblo`) is skipped (ally checks negative only).
    vm.host()
        .inner
        .attach_unit_buff(
            a,
            crate::playercolor_host::ActiveBuff::new(*b"Bblo", pos_magic),
        )
        .unwrap();
    advance(&mut vm, first + 3.0).unwrap();
    assert_eq!(
        vm.host().inner.next_timer_activity_boundary(start + 10.0),
        Some(first + 6.0)
    );
    // Bring `b` into scan range (x=40 -> distance 24 <= 55).
    vm.host()
        .inner
        .native(
            "SetUnitPosition",
            &[Value::Handle(b), Value::Real(40.0), Value::Real(16.0)],
        )
        .unwrap();
    assert!(vm.host().inner.detach_unit_buff(b, *b"Bblo"));
    // Non-magic positive buff (`Bprg`), non-auto-dispellable positive buff (for Aadm/X001),
    // and negative magic buff on non-shared enemy all retry.
    vm.host()
        .inner
        .attach_unit_buff(
            b,
            crate::playercolor_host::ActiveBuff::new(*b"Bprg", non_magic),
        )
        .unwrap();
    vm.host()
        .inner
        .attach_unit_buff(
            b,
            crate::playercolor_host::ActiveBuff::new(*b"Binf", non_auto),
        )
        .unwrap();
    vm.host()
        .inner
        .attach_unit_buff(
            b,
            crate::playercolor_host::ActiveBuff::new(*b"Bslo", neg_magic),
        )
        .unwrap();
    advance(&mut vm, first + 6.0).unwrap();
    assert_eq!(
        vm.host().inner.next_timer_activity_boundary(start + 20.0),
        Some(first + 9.0)
    );
    // Positive auto-dispellable magic buff on in-range enemy refuses.
    vm.host()
        .inner
        .attach_unit_buff(
            b,
            crate::playercolor_host::ActiveBuff::new(*b"Bblo", pos_magic),
        )
        .unwrap();
    let err = advance(&mut vm, first + 9.0).unwrap_err();
    assert!(err.contains("active buff or timed unit present"), "{err}");
    // Detaching `Bblo` and placing negative magic buff on same-owner `a` refuses.
    assert!(vm.host().inner.detach_unit_buff(b, *b"Bblo"));
    vm.host()
        .inner
        .attach_unit_buff(
            a,
            crate::playercolor_host::ActiveBuff::new(*b"Bslo", neg_magic),
        )
        .unwrap();
    let err = advance(&mut vm, first + 9.0).unwrap_err();
    assert!(err.contains("active buff or timed unit present"), "{err}");
}

#[test]
fn dispellable_buff_filter_skips_enemy_curses_and_refuses_ally_curses() {
    let (mut vm, a, b) = open_autocast_combat_vm_with_targs(
        crate::autocast_rules::NegativeFilter::DispellableBuff,
        None,
        Some("air,ground,friend,enemy,neutral"),
        "foot",
    );
    assert_eq!(
        vm.host()
            .inner
            .native(
                "IssueImmediateOrder",
                &[Value::Handle(b), Value::Str("delta".into())]
            )
            .unwrap(),
        Value::Bool(true)
    );
    vm.host()
        .inner
        .native(
            "SetUnitPosition",
            &[Value::Handle(b), Value::Real(40.0), Value::Real(16.0)],
        )
        .unwrap();
    let start = vm.host().inner.timer_game_time().unwrap();
    let first = start + f64::from(FIRST_TICK);
    // Active negative curse (`Slow`) on enemy `b` must not falsely trigger `Aadm`/`Asps`.
    vm.host().inner.test_set_curse_slow(b, *b"Bslo", 100.0);
    advance(&mut vm, first).unwrap();
    assert_eq!(
        vm.host().inner.next_timer_activity_boundary(start + 10.0),
        Some(first + 3.0)
    );
    // Active negative curse (`Slow`) on same-owner ally `a` refuses.
    vm.host().inner.test_set_curse_slow(a, *b"Bslo", 100.0);
    let err = advance(&mut vm, first + 3.0).unwrap_err();
    assert!(err.contains("active buff or timed unit present"), "{err}");
}

#[test]
fn air_unit_filter_skips_already_webbed_and_hidden_flyers() {
    let (mut vm, _, b) = open_autocast_combat_vm_with_targs(
        crate::autocast_rules::NegativeFilter::AirUnit,
        None,
        Some("air,enemy,neutral,organic"),
        "fly",
    );
    assert_eq!(
        vm.host()
            .inner
            .native(
                "IssueImmediateOrder",
                &[Value::Handle(b), Value::Str("delta".into())]
            )
            .unwrap(),
        Value::Bool(true)
    );
    vm.host()
        .inner
        .native(
            "SetUnitPosition",
            &[Value::Handle(b), Value::Real(40.0), Value::Real(16.0)],
        )
        .unwrap();
    let web = crate::playercolor_host::BuffTraits {
        negative: true,
        ..crate::playercolor_host::BuffTraits::default()
    };
    vm.host()
        .inner
        .attach_unit_buff(b, crate::playercolor_host::ActiveBuff::new(*b"Bweb", web))
        .unwrap();
    let start = vm.host().inner.timer_game_time().unwrap();
    let first = start + f64::from(FIRST_TICK);
    advance(&mut vm, first).unwrap();
    assert_eq!(
        vm.host().inner.next_timer_activity_boundary(start + 10.0),
        Some(first + 3.0)
    );
    // Removing `Bweb` makes in-range enemy flyer `b` qualify again.
    assert!(vm.host().inner.detach_unit_buff(b, *b"Bweb"));
    let err = advance(&mut vm, first + 3.0).unwrap_err();
    assert!(err.contains("air candidate present"), "{err}");
    // Hiding `b` skips it again.
    vm.host()
        .inner
        .native("ShowUnit", &[Value::Handle(b), Value::Bool(false)])
        .unwrap();
    advance(&mut vm, first + 3.0).unwrap();
    assert_eq!(
        vm.host().inner.next_timer_activity_boundary(start + 10.0),
        Some(first + 6.0)
    );
}

#[test]
fn parasite_target_filter_skips_hidden_and_already_parasited_targets() {
    let (mut vm, _, b) = open_autocast_combat_vm_with_targs(
        crate::autocast_rules::NegativeFilter::ParasiteTarget,
        None,
        Some("air,ground,enemy,neutral,organic"),
        "foot",
    );
    assert_eq!(
        vm.host()
            .inner
            .native(
                "IssueImmediateOrder",
                &[Value::Handle(b), Value::Str("delta".into())]
            )
            .unwrap(),
        Value::Bool(true)
    );
    vm.host()
        .inner
        .native(
            "SetUnitPosition",
            &[Value::Handle(b), Value::Real(40.0), Value::Real(16.0)],
        )
        .unwrap();
    let para = crate::playercolor_host::BuffTraits {
        negative: true,
        ..crate::playercolor_host::BuffTraits::default()
    };
    vm.host()
        .inner
        .attach_unit_buff(b, crate::playercolor_host::ActiveBuff::new(*b"BNpa", para))
        .unwrap();
    let start = vm.host().inner.timer_game_time().unwrap();
    let first = start + f64::from(FIRST_TICK);
    advance(&mut vm, first).unwrap();
    assert_eq!(
        vm.host().inner.next_timer_activity_boundary(start + 10.0),
        Some(first + 3.0)
    );
    // Hiding `b` without `BNpa` also retries.
    assert!(vm.host().inner.detach_unit_buff(b, *b"BNpa"));
    vm.host()
        .inner
        .native("ShowUnit", &[Value::Handle(b), Value::Bool(false)])
        .unwrap();
    advance(&mut vm, first + 3.0).unwrap();
    assert_eq!(
        vm.host().inner.next_timer_activity_boundary(start + 10.0),
        Some(first + 6.0)
    );
    // Showing unparasited in-range enemy `b` refuses.
    vm.host()
        .inner
        .native("ShowUnit", &[Value::Handle(b), Value::Bool(true)])
        .unwrap();
    // Marking `b` summoned (`UNIT_TYPE_SUMMONED`, `0xc99e70`) skips it cleanly.
    vm.host().inner.test_set_summoned(b, true);
    advance(&mut vm, first + 6.0).unwrap();
    assert_eq!(
        vm.host().inner.next_timer_activity_boundary(start + 15.0),
        Some(first + 9.0)
    );
    vm.host().inner.test_set_summoned(b, false);
    let err = advance(&mut vm, first + 9.0).unwrap_err();
    assert!(err.contains("parasite candidate present"), "{err}");
}

#[test]
fn heal_autocast_prefers_lowest_ratio_in_range_debits_mana_and_rearms_padded_cooldown() {
    let mut fields = armed("64", "normal");
    fields.push(column(
        b"M001",
        SlkId::UnitData,
        "movetp",
        FieldKind::Token,
        "foot",
    ));
    fields.push(column(
        b"A008",
        SlkId::UnitAbilities,
        "abilList",
        FieldKind::Token,
        "X002",
    ));
    fields.push(column(
        b"A009",
        SlkId::UnitAbilities,
        "auto",
        FieldKind::Token,
        "X001",
    ));
    fields.push(column(
        b"H000",
        SlkId::UnitBalance,
        "HP",
        FieldKind::Int,
        "20",
    ));
    fields.push(column(
        b"H001",
        SlkId::UnitBalance,
        "manaN",
        FieldKind::Int,
        "20",
    ));
    fields.push(column(
        b"H002",
        SlkId::UnitBalance,
        "mana0",
        FieldKind::Int,
        "10",
    ));
    fields.push(column(
        b"H003",
        SlkId::UnitBalance,
        "regenMana",
        FieldKind::Real,
        "0",
    ));
    let (registry, activity) = super::super::activity::rules_with_repair();
    let autocast = crate::autocast_rules::Rules {
        origin: registry.binding().origin.clone(),
        image_sha256: registry.binding().image_sha256,
        classes: vec![crate::autocast_rules::Class {
            code: *b"X001",
            on: registry.id("repair").unwrap(),
            off: registry.id("delta").unwrap(),
            enable: enable(),
            tick: Some(crate::autocast_rules::TickTiming {
                retry: 3.0,
                minimum_after_cast: 0.5,
            }),
            negative_filter: Some(crate::autocast_rules::NegativeFilter::WoundedUnit {
                threshold: 1.0,
                skip_under_construction: false,
                reject_dead: false,
            }),
            cooldown_pad: Some(0.01),
            min_life_ratio: None,
        }],
        groups: vec![(*b"X001", GROUP)],
        alarm_code: Some(*b"X005"),
        mana_minimum: Some(0.0),
        min_repair_time: None,
        clock: None,
        slow: None,
    };
    let mut hero = hero_rules().0;
    hero.binding.image_sha256 = autocast.image_sha256;
    let hero = hero.with_autocast(Ok(autocast));
    let data = sylk(
        &[
            "alias",
            "code",
            "levels",
            "reqLevel",
            "levelSkip",
            "hero",
            "Rng1",
            "targs1",
            "Cost1",
            "Cool1",
            "DataA1",
        ],
        &[&[
            "X002",
            "X001",
            "1",
            "0",
            "0",
            "0",
            "50",
            "ground,friend,self,organic",
            "5",
            "1.5",
            "8",
        ]],
    );
    let tables = DefaultTables::from_bytes(
        Identity {
            install: source().install,
            edition_version: "fixture".into(),
        },
        &[(SlkId::AbilityData.path(), &data)],
        &[("Units\\HumanAbilityFunc.txt", PROFILE)],
        pcx_objects::editor::EditorReadLimits {
            max_listed_paths: 4,
            max_asset_bytes: 65536,
            max_aggregate_input_bytes: 131072,
        },
    )
    .unwrap();
    let script = r#"
globals
unit Caster=null
unit HighRatio=null
unit LowRatio=null
unit OutOfRange=null
endglobals
function main takes nothing returns nothing
set Caster=CreateUnit(Player(4),'u001',16.,16.,0.)
set HighRatio=CreateUnit(Player(4),'u001',30.,16.,0.)
set LowRatio=CreateUnit(Player(4),'u001',40.,16.,0.)
set OutOfRange=CreateUnit(Player(4),'u001',120.,16.,0.)
endfunction
"#;
    let extra = format!(
        "{}\n{}{DECLARATIONS}\nnative SetUnitPosition takes unit u, real x, real y returns nothing\nnative ShowUnit takes unit u, boolean shown returns nothing\nglobals\nconstant unitevent EVENT_UNIT_ISSUED_ORDER=ConvertUnitEvent(123)\nconstant playerunitevent EVENT_PLAYER_UNIT_ISSUED_ORDER=ConvertPlayerUnitEvent(-456)\nendglobals\n",
        enumeration::TRIGGERS,
        super::super::activity::ORDERS
    );
    let mut h = position_host_admitting(1000, 16, script, &extra, &fields, |h| h)
        .with_locations()
        .unwrap()
        .with_player_unit_events(8)
        .unwrap()
        .with_unit_states(crate::playercolor_host::UnitStateBudget { max_records: 8 })
        .unwrap()
        .with_player_alliances(crate::playercolor_host::PlayerAllianceBudget { max_records: 8 })
        .unwrap()
        .with_unit_explosions(8)
        .unwrap()
        .with_player_scores()
        .unwrap()
        .with_order_registry(registry)
        .unwrap()
        .with_script_random(Arc::new(crate::script_random::profile::fixture()), 64)
        .unwrap()
        .with_hero_skills(
            tables,
            crate::scripts::AssetIdentity {
                source: source().install,
                edition: "fixture".into(),
                version: "fixture".into(),
            },
            Default::default(),
            hero,
            crate::playercolor_host::HeroBudget {
                abilities_per_unit: 8,
                overlay_objects: 0,
                modifications_per_ability: 0,
            },
        )
        .unwrap();
    h.admit_unit_activity(activity, 65536).unwrap();
    h.admit_unit_vitals(HeroVitals {
        life_per_strength: 25.0,
        mana_per_intelligence: 15.0,
        life_regen_per_strength: 0.0,
        mana_regen_per_intelligence: 0.0,
    })
    .unwrap();
    h.admit_combat(rules(), "alpha").unwrap();
    h.set_neutral_passive(15);
    let context = Arc::clone(h.player_context().unwrap());
    let mut vm = context.scripts.clone().owned_vm(h);
    vm.call("main", &[]).unwrap();
    let (
        Value::Handle(caster),
        Value::Handle(high_ratio),
        Value::Handle(low_ratio),
        Value::Handle(out_of_range),
    ) = (
        vm.global("Caster"),
        vm.global("HighRatio"),
        vm.global("LowRatio"),
        vm.global("OutOfRange"),
    )
    else {
        panic!("units");
    };
    // Keep only Caster's autocast enabled.
    for other in [high_ratio, low_ratio, out_of_range] {
        assert_eq!(
            vm.host()
                .inner
                .native(
                    "IssueImmediateOrder",
                    &[Value::Handle(other), Value::Str("delta".into())]
                )
                .unwrap(),
            Value::Bool(true)
        );
    }
    // `high_ratio` is closer (14 vs 24), `out_of_range` is lowest (1/20) but outside Rng1=50,
    // so `0xbed270` must select `low_ratio` (10/20 < 16/20).
    vm.host().inner.set_test_life(high_ratio, 16.0);
    vm.host().inner.set_test_life(low_ratio, 10.0);
    vm.host().inner.set_test_life(out_of_range, 1.0);
    let start = vm.host().inner.timer_game_time().unwrap();
    let first = start + f64::from(FIRST_TICK);
    advance(&mut vm, first).unwrap();
    assert_eq!(
        vm.host()
            .inner
            .executed_unit(low_ratio)
            .unwrap()
            .vitals
            .unwrap()
            .life,
        18.0
    );
    assert_eq!(
        vm.host()
            .inner
            .executed_unit(high_ratio)
            .unwrap()
            .vitals
            .unwrap()
            .life,
        16.0
    );
    assert_eq!(
        vm.host()
            .inner
            .executed_unit(out_of_range)
            .unwrap()
            .vitals
            .unwrap()
            .life,
        1.0
    );
    assert_eq!(
        vm.host()
            .inner
            .executed_unit(caster)
            .unwrap()
            .vitals
            .unwrap()
            .mana,
        5.0
    );
    // Next due time is `first + max(Cool1 + cooldown_pad, minimum_after_cast) = first + 1.51`.
    let next = vm
        .host()
        .inner
        .next_timer_activity_boundary(start + 10.0)
        .unwrap();
    assert!(
        (next - (first + 1.51)).abs() < 1e-4,
        "next={next}, first={first}"
    );
    // Second cast heals `high_ratio` (16 + 8 clamped to max_life 20) and spends last 5 mana.
    advance(&mut vm, next).unwrap();
    assert_eq!(
        vm.host()
            .inner
            .executed_unit(high_ratio)
            .unwrap()
            .vitals
            .unwrap()
            .life,
        20.0
    );
    assert_eq!(
        vm.host()
            .inner
            .executed_unit(caster)
            .unwrap()
            .vitals
            .unwrap()
            .mana,
        0.0
    );
    // Third evaluation sees mana 0 < Cost 5 and rearms at retry cadence (3.0s).
    let third = vm
        .host()
        .inner
        .next_timer_activity_boundary(start + 10.0)
        .unwrap();
    assert!(
        (third - (next + 1.51)).abs() < 1e-4,
        "third={third}, next={next}"
    );
    advance(&mut vm, third).unwrap();
    let retry = vm
        .host()
        .inner
        .next_timer_activity_boundary(start + 10.0)
        .unwrap();
    assert!(
        (retry - (third + 3.0)).abs() < 1e-4,
        "retry={retry}, third={third}"
    );
}

#[test]
fn attacking_unit_skips_candidates_already_carrying_buff_id_and_selects_unbuffed() {
    let mut fields = armed("64", "normal");
    fields.push(column(
        b"M001",
        SlkId::UnitData,
        "movetp",
        FieldKind::Token,
        "foot",
    ));
    fields.push(column(
        b"A008",
        SlkId::UnitAbilities,
        "abilList",
        FieldKind::Token,
        "X002",
    ));
    fields.push(column(
        b"A009",
        SlkId::UnitAbilities,
        "auto",
        FieldKind::Token,
        "X001",
    ));
    let (registry, activity) = super::super::activity::rules_with_repair();
    let autocast = crate::autocast_rules::Rules {
        origin: registry.binding().origin.clone(),
        image_sha256: registry.binding().image_sha256,
        classes: vec![crate::autocast_rules::Class {
            code: *b"X001",
            on: registry.id("repair").unwrap(),
            off: registry.id("delta").unwrap(),
            enable: enable(),
            tick: Some(crate::autocast_rules::TickTiming {
                retry: 3.0,
                minimum_after_cast: 1.0,
            }),
            negative_filter: Some(crate::autocast_rules::NegativeFilter::AttackingUnit {
                data_gate: None,
                help_response_alliance: None,
            }),
            cooldown_pad: None,
            min_life_ratio: None,
        }],
        groups: vec![(*b"X001", GROUP)],
        alarm_code: Some(*b"X005"),
        mana_minimum: Some(0.0),
        min_repair_time: None,
        clock: None,
        slow: None,
    };
    let mut hero = hero_rules().0;
    hero.binding.image_sha256 = autocast.image_sha256;
    let hero = hero.with_autocast(Ok(autocast));
    let data = sylk(
        &[
            "alias",
            "code",
            "levels",
            "reqLevel",
            "levelSkip",
            "hero",
            "Rng1",
            "BuffID1",
        ],
        &[&["X002", "X001", "1", "0", "0", "0", "150", "Bslo"]],
    );
    let tables = DefaultTables::from_bytes(
        Identity {
            install: source().install,
            edition_version: "fixture".into(),
        },
        &[(SlkId::AbilityData.path(), &data)],
        &[("Units\\HumanAbilityFunc.txt", PROFILE)],
        pcx_objects::editor::EditorReadLimits {
            max_listed_paths: 4,
            max_asset_bytes: 65536,
            max_aggregate_input_bytes: 131072,
        },
    )
    .unwrap();
    let script = r#"
globals
unit A=null
unit B=null
endglobals
function main takes nothing returns nothing
set A=CreateUnit(Player(4),'u001',16.,16.,0.)
set B=CreateUnit(Player(5),'u001',60.,16.,0.)
endfunction
"#;
    let extra = format!(
        "{}\n{}{DECLARATIONS}\nnative SetUnitPosition takes unit u, real x, real y returns nothing\nnative ShowUnit takes unit u, boolean shown returns nothing\nglobals\nconstant unitevent EVENT_UNIT_ISSUED_ORDER=ConvertUnitEvent(123)\nconstant playerunitevent EVENT_PLAYER_UNIT_ISSUED_ORDER=ConvertPlayerUnitEvent(-456)\nendglobals\n",
        enumeration::TRIGGERS,
        super::super::activity::ORDERS
    );
    let mut h = position_host_admitting(1000, 16, script, &extra, &fields, |h| h)
        .with_locations()
        .unwrap()
        .with_player_unit_events(8)
        .unwrap()
        .with_unit_states(crate::playercolor_host::UnitStateBudget { max_records: 8 })
        .unwrap()
        .with_player_alliances(crate::playercolor_host::PlayerAllianceBudget { max_records: 8 })
        .unwrap()
        .with_unit_explosions(8)
        .unwrap()
        .with_player_scores()
        .unwrap()
        .with_order_registry(registry)
        .unwrap()
        .with_script_random(Arc::new(crate::script_random::profile::fixture()), 64)
        .unwrap()
        .with_hero_skills(
            tables,
            crate::scripts::AssetIdentity {
                source: source().install,
                edition: "fixture".into(),
                version: "fixture".into(),
            },
            Default::default(),
            hero,
            crate::playercolor_host::HeroBudget {
                abilities_per_unit: 8,
                overlay_objects: 0,
                modifications_per_ability: 0,
            },
        )
        .unwrap();
    h.admit_unit_activity(activity, 65536).unwrap();
    h.admit_unit_vitals(HeroVitals {
        life_per_strength: 25.0,
        mana_per_intelligence: 15.0,
        life_regen_per_strength: 0.0,
        mana_regen_per_intelligence: 0.0,
    })
    .unwrap();
    h.admit_combat(rules(), "alpha").unwrap();
    h.set_neutral_passive(15);
    let context = Arc::clone(h.player_context().unwrap());
    let mut vm = context.scripts.clone().owned_vm(h);
    vm.call("main", &[]).unwrap();
    let (Value::Handle(a), Value::Handle(b)) = (vm.global("A"), vm.global("B")) else {
        panic!("units");
    };
    assert_eq!(
        vm.host()
            .inner
            .native(
                "IssueTargetOrder",
                &[
                    Value::Handle(b),
                    Value::Str("alpha".into()),
                    Value::Handle(a)
                ]
            )
            .unwrap(),
        Value::Bool(true)
    );
    // Once `b` already carries the ability's authored `BuffID` (`Bslo`), autocast skips it and retries.
    vm.host()
        .inner
        .attach_unit_buff(
            b,
            crate::playercolor_host::ActiveBuff::new(
                *b"Bslo",
                crate::playercolor_host::BuffTraits::default(),
            ),
        )
        .unwrap();
    let start = vm.host().inner.timer_game_time().unwrap();
    let first = start + f64::from(FIRST_TICK);
    advance(&mut vm, first).unwrap();
    assert_eq!(
        vm.host().inner.next_timer_activity_boundary(start + 10.0),
        Some(first + 3.0)
    );
    // Removing `Bslo` makes `b` eligible again (no cast order wired in this fixture -> refuses).
    assert!(vm.host().inner.detach_unit_buff(b, *b"Bslo"));
    let err = advance(&mut vm, first + 3.0).unwrap_err();
    assert!(err.contains("attacking candidate present"), "{err}");
}

#[test]
fn bloodlust_faerie_fire_and_inner_fire_apply_timed_buffs_stats_and_expire() {
    for (
        class_code,
        buff_id,
        data_a,
        data_b,
        data_c,
        min_life_ratio,
        expect_armor,
        expect_as,
        expect_dmg,
        expect_regen,
    ) in [
        (
            *b"Ablo",
            "Bblo",
            "0.40",
            "0.25",
            "0",
            Some(0.1),
            0.0f32,
            0.40f32,
            0.0f32,
            0.0f64,
        ),
        (
            *b"Afae",
            "Bfae",
            "4",
            "0",
            "0",
            Some(0.1),
            -4.0f32,
            0.0f32,
            0.0f32,
            0.0f64,
        ),
        (
            *b"Ainf", "Binf", "0.10", "5", "2.5", None, 5.0f32, 0.0f32, 0.10f32, 2.5f64,
        ),
    ] {
        let mut fields = armed("64", "normal");
        fields.push(column(
            b"M001",
            SlkId::UnitData,
            "movetp",
            FieldKind::Token,
            "foot",
        ));
        fields.push(column(
            b"A008",
            SlkId::UnitAbilities,
            "abilList",
            FieldKind::Token,
            "X002",
        ));
        fields.push(column(
            b"A009",
            SlkId::UnitAbilities,
            "auto",
            FieldKind::Token,
            std::str::from_utf8(&class_code).unwrap(),
        ));
        fields.push(column(
            b"H000",
            SlkId::UnitBalance,
            "HP",
            FieldKind::Int,
            "200",
        ));
        fields.push(column(
            b"H001",
            SlkId::UnitBalance,
            "manaN",
            FieldKind::Int,
            "20",
        ));
        fields.push(column(
            b"H002",
            SlkId::UnitBalance,
            "mana0",
            FieldKind::Int,
            "10",
        ));
        fields.push(column(
            b"H003",
            SlkId::UnitBalance,
            "regenMana",
            FieldKind::Real,
            "0",
        ));
        let (registry, activity) = super::super::activity::rules_with_repair();
        let autocast = crate::autocast_rules::Rules {
            origin: registry.binding().origin.clone(),
            image_sha256: registry.binding().image_sha256,
            classes: vec![crate::autocast_rules::Class {
                code: class_code,
                on: registry.id("repair").unwrap(),
                off: registry.id("delta").unwrap(),
                enable: enable(),
                tick: Some(crate::autocast_rules::TickTiming {
                    retry: 3.0,
                    minimum_after_cast: 0.5,
                }),
                negative_filter: Some(crate::autocast_rules::NegativeFilter::AttackingUnit {
                    data_gate: None,
                    help_response_alliance: None,
                }),
                cooldown_pad: None,
                min_life_ratio,
            }],
            groups: vec![(class_code, GROUP)],
            alarm_code: Some(*b"X005"),
            mana_minimum: Some(0.0),
            min_repair_time: None,
            clock: None,
            slow: None,
        };
        let mut hero = hero_rules().0;
        hero.binding.image_sha256 = autocast.image_sha256;
        let hero = hero.with_autocast(Ok(autocast));
        let data = sylk(
            &[
                "alias",
                "code",
                "levels",
                "reqLevel",
                "levelSkip",
                "hero",
                "Rng1",
                "Cost1",
                "Cool1",
                "Dur1",
                "HeroDur1",
                "BuffID1",
                "DataA1",
                "DataB1",
                "DataC1",
            ],
            &[&[
                "X002",
                std::str::from_utf8(&class_code).unwrap(),
                "1",
                "0",
                "0",
                "0",
                "150",
                "6",
                "1.25",
                "4.0",
                "2.0",
                buff_id,
                data_a,
                data_b,
                data_c,
            ]],
        );
        let tables = DefaultTables::from_bytes(
            Identity {
                install: source().install,
                edition_version: "fixture".into(),
            },
            &[(SlkId::AbilityData.path(), &data)],
            &[("Units\\HumanAbilityFunc.txt", PROFILE)],
            pcx_objects::editor::EditorReadLimits {
                max_listed_paths: 4,
                max_asset_bytes: 65536,
                max_aggregate_input_bytes: 131072,
            },
        )
        .unwrap();
        let script = r#"
globals
unit A=null
unit B=null
endglobals
function main takes nothing returns nothing
set A=CreateUnit(Player(4),'u001',16.,16.,0.)
set B=CreateUnit(Player(5),'u001',60.,16.,0.)
endfunction
"#;
        let extra = format!(
            "{}\n{}{DECLARATIONS}\nglobals\nconstant unitevent EVENT_UNIT_ISSUED_ORDER=ConvertUnitEvent(123)\nconstant playerunitevent EVENT_PLAYER_UNIT_ISSUED_ORDER=ConvertPlayerUnitEvent(-456)\nendglobals\n",
            enumeration::TRIGGERS,
            super::super::activity::ORDERS
        );
        let mut h = position_host_admitting(1000, 16, script, &extra, &fields, |h| h)
            .with_locations()
            .unwrap()
            .with_player_unit_events(8)
            .unwrap()
            .with_unit_states(crate::playercolor_host::UnitStateBudget { max_records: 8 })
            .unwrap()
            .with_player_alliances(crate::playercolor_host::PlayerAllianceBudget { max_records: 8 })
            .unwrap()
            .with_unit_explosions(8)
            .unwrap()
            .with_player_scores()
            .unwrap()
            .with_order_registry(registry)
            .unwrap()
            .with_script_random(Arc::new(crate::script_random::profile::fixture()), 64)
            .unwrap()
            .with_hero_skills(
                tables,
                crate::scripts::AssetIdentity {
                    source: source().install,
                    edition: "fixture".into(),
                    version: "fixture".into(),
                },
                Default::default(),
                hero,
                crate::playercolor_host::HeroBudget {
                    abilities_per_unit: 8,
                    overlay_objects: 0,
                    modifications_per_ability: 0,
                },
            )
            .unwrap();
        h.admit_unit_activity(activity, 65536).unwrap();
        h.admit_unit_vitals(HeroVitals {
            life_per_strength: 25.0,
            mana_per_intelligence: 15.0,
            life_regen_per_strength: 0.0,
            mana_regen_per_intelligence: 0.0,
        })
        .unwrap();
        h.admit_combat(rules(), "alpha").unwrap();
        h.set_neutral_passive(15);
        let context = Arc::clone(h.player_context().unwrap());
        let mut vm = context.scripts.clone().owned_vm(h);
        vm.call("main", &[]).unwrap();
        let (Value::Handle(a), Value::Handle(b)) = (vm.global("A"), vm.global("B")) else {
            panic!("units");
        };
        assert_eq!(
            vm.host()
                .inner
                .native(
                    "IssueImmediateOrder",
                    &[Value::Handle(b), Value::Str("delta".into())]
                )
                .unwrap(),
            Value::Bool(true)
        );
        assert_eq!(
            vm.host()
                .inner
                .native(
                    "IssueTargetOrder",
                    &[
                        Value::Handle(b),
                        Value::Str("alpha".into()),
                        Value::Handle(a)
                    ]
                )
                .unwrap(),
            Value::Bool(true)
        );
        let start = vm.host().inner.timer_game_time().unwrap();
        let first = start + f64::from(FIRST_TICK);
        advance(&mut vm, first).unwrap();
        let raw: [u8; 4] = buff_id.as_bytes().try_into().unwrap();
        let h = &vm.host().inner;
        assert!(
            h.unit_buffs(b)
                .unwrap()
                .iter()
                .any(|bf| bf.rawcode() == raw)
        );
        assert_eq!(h.executed_unit(a).unwrap().vitals.unwrap().mana, 4.0);
        assert_eq!(h.timed_autocast_armor_bonus(b), expect_armor);
        assert_eq!(h.timed_autocast_attack_speed_bonus(b), expect_as);
        assert_eq!(h.timed_autocast_damage_fraction(b), expect_dmg);
        assert_eq!(h.timed_autocast_life_regen(b), expect_regen);
        // After Dur1 = 4.0s expires, buff and stat deltas are detached.
        let exp = first + 4.0;
        advance(&mut vm, exp).unwrap();
        let h = &vm.host().inner;
        assert!(
            !h.unit_buffs(b)
                .unwrap()
                .iter()
                .any(|bf| bf.rawcode() == raw)
        );
        assert_eq!(h.timed_autocast_armor_bonus(b), 0.0);
        assert_eq!(h.timed_autocast_attack_speed_bonus(b), 0.0);
        assert_eq!(h.timed_autocast_damage_fraction(b), 0.0);
        assert_eq!(h.timed_autocast_life_regen(b), 0.0);
    }
}
