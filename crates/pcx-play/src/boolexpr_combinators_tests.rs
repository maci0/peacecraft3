use super::{COMMON, budget, context, id, slots_rule};
use crate::playercolor_host::{
    ConditionBudget, EnumHost, FilterBudget, ForceBudget, Limits, ObjectHost, TriggerBudget,
};
use pcx_script::{Host, Value};
use std::sync::Arc;

fn common() -> String {
    format!(
        "{COMMON}\n\
type widget extends agent\n\
type unit extends widget\n\
type boolexpr extends agent\n\
type conditionfunc extends boolexpr\n\
type filterfunc extends boolexpr\n\
type trigger extends agent\n\
type triggercondition extends agent\n\
type triggeraction extends handle\n\
type eventid extends handle\n\
type event extends agent\n\
type unitevent extends eventid\n\
type gameevent extends eventid\n\
type force extends agent\n\
native TimerStart takes timer whichTimer, real timeout, boolean periodic, code handlerFunc returns nothing\n\
native TimerGetElapsed takes timer whichTimer returns real\n\
native TimerGetRemaining takes timer whichTimer returns real\n\
native TimerGetTimeout takes timer whichTimer returns real\n\
native GetExpiredTimer takes nothing returns timer\n\
native TriggerRegisterUnitEvent takes trigger t, unit u, unitevent e returns event\n\
native TriggerRegisterTimerEvent takes trigger whichTrigger, real timeout, boolean periodic returns event\n\
constant native GetTriggeringTrigger takes nothing returns trigger\n\
constant native GetTriggerEventId takes nothing returns eventid\n\
constant native ConvertUnitEvent takes integer i returns unitevent\n\
native CreateTrigger takes nothing returns trigger\n\
native DestroyTrigger takes trigger t returns nothing\n\
native TriggerAddCondition takes trigger t, boolexpr c returns triggercondition\n\
native TriggerAddAction takes trigger t, code actionFunc returns triggeraction\n\
native TriggerClearConditions takes trigger t returns nothing\n\
native TriggerEvaluate takes trigger t returns boolean\n\
native Condition takes code func returns conditionfunc\n\
native Filter takes code func returns filterfunc\n\
native And takes boolexpr operandA, boolexpr operandB returns boolexpr\n\
native Or takes boolexpr operandA, boolexpr operandB returns boolexpr\n\
native Not takes boolexpr operand returns boolexpr\n\
native DestroyBoolExpr takes boolexpr e returns nothing\n\
native DestroyCondition takes conditionfunc c returns nothing\n\
native DestroyFilter takes filterfunc f returns nothing\n\
native CreateForce takes nothing returns force\n\
native ForceAddPlayer takes force f, player p returns nothing\n\
native ForceEnumPlayers takes force f, boolexpr filter returns nothing\n\
constant native GetFilterPlayer takes nothing returns player\n\
constant native ConvertGameEvent takes integer i returns gameevent\n\
globals\n\
constant unitevent EVENT_UNIT = ConvertUnitEvent(1)\n\
constant gameevent EVENT_TIMER = ConvertGameEvent(1)\n\
endglobals\n"
    )
}

fn host(map: &str) -> ObjectHost {
    let ctx = context(301, &common(), map, "synthetic:boolexpr-combinators");
    let enums = EnumHost::checked_selected(
        ctx.scripts.shared_program(),
        &ctx.map_digest.label,
        &[
            "ConvertPlacement",
            "ConvertPlayerColor",
            "ConvertRacePref",
            "ConvertMapControl",
            "ConvertUnitEvent",
            "ConvertGameEvent",
        ],
        Limits {
            max_handles: 160,
            admission_steps: 4000,
            expression_depth: 16,
            expression_work: 4000,
        },
    )
    .unwrap();
    ObjectHost::checked(enums)
        .unwrap()
        .with_players(Arc::clone(&ctx), slots_rule(301, -3, 9), budget())
        .unwrap()
        .with_timer_runtime(0.0)
        .unwrap()
        .with_conditions(ConditionBudget { max_records: 16 })
        .unwrap()
        .with_filters(FilterBudget { max_records: 16 })
        .unwrap()
        .with_trigger_admission(TriggerBudget {
            max_triggers: 4,
            max_actions: 4,
            max_unit_events: 4,
        })
        .unwrap()
        .with_trigger_conditions(4)
        .unwrap()
        .with_trigger_runtime(crate::playercolor_host::TriggerRuntimeInput {
            initial_enabled: true,
            timer_event_global: "EVENT_TIMER".into(),
            max_timed_events: 4,
            max_parked_threads: 0,
        })
        .unwrap()
        .with_forces(ForceBudget {
            max_records: 4,
            max_memberships: 16,
        })
        .unwrap()
}

#[test]
fn and_or_not_truth_table_short_circuit_and_null_semantics_match_native() {
    let map = r#"
globals
integer left_calls = 0
integer right_calls = 0
boolean left_val = false
boolean right_val = false
trigger T = null
endglobals
function lhs takes nothing returns boolean
    set left_calls = left_calls + 1
    return left_val
endfunction
function rhs takes nothing returns boolean
    set right_calls = right_calls + 1
    return right_val
endfunction
function eval_expr takes boolexpr e returns boolean
    local boolean out
    set left_calls = 0
    set right_calls = 0
    if T == null then
        set T = CreateTrigger()
    endif
    call TriggerClearConditions(T)
    call TriggerAddCondition(T, e)
    set out = TriggerEvaluate(T)
    call TriggerClearConditions(T)
    return out
endfunction
function check_all takes nothing returns integer
    local boolexpr l = Condition(function lhs)
    local boolexpr r = Filter(function rhs)
    local boolexpr e

    // And(null, null) == false
    if eval_expr(And(null, null)) then
        return 1
    endif
    // And(null, r) == false without calling rhs (0x4e4358)
    set right_val = true
    if eval_expr(And(null, r)) or right_calls != 0 then
        return 2
    endif
    // And(false, r) == false without calling rhs (0x4e4361)
    set left_val = false
    set right_val = true
    if eval_expr(And(l, r)) or left_calls != 1 or right_calls != 0 then
        return 3
    endif
    // And(true, null) == false
    set left_val = true
    if eval_expr(And(l, null)) or left_calls != 1 then
        return 4
    endif
    // And(true, false) == false
    set left_val = true
    set right_val = false
    if eval_expr(And(l, r)) or left_calls != 1 or right_calls != 1 then
        return 5
    endif
    // And(true, true) == true
    set left_val = true
    set right_val = true
    if not eval_expr(And(l, r)) or left_calls != 1 or right_calls != 1 then
        return 6
    endif

    // Or(null, null) == false
    if eval_expr(Or(null, null)) then
        return 7
    endif
    // Or(null, true) == true (0x4e39c8)
    set right_val = true
    if not eval_expr(Or(null, r)) or right_calls != 1 then
        return 8
    endif
    // Or(null, false) == false
    set right_val = false
    if eval_expr(Or(null, r)) or right_calls != 1 then
        return 9
    endif
    // Or(true, r) == true without calling rhs (0x4e39d1)
    set left_val = true
    set right_val = true
    if not eval_expr(Or(l, r)) or left_calls != 1 or right_calls != 0 then
        return 10
    endif
    // Or(false, null) == false
    set left_val = false
    if eval_expr(Or(l, null)) or left_calls != 1 then
        return 11
    endif
    // Or(false, true) == true
    set left_val = false
    set right_val = true
    if not eval_expr(Or(l, r)) or left_calls != 1 or right_calls != 1 then
        return 12
    endif

    // Not(null) == false (0x4e3ad5, NOT true)
    if eval_expr(Not(null)) then
        return 13
    endif
    // Not(true) == false
    set left_val = true
    if eval_expr(Not(l)) or left_calls != 1 then
        return 14
    endif
    // Not(false) == true
    set left_val = false
    if not eval_expr(Not(l)) or left_calls != 1 then
        return 15
    endif
    // Nested Not(And(null, r)) == true without calling rhs
    set right_val = true
    if not eval_expr(Not(And(null, r))) or right_calls != 0 then
        return 16
    endif
    // Nested And(Not(false), Or(null, true)) == true
    set left_val = false
    set right_val = true
    set e = And(Not(l), Or(null, r))
    if not eval_expr(e) or left_calls != 1 or right_calls != 1 then
        return 17
    endif
    return 0
endfunction
"#;
    let h = host(map);
    let mut vm = h.into_vm();
    vm.init_globals().unwrap();
    assert_eq!(vm.call("check_all", &[]).unwrap(), Value::Int(0));
}

#[test]
fn force_enum_evaluates_composite_filter_with_get_filter_player() {
    let map = r#"
globals
player P0 = Player(0)
player P1 = Player(1)
player P2 = Player(2)
force F = null
integer calls = 0
endglobals
function is_p0 takes nothing returns boolean
    set calls = calls + 1
    return GetFilterPlayer() == P0
endfunction
function is_p2 takes nothing returns boolean
    set calls = calls + 1
    return GetFilterPlayer() == P2
endfunction
function run_enum takes nothing returns nothing
    local boolexpr comb = Or(Filter(function is_p0), Filter(function is_p2))
    set F = CreateForce()
    call ForceEnumPlayers(F, comb)
endfunction
"#;
    let mut h = host(map);
    let ctx = Arc::clone(h.player_context().unwrap());
    let p0 = h.native("Player", &[Value::Int(0)]).unwrap();
    let p1 = h.native("Player", &[Value::Int(1)]).unwrap();
    let p2 = h.native("Player", &[Value::Int(2)]).unwrap();
    h.admit_startup_force_players(&ctx, &[id(&p0), id(&p1), id(&p2)])
        .unwrap();
    let mut vm = h.into_vm();
    vm.init_globals().unwrap();
    vm.call("run_enum", &[]).unwrap();
    let f = id(&vm.global("F"));
    assert_eq!(vm.host().force_members(f).unwrap(), &[id(&p0), id(&p2)]);
    // P0 short-circuits Or (1 call), P1 calls both (2), P2 calls both (2) => 5 total.
    assert_eq!(vm.global("calls"), Value::Int(5));
}

#[test]
fn destroy_boolexpr_and_depth_budget_enforce_combinator_invariants() {
    let map = r#"
globals
conditionfunc C = null
endglobals
function p takes nothing returns boolean
    return true
endfunction
function setup takes nothing returns nothing
    set C = Condition(function p)
endfunction
"#;
    let h = host(map);
    let mut vm = h.into_vm();
    vm.init_globals().unwrap();
    vm.call("setup", &[]).unwrap();
    let cond = vm.global("C");
    let comb = vm
        .host()
        .native("Not", std::slice::from_ref(&cond))
        .unwrap();
    // DestroyCondition and DestroyFilter must reject composite Entry::BoolExpr.
    assert!(
        vm.host()
            .native("DestroyCondition", std::slice::from_ref(&comb))
            .is_err()
    );
    assert!(
        vm.host()
            .native("DestroyFilter", std::slice::from_ref(&comb))
            .is_err()
    );
    // DestroyBoolExpr frees the composite handle and revokes its identity.
    assert_eq!(
        vm.host()
            .native("DestroyBoolExpr", std::slice::from_ref(&comb))
            .unwrap(),
        Value::Null
    );
    assert!(vm.host().inner().kind(id(&comb)).is_err());
    assert!(
        vm.host()
            .native("DestroyBoolExpr", std::slice::from_ref(&comb))
            .is_err()
    );
    // Depth limit refuses > 64 nested combinators.
    let mut deep = cond;
    for _ in 0..63 {
        deep = vm
            .host()
            .native("Not", std::slice::from_ref(&deep))
            .unwrap();
    }
    assert!(
        vm.host()
            .native("Not", std::slice::from_ref(&deep))
            .is_err()
    );
}
