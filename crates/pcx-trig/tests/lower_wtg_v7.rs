//! Synthetic `war3map.wtg` version 7 files lowered against a synthetic
//! TriggerData. Verifies exact World Editor JASS structure for all eight
//! multi-action / compound-condition constructs plus `ForLoopB`, nested
//! wrapper ordering, disabled-ECA omission, JASS lex/parse roundtrips, and
//! strict malformed/non-integer/unsupported refusals.

use pcx_trig::catalog::{Catalog, Kind};
use pcx_trig::lower::{LowerError, lower, lower_v7};
use pcx_trig::wtg_v7::WtgV7;
use pcx_trig::{TriggerArity, Wct, Wtg};

const TRIGGER_DATA: &str = "\
[TriggerTypes]
boolean=0,1,1,WESTRING_boolean
real=0,1,1,WESTRING_real
string=0,1,1,WESTRING_string
integer=0,1,1,WESTRING_integer
player=0,1,1,WESTRING_player
unit=0,1,1,WESTRING_unit
force=0,1,1,WESTRING_force
group=0,1,1,WESTRING_group
[TriggerTypeDefaults]
boolean=false,WESTRING_FALSE
integer=0
[TriggerParams]
Num1=0,integer,1,WESTRING_ONE
Num2=0,integer,2,WESTRING_TWO
PlayerOne=0,player,Player(0),WESTRING_P1
OperatorAdd=0,ArithmeticOperator,\"+\",WESTRING_ADD
OperatorEqual=0,ComparisonOperator,\"==\",WESTRING_EQ
[TriggerEvents]
MapInitializationEvent=0,nothing
TriggerRegisterTimerEventSingle=0,real
[TriggerConditions]
OperatorCompareInteger=0,integer,ComparisonOperator,integer
AndMultiple=1,nothing
OrMultiple=1,nothing
[TriggerActions]
DoNothing=0,nothing
DisplayTextToPlayer=0,player,string
SetVariable=0,AnyGlobal,Null
ReturnAction=0,nothing
CommentString=0,scriptcode
CustomScriptCode=1,scriptcode
IfThenElse=0,boolexpr,code,code
IfThenElseMultiple=1,nothing
ForLoopA=0,integer,integer,code
ForLoopB=0,integer,integer,code
ForLoopAMultiple=1,integer,integer
ForLoopBMultiple=1,integer,integer
ForLoopVarMultiple=1,integervar,integer,integer
ForForce=0,force,code
ForForceMultiple=1,force
ForGroup=0,group,code
_ForGroup_ScriptName=ForGroupBJ
ForGroupMultiple=1,group
KillUnit=0,unit
RemovePlayer=0,player
[TriggerCalls]
OperatorInt=0,1,integer,integer,ArithmeticOperator,integer
GetEnumPlayer=0,0,player
GetEnumUnit=0,0,unit
";

fn catalog() -> Catalog {
    Catalog::parse(
        "synthetic-TriggerData.txt",
        "synthetic",
        "test",
        TRIGGER_DATA,
    )
    .unwrap()
}

fn catalog_with(extra: &str) -> Catalog {
    let text = format!("{TRIGGER_DATA}{extra}");
    Catalog::parse("synthetic-TriggerData.txt", "synthetic", "test", &text).unwrap()
}

fn u(v: &mut Vec<u8>, n: u32) {
    v.extend_from_slice(&n.to_le_bytes());
}

fn s(v: &mut Vec<u8>, text: &str) {
    v.extend_from_slice(text.as_bytes());
    v.push(0);
}

fn var_v7(name: &str, ty: &str, is_array: bool, initial: Option<&str>) -> Vec<u8> {
    let mut v = Vec::new();
    s(&mut v, name);
    s(&mut v, ty);
    u(&mut v, 1); // unknown
    u(&mut v, is_array as u32);
    u(&mut v, if is_array { 4 } else { 1 }); // array_size
    u(&mut v, initial.is_some() as u32);
    s(&mut v, initial.unwrap_or(""));
    v
}

fn param(kind: u32, value: &str, sub: Option<Vec<u8>>, index: Option<Vec<u8>>) -> Vec<u8> {
    let mut v = Vec::new();
    u(&mut v, kind);
    s(&mut v, value);
    u(&mut v, sub.is_some() as u32);
    if let Some(sub) = sub {
        v.extend_from_slice(&sub);
    }
    match index {
        Some(idx) => {
            u(&mut v, 1);
            v.extend_from_slice(&idx);
        }
        None => u(&mut v, 0),
    }
    v
}

fn preset(key: &str) -> Vec<u8> {
    param(0, key, None, None)
}

fn var_ref(name: &str) -> Vec<u8> {
    param(1, name, None, None)
}

fn var_arr_ref(name: &str, index: Vec<u8>) -> Vec<u8> {
    param(1, name, None, Some(index))
}

fn string_lit(text: &str) -> Vec<u8> {
    param(3, text, None, None)
}

fn sub(kind: u32, name: &str, params: Vec<Vec<u8>>) -> Vec<u8> {
    let mut v = Vec::new();
    u(&mut v, kind);
    s(&mut v, name);
    u(&mut v, 1); // flag
    for p in params {
        v.extend_from_slice(&p);
    }
    v
}

fn call(sub_kind: u32, name: &str, params: Vec<Vec<u8>>) -> Vec<u8> {
    let value = if sub_kind == 3 { name } else { "" };
    param(2, value, Some(sub(sub_kind, name, params)), None)
}

fn eca_v7(
    kind: u32,
    group: Option<u32>,
    name: &str,
    enabled: bool,
    params: Vec<Vec<u8>>,
    children: Vec<Vec<u8>>,
) -> Vec<u8> {
    let mut v = Vec::new();
    u(&mut v, kind);
    if let Some(g) = group {
        u(&mut v, g);
    }
    s(&mut v, name);
    u(&mut v, enabled as u32);
    for p in params {
        v.extend_from_slice(&p);
    }
    u(&mut v, 0); // child_branch
    u(&mut v, children.len() as u32);
    for c in children {
        v.extend_from_slice(&c);
    }
    v
}

fn top_action(name: &str, enabled: bool, params: Vec<Vec<u8>>, children: Vec<Vec<u8>>) -> Vec<u8> {
    eca_v7(2, None, name, enabled, params, children)
}

fn child_action(
    group: u32,
    name: &str,
    enabled: bool,
    params: Vec<Vec<u8>>,
    children: Vec<Vec<u8>>,
) -> Vec<u8> {
    eca_v7(2, Some(group), name, enabled, params, children)
}

fn top_cond(name: &str, enabled: bool, params: Vec<Vec<u8>>, children: Vec<Vec<u8>>) -> Vec<u8> {
    eca_v7(1, None, name, enabled, params, children)
}

fn child_cond(
    group: u32,
    name: &str,
    enabled: bool,
    params: Vec<Vec<u8>>,
    children: Vec<Vec<u8>>,
) -> Vec<u8> {
    eca_v7(1, Some(group), name, enabled, params, children)
}

fn cmp_count(rhs: &str) -> Vec<Vec<u8>> {
    vec![var_ref("Count"), preset("OperatorEqual"), string_lit(rhs)]
}

fn say(msg: &str) -> Vec<Vec<u8>> {
    vec![preset("PlayerOne"), string_lit(msg)]
}

struct TrigV7 {
    name: &'static str,
    is_comment: bool,
    enabled: bool,
    custom: bool,
    initially_off: bool,
    run_on_init: bool,
    ecas: Vec<Vec<u8>>,
}

impl TrigV7 {
    fn new(name: &'static str, ecas: Vec<Vec<u8>>) -> Self {
        Self {
            name,
            is_comment: false,
            enabled: true,
            custom: false,
            initially_off: false,
            run_on_init: false,
            ecas,
        }
    }
}

fn wtg_v7_bytes(vars: &[Vec<u8>], triggers: &[TrigV7]) -> Vec<u8> {
    let mut v = Vec::new();
    v.extend_from_slice(b"WTG!");
    u(&mut v, 7);
    u(&mut v, 1); // category count
    u(&mut v, 1); // category id
    s(&mut v, "Cat");
    u(&mut v, 0); // is_comment
    u(&mut v, 1); // is_expandable
    u(&mut v, 0); // parent_id
    u(&mut v, 1); // unknown_root
    u(&mut v, vars.len() as u32);
    for var in vars {
        v.extend_from_slice(var);
    }
    u(&mut v, triggers.len() as u32);
    for (id, t) in triggers.iter().enumerate() {
        s(&mut v, t.name);
        s(&mut v, "");
        u(&mut v, t.is_comment as u32);
        u(&mut v, id as u32);
        u(&mut v, t.enabled as u32);
        u(&mut v, t.custom as u32);
        u(&mut v, t.initially_off as u32);
        u(&mut v, t.run_on_init as u32);
        u(&mut v, 1); // parent_id
        u(&mut v, t.ecas.len() as u32);
        for e in &t.ecas {
            v.extend_from_slice(e);
        }
    }
    v
}

fn wct_bytes(blocks: &[&[u8]]) -> Vec<u8> {
    let mut v = Vec::new();
    u(&mut v, 0);
    u(&mut v, blocks.len() as u32);
    for b in blocks {
        u(&mut v, b.len() as u32);
        v.extend_from_slice(b);
    }
    v
}

fn lower_with_catalog(bytes: &[u8], cat: &Catalog) -> Result<String, LowerError> {
    let arity: TriggerArity = cat.arity().unwrap();
    let parsed = WtgV7::parse(bytes, &arity).unwrap();
    let empty: Vec<&[u8]> = vec![&[]; parsed.triggers().len()];
    let wct_raw = wct_bytes(&empty);
    let wct = Wct::parse(&wct_raw).unwrap();
    lower_v7(&parsed, &wct, cat)
}

fn lower_ok(bytes: &[u8], cat: &Catalog) -> String {
    let jass = lower_with_catalog(bytes, cat).unwrap();
    assert_lex_parse_ok(&jass);
    jass
}

fn assert_lex_parse_ok(jass: &str) {
    pcx_script::lex(jass).unwrap_or_else(|e| panic!("JASS lex failed: {e}\n{jass}"));
    pcx_script::parse_script(jass).unwrap_or_else(|e| panic!("JASS parse failed: {e}\n{jass}"));
}

/// Checks that every `Trig_<id>_FuncNNN[AC]` reference appears strictly after
/// its corresponding `function Trig_<id>_FuncNNN[AC]` definition.
fn assert_wrappers_declared_before_use(jass: &str) {
    let mut defined = std::collections::BTreeSet::new();
    for line in jass.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("function ") {
            let name = rest.split_whitespace().next().unwrap();
            defined.insert(name.to_string());
            continue;
        }
        let mut rest = trimmed;
        while let Some(at) = rest.find("Trig_") {
            let slice = &rest[at..];
            let end = slice
                .bytes()
                .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_')
                .count();
            let ident = &slice[..end];
            if ident.contains("_Func") {
                assert!(
                    defined.contains(ident),
                    "wrapper {ident} referenced before definition on line: {trimmed}\n{jass}"
                );
            }
            rest = &slice[end..];
        }
    }
}

#[test]
fn for_loop_b_lowers_with_bj_for_loop_b_globals() {
    let vars = [var_v7("Count", "integer", false, Some("0"))];
    let trig = TrigV7::new(
        "LoopB",
        vec![top_action(
            "ForLoopB",
            true,
            vec![
                string_lit("1"),
                string_lit("5"),
                call(2, "DoNothing", vec![]),
            ],
            vec![],
        )],
    );
    let jass = lower_ok(&wtg_v7_bytes(&vars, &[trig]), &catalog());
    assert!(
        jass.contains(
            "function Trig_LoopB_Actions takes nothing returns nothing\n    set bj_forLoopBIndex = 1\n    set bj_forLoopBIndexEnd = 5\n    loop\n        exitwhen bj_forLoopBIndex > bj_forLoopBIndexEnd\n        call DoNothing()\n        set bj_forLoopBIndex = bj_forLoopBIndex + 1\n    endloop\nendfunction\n"
        ),
        "{jass}"
    );
}

#[test]
fn for_loop_b_v4_lowers_identically() {
    let cat = catalog();
    let mut v = Vec::new();
    v.extend_from_slice(b"WTG!");
    u(&mut v, 4);
    u(&mut v, 1);
    u(&mut v, 1);
    s(&mut v, "Cat");
    u(&mut v, 1);
    u(&mut v, 0);
    u(&mut v, 1);
    s(&mut v, "LoopB4");
    s(&mut v, "");
    u(&mut v, 1);
    u(&mut v, 0);
    u(&mut v, 0);
    u(&mut v, 0);
    u(&mut v, 1);
    u(&mut v, 1);
    u(&mut v, 2);
    s(&mut v, "ForLoopB");
    u(&mut v, 1);
    v.extend(string_lit("2"));
    v.extend(string_lit("4"));
    v.extend(call(2, "DoNothing", vec![]));
    let parsed = Wtg::parse(&v, &cat.arity().unwrap()).unwrap();
    let wct_raw = wct_bytes(&[&[]]);
    let wct = Wct::parse(&wct_raw).unwrap();
    let jass = lower(&parsed, &wct, &cat).unwrap();
    assert_lex_parse_ok(&jass);
    assert!(
        jass.contains(
            "function Trig_LoopB4_Actions takes nothing returns nothing\n    set bj_forLoopBIndex = 2\n    set bj_forLoopBIndexEnd = 4\n    loop\n        exitwhen bj_forLoopBIndex > bj_forLoopBIndexEnd\n        call DoNothing()\n        set bj_forLoopBIndex = bj_forLoopBIndex + 1\n    endloop\nendfunction\n"
        ),
        "{jass}"
    );
}

#[test]
fn and_multiple_and_or_multiple_lower_with_nested_wrappers_and_empty_forms() {
    let vars = [var_v7("Count", "integer", false, Some("1"))];
    let trig = TrigV7::new(
        "Conds",
        vec![
            top_cond(
                "OrMultiple",
                true,
                vec![],
                vec![
                    child_cond(0, "OperatorCompareInteger", true, cmp_count("1"), vec![]),
                    child_cond(0, "OperatorCompareInteger", false, cmp_count("99"), vec![]),
                    child_cond(
                        0,
                        "AndMultiple",
                        true,
                        vec![],
                        vec![
                            child_cond(0, "OperatorCompareInteger", true, cmp_count("2"), vec![]),
                            child_cond(0, "OperatorCompareInteger", true, cmp_count("3"), vec![]),
                        ],
                    ),
                ],
            ),
            top_cond("AndMultiple", true, vec![], vec![]),
            top_cond("OrMultiple", true, vec![], vec![]),
            top_action("DoNothing", true, vec![], vec![]),
        ],
    );
    let jass = lower_ok(&wtg_v7_bytes(&vars, &[trig]), &catalog());
    assert_wrappers_declared_before_use(&jass);
    let expected = "\
globals
    integer udg_Count
    trigger gg_trg_Conds
endglobals

function InitGlobals takes nothing returns nothing
    set udg_Count = 1
endfunction

function Trig_Conds_Func001C takes nothing returns boolean
    if (not (udg_Count == 2)) then
        return false
    endif
    if (not (udg_Count == 3)) then
        return false
    endif
    return true
endfunction

function Trig_Conds_Func002C takes nothing returns boolean
    if ((udg_Count == 1)) then
        return true
    endif
    if (Trig_Conds_Func001C()) then
        return true
    endif
    return false
endfunction

function Trig_Conds_Func003C takes nothing returns boolean
    return true
endfunction

function Trig_Conds_Func004C takes nothing returns boolean
    return false
endfunction

function Trig_Conds_Actions takes nothing returns nothing
    call DoNothing()
endfunction

function Trig_Conds_Conditions takes nothing returns boolean
    if (not Trig_Conds_Func002C()) then
        return false
    endif
    if (not Trig_Conds_Func003C()) then
        return false
    endif
    if (not Trig_Conds_Func004C()) then
        return false
    endif
    return true
endfunction

function InitTrig_Conds takes nothing returns nothing
    set gg_trg_Conds = CreateTrigger()
    call TriggerAddCondition(gg_trg_Conds, Condition(function Trig_Conds_Conditions))
    call TriggerAddAction(gg_trg_Conds, function Trig_Conds_Actions)
endfunction

function InitCustomTriggers takes nothing returns nothing
    call InitTrig_Conds()
endfunction

function RunInitializationTriggers takes nothing returns nothing
endfunction
";
    assert_eq!(jass, expected);
}

#[test]
fn if_then_else_multiple_lowers_all_branches_and_omits_disabled_children() {
    let vars = [var_v7("Count", "integer", false, None)];
    let trig = TrigV7::new(
        "Branch",
        vec![top_action(
            "IfThenElseMultiple",
            true,
            vec![],
            vec![
                child_cond(0, "OperatorCompareInteger", true, cmp_count("1"), vec![]),
                child_cond(0, "OperatorCompareInteger", false, cmp_count("2"), vec![]),
                // Interleaved group order should preserve order within each branch.
                child_action(1, "DisplayTextToPlayer", true, say("t1"), vec![]),
                child_action(2, "DisplayTextToPlayer", true, say("e1"), vec![]),
                child_action(1, "DisplayTextToPlayer", false, say("disabled"), vec![]),
                child_action(1, "DoNothing", true, vec![], vec![]),
                child_action(2, "ReturnAction", true, vec![], vec![]),
                child_action(2, "DoNothing", false, vec![], vec![]),
            ],
        )],
    );
    let jass = lower_ok(&wtg_v7_bytes(&vars, &[trig]), &catalog());
    assert_wrappers_declared_before_use(&jass);
    assert!(
        jass.contains(
            "function Trig_Branch_Func001C takes nothing returns boolean\n    if (not (udg_Count == 1)) then\n        return false\n    endif\n    return true\nendfunction\n\nfunction Trig_Branch_Actions takes nothing returns nothing\n    if (Trig_Branch_Func001C()) then\n        call DisplayTextToPlayer(Player(0), \"t1\")\n        call DoNothing()\n    else\n        call DisplayTextToPlayer(Player(0), \"e1\")\n        return\n    endif\nendfunction\n"
        ),
        "{jass}"
    );
    assert!(!jass.contains("disabled"), "{jass}");
    assert!(!jass.contains("== 2"), "{jass}");
}

#[test]
fn if_then_else_multiple_with_empty_branches_and_conditions_parses() {
    let trig = TrigV7::new(
        "EmptyIf",
        vec![top_action("IfThenElseMultiple", true, vec![], vec![])],
    );
    let jass = lower_ok(&wtg_v7_bytes(&[], &[trig]), &catalog());
    assert!(
        jass.contains(
            "function Trig_EmptyIf_Func001C takes nothing returns boolean\n    return true\nendfunction\n\nfunction Trig_EmptyIf_Actions takes nothing returns nothing\n    if (Trig_EmptyIf_Func001C()) then\n    else\n    endif\nendfunction\n"
        ),
        "{jass}"
    );
}

#[test]
fn for_loop_a_b_and_var_multiple_lower_with_exact_structure() {
    let vars = [
        var_v7("Count", "integer", false, Some("0")),
        var_v7("Arr", "integer", true, None),
    ];
    let trig = TrigV7::new(
        "Loops",
        vec![
            top_action(
                "ForLoopAMultiple",
                true,
                vec![string_lit("-1"), var_ref("Count")],
                vec![
                    child_action(0, "DisplayTextToPlayer", true, say("a1"), vec![]),
                    child_action(0, "DoNothing", false, vec![], vec![]),
                    child_action(0, "DoNothing", true, vec![], vec![]),
                ],
            ),
            top_action(
                "ForLoopBMultiple",
                true,
                vec![string_lit("1"), string_lit("3")],
                vec![],
            ),
            top_action(
                "ForLoopVarMultiple",
                true,
                vec![
                    var_arr_ref("Arr", string_lit("1")),
                    string_lit("1"),
                    string_lit("4"),
                ],
                vec![
                    child_action(0, "DisplayTextToPlayer", true, say("v1"), vec![]),
                    child_action(0, "ReturnAction", true, vec![], vec![]),
                ],
            ),
        ],
    );
    let jass = lower_ok(&wtg_v7_bytes(&vars, &[trig]), &catalog());
    let expected = "\
function Trig_Loops_Actions takes nothing returns nothing
    set bj_forLoopAIndex = -1
    set bj_forLoopAIndexEnd = udg_Count
    loop
        exitwhen bj_forLoopAIndex > bj_forLoopAIndexEnd
        call DisplayTextToPlayer(Player(0), \"a1\")
        call DoNothing()
        set bj_forLoopAIndex = bj_forLoopAIndex + 1
    endloop
    set bj_forLoopBIndex = 1
    set bj_forLoopBIndexEnd = 3
    loop
        exitwhen bj_forLoopBIndex > bj_forLoopBIndexEnd
        set bj_forLoopBIndex = bj_forLoopBIndex + 1
    endloop
    set udg_Arr[1] = 1
    loop
        exitwhen udg_Arr[1] > 4
        call DisplayTextToPlayer(Player(0), \"v1\")
        return
        set udg_Arr[1] = udg_Arr[1] + 1
    endloop
endfunction
";
    assert!(jass.contains(expected), "{jass}");
}

#[test]
fn for_force_and_for_group_multiple_derive_callee_from_catalog() {
    let vars = [
        var_v7("Players", "force", false, None),
        var_v7("Units", "group", false, None),
    ];
    let trig = TrigV7::new(
        "Enum",
        vec![
            top_action(
                "ForForceMultiple",
                true,
                vec![var_ref("Players")],
                vec![
                    child_action(
                        0,
                        "RemovePlayer",
                        true,
                        vec![call(3, "GetEnumPlayer", vec![])],
                        vec![],
                    ),
                    child_action(0, "DoNothing", false, vec![], vec![]),
                ],
            ),
            top_action(
                "ForGroupMultiple",
                true,
                vec![var_ref("Units")],
                vec![child_action(
                    0,
                    "KillUnit",
                    true,
                    vec![call(3, "GetEnumUnit", vec![])],
                    vec![],
                )],
            ),
            top_action("ForGroupMultiple", true, vec![var_ref("Units")], vec![]),
        ],
    );
    let jass = lower_ok(&wtg_v7_bytes(&vars, &[trig]), &catalog());
    assert_wrappers_declared_before_use(&jass);
    assert!(
        jass.contains(
            "function Trig_Enum_Func001A takes nothing returns nothing\n    call RemovePlayer(GetEnumPlayer())\nendfunction\n"
        ),
        "{jass}"
    );
    assert!(
        jass.contains(
            "function Trig_Enum_Func002A takes nothing returns nothing\n    call KillUnit(GetEnumUnit())\nendfunction\n"
        ),
        "{jass}"
    );
    assert!(
        jass.contains("function Trig_Enum_Func003A takes nothing returns nothing\nendfunction\n"),
        "{jass}"
    );
    assert!(
        jass.contains(
            "function Trig_Enum_Actions takes nothing returns nothing\n    call ForForce(udg_Players, function Trig_Enum_Func001A)\n    call ForGroupBJ(udg_Units, function Trig_Enum_Func002A)\n    call ForGroupBJ(udg_Units, function Trig_Enum_Func003A)\nendfunction\n"
        ),
        "{jass}"
    );

    // Explicit ScriptName on ForGroupMultiple itself overrides the base action alias.
    let overridden = catalog_with("[TriggerActions]\n_ForGroupMultiple_ScriptName=CustomGroup\n");
    let jass_over = lower_ok(&wtg_v7_bytes(&vars, &[trig_group_only()]), &overridden);
    assert!(
        jass_over.contains("call CustomGroup(udg_Units, function Trig_Grp_Func001A)\n"),
        "{jass_over}"
    );

    // Missing both explicit alias and base action is refused as UnknownDefinition.
    let minimal = Catalog::parse(
        "minimal.txt",
        "synthetic",
        "test",
        "[TriggerTypes]\ngroup=0,1,1,WESTRING_group\n[TriggerActions]\nForGroupMultiple=1,group\n",
    )
    .unwrap();
    let err =
        lower_with_catalog(&wtg_v7_bytes(&vars[1..2], &[trig_group_only()]), &minimal).unwrap_err();
    assert_eq!(
        err,
        LowerError::UnknownDefinition {
            context: "Grp".into(),
            kind: Kind::Action,
            name: "ForGroup".into(),
        }
    );
}

fn trig_group_only() -> TrigV7 {
    TrigV7::new(
        "Grp",
        vec![top_action(
            "ForGroupMultiple",
            true,
            vec![var_ref("Units")],
            vec![],
        )],
    )
}

#[test]
fn deeply_nested_mixed_multi_actions_emit_wrappers_before_use_and_parse() {
    let vars = [
        var_v7("Count", "integer", false, Some("0")),
        var_v7("Idx", "integer", false, Some("0")),
        var_v7("Players", "force", false, None),
        var_v7("Units", "group", false, None),
    ];
    let inner_if = child_action(
        0,
        "IfThenElseMultiple",
        true,
        vec![],
        vec![
            child_cond(0, "OperatorCompareInteger", true, cmp_count("2"), vec![]),
            child_action(
                1,
                "KillUnit",
                true,
                vec![call(3, "GetEnumUnit", vec![])],
                vec![],
            ),
        ],
    );
    let inner_group = child_action(
        0,
        "ForGroupMultiple",
        true,
        vec![var_ref("Units")],
        vec![inner_if],
    );
    let else_force = child_action(
        2,
        "ForForceMultiple",
        true,
        vec![var_ref("Players")],
        vec![inner_group],
    );
    let loop_var = child_action(
        0,
        "ForLoopVarMultiple",
        true,
        vec![var_ref("Idx"), string_lit("1"), string_lit("2")],
        vec![child_action(0, "DoNothing", true, vec![], vec![])],
    );
    let loop_b = child_action(
        0,
        "ForLoopBMultiple",
        true,
        vec![string_lit("1"), string_lit("3")],
        vec![loop_var],
    );
    let then_loop_a = child_action(
        1,
        "ForLoopAMultiple",
        true,
        vec![string_lit("1"), string_lit("2")],
        vec![loop_b],
    );
    let trig = TrigV7::new(
        "Nested",
        vec![top_action(
            "IfThenElseMultiple",
            true,
            vec![],
            vec![
                child_cond(
                    0,
                    "OrMultiple",
                    true,
                    vec![],
                    vec![child_cond(
                        0,
                        "AndMultiple",
                        true,
                        vec![],
                        vec![child_cond(
                            0,
                            "OperatorCompareInteger",
                            true,
                            cmp_count("1"),
                            vec![],
                        )],
                    )],
                ),
                then_loop_a,
                else_force,
            ],
        )],
    );
    let jass = lower_ok(&wtg_v7_bytes(&vars, &[trig]), &catalog());
    assert_wrappers_declared_before_use(&jass);
    assert!(jass.contains("bj_forLoopAIndex"), "{jass}");
    assert!(jass.contains("bj_forLoopBIndex"), "{jass}");
    assert!(jass.contains("set udg_Idx = 1"), "{jass}");
    assert!(
        jass.contains("call ForForce(udg_Players, function "),
        "{jass}"
    );
    assert!(
        jass.contains("call ForGroupBJ(udg_Units, function "),
        "{jass}"
    );
}

#[test]
fn comment_triggers_are_skipped_and_disabled_triggers_keep_declarations() {
    let mut comment = TrigV7::new("A Note With Spaces", vec![]);
    comment.is_comment = true;
    let mut disabled = TrigV7::new("Off", vec![]);
    disabled.enabled = false;
    let active = TrigV7::new("On", vec![top_action("DoNothing", true, vec![], vec![])]);
    let jass = lower_ok(&wtg_v7_bytes(&[], &[comment, disabled, active]), &catalog());
    assert!(!jass.contains("A_Note"), "{jass}");
    assert!(jass.contains("trigger gg_trg_Off\n"), "{jass}");
    assert!(!jass.contains("InitTrig_Off"), "{jass}");
    assert!(jass.contains("call InitTrig_On()\n"), "{jass}");
}

#[test]
fn malformed_and_non_integer_inputs_are_strictly_refused() {
    let cat = catalog();
    let vars = [
        var_v7("Count", "integer", false, None),
        var_v7("Flag", "boolean", false, None),
        var_v7("Speed", "real", false, None),
        var_v7("Units", "group", false, None),
    ];

    // Non-integer string literals in loop bounds.
    for bad in ["2.5", "+5", "abc", "1e2", ""] {
        let trig = TrigV7::new(
            "BadBound",
            vec![top_action(
                "ForLoopAMultiple",
                true,
                vec![string_lit(bad), string_lit("10")],
                vec![],
            )],
        );
        let err = lower_with_catalog(&wtg_v7_bytes(&vars, &[trig]), &cat).unwrap_err();
        assert_eq!(
            err,
            LowerError::Malformed {
                context: "BadBound".into(),
                reason: format!("integer literal {bad:?}"),
            }
        );
    }

    // Non-integer variable bounds in loop actions.
    for var_name in ["Flag", "Speed"] {
        let trig = TrigV7::new(
            "BadVarBound",
            vec![top_action(
                "ForLoopBMultiple",
                true,
                vec![string_lit("1"), var_ref(var_name)],
                vec![],
            )],
        );
        let err = lower_with_catalog(&wtg_v7_bytes(&vars, &[trig]), &cat).unwrap_err();
        assert_eq!(
            err,
            LowerError::Unsupported {
                context: "BadVarBound".into(),
                construct: "ForLoopBMultiple bound that is not an integer variable".into(),
            }
        );
    }

    // ForLoopVarMultiple non-variable and non-integer index.
    let non_var_idx = TrigV7::new(
        "NonVarIdx",
        vec![top_action(
            "ForLoopVarMultiple",
            true,
            vec![string_lit("1"), string_lit("1"), string_lit("2")],
            vec![],
        )],
    );
    assert_eq!(
        lower_with_catalog(&wtg_v7_bytes(&vars, &[non_var_idx]), &cat).unwrap_err(),
        LowerError::Unsupported {
            context: "NonVarIdx".into(),
            construct: "ForLoopVarMultiple index that is not a variable".into(),
        }
    );
    let bool_idx = TrigV7::new(
        "BoolIdx",
        vec![top_action(
            "ForLoopVarMultiple",
            true,
            vec![var_ref("Flag"), string_lit("1"), string_lit("2")],
            vec![],
        )],
    );
    assert_eq!(
        lower_with_catalog(&wtg_v7_bytes(&vars, &[bool_idx]), &cat).unwrap_err(),
        LowerError::Unsupported {
            context: "BoolIdx".into(),
            construct: "ForLoopVarMultiple index that is not an integer variable".into(),
        }
    );

    // Invalid child group or kind, including on disabled children.
    let bad_if_cases = [
        child_cond(3, "OperatorCompareInteger", true, cmp_count("1"), vec![]),
        child_cond(1, "OperatorCompareInteger", true, cmp_count("1"), vec![]),
        child_action(0, "DoNothing", true, vec![], vec![]),
        child_action(9, "DoNothing", false, vec![], vec![]),
    ];
    for bad_child in bad_if_cases {
        let trig = TrigV7::new(
            "BadIf",
            vec![top_action(
                "IfThenElseMultiple",
                true,
                vec![],
                vec![bad_child],
            )],
        );
        assert!(matches!(
            lower_with_catalog(&wtg_v7_bytes(&vars, &[trig]), &cat).unwrap_err(),
            LowerError::Malformed { context, .. } if context == "BadIf"
        ));
    }

    // Wrong group or kind in AndMultiple, OrMultiple, ForLoop*Multiple, ForGroupMultiple.
    let wrong_group_and = TrigV7::new(
        "BadAnd",
        vec![top_cond(
            "AndMultiple",
            true,
            vec![],
            vec![child_cond(
                1,
                "OperatorCompareInteger",
                true,
                cmp_count("1"),
                vec![],
            )],
        )],
    );
    assert!(matches!(
        lower_with_catalog(&wtg_v7_bytes(&vars, &[wrong_group_and]), &cat).unwrap_err(),
        LowerError::Malformed { context, .. } if context == "BadAnd"
    ));

    let wrong_kind_group = TrigV7::new(
        "BadGrp",
        vec![top_action(
            "ForGroupMultiple",
            true,
            vec![var_ref("Units")],
            vec![child_cond(
                0,
                "OperatorCompareInteger",
                true,
                cmp_count("1"),
                vec![],
            )],
        )],
    );
    assert!(matches!(
        lower_with_catalog(&wtg_v7_bytes(&vars, &[wrong_kind_group]), &cat).unwrap_err(),
        LowerError::Malformed { context, .. } if context == "BadGrp"
    ));

    // Unexpected child ECAs on a regular action.
    let extra_child = TrigV7::new(
        "Extra",
        vec![top_action(
            "DoNothing",
            true,
            vec![],
            vec![child_action(0, "DoNothing", true, vec![], vec![])],
        )],
    );
    assert!(matches!(
        lower_with_catalog(&wtg_v7_bytes(&vars, &[extra_child]), &cat).unwrap_err(),
        LowerError::Malformed { context, reason } if context == "Extra" && reason.contains("unexpected child ECAs")
    ));

    // Call-shaped *Multiple inside a parameter Sub stays refused.
    let call_shaped = TrigV7::new(
        "CallShape",
        vec![top_action(
            "ForGroup",
            true,
            vec![var_ref("Units"), call(2, "IfThenElseMultiple", vec![])],
            vec![],
        )],
    );
    assert_eq!(
        lower_with_catalog(&wtg_v7_bytes(&vars, &[call_shaped]), &cat).unwrap_err(),
        LowerError::Unsupported {
            context: "CallShape".into(),
            construct: "editor-expanded IfThenElseMultiple".into(),
        }
    );

    // Nesting deeper than NESTING_LIMIT (64) is refused.
    let mut node = child_action(1, "DoNothing", true, vec![], vec![]);
    for _ in 0..70 {
        node = child_action(1, "IfThenElseMultiple", true, vec![], vec![node]);
    }
    let deep = TrigV7::new(
        "DeepIf",
        vec![top_action("IfThenElseMultiple", true, vec![], vec![node])],
    );
    assert_eq!(
        lower_with_catalog(&wtg_v7_bytes(&vars, &[deep]), &cat).unwrap_err(),
        LowerError::Malformed {
            context: "DeepIf".into(),
            reason: "nesting deeper than 64".into(),
        }
    );

    // WCT / WTG v7 custom-text mismatch is refused.
    let mut custom = TrigV7::new(
        "BadCustom",
        vec![top_action("DoNothing", true, vec![], vec![])],
    );
    custom.custom = true;
    let raw = wtg_v7_bytes(&[], &[custom]);
    let parsed = WtgV7::parse(&raw, &cat.arity().unwrap()).unwrap();
    let wct_raw = wct_bytes(&[b"function x takes nothing returns nothing\nendfunction\n\0"]);
    let wct = Wct::parse(&wct_raw).unwrap();
    assert!(matches!(
        lower_v7(&parsed, &wct, &cat).unwrap_err(),
        LowerError::Malformed { context, .. } if context == "war3map.wct"
    ));
}

#[test]
fn v7_single_action_forms_comment_custom_script_and_map_init_parity() {
    let cat = catalog();
    let vars = [
        var_v7("Count", "integer", false, Some("3")),
        var_v7("Title", "string", false, None),
        var_v7("Flag", "boolean", false, None),
    ];
    let map_init = TrigV7::new(
        "Init",
        vec![
            eca_v7(0, None, "MapInitializationEvent", true, vec![], vec![]),
            top_action(
                "IfThenElse",
                true,
                vec![
                    call(1, "OperatorCompareInteger", cmp_count("3")),
                    call(
                        2,
                        "CustomScriptCode",
                        vec![string_lit("call DoNothing()\nset udg_Count = 4")],
                    ),
                    call(2, "CommentString", vec![string_lit("alt branch")]),
                ],
                vec![],
            ),
            top_action(
                "ForLoopA",
                true,
                vec![
                    string_lit("1"),
                    string_lit("2"),
                    call(2, "DoNothing", vec![]),
                ],
                vec![],
            ),
        ],
    );
    let mut off_init = TrigV7::new(
        "OffInit",
        vec![eca_v7(
            0,
            None,
            "MapInitializationEvent",
            true,
            vec![],
            vec![],
        )],
    );
    off_init.initially_off = true;
    // Disabled MapInitializationEvent combined with another enabled event is allowed.
    let disabled_map_init = TrigV7::new(
        "MixedOk",
        vec![
            eca_v7(0, None, "MapInitializationEvent", false, vec![], vec![]),
            eca_v7(
                0,
                None,
                "TriggerRegisterTimerEventSingle",
                true,
                vec![string_lit("1.0")],
                vec![],
            ),
        ],
    );
    let jass = lower_ok(
        &wtg_v7_bytes(&vars, &[map_init, off_init, disabled_map_init]),
        &cat,
    );
    assert_wrappers_declared_before_use(&jass);
    assert!(jass.contains("set udg_Count = 3\n"), "{jass}");
    assert!(jass.contains("set udg_Title = \"\"\n"), "{jass}");
    assert!(jass.contains("set udg_Flag = false\n"), "{jass}");
    assert!(jass.contains("// alt branch\n"), "{jass}");
    assert!(
        jass.contains("        call DoNothing()\n        set udg_Count = 4\n"),
        "{jass}"
    );
    assert!(
        jass.contains(
            "function RunInitializationTriggers takes nothing returns nothing\n    call ConditionalTriggerExecute(gg_trg_Init)\nendfunction\n"
        ),
        "{jass}"
    );
    let init_trig = jass.split("function InitTrig_Init ").nth(1).unwrap();
    let init_trig = init_trig.split("endfunction").next().unwrap();
    assert!(!init_trig.contains("TriggerRegister"), "{init_trig}");
    assert!(
        jass.contains("call TriggerRegisterTimerEventSingle(gg_trg_MixedOk, 1.0)\n"),
        "{jass}"
    );

    // Enabled MapInitializationEvent combined with another enabled event is refused.
    let mixed_bad = TrigV7::new(
        "MixedBad",
        vec![
            eca_v7(0, None, "MapInitializationEvent", true, vec![], vec![]),
            eca_v7(
                0,
                None,
                "TriggerRegisterTimerEventSingle",
                true,
                vec![string_lit("1.0")],
                vec![],
            ),
        ],
    );
    assert_eq!(
        lower_with_catalog(&wtg_v7_bytes(&[], &[mixed_bad]), &cat).unwrap_err(),
        LowerError::Unsupported {
            context: "MixedBad".into(),
            construct: "map initialization combined with other events".into(),
        }
    );
}

#[test]
fn init_globals_trigger_ids_and_and_multiple_nesting_refusals() {
    let cat = catalog();

    // Non-integer integer initializer, invalid boolean initializer, and non-finite reals are refused.
    for (ty, val, expected_reason) in [
        ("integer", "2.5", "integer initial value \"2.5\""),
        ("integer", "+1", "integer initial value \"+1\""),
        ("real", "NaN", "numeric initial value \"NaN\""),
        ("real", "inf", "numeric initial value \"inf\""),
        ("boolean", "maybe", "boolean initial value \"maybe\""),
    ] {
        let vars = [var_v7("V", ty, false, Some(val))];
        let err = lower_with_catalog(&wtg_v7_bytes(&vars, &[]), &cat).unwrap_err();
        assert_eq!(
            err,
            LowerError::Malformed {
                context: "variable V".into(),
                reason: expected_reason.into(),
            }
        );
    }

    // Empty / whitespace-only trigger names are refused rather than emitting `gg_trg_`.
    for bad_name in ["", "   "] {
        let trig = TrigV7::new(bad_name, vec![]);
        assert!(matches!(
            lower_with_catalog(&wtg_v7_bytes(&[], &[trig]), &cat).unwrap_err(),
            LowerError::Malformed { reason, .. } if reason.contains("empty JASS identifier")
        ));
    }

    // Sanitized trigger name collisions are refused, while a comment trigger with the same name is ignored.
    let mut comment_same = TrigV7::new("A B", vec![]);
    comment_same.is_comment = true;
    let first = TrigV7::new("A B", vec![]);
    assert!(lower_ok(&wtg_v7_bytes(&[], &[comment_same, first]), &cat).contains("gg_trg_A_B"));

    let a = TrigV7::new("A B", vec![]);
    let b = TrigV7::new("A_B", vec![]);
    assert_eq!(
        lower_with_catalog(&wtg_v7_bytes(&[], &[a, b]), &cat).unwrap_err(),
        LowerError::Unsupported {
            context: "A_B".into(),
            construct: "trigger names that collide after sanitizing".into(),
        }
    );

    // Nested AndMultiple past NESTING_LIMIT (64) is refused.
    let mut node = child_cond(0, "AndMultiple", true, vec![], vec![]);
    for _ in 0..70 {
        node = child_cond(0, "AndMultiple", true, vec![], vec![node]);
    }
    let deep = TrigV7::new(
        "DeepAnd",
        vec![top_cond("AndMultiple", true, vec![], vec![node])],
    );
    assert_eq!(
        lower_with_catalog(&wtg_v7_bytes(&[], &[deep]), &cat).unwrap_err(),
        LowerError::Malformed {
            context: "DeepAnd".into(),
            reason: "nesting deeper than 64".into(),
        }
    );
}

#[test]
fn v7_init_globals_emits_array_size_loops_and_custom_text_run_on_init() {
    let vars = [
        var_v7("Scalar", "integer", false, Some("7")),
        var_v7("Scores", "integer", true, Some("5")),
        var_v7("Labels", "string", true, None),
        var_v7("Units", "unit", true, None),
    ];
    let mut custom = TrigV7::new("Custom Init", vec![]);
    custom.is_custom = true;
    custom.run_on_init = true;
    let custom_jass = b"function InitTrig_Custom_Init takes nothing returns nothing\n    set gg_trg_Custom_Init = CreateTrigger()\nendfunction\n\0";
    let wtg = pcx_trig::wtg_v7::parse(&wtg_v7_bytes(&vars, &[custom])).unwrap();
    let mut wct_bytes = Vec::new();
    wct_bytes.extend_from_slice(&1u32.to_le_bytes()); // WCT v1
    wct_bytes.extend_from_slice(&0u32.to_le_bytes()); // header comment len
    wct_bytes.extend_from_slice(&0u32.to_le_bytes()); // map custom script len
    wct_bytes.extend_from_slice(&1u32.to_le_bytes()); // 1 trigger block
    wct_bytes.extend_from_slice(&(custom_jass.len() as u32).to_le_bytes());
    wct_bytes.extend_from_slice(custom_jass);
    let wct = Wct::parse(&wct_bytes).unwrap();
    let jass = lower_v7(&wtg, &wct, &catalog()).unwrap();
    let _ = pcx_script::parse_script(&jass).expect("valid JASS");
    let expected_init = "\
function InitGlobals takes nothing returns nothing
    local integer i = 0
    set udg_Scalar = 7
    set i = 0
    loop
        exitwhen (i > 4)
        set udg_Scores[i] = 5
        set i = i + 1
    endloop
    set i = 0
    loop
        exitwhen (i > 4)
        set udg_Labels[i] = \"\"
        set i = i + 1
    endloop
endfunction
";
    assert!(jass.contains(expected_init), "{jass}");
    let expected_run = "\
function RunInitializationTriggers takes nothing returns nothing
    call ConditionalTriggerExecute(gg_trg_Custom_Init)
endfunction
";
    assert!(jass.contains(expected_run), "{jass}");

    // Array with no type default and no explicit initializer emits no loop or `local integer i`.
    let no_default_vars = [var_v7("Units", "unit", true, None)];
    let jass_no_loop = lower_ok(&wtg_v7_bytes(&no_default_vars, &[]), &catalog());
    assert!(
        jass_no_loop.contains("function InitGlobals takes nothing returns nothing\nendfunction\n"),
        "{jass_no_loop}"
    );
}
