use super::*;
use pcx_script::HandleId;
type Vm = pcx_script::OwnedVm<crate::scripts::OwnedLocalizedHost<ObjectHost>>;

const DECLARATIONS: &str = r#"
type region extends agent
type unittype extends handle
constant native ConvertUnitType takes integer i returns unittype
native CreateRegion takes nothing returns region
native RemoveRegion takes region g returns nothing
native DestroyBoolExpr takes boolexpr f returns nothing
native RegionAddRect takes region g, rect r returns nothing
native TriggerRegisterEnterRegion takes trigger t, region g, boolexpr f returns event
native TriggerRegisterLeaveRegion takes trigger t, region g, boolexpr f returns event
native RemoveUnit takes unit u returns nothing
native SetUnitFacing takes unit u, real a returns nothing
native SetUnitFacingTimed takes unit u, real a, real d returns nothing
constant native GetUnitFacing takes unit u returns real
native SetUnitPathing takes unit u, boolean b returns nothing
native SetUnitPosition takes unit u, real x, real y returns nothing
native SetUnitPositionLoc takes unit u, location l returns nothing
native CreateUnitAtLoc takes player id, integer unitid, location whichLocation, real face returns unit
native CreateBlightedGoldmine takes player id, real x, real y, real face returns unit
native SetBlight takes player p, real x, real y, real radius, boolean add returns nothing
native SetBlightRect takes player p, rect r, boolean add returns nothing
native IsPointBlighted takes real x, real y returns boolean
constant native IsUnitType takes unit u, unittype t returns boolean
native ClearSelection takes nothing returns nothing
native SelectUnit takes unit u, boolean b returns nothing
constant native IsUnitSelected takes unit u, player p returns boolean
type effect extends agent
native AddSpecialEffectTarget takes string model, widget w, string point returns effect
native AddSpecialEffectLoc takes string modelName, location where returns effect
native AddSpecialEffect takes string modelName, real x, real y returns effect
native DestroyEffect takes effect e returns nothing
constant native GetEnteringUnit takes nothing returns unit
constant native GetLeavingUnit takes nothing returns unit
globals
constant unittype UNIT_TYPE_HERO = ConvertUnitType(0)
constant unittype UNIT_TYPE_DEAD = ConvertUnitType(1)
endglobals
"#;

const MAP: &str = r#"
globals
unit A=null
unit B=null
region G=null
trigger In=null
trigger Out=null
endglobals
function setup takes nothing returns nothing
set A=CreateUnit(Player(4),'U001',16.0,16.0,0.0)
set B=CreateUnit(Player(4),'u001',80.0,16.0,0.0)
set G=CreateRegion()
call RegionAddRect(G,Rect(48.0,0.0,96.0,32.0))
set In=CreateTrigger()
set Out=CreateTrigger()
call TriggerRegisterEnterRegion(In,G,null)
call TriggerRegisterLeaveRegion(Out,G,null)
endfunction
function walk takes real x returns boolean
return IssuePointOrder(A,"gamma",x,16.0)
endfunction
"#;

fn open() -> (Vm, HandleId, HandleId) {
    open_map(MAP)
}

/// The shipped script routes one rawcode to `CreateBlightedGoldmine`; this nonstock map routes
/// the fixture's `u001` instead of the stock Haunted Gold Mine type.
const BLIGHT_MAPPER: &str = r#"
function CreateUnitAtLocSaveLast takes player id, integer unitid, real x, real y returns unit
local unit made = null
if (unitid == 'u001') then
set made = CreateBlightedGoldmine(id, x, y, 0.0)
else
set made = CreateUnit(id, unitid, x, y, 0.0)
endif
return made
endfunction
"#;

fn open_map(map: &str) -> (Vm, HandleId, HandleId) {
    open_map_with_blight(map, None)
}

fn open_map_with_blight(
    map: &str,
    blight: Option<crate::terrain_blight::InitialBlight>,
) -> (Vm, HandleId, HandleId) {
    let extra = format!(
        "{}\n{}{DECLARATIONS}",
        enumeration::TRIGGERS,
        super::activity::ORDERS
    );
    let h = position_host_admitting(1000, 16, map, &extra, &[], |h| h)
        .with_locations()
        .unwrap()
        .with_regions(crate::playercolor_host::RegionBudget {
            max_regions: 2,
            max_rect_additions: 2,
            max_events: 4,
        })
        .unwrap()
        .with_selection()
        .unwrap()
        .with_unit_effects()
        .unwrap();
    let (registry, rules) = super::activity::rules();
    let mut h = h.with_order_registry(registry).unwrap();
    h.admit_unit_activity(rules, 65536).unwrap();
    if let Some(blight) = blight {
        h.admit_initial_blight(blight).unwrap();
    }
    let context = Arc::clone(h.player_context().unwrap());
    let mut vm = context.scripts.clone().owned_vm(h);
    vm.init_globals().unwrap();
    vm.call("setup", &[]).unwrap();
    let id = |name| match vm.global(name) {
        Value::Handle(id) => id,
        _ => panic!("{name}"),
    };
    let (a, b) = (id("A"), id("B"));
    (vm, a, b)
}

fn tick(vm: &mut Vm, now: f64) {
    let h = &mut vm.host().inner;
    assert!(h.next_timer_expiry(now, &mut 1000).unwrap().is_none());
    h.advance_unit_activity(now, &mut 65536).unwrap();
}

#[test]
fn unit_birth_retains_accepted_position_and_time_after_movement_and_removal() {
    let (mut vm, unit, _) = open();
    let birth = vm.host().inner.unit_birth(unit).unwrap();
    assert_eq!(birth.game_time, vm.host().inner.timer_game_time());
    assert_eq!(
        birth.position,
        vm.host().inner.executed_unit(unit).unwrap().position
    );
    assert!(birth.position.is_some());
    assert_eq!(
        vm.call("walk", &[Value::Real(64.0)]).unwrap(),
        Value::Bool(true)
    );
    tick(&mut vm, birth.game_time.unwrap() + 10.0);
    assert_ne!(
        vm.host().inner.executed_unit(unit).unwrap().position,
        birth.position
    );
    assert_eq!(vm.host().inner.unit_birth(unit).unwrap(), birth);
    vm.host()
        .inner
        .native("RemoveUnit", &[Value::Handle(unit)])
        .unwrap();
    assert_eq!(vm.host().inner.unit_birth(unit).unwrap(), birth);
}

#[test]
fn live_birth_bound_refuses_after_a_scripted_relocation() {
    let (mut vm, source, target) = open();
    let h = &mut vm.host().inner;
    assert!(matches!(
        h.ai_live_birth_reach_bound(source, target, 0.),
        Err(crate::ai_placement::ExclusionError::Unavailable {
            source_name: "movement speed limits",
            ..
        })
    ));
    assert_eq!(
        h.ai_birth_reach_bound(source, target, [0., 0.], 0.),
        Ok(true)
    );
    h.native(
        "SetUnitPosition",
        &[Value::Handle(source), Value::Real(48.), Value::Real(48.)],
    )
    .unwrap();
    assert!(matches!(
        h.ai_birth_reach_bound(source, target, [0., 0.], 0.),
        Err(crate::ai_placement::ExclusionError::UnknownMovement { unit, .. }) if unit == source
    ));
}

#[test]
fn live_birth_bound_uses_the_overlap_of_the_two_lifetimes() {
    let (mut vm, source, _) = open();
    tick(&mut vm, 100.);
    let h = &mut vm.host().inner;
    let owner = h.executed_unit(source).unwrap().owner;
    let Value::Handle(target) = h
        .native(
            "CreateUnit",
            &[
                Value::Handle(owner),
                Value::Int(i32::from_be_bytes(*b"u001")),
                Value::Real(80.),
                Value::Real(80.),
                Value::Real(0.),
            ],
        )
        .unwrap()
    else {
        panic!("target unit")
    };
    assert_eq!(
        h.ai_birth_reach_bound(source, target, [2., 2.], 0.),
        Ok(true)
    );
}

#[test]
fn a_long_lifetime_disk_does_not_put_distant_units_inside_the_live_cast_range() {
    let (mut vm, source, target) = open();
    tick(&mut vm, 100.);
    let h = &mut vm.host().inner;
    let lifetime = h.ai_birth_reach_bound(source, target, [400., 400.], 0.);
    assert_eq!(
        lifetime,
        Ok(false),
        "max speed since birth can close this gap"
    );
    let currently = h.ai_birth_reach_bound(source, target, [0., 0.], 0.);
    assert_eq!(
        currently,
        Ok(true),
        "the units are standing farther apart than a zero cast range"
    );
    assert!(crate::ai_placement::placement_effect_separated(
        lifetime.unwrap(),
        currently.unwrap()
    ));
}

#[test]
fn region_membership_fires_enter_and_leave_with_the_moving_unit() {
    let (mut vm, a, b) = open();
    let (Value::Handle(enter), Value::Handle(leave)) = (vm.global("In"), vm.global("Out")) else {
        panic!("triggers")
    };
    let h = &mut vm.host().inner;
    // B starts inside: registration seeds membership without firing.
    h.poll_region_events(&mut 1000).unwrap();
    assert!(h.take_fired_event().is_none());
    assert_eq!(
        vm.call("walk", &[Value::Real(64.0)]).unwrap(),
        Value::Bool(true)
    );
    let start = vm.host().inner.timer_game_time().unwrap();
    tick(&mut vm, start + 10.0);
    let h = &mut vm.host().inner;
    h.poll_region_events(&mut 1000).unwrap();
    let fired = h.take_fired_event().expect("enter");
    assert_eq!(fired.trigger, enter);
    h.begin_fired_event(&fired).unwrap().unwrap();
    assert_eq!(h.native("GetEnteringUnit", &[]).unwrap(), Value::Handle(a));
    h.finish_fired_event();
    assert!(h.take_fired_event().is_none());
    // Removal does not produce a leave notification in the native cohort.
    h.native("RemoveUnit", &[Value::Handle(b)]).unwrap();
    h.native("RemoveUnit", &[Value::Handle(b)]).unwrap();
    assert!(h.executed_units().all(|(id, _)| id != b));
    h.poll_region_events(&mut 1000).unwrap();
    assert!(h.take_fired_event().is_none());
    h.native(
        "SetUnitPosition",
        &[Value::Handle(a), Value::Real(16.0), Value::Real(16.0)],
    )
    .unwrap();
    let fired = h.take_fired_event().expect("movement leave");
    assert_eq!(fired.trigger, leave);
    h.begin_fired_event(&fired).unwrap().unwrap();
    assert_eq!(h.native("GetLeavingUnit", &[]).unwrap(), Value::Handle(a));
    h.finish_fired_event();
}

#[test]
fn removed_unit_location_survives_synchronous_removal_then_retires_on_clock_advance() {
    let (mut vm, a, _) = open();
    let h = &mut vm.host().inner;
    let snapshot = h.native("GetUnitLoc", &[Value::Handle(a)]).unwrap();
    h.native("RemoveUnit", &[Value::Handle(a)]).unwrap();
    let immediate = h.native("GetUnitLoc", &[Value::Handle(a)]).unwrap();
    assert_ne!(immediate, Value::Null);
    assert_eq!(
        h.native("GetLocationX", &[immediate]).unwrap(),
        Value::Real(16.0)
    );
    assert!(h.executed_unit(a).is_err());
    assert!(!h.executed_units().any(|(unit, _)| unit == a));
    tick(&mut vm, 1.0);
    let h = &mut vm.host().inner;
    let Value::Handle(before) = h
        .native("Location", &[Value::Real(1.0), Value::Real(2.0)])
        .unwrap()
    else {
        panic!("location handle");
    };
    for _ in 0..3 {
        assert_eq!(
            h.native("GetUnitLoc", &[Value::Handle(a)]).unwrap(),
            Value::Null
        );
        assert_eq!(h.native("GetUnitLoc", &[Value::Null]).unwrap(), Value::Null);
    }
    let Value::Handle(after) = h
        .native("Location", &[Value::Real(1.0), Value::Real(2.0)])
        .unwrap()
    else {
        panic!("location handle");
    };
    assert_eq!(
        after.token(),
        before.token() + 1,
        "null queries allocate nothing"
    );
    assert_eq!(
        h.native("GetLocationX", &[snapshot]).unwrap(),
        Value::Real(16.0)
    );
}

#[test]
fn removed_unit_coordinates_survive_the_removal_tick_then_read_zero() {
    let (mut vm, a, _) = open();
    let h = &mut vm.host().inner;
    h.native("RemoveUnit", &[Value::Handle(a)]).unwrap();
    assert_eq!(
        h.native("GetUnitX", &[Value::Handle(a)]).unwrap(),
        Value::Real(16.0)
    );
    tick(&mut vm, 1.0);
    let h = &mut vm.host().inner;
    for name in ["GetUnitX", "GetUnitY"] {
        assert_eq!(
            h.native(name, &[Value::Handle(a)]).unwrap(),
            Value::Real(0.0)
        );
        assert_eq!(h.native(name, &[Value::Null]).unwrap(), Value::Real(0.0));
    }
}

#[test]
fn null_location_natives_preserve_their_argument_and_family_checks() {
    let (mut vm, a, _) = open();
    let h = &mut vm.host().inner;
    for name in ["GetLocationX", "GetLocationY"] {
        assert_eq!(h.native(name, &[Value::Null]).unwrap(), Value::Real(0.0));
        assert!(h.native(name, &[Value::Handle(a)]).is_err());
        assert!(h.native(name, &[]).is_err());
        assert!(h.native(name, &[Value::Null, Value::Null]).is_err());
    }
    h.native("RemoveLocation", &[Value::Null]).unwrap();
    h.native(
        "MoveLocation",
        &[Value::Null, Value::Real(2.0), Value::Real(3.0)],
    )
    .unwrap();
    for args in [
        vec![Value::Null],
        vec![Value::Null, Value::Real(1.0)],
        vec![Value::Null, Value::Bool(false), Value::Real(1.0)],
        vec![Value::Null, Value::Real(f32::NAN), Value::Real(1.0)],
        vec![Value::Null, Value::Real(1.0), Value::Real(f32::INFINITY)],
        vec![Value::Null, Value::Real(1.0), Value::Real(1.0), Value::Null],
    ] {
        assert!(h.native("MoveLocation", &args).is_err());
    }
    let location = h
        .native("Location", &[Value::Real(1.0), Value::Real(2.0)])
        .unwrap();
    assert!(h.native("GetUnitLoc", &[location]).is_err());
    assert!(h.native("GetUnitLoc", &[]).is_err());
    assert!(h.native("GetUnitLoc", &[Value::Int(0)]).is_err());
    assert!(
        h.native("RemoveLocation", &[Value::Null, Value::Null])
            .is_err()
    );
}

#[test]
fn pause_freezes_turn_progress_and_resumes_the_remaining_interval() {
    let (mut vm, unit, _) = open();
    vm.host()
        .inner
        .native(
            "SetUnitFacingTimed",
            &[Value::Handle(unit), Value::Real(90.), Value::Real(2.)],
        )
        .unwrap();
    tick(&mut vm, 0.5);
    assert_eq!(vm.host().inner.executed_unit(unit).unwrap().face, 22.5);
    vm.host()
        .inner
        .native("PauseUnit", &[Value::Handle(unit), Value::Bool(true)])
        .unwrap();
    tick(&mut vm, 5.5);
    assert_eq!(vm.host().inner.executed_unit(unit).unwrap().face, 22.5);
    vm.host()
        .inner
        .native("PauseUnit", &[Value::Handle(unit), Value::Bool(false)])
        .unwrap();
    tick(&mut vm, 6.);
    assert_eq!(vm.host().inner.executed_unit(unit).unwrap().face, 45.);
    tick(&mut vm, 7.);
    assert_eq!(vm.host().inner.executed_unit(unit).unwrap().face, 90.);
}

#[test]
fn facing_turns_over_time_and_unit_types_and_selection_read_live_state() {
    let (mut vm, a, b) = open();
    let hero = vm.global("UNIT_TYPE_HERO");
    let dead = vm.global("UNIT_TYPE_DEAD");
    let h = &mut vm.host().inner;
    let start = h.timer_game_time().unwrap();
    h.native(
        "SetUnitFacingTimed",
        &[Value::Handle(a), Value::Real(-90.0), Value::Real(2.0)],
    )
    .unwrap();
    tick(&mut vm, start + 1.0);
    assert_eq!(vm.host().inner.executed_unit(a).unwrap().face, 315.0);
    tick(&mut vm, start + 3.0);
    let h = &mut vm.host().inner;
    assert_eq!(h.executed_unit(a).unwrap().face, 270.0);
    let is =
        |h: &mut ObjectHost, u, t: &Value| h.native("IsUnitType", &[Value::Handle(u), t.clone()]);
    assert_eq!(is(h, a, &hero).unwrap(), Value::Bool(true));
    assert_eq!(is(h, b, &hero).unwrap(), Value::Bool(false));
    assert_eq!(is(h, b, &dead).unwrap(), Value::Bool(false));
    let player = h.native("Player", &[Value::Int(4)]).unwrap();
    h.native("SelectUnit", &[Value::Handle(a), Value::Bool(true)])
        .unwrap();
    h.native("SelectUnit", &[Value::Handle(a), Value::Bool(true)])
        .unwrap();
    assert_eq!(h.selection(), &[a]);
    h.native("ClearSelection", &[]).unwrap();
    assert!(h.selection().is_empty());
    assert_eq!(
        h.native("IsUnitSelected", &[Value::Handle(a), player])
            .unwrap(),
        Value::Bool(false)
    );
}

#[test]
fn blocked_destinations_route_near_and_disabled_pathing_ignores_collision() {
    let (mut vm, a, b) = open();
    // B blocks the cell at x=80; A stops short instead of refusing the order.
    assert_eq!(
        vm.call("walk", &[Value::Real(80.0)]).unwrap(),
        Value::Bool(true)
    );
    let start = vm.host().inner.timer_game_time().unwrap();
    tick(&mut vm, start + 20.0);
    let x = vm.host().inner.executed_unit(a).unwrap().position.unwrap()[0];
    assert!(x > 16.0 && x < 80.0, "{x}");
    let h = &mut vm.host().inner;
    h.native("SetUnitPathing", &[Value::Handle(a), Value::Bool(false)])
        .unwrap();
    assert_eq!(
        vm.call("walk", &[Value::Real(80.0)]).unwrap(),
        Value::Bool(true)
    );
    tick(&mut vm, start + 40.0);
    assert_eq!(
        vm.host().inner.executed_unit(a).unwrap().position,
        Some([80.0, 16.0])
    );
    let h = &mut vm.host().inner;
    let location = h
        .native("Location", &[Value::Real(16.0), Value::Real(16.0)])
        .unwrap();
    let player = h.native("Player", &[Value::Int(4)]).unwrap();
    let Value::Handle(c) = h
        .native(
            "CreateUnitAtLoc",
            &[
                player,
                Value::Int(i32::from_be_bytes(*b"u001")),
                location,
                Value::Real(0.0),
            ],
        )
        .unwrap()
    else {
        panic!("unit")
    };
    assert_eq!(h.executed_unit(c).unwrap().x, 16.0);
    let _ = b;
}

#[test]
fn the_blighted_goldmine_native_creates_the_type_the_script_maps_to_it() {
    let (mut vm, a, _) = open_map(&format!("{MAP}{BLIGHT_MAPPER}"));
    let h = &mut vm.host().inner;
    let owner = Value::Handle(h.executed_unit(a).unwrap().owner);
    let Value::Handle(mine) = h
        .native(
            "CreateBlightedGoldmine",
            &[
                owner.clone(),
                Value::Real(40.0),
                Value::Real(48.0),
                Value::Real(90.0),
            ],
        )
        .unwrap()
    else {
        panic!("unit")
    };
    let made = h.executed_unit(mine).unwrap();
    assert_eq!(made.definition.rawcode, *b"u001");
    assert_eq!(made.position, Some([40.0, 48.0]));
    assert_eq!(made.owner, h.executed_unit(a).unwrap().owner);
    assert_eq!(made.face, 90.0);
}

#[test]
fn scripted_blight_paints_the_shared_state_and_refuses_removal() {
    use crate::terrain_blight::{
        GrowthRules, InitialBlight,
        tests::{identity, terrain},
    };
    let ground = terrain([9, 9], [0.0; 2], &[0; 81]);
    let state = InitialBlight::read(&ground, 16.0, identity(), 81)
        .unwrap()
        .with_growth_rules(GrowthRules {
            ability_class: *b"Q123",
            spacing: 16.0,
            fine_spacing: 4.0,
            interval_cap: 5.0,
            tolerance: 0.01,
        });
    let (mut vm, unit, _) = open_map_with_blight(MAP, Some(state));
    let h = &mut vm.host().inner;
    let owner = h.executed_unit(unit).unwrap().owner;
    let args = [
        Value::Handle(owner),
        Value::Real(40.0),
        Value::Real(40.0),
        Value::Real(20.0),
        Value::Bool(true),
    ];
    assert_eq!(h.native("SetBlight", &args).unwrap(), Value::Null);
    assert_eq!(
        h.native("IsPointBlighted", &[Value::Real(40.0), Value::Real(40.0)])
            .unwrap(),
        Value::Bool(true)
    );
    let mut remove = args;
    remove[4] = Value::Bool(false);
    assert!(
        h.native("SetBlight", &remove)
            .unwrap_err()
            .contains("removal")
    );

    let rect = h
        .native(
            "Rect",
            &[
                Value::Real(80.0),
                Value::Real(16.0),
                Value::Real(112.0),
                Value::Real(48.0),
            ],
        )
        .unwrap();
    assert_eq!(
        h.native(
            "SetBlightRect",
            &[Value::Null, rect.clone(), Value::Bool(true)]
        )
        .unwrap(),
        Value::Null
    );
    assert_eq!(
        h.native(
            "SetBlightRect",
            &[Value::Handle(owner), Value::Null, Value::Bool(true)]
        )
        .unwrap(),
        Value::Null
    );
    assert_eq!(
        h.native("IsPointBlighted", &[Value::Real(96.0), Value::Real(32.0)])
            .unwrap(),
        Value::Bool(false)
    );
    assert_eq!(
        h.native(
            "SetBlightRect",
            &[Value::Handle(owner), rect.clone(), Value::Bool(true)]
        )
        .unwrap(),
        Value::Null
    );
    assert_eq!(
        h.native("IsPointBlighted", &[Value::Real(96.0), Value::Real(32.0)])
            .unwrap(),
        Value::Bool(true)
    );
    assert!(
        h.native(
            "SetBlightRect",
            &[Value::Handle(owner), rect, Value::Bool(false)]
        )
        .unwrap_err()
        .contains("removal")
    );
}

#[test]
fn the_blighted_goldmine_native_refuses_when_the_script_does_not_name_its_type() {
    let (mut vm, a, _) = open();
    let h = &mut vm.host().inner;
    let owner = Value::Handle(h.executed_unit(a).unwrap().owner);
    let error = h
        .native(
            "CreateBlightedGoldmine",
            &[
                owner,
                Value::Real(40.0),
                Value::Real(48.0),
                Value::Real(0.0),
            ],
        )
        .unwrap_err();
    assert!(
        error.contains("does not name the haunted gold mine type"),
        "{error}"
    );
    assert_eq!(h.executed_units().count(), 2);
}

#[test]
fn unit_effects_keep_authored_strings_until_destroyed_or_their_unit_is_removed() {
    let (mut vm, a, b) = open();
    let h = &mut vm.host().inner;
    let add = |h: &mut ObjectHost, unit| {
        h.native(
            "AddSpecialEffectTarget",
            &[
                Value::Str("Models\\Talk.mdl".into()),
                Value::Handle(unit),
                Value::Str("overhead".into()),
            ],
        )
    };
    let first = add(h, a).unwrap();
    let second = add(h, b).unwrap();
    let live: Vec<_> = h
        .unit_effects()
        .map(|(_, e)| (e.unit, e.model.to_owned(), e.attach_point.to_owned()))
        .collect();
    assert_eq!(
        live,
        [
            (a, "Models\\Talk.mdl".to_owned(), "overhead".to_owned()),
            (b, "Models\\Talk.mdl".to_owned(), "overhead".to_owned())
        ]
    );
    h.native("DestroyEffect", std::slice::from_ref(&first))
        .unwrap();
    // Destroying again or destroying null is accepted (Human01 does both).
    h.native("DestroyEffect", &[first]).unwrap();
    h.native("DestroyEffect", &[Value::Null]).unwrap();
    assert_eq!(h.unit_effects().count(), 1);
    h.native("RemoveUnit", &[Value::Handle(b)]).unwrap();
    assert_eq!(h.unit_effects().count(), 0);
    h.native("DestroyEffect", &[second]).unwrap();
    assert!(add(h, b).is_err());
    assert!(
        h.native(
            "AddSpecialEffectTarget",
            &[Value::Str("m".into()), Value::Null, Value::Str("o".into())]
        )
        .is_err()
    );
}

#[test]
fn point_effects_copy_the_location_and_end_when_destroyed() {
    let (mut vm, _, _) = open();
    let h = &mut vm.host().inner;
    let Value::Handle(location) = h
        .native("Location", &[Value::Real(12.5), Value::Real(-3.0)])
        .unwrap()
    else {
        panic!("location")
    };
    let add = |h: &mut ObjectHost, model: &str| {
        h.native(
            "AddSpecialEffectLoc",
            &[Value::Str(model.into()), Value::Handle(location)],
        )
    };
    let effect = add(h, "Models\\Teleport.mdl").unwrap();
    // The effect keeps the point it was created at.
    h.native(
        "MoveLocation",
        &[
            Value::Handle(location),
            Value::Real(99.0),
            Value::Real(99.0),
        ],
    )
    .unwrap();
    let live: Vec<_> = h.point_effects().collect();
    assert_eq!(
        live,
        [(
            match effect {
                Value::Handle(id) => id,
                _ => panic!("effect"),
            },
            "Models\\Teleport.mdl",
            [12.5, -3.0]
        )]
    );
    assert_eq!(h.unit_effects().count(), 0);
    h.native("DestroyEffect", std::slice::from_ref(&effect))
        .unwrap();
    h.native("DestroyEffect", &[effect]).unwrap();
    assert_eq!(h.point_effects().count(), 0);
    assert!(
        h.native(
            "AddSpecialEffectLoc",
            &[Value::Str("m".into()), Value::Null]
        )
        .is_err()
    );
    h.native("RemoveLocation", &[Value::Handle(location)])
        .unwrap();
    assert!(add(h, "m").is_err());
    // AddSpecialEffect(modelName, x, y) creates a live point effect without a location handle.
    let xy_effect = h
        .native(
            "AddSpecialEffect",
            &[
                Value::Str("Models\\Pulse.mdl".into()),
                Value::Real(-42.5),
                Value::Real(18.25),
            ],
        )
        .unwrap();
    let xy_id = match xy_effect {
        Value::Handle(id) => id,
        _ => panic!("effect"),
    };
    assert_eq!(
        h.point_effects().collect::<Vec<_>>(),
        [(xy_id, "Models\\Pulse.mdl", [-42.5, 18.25])]
    );
    assert!(
        h.native(
            "AddSpecialEffect",
            &[
                Value::Str("Models\\Pulse.mdl".into()),
                Value::Real(f32::NAN),
                Value::Real(0.0),
            ],
        )
        .is_err()
    );
    assert!(
        h.native(
            "AddSpecialEffect",
            &[
                Value::Str("Models\\Pulse.mdl".into()),
                Value::Real(0.0),
                Value::Real(f32::INFINITY),
            ],
        )
        .is_err()
    );
    h.native("DestroyEffect", &[xy_effect]).unwrap();
    assert_eq!(h.point_effects().count(), 0);
}

#[test]
fn set_unit_position_places_like_a_reveal_unless_pathing_is_off() {
    let (mut vm, a, _) = open();
    let h = &mut vm.host().inner;
    let at = |h: &ObjectHost| h.executed_unit(a).unwrap().position.unwrap();
    let set = |h: &mut ObjectHost, x: f32, y: f32| {
        h.native(
            "SetUnitPosition",
            &[Value::Handle(a), Value::Real(x), Value::Real(y)],
        )
    };
    // B occupies x=80, so A lands on the nearest free placement.
    set(h, 80.0, 16.0).unwrap();
    let [x, _] = at(h);
    assert!(x != 80.0 && x != 16.0, "{x}");
    let location = h
        .native("Location", &[Value::Real(16.0), Value::Real(16.0)])
        .unwrap();
    h.native("SetUnitPositionLoc", &[Value::Handle(a), location])
        .unwrap();
    assert_eq!(at(h), [16.0, 16.0]);
    // Placement refusal must preserve both the record and its collision stamp.
    assert!(set(h, f32::MAX, 16.0).is_err());
    assert_eq!(at(h), [16.0, 16.0]);
    set(h, 16.0, 16.0).unwrap();
    assert!(set(h, f32::NAN, 16.0).is_err());
    assert_eq!(at(h), [16.0, 16.0]);
    h.native(
        "SetUnitPosition",
        &[Value::Null, Value::Real(1.0), Value::Real(1.0)],
    )
    .unwrap();
    h.native("SetUnitPathing", &[Value::Handle(a), Value::Bool(false)])
        .unwrap();
    set(h, 80.0, 16.0).unwrap();
    assert_eq!(at(h), [80.0, 16.0]);
}

#[test]
fn set_unit_pathing_on_a_removed_unit_changes_nothing() {
    let (mut vm, a, b) = open();
    let h = &mut vm.host().inner;
    h.native("RemoveUnit", &[Value::Handle(b)]).unwrap();
    assert_eq!(
        h.native("SetUnitPathing", &[Value::Handle(b), Value::Bool(false)])
            .unwrap(),
        Value::Null
    );
    // A live unit is still accepted.
    h.native("SetUnitPathing", &[Value::Handle(a), Value::Bool(false)])
        .unwrap();
}

#[test]
fn destroyed_region_subscriptions_do_not_read_a_removed_region() {
    let (mut vm, _, _) = open();
    let entering = vm.global("In");
    let leaving = vm.global("Out");
    let region = vm.global("G");
    let h = &mut vm.host().inner;
    h.poll_region_events(&mut 1000).unwrap();
    let handles = h.inner().handles();
    h.native("DestroyTrigger", &[entering]).unwrap();
    h.native("DestroyTrigger", &[leaving]).unwrap();
    h.native("RemoveRegion", &[region]).unwrap();
    assert_eq!(h.poll_region_events(&mut 1000).unwrap(), 0);
    assert!(h.take_fired_event().is_none());
    assert_eq!(h.retained_region_events().unwrap(), 2);
    assert_eq!(h.inner().handles(), handles);
}

#[test]
fn removing_a_subscribed_region_preserves_other_regions_and_live_triggers() {
    let map = MAP
        .replace("region G=null", "region G=null\nregion K=null")
        .replace("set G=CreateRegion()", "set G=CreateRegion()\nset K=CreateRegion()")
        .replace(
            "call RegionAddRect(G,Rect(48.0,0.0,96.0,32.0))",
            "call RegionAddRect(G,Rect(48.0,0.0,96.0,32.0))\ncall RegionAddRect(K,Rect(48.0,0.0,96.0,32.0))",
        )
        .replace(
            "call TriggerRegisterLeaveRegion(Out,G,null)",
            "call TriggerRegisterLeaveRegion(Out,G,null)\ncall TriggerRegisterEnterRegion(In,K,null)\ncall TriggerRegisterLeaveRegion(Out,K,null)",
        )
        + "function retire takes nothing returns nothing\ncall RemoveRegion(G)\nendfunction\n";
    for seed_membership in [false, true] {
        let (mut vm, a, _) = open_map(&map);
        if seed_membership {
            vm.host().inner.poll_region_events(&mut 1000).unwrap();
        }
        let handles = vm.host().inner.inner().handles();
        vm.call("retire", &[]).unwrap();
        assert_eq!(vm.host().inner.poll_region_events(&mut 1000).unwrap(), 0);
        assert!(vm.host().inner.take_fired_event().is_none());
        assert_eq!(vm.host().inner.retained_region_events().unwrap(), 4);
        assert_eq!(vm.host().inner.inner().handles(), handles);
        let entering = vm.global("In");
        assert_eq!(
            vm.call("walk", &[Value::Real(64.0)]).unwrap(),
            Value::Bool(true)
        );
        let start = vm.host().inner.timer_game_time().unwrap();
        tick(&mut vm, start + 10.0);
        let h = &mut vm.host().inner;
        assert_eq!(h.poll_region_events(&mut 1000).unwrap(), 0);
        let fired = h.take_fired_event().expect("surviving region entry");
        assert_eq!(Value::Handle(fired.trigger), entering);
        h.begin_fired_event(&fired).unwrap().unwrap();
        assert_eq!(h.native("GetEnteringUnit", &[]).unwrap(), Value::Handle(a));
        h.finish_fired_event();
        assert!(h.take_fired_event().is_none());
    }
}

#[test]
fn removed_regions_release_only_their_shared_filter_references() {
    let map = MAP
        .replace(
            "region G=null",
            "region G=null\nregion K=null\nfilterfunc F=null",
        )
        .replace(
            "set G=CreateRegion()",
            "set G=CreateRegion()\nset K=CreateRegion()\nset F=Filter(function predicate)",
        )
        .replace(
            "TriggerRegisterEnterRegion(In,G,null)",
            "TriggerRegisterEnterRegion(In,G,F)",
        )
        .replace(
            "TriggerRegisterLeaveRegion(Out,G,null)",
            "TriggerRegisterLeaveRegion(Out,G,F)\ncall TriggerRegisterEnterRegion(In,K,F)",
        )
        + "function predicate takes nothing returns boolean\nreturn true\nendfunction\nfunction retire_first takes nothing returns nothing\ncall RemoveRegion(G)\nendfunction\nfunction retire_second takes nothing returns nothing\ncall RemoveRegion(K)\nendfunction\nfunction cleanup takes nothing returns nothing\ncall DestroyBoolExpr(F)\nendfunction\n";
    let (mut vm, _, _) = open_map(&map);
    vm.host().inner.poll_region_events(&mut 1000).unwrap();
    let handles = vm.host().inner.inner().handles();
    vm.call("retire_first", &[]).unwrap();
    assert_eq!(vm.host().inner.poll_region_events(&mut 1000).unwrap(), 0);
    assert!(vm.call("cleanup", &[]).is_err());
    vm.call("retire_second", &[]).unwrap();
    assert_eq!(vm.host().inner.poll_region_events(&mut 1000).unwrap(), 0);
    vm.call("cleanup", &[]).unwrap();
    assert!(vm.host().inner.take_fired_event().is_none());
    assert_eq!(vm.host().inner.retained_region_events().unwrap(), 3);
    assert_eq!(vm.host().inner.inner().handles(), handles);
}

#[test]
fn region_unit_membership_uses_position_through_hiding_and_the_removal_tick() {
    let extra = format!(
        "{}\ntype region extends agent\nnative CreateRegion takes nothing returns region\nnative RegionAddRect takes region g, rect r returns nothing\nnative RegionAddCell takes region g, real x, real y returns nothing\nnative IsPointInRegion takes region g, real x, real y returns boolean\nnative IsUnitInRegion takes region g, unit u returns boolean\nnative TriggerRegisterEnterRegion takes trigger t, region g, boolexpr f returns event\nnative ShowUnit takes unit u, boolean shown returns nothing\nnative RemoveUnit takes unit u returns nothing\n",
        enumeration::TRIGGERS
    );
    let map = "globals\nunit A=null\nunit B=null\nendglobals\nfunction setup takes nothing returns nothing\nset A=CreateUnit(Player(4),'U001',16.0,16.0,0.0)\nset B=CreateUnit(Player(4),'U001',80.0,16.0,0.0)\nendfunction\n";
    let host = position_host_program(100, 16, map, &extra)
        .with_script_numeric(crate::script_numeric::region_cells::tests::policy(5))
        .with_world_bounds([0., 0., 128., 128.])
        .unwrap()
        .with_regions(crate::playercolor_host::RegionBudget {
            max_regions: 2,
            max_rect_additions: 4,
            max_events: 1,
        })
        .unwrap();
    let ctx = Arc::clone(host.player_context().unwrap());
    let mut vm = ctx.scripts.clone().owned_vm(host);
    vm.init_globals().unwrap();
    vm.call("setup", &[]).unwrap();
    let Value::Handle(a) = vm.global("A") else {
        panic!("unit")
    };
    let Value::Handle(b) = vm.global("B") else {
        panic!("unit")
    };
    let h = &mut vm.host().inner;
    let g = h.native("CreateRegion", &[]).unwrap();
    let query = |h: &mut ObjectHost| {
        h.native("IsUnitInRegion", &[g.clone(), Value::Handle(a)])
            .unwrap()
    };
    assert_eq!(query(h), Value::Bool(false));
    h.native(
        "RegionAddCell",
        &[g.clone(), Value::Real(16.), Value::Real(16.)],
    )
    .unwrap();
    assert_eq!(query(h), Value::Bool(true));
    h.native("ShowUnit", &[Value::Handle(a), Value::Bool(false)])
        .unwrap();
    assert_eq!(query(h), Value::Bool(true));
    h.range_test_position(a, Some([80., 80.]));
    assert_eq!(query(h), Value::Bool(false));
    h.native(
        "RegionAddCell",
        &[g.clone(), Value::Real(80.), Value::Real(80.)],
    )
    .unwrap();
    assert_eq!(query(h), Value::Bool(true));
    h.native("RemoveUnit", &[Value::Handle(a)]).unwrap();
    assert_eq!(query(h), Value::Bool(true));
    let before = h.inner().handles();
    for args in [
        vec![Value::Null, Value::Null],
        vec![g.clone(), Value::Null],
        vec![Value::Null, Value::Handle(a)],
    ] {
        assert_eq!(
            h.native("IsUnitInRegion", &args).unwrap(),
            Value::Bool(false)
        );
    }
    for args in [
        vec![],
        vec![g.clone()],
        vec![g.clone(), g.clone()],
        vec![Value::Handle(b), Value::Handle(a)],
        vec![g.clone(), Value::Int(0)],
    ] {
        assert!(h.native("IsUnitInRegion", &args).is_err());
    }
    h.range_test_position(b, None);
    assert!(
        h.native("IsUnitInRegion", &[g.clone(), Value::Handle(b)])
            .is_err()
    );
    h.native("RemoveUnit", &[Value::Handle(b)]).unwrap();
    assert!(
        h.native("IsUnitInRegion", &[g.clone(), Value::Handle(b)])
            .is_err()
    );
    assert!(h.next_timer_expiry(1., &mut 1000).unwrap().is_none());
    assert_eq!(query(h), Value::Bool(false));
    assert_eq!(
        h.native("IsPointInRegion", &[g, Value::Real(0.), Value::Real(0.)])
            .unwrap(),
        Value::Bool(true)
    );
    assert_eq!(h.inner().handles(), before);
}

#[test]
fn a_region_filter_failure_keeps_the_move_and_unwinds_filter_context() {
    let map = MAP.replace(
        "TriggerRegisterEnterRegion(In,G,null)",
        "TriggerRegisterEnterRegion(In,G,Filter(function broken))",
    ) + r#"
function broken takes nothing returns boolean
local integer bad=1/0
return true
endfunction
function fail takes nothing returns nothing
call SetUnitPosition(A,64.0,16.0)
endfunction
"#;
    let (mut vm, a, _) = open_map(&map);
    let error = vm.call("fail", &[]).unwrap_err();
    assert!(error.message.contains("zero"), "{error:?}");
    let host = &mut vm.host().inner;
    assert_eq!(host.executed_unit(a).unwrap().position, Some([64., 16.]));
    assert_eq!(host.native("GetFilterUnit", &[]).unwrap(), Value::Null);
    assert_eq!(
        host.native("GetTriggeringTrigger", &[]).unwrap(),
        Value::Null
    );
    assert!(host.take_fired_event().is_none());
}

#[test]
fn region_events_keep_both_patrol_crossings_within_one_projection() {
    for pathing in [true, false] {
        let (mut vm, unit, _) = open();
        let (Value::Handle(enter), Value::Handle(leave)) = (vm.global("In"), vm.global("Out"))
        else {
            panic!("triggers")
        };
        let host = &mut vm.host().inner;
        host.native(
            "SetUnitPathing",
            &[Value::Handle(unit), Value::Bool(pathing)],
        )
        .unwrap();
        let Value::Real(speed) = host
            .native("GetUnitMoveSpeed", &[Value::Handle(unit)])
            .unwrap()
        else {
            panic!("move speed")
        };
        assert_eq!(
            host.native(
                "IssuePointOrder",
                &[
                    Value::Handle(unit),
                    Value::Str("delta".into()),
                    Value::Real(64.0),
                    Value::Real(16.0),
                ]
            )
            .unwrap(),
            Value::Bool(true)
        );
        let until = host.timer_game_time().unwrap() + 100.0 / f64::from(speed);
        tick(&mut vm, until);
        let host = &mut vm.host().inner;
        assert!(host.executed_unit(unit).unwrap().position.unwrap()[0] < 48.0);
        assert_eq!(host.poll_region_events(&mut 1000).unwrap(), 0);
        for trigger in [enter, leave] {
            let event = host.take_fired_event().expect("patrol crossing");
            assert_eq!(event.trigger, trigger);
            assert_eq!(event.subject.unit, Some(unit));
        }
        assert!(host.take_fired_event().is_none());
    }
}
