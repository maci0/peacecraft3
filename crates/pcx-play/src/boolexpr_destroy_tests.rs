use super::super::{ConditionBudget, EnumHost, Failure, FilterBudget, Limits, ObjectHost};
use pcx_script::{Host as _, Prelude, Value};
use std::sync::Arc;

const DECLARATION: &str = "native DestroyBoolExpr takes boolexpr e returns nothing";
const COMMON: &str = "type agent extends handle\ntype boolexpr extends agent\ntype conditionfunc extends boolexpr\ntype filterfunc extends boolexpr\ntype timer extends agent\ntype playercolor extends handle\nconstant native ConvertPlayerColor takes integer i returns playercolor\nnative CreateTimer takes nothing returns timer\nnative DestroyTimer takes timer t returns nothing\nnative Condition takes code func returns conditionfunc\nnative Filter takes code predicate returns filterfunc\nnative DestroyBoolExpr takes boolexpr e returns nothing\nglobals\nconstant playercolor C = ConvertPlayerColor(37)\nendglobals\n";
const MAP: &str = "globals\nfilterfunc F = null\nconditionfunc C = null\ntimer T = null\nendglobals\nfunction TruePred takes nothing returns boolean\nreturn true\nendfunction\nfunction setup takes nothing returns nothing\nset F = Filter(function TruePred)\nset C = Condition(function TruePred)\nset T = CreateTimer()\nendfunction\nfunction kill_filter takes nothing returns nothing\ncall DestroyBoolExpr(F)\nendfunction\nfunction kill_condition takes nothing returns nothing\ncall DestroyBoolExpr(C)\nendfunction\nfunction kill_timer takes nothing returns nothing\ncall DestroyBoolExpr(T)\nendfunction\nfunction kill_null takes nothing returns nothing\ncall DestroyBoolExpr(null)\nendfunction\n";

fn enums(common: &str) -> EnumHost {
    enums_with_map(common, MAP)
}

fn enums_with_map(common: &str, map: &str) -> EnumHost {
    let common = pcx_script::parse_script(common).unwrap();
    let map = pcx_script::parse_script(map).unwrap();
    let program =
        pcx_script::resolve_with(&map, &[Prelude::new("synthetic:boolexpr", &common)]).unwrap();
    EnumHost::checked_selected(
        Arc::new(program),
        "synthetic:map:boolexpr",
        &["ConvertPlayerColor"],
        Limits {
            max_handles: 16,
            admission_steps: 2000,
            expression_depth: 16,
            expression_work: 100,
        },
    )
    .unwrap()
}

fn host() -> ObjectHost {
    ObjectHost::checked(enums(COMMON))
        .unwrap()
        .with_conditions(ConditionBudget { max_records: 4 })
        .unwrap()
        .with_filters(FilterBudget { max_records: 4 })
        .unwrap()
}

fn handle(vm: &pcx_script::OwnedVm<ObjectHost>, name: &str) -> pcx_script::HandleId {
    let Value::Handle(id) = vm.global(name) else {
        panic!("{name} is a handle")
    };
    id
}

#[test]
fn destroying_a_filter_frees_it_and_every_later_use_refuses() {
    let mut vm = host().into_vm();
    vm.init_globals().unwrap();
    vm.call("setup", &[]).unwrap();
    let id = handle(&vm, "F");
    assert!(vm.host().filter_callback(id).is_ok());
    vm.call("kill_filter", &[]).unwrap();
    assert_eq!(
        vm.host().filter_callback(id).unwrap_err().failure,
        Failure::Identity
    );
    assert!(
        vm.call("kill_filter", &[]).is_err(),
        "a second destroy refuses"
    );
}

#[test]
fn destroying_a_condition_frees_it_and_every_later_use_refuses() {
    let mut vm = host().into_vm();
    vm.init_globals().unwrap();
    vm.call("setup", &[]).unwrap();
    let id = handle(&vm, "C");
    assert!(vm.host().condition_callback(id).is_ok());
    vm.call("kill_condition", &[]).unwrap();
    assert_eq!(
        vm.host().condition_callback(id).unwrap_err().failure,
        Failure::Identity
    );
    assert!(vm.call("kill_condition", &[]).is_err());
}

#[test]
fn destroying_null_is_the_declared_no_op() {
    let mut vm = host().into_vm();
    vm.init_globals().unwrap();
    vm.call("setup", &[]).unwrap();
    vm.call("kill_null", &[]).unwrap();
    let id = handle(&vm, "F");
    assert!(vm.host().filter_callback(id).is_ok());
}

#[test]
fn a_non_boolexpr_handle_refuses_and_stays_live() {
    let mut vm = host().into_vm();
    vm.init_globals().unwrap();
    vm.call("setup", &[]).unwrap();
    assert!(vm.call("kill_timer", &[]).is_err());
}

#[test]
fn destroying_a_condition_without_filter_admission_frees_it() {
    let mut host = ObjectHost::checked(enums(COMMON))
        .unwrap()
        .with_conditions(ConditionBudget { max_records: 4 })
        .unwrap();
    let callback = host.inner.program.function_id("TruePred").unwrap();
    let wrapper = host.native("Condition", &[Value::Code(callback)]).unwrap();
    let Value::Handle(id) = wrapper else {
        panic!("condition wrapper is a handle");
    };
    assert_eq!(
        host.native("DestroyBoolExpr", &[Value::Null]).unwrap(),
        Value::Null
    );
    assert_eq!(
        host.native("DestroyBoolExpr", std::slice::from_ref(&wrapper))
            .unwrap(),
        Value::Null
    );
    assert_eq!(
        host.condition_callback(id).unwrap_err().failure,
        Failure::Identity
    );
    let undeclared = COMMON.replace(DECLARATION, "");
    let map = MAP
        .replace("call DestroyBoolExpr(F)\n", "")
        .replace("call DestroyBoolExpr(C)\n", "")
        .replace("call DestroyBoolExpr(T)\n", "")
        .replace("call DestroyBoolExpr(null)\n", "");
    let mut host = ObjectHost::checked(enums_with_map(&undeclared, &map))
        .unwrap()
        .with_conditions(ConditionBudget { max_records: 4 })
        .unwrap();
    assert!(host.native("DestroyBoolExpr", &[Value::Null]).is_err());
}

#[test]
fn admission_requires_the_declared_boolexpr_parameter() {
    let wrong = COMMON.replace(
        DECLARATION,
        "native DestroyBoolExpr takes timer e returns nothing",
    );
    let host = ObjectHost::checked(enums(&wrong)).unwrap();
    // Conditions admission runs first and must refuse the wrong parameter.
    assert!(
        host.with_conditions(ConditionBudget { max_records: 4 })
            .is_err()
    );
    // Filters admission refuses the same declaration independently.
    assert!(
        ObjectHost::checked(enums(&wrong))
            .unwrap()
            .with_filters(FilterBudget { max_records: 4 })
            .is_err()
    );
}

#[test]
fn destroy_condition_and_destroy_filter_validate_exact_family_and_null() {
    let common = format!(
        "{COMMON}native DestroyCondition takes conditionfunc c returns nothing\nnative DestroyFilter takes filterfunc f returns nothing\n"
    );
    let mut h = ObjectHost::checked(enums_with_map(&common, MAP))
        .unwrap()
        .with_conditions(ConditionBudget { max_records: 4 })
        .unwrap()
        .with_filters(FilterBudget { max_records: 4 })
        .unwrap();
    let pred = h.inner.program.function_id("TruePred").unwrap();
    let cond = h.native("Condition", &[Value::Code(pred)]).unwrap();
    let filt = h.native("Filter", &[Value::Code(pred)]).unwrap();
    let Value::Handle(cond_id) = cond else {
        panic!("condition handle");
    };
    let Value::Handle(filt_id) = filt else {
        panic!("filter handle");
    };
    // Null is a no-op for both.
    assert_eq!(
        h.native("DestroyCondition", &[Value::Null]).unwrap(),
        Value::Null
    );
    assert_eq!(
        h.native("DestroyFilter", &[Value::Null]).unwrap(),
        Value::Null
    );
    // Cross-family calls refuse without freeing the wrapper.
    assert!(
        h.native("DestroyCondition", std::slice::from_ref(&filt))
            .is_err()
    );
    assert!(
        h.native("DestroyFilter", std::slice::from_ref(&cond))
            .is_err()
    );
    assert!(h.condition_callback(cond_id).is_ok());
    assert!(h.filter_callback(filt_id).is_ok());
    // Exact-family destruction frees each wrapper and rejects double-destroy.
    assert_eq!(
        h.native("DestroyCondition", std::slice::from_ref(&cond))
            .unwrap(),
        Value::Null
    );
    assert_eq!(
        h.condition_callback(cond_id).unwrap_err().failure,
        Failure::Identity
    );
    assert!(h.native("DestroyCondition", &[cond]).is_err());
    assert_eq!(
        h.native("DestroyFilter", std::slice::from_ref(&filt))
            .unwrap(),
        Value::Null
    );
    assert_eq!(
        h.filter_callback(filt_id).unwrap_err().failure,
        Failure::Identity
    );
    assert!(h.native("DestroyFilter", &[filt]).is_err());
}
