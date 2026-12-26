//! The lowered editor trigger graph and a hand-written script with the same
//! behavior run in the VM under one recording host. Both must make the same native
//! calls, in the same order, and leave the same globals.
//!
//! The second test covers the forms the editor expands into control flow —
//! the conditional action and the two numeric loops. For those, the desugar
//! must reproduce the editor's compiled script exactly, not merely behave
//! like it.

use pcx_play::editor_triggers::{LOWERED_LABEL, compile_editor_triggers};
use pcx_play::scripts::{AssetIdentity, MapScripts, ScriptAsset};
use pcx_script::{HandleId, Host, Value};
use pcx_trig::catalog::Catalog;
use std::num::NonZeroU64;

#[path = "support/editor_fixture.rs"]
mod editor_fixture;
use editor_fixture::{
    BLIZZARD, PRELUDE, TRIGGER_DATA, eca, empty_wct, nested, param, s, trigger, u, variable, wct,
    wtg, wtg_with_variables,
};

/// The compiled-script equivalent of the enabled trigger, written as the editor writes it.
const HAND_WRITTEN: &str = "globals
integer udg_Count
trigger gg_trg_Start
endglobals

function InitGlobals takes nothing returns nothing
    set udg_Count = 5
endfunction

function Trig_Start_Actions takes nothing returns nothing
    set udg_Count = (udg_Count + 1)
    call DisplayTextToPlayer(Player(0), \"hi\")
    call DisplayTextToPlayer(Player(0), \"custom\")
endfunction

function InitTrig_Start takes nothing returns nothing
    set gg_trg_Start = CreateTrigger()
    call TriggerRegisterTimerEventSingle(gg_trg_Start, 0.5)
    call TriggerAddAction(gg_trg_Start, function Trig_Start_Actions)
endfunction

function InitCustomTriggers takes nothing returns nothing
    call InitTrig_Start()
endfunction

function RunInitializationTriggers takes nothing returns nothing
endfunction
";

/// Records every native call as `name(args)`. Code arguments are shown by the
/// name of the function they refer to, so the two programs compare by meaning.
struct Recorder {
    names: Vec<String>,
    trace: Vec<String>,
    next_handle: u64,
}

impl Host for Recorder {
    fn native(&mut self, name: &str, args: &[Value]) -> Result<Value, String> {
        let rendered: Vec<String> = args
            .iter()
            .map(|a| match a {
                Value::Null => "null".to_string(),
                Value::Bool(b) => b.to_string(),
                Value::Int(i) => i.to_string(),
                Value::Real(r) => r.to_string(),
                Value::Str(s) => format!("{s:?}"),
                Value::Code(id) => format!("code {}", self.names[id.index()]),
                Value::Handle(_) => "handle".to_string(),
            })
            .collect();
        self.trace.push(format!("{name}({})", rendered.join(", ")));
        Ok(match name {
            "CreateTrigger" => {
                self.next_handle += 1;
                Value::Handle(HandleId::new(NonZeroU64::new(self.next_handle).unwrap()))
            }
            _ => Value::Null,
        })
    }
}

fn run(
    scripts: &MapScripts,
    actions: &str,
    globals: &[&str],
) -> (Vec<String>, Vec<(String, Value)>) {
    let names: Vec<String> = scripts
        .program()
        .functions()
        .iter()
        .map(|f| f.name.clone())
        .collect();
    let host = Recorder {
        names,
        trace: Vec::new(),
        next_handle: 0,
    };
    let mut vm = scripts.vm(host);
    vm.init_globals().unwrap();
    // The order the editor's `main` uses.
    vm.call("InitGlobals", &[]).unwrap();
    vm.call("InitCustomTriggers", &[]).unwrap();
    vm.call("RunInitializationTriggers", &[]).unwrap();
    vm.call(actions, &[]).unwrap();
    let globals = globals
        .iter()
        .map(|name| ((*name).to_string(), vm.global(name)))
        .collect();
    (vm.host().inner.trace.clone(), globals)
}

fn identity() -> AssetIdentity {
    AssetIdentity {
        edition: "synthetic".into(),
        version: "fixture".into(),
        source: "memory".into(),
    }
}

#[test]
fn lowered_triggers_and_the_hand_written_script_make_the_same_calls_and_state() {
    let catalog = Catalog::parse(
        "synthetic-TriggerData.txt",
        "synthetic",
        "fixture",
        TRIGGER_DATA,
    )
    .unwrap();
    let common_text = PRELUDE.as_bytes();
    let lowered = compile_editor_triggers(
        identity(),
        ScriptAsset {
            label: "common.j",
            bytes: common_text,
        },
        ScriptAsset {
            label: "Blizzard.j",
            bytes: BLIZZARD,
        },
        &wtg(),
        &wct(),
        &catalog,
    );
    let lowered = lowered.unwrap();
    let hand = MapScripts::compile(
        identity(),
        ScriptAsset {
            label: "common.j",
            bytes: common_text,
        },
        ScriptAsset {
            label: "Blizzard.j",
            bytes: BLIZZARD,
        },
        ScriptAsset {
            label: "war3map.j",
            bytes: HAND_WRITTEN.as_bytes(),
        },
        None,
    )
    .unwrap();
    let (lowered_trace, lowered_globals) = run(&lowered, "Trig_Start_Actions", &["udg_Count"]);
    let (hand_trace, hand_globals) = run(&hand, "Trig_Start_Actions", &["udg_Count"]);
    assert_eq!(lowered_trace, hand_trace);
    assert_eq!(lowered_globals, hand_globals);
    assert_eq!(lowered_globals[0].1, Value::Int(6));
    assert!(
        lowered_trace.iter().all(|c| !c.contains("never")),
        "{lowered_trace:?}"
    );
    assert!(
        lowered_trace
            .iter()
            .any(|c| c.contains("TriggerAddAction") && c.contains("Trig_Start_Actions")),
        "{lowered_trace:?}"
    );
}

// ----- the branch and loop forms ------------------------------------------
/// A TriggerData with the forms the editor expands into control flow: the
/// conditional action, the two numeric loops and the comparison condition
/// they call.
const BRANCH_TRIGGER_DATA: &str = "\
[TriggerTypes]
integer=0,1,1,WESTRING_integer
string=0,1,1,WESTRING_string
[TriggerTypeDefaults]
integer=0
[TriggerParams]
Num1=0,integer,1,WESTRING_ONE
PlayerOne=0,player,Player(0),WESTRING_P1
RealHalf=0,real,0.5,WESTRING_HALF
OperatorAdd=0,ArithmeticOperator,\"+\",WESTRING_ADD
OperatorEqual=0,ComparisonOperator,\"==\",WESTRING_EQ
[TriggerEvents]
TriggerRegisterTimerEventSingle=0,real
[TriggerConditions]
OperatorCompareInteger=0,integer,ComparisonOperator,integer
[TriggerActions]
DisplayTextToPlayer=0,player,string
SetVariable=0,AnyGlobal,Null
IfThenElse=0,boolexpr,code,code
ForLoopA=0,integer,integer,code
ForLoopVar=1,integervar,integer,integer,code
[TriggerCalls]
OperatorInt=0,1,integer,integer,ArithmeticOperator,integer
";

/// The loop index globals the numeric loop form uses. In the game they are
/// declared by `Blizzard.j`, so they are declared here the same way.
const BRANCH_BLIZZARD: &[u8] = b"globals
integer bj_forLoopAIndex
integer bj_forLoopAIndexEnd
endglobals
";

/// A function-typed parameter: a wrapped condition (kind 1) or a wrapped
/// action (kind 2).
fn wrapped(kind: u32, name: &str, params: Vec<Vec<u8>>) -> Vec<u8> {
    let mut sub = Vec::new();
    u(&mut sub, kind);
    s(&mut sub, name);
    u(&mut sub, 1);
    for p in params {
        sub.extend_from_slice(&p);
    }
    param(2, "", Some(sub))
}

/// A trigger whose actions are the editor's branch and loop forms: a
/// conditional action, a numeric loop that adds to the global, and a loop
/// over the declared integer.
fn branch_wtg() -> (Vec<u8>, Vec<u8>) {
    let ecas = vec![
        eca(
            0,
            "TriggerRegisterTimerEventSingle",
            vec![param(0, "RealHalf", None)],
        ),
        eca(
            2,
            "IfThenElse",
            vec![
                wrapped(
                    1,
                    "OperatorCompareInteger",
                    vec![
                        param(1, "Count", None),
                        param(0, "OperatorEqual", None),
                        param(0, "Num1", None),
                    ],
                ),
                wrapped(
                    2,
                    "DisplayTextToPlayer",
                    vec![param(0, "PlayerOne", None), param(3, "yes", None)],
                ),
                wrapped(
                    2,
                    "DisplayTextToPlayer",
                    vec![param(0, "PlayerOne", None), param(3, "no", None)],
                ),
            ],
        ),
        eca(
            2,
            "ForLoopA",
            vec![
                param(3, "1", None),
                param(3, "3", None),
                wrapped(
                    2,
                    "SetVariable",
                    vec![
                        param(1, "Count", None),
                        nested(
                            "OperatorInt",
                            vec![
                                param(1, "Count", None),
                                param(0, "OperatorAdd", None),
                                param(0, "Num1", None),
                            ],
                        ),
                    ],
                ),
            ],
        ),
        eca(
            2,
            "ForLoopVar",
            vec![
                param(1, "Count", None),
                param(3, "1", None),
                param(3, "2", None),
                wrapped(
                    2,
                    "DisplayTextToPlayer",
                    vec![param(0, "PlayerOne", None), param(3, "loop", None)],
                ),
            ],
        ),
    ];
    let wtg = wtg_with_variables(
        &[variable("Count", "integer", Some("5"))],
        &[trigger("Work", true, &ecas)],
    );
    (wtg, empty_wct(1))
}

/// The compiled-script equivalent of that trigger, in the shape the editor
/// writes: the conditional action as an `if`, the numeric loop as a `loop`
/// over the `Blizzard.j` index globals, and the loop over the declared
/// integer as a `loop` over the variable itself.
const BRANCH_HAND_WRITTEN: &str = "globals
    integer udg_Count
    trigger gg_trg_Work
endglobals

function InitGlobals takes nothing returns nothing
    set udg_Count = 5
endfunction

function Trig_Work_Func001C takes nothing returns boolean
    return (udg_Count == 1)
endfunction

function Trig_Work_Actions takes nothing returns nothing
    if (Trig_Work_Func001C()) then
        call DisplayTextToPlayer(Player(0), \"yes\")
    else
        call DisplayTextToPlayer(Player(0), \"no\")
    endif
    set bj_forLoopAIndex = 1
    set bj_forLoopAIndexEnd = 3
    loop
        exitwhen bj_forLoopAIndex > bj_forLoopAIndexEnd
        set udg_Count = (udg_Count + 1)
        set bj_forLoopAIndex = bj_forLoopAIndex + 1
    endloop
    set udg_Count = 1
    loop
        exitwhen udg_Count > 2
        call DisplayTextToPlayer(Player(0), \"loop\")
        set udg_Count = udg_Count + 1
    endloop
endfunction

function InitTrig_Work takes nothing returns nothing
    set gg_trg_Work = CreateTrigger()
    call TriggerRegisterTimerEventSingle(gg_trg_Work, 0.5)
    call TriggerAddAction(gg_trg_Work, function Trig_Work_Actions)
endfunction

function InitCustomTriggers takes nothing returns nothing
    call InitTrig_Work()
endfunction

function RunInitializationTriggers takes nothing returns nothing
endfunction
";

/// The forms the editor expands into control flow must desugar to the script
/// the editor compiles for the same graph, and both must run the same way in
/// the VM: the same native calls in the same order, and the same globals
/// afterwards.
#[test]
fn the_branch_and_loop_forms_desugar_to_the_editor_script_and_run_the_same() {
    let catalog = Catalog::parse(
        "synthetic-TriggerData.txt",
        "synthetic",
        "fixture",
        BRANCH_TRIGGER_DATA,
    )
    .unwrap();
    let common_text = PRELUDE.as_bytes();
    let (wtg_bytes, wct_bytes) = branch_wtg();
    let lowered = compile_editor_triggers(
        identity(),
        ScriptAsset {
            label: "common.j",
            bytes: common_text,
        },
        ScriptAsset {
            label: "Blizzard.j",
            bytes: BRANCH_BLIZZARD,
        },
        &wtg_bytes,
        &wct_bytes,
        &catalog,
    )
    .unwrap();
    let hand = MapScripts::compile(
        identity(),
        ScriptAsset {
            label: "common.j",
            bytes: common_text,
        },
        ScriptAsset {
            label: "Blizzard.j",
            bytes: BRANCH_BLIZZARD,
        },
        ScriptAsset {
            label: "war3map.j",
            bytes: BRANCH_HAND_WRITTEN.as_bytes(),
        },
        None,
    )
    .unwrap();
    // The desugar writes the editor's compiled script, not a paraphrase of it.
    assert_eq!(
        lowered.source(LOWERED_LABEL),
        Some(BRANCH_HAND_WRITTEN),
        "the desugared trigger graph must compile to the editor's script"
    );
    let globals = ["udg_Count", "bj_forLoopAIndex", "bj_forLoopAIndexEnd"];
    let (lowered_trace, lowered_globals) = run(&lowered, "Trig_Work_Actions", &globals);
    let (hand_trace, hand_globals) = run(&hand, "Trig_Work_Actions", &globals);
    assert_eq!(lowered_trace, hand_trace);
    assert_eq!(lowered_globals, hand_globals);
    // The branch takes the `else` arm (`udg_Count` is 5, not 1), the numeric
    // loop runs three times and the loop over the declared integer twice.
    assert_eq!(
        lowered_globals,
        vec![
            ("udg_Count".to_string(), Value::Int(3)),
            ("bj_forLoopAIndex".to_string(), Value::Int(4)),
            ("bj_forLoopAIndexEnd".to_string(), Value::Int(3)),
        ]
    );
    assert_eq!(
        lowered_trace,
        vec![
            "CreateTrigger()",
            "TriggerRegisterTimerEventSingle(handle, 0.5)",
            "TriggerAddAction(handle, code Trig_Work_Actions)",
            "Player(0)",
            "DisplayTextToPlayer(null, \"no\")",
            "Player(0)",
            "DisplayTextToPlayer(null, \"loop\")",
            "Player(0)",
            "DisplayTextToPlayer(null, \"loop\")",
        ]
    );
}

// ----- version 7 multi-action and compound-condition forms ----------------

const V7_TRIGGER_DATA: &str = "\
[TriggerTypes]
boolean=0,1,1,WESTRING_boolean
integer=0,1,1,WESTRING_integer
string=0,1,1,WESTRING_string
group=0,1,1,WESTRING_group
unit=0,1,1,WESTRING_unit
[TriggerTypeDefaults]
boolean=false,WESTRING_FALSE
integer=0
group=null
[TriggerParams]
RealHalf=0,real,0.5,WESTRING_HALF
Num1=0,integer,1,WESTRING_ONE
PlayerOne=0,player,Player(0),WESTRING_P1
OperatorAdd=0,ArithmeticOperator,\"+\",WESTRING_ADD
OperatorEqual=0,ComparisonOperator,\"==\",WESTRING_EQ
[TriggerEvents]
TriggerRegisterTimerEventSingle=0,real
[TriggerConditions]
OperatorCompareInteger=0,integer,ComparisonOperator,integer
AndMultiple=1,nothing
OrMultiple=1,nothing
[TriggerActions]
DisplayTextToPlayer=0,player,string
SetVariable=0,AnyGlobal,Null
IfThenElseMultiple=1,nothing
ForLoopAMultiple=1,integer,integer
ForGroup=0,group,code
_ForGroup_ScriptName=ForGroupBJ
ForGroupMultiple=1,group
KillUnit=0,unit
[TriggerCalls]
OperatorInt=0,1,integer,integer,ArithmeticOperator,integer
GetEnumUnit=0,0,unit
";

const V7_PRELUDE: &str = "type trigger extends handle
type triggeraction extends handle
type triggercondition extends handle
type event extends handle
type player extends handle
type unit extends handle
type group extends handle
type boolexpr extends handle
type conditionfunc extends boolexpr
native CreateTrigger takes nothing returns trigger
native TriggerAddAction takes trigger t, code c returns triggeraction
native TriggerAddCondition takes trigger t, boolexpr c returns triggercondition
native Condition takes code c returns conditionfunc
native TriggerRegisterTimerEventSingle takes trigger t, real r returns event
native DisplayTextToPlayer takes player p, string s returns nothing
native Player takes integer n returns player
native KillUnit takes unit u returns nothing
native GetEnumUnit takes nothing returns unit
native ForGroupBJ takes group g, code callback returns nothing
";

const V7_BLIZZARD: &[u8] = b"globals
integer bj_forLoopAIndex
integer bj_forLoopAIndexEnd
endglobals
";

fn param_v7(kind: u32, value: &str, sub: Option<Vec<u8>>) -> Vec<u8> {
    let mut v = Vec::new();
    u(&mut v, kind);
    s(&mut v, value);
    u(&mut v, sub.is_some() as u32);
    if let Some(sub) = sub {
        v.extend_from_slice(&sub);
    }
    u(&mut v, 0);
    v
}

fn var_v7(name: &str, ty: &str, initial: Option<&str>) -> Vec<u8> {
    let mut v = Vec::new();
    s(&mut v, name);
    s(&mut v, ty);
    u(&mut v, 1);
    u(&mut v, 0);
    u(&mut v, 1);
    u(&mut v, initial.is_some() as u32);
    s(&mut v, initial.unwrap_or(""));
    v
}

fn eca_v7(
    kind: u32,
    group: Option<u32>,
    name: &str,
    params: Vec<Vec<u8>>,
    children: Vec<Vec<u8>>,
) -> Vec<u8> {
    let mut v = Vec::new();
    u(&mut v, kind);
    if let Some(g) = group {
        u(&mut v, g);
    }
    s(&mut v, name);
    u(&mut v, 1);
    for p in params {
        v.extend_from_slice(&p);
    }
    u(&mut v, 0);
    u(&mut v, children.len() as u32);
    for c in children {
        v.extend_from_slice(&c);
    }
    v
}

fn cmp_v7(var_name: &str, rhs: &str) -> Vec<Vec<u8>> {
    vec![
        param_v7(1, var_name, None),
        param_v7(0, "OperatorEqual", None),
        param_v7(3, rhs, None),
    ]
}

fn say_v7(msg: &str) -> Vec<Vec<u8>> {
    vec![param_v7(0, "PlayerOne", None), param_v7(3, msg, None)]
}

fn v7_multiple_wtg() -> Vec<u8> {
    let ecas = vec![
        eca_v7(
            0,
            None,
            "TriggerRegisterTimerEventSingle",
            vec![param_v7(0, "RealHalf", None)],
            vec![],
        ),
        // Top-level AndMultiple containing an OrMultiple (exercises compound conditions).
        eca_v7(
            1,
            None,
            "AndMultiple",
            vec![],
            vec![
                eca_v7(
                    1,
                    Some(0),
                    "OperatorCompareInteger",
                    cmp_v7("Count", "5"),
                    vec![],
                ),
                eca_v7(
                    1,
                    Some(0),
                    "OrMultiple",
                    vec![],
                    vec![
                        eca_v7(
                            1,
                            Some(0),
                            "OperatorCompareInteger",
                            cmp_v7("Flag", "0"),
                            vec![],
                        ),
                        eca_v7(
                            1,
                            Some(0),
                            "OperatorCompareInteger",
                            cmp_v7("Flag", "1"),
                            vec![],
                        ),
                    ],
                ),
            ],
        ),
        // IfThenElseMultiple checking Flag == 1 (else branch runs when Flag == 0).
        eca_v7(
            2,
            None,
            "IfThenElseMultiple",
            vec![],
            vec![
                eca_v7(
                    1,
                    Some(0),
                    "OperatorCompareInteger",
                    cmp_v7("Flag", "1"),
                    vec![],
                ),
                eca_v7(2, Some(1), "DisplayTextToPlayer", say_v7("then"), vec![]),
                eca_v7(2, Some(2), "DisplayTextToPlayer", say_v7("else"), vec![]),
            ],
        ),
        // ForLoopAMultiple incrementing Count 3 times (5 -> 8).
        eca_v7(
            2,
            None,
            "ForLoopAMultiple",
            vec![param_v7(3, "1", None), param_v7(3, "3", None)],
            vec![eca_v7(
                2,
                Some(0),
                "SetVariable",
                vec![
                    param_v7(1, "Count", None),
                    nested(
                        "OperatorInt",
                        vec![
                            param_v7(1, "Count", None),
                            param_v7(0, "OperatorAdd", None),
                            param_v7(0, "Num1", None),
                        ],
                    ),
                ],
                vec![],
            )],
        ),
        // ForGroupMultiple emitting callback wrapper before ForGroupBJ call.
        eca_v7(
            2,
            None,
            "ForGroupMultiple",
            vec![param_v7(1, "Targets", None)],
            vec![eca_v7(
                2,
                Some(0),
                "KillUnit",
                vec![nested("GetEnumUnit", vec![])],
                vec![],
            )],
        ),
    ];

    let vars = [
        var_v7("Count", "integer", Some("5")),
        var_v7("Flag", "integer", Some("0")),
        var_v7("Targets", "group", None),
    ];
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
    for var in &vars {
        v.extend_from_slice(var);
    }
    u(&mut v, 1); // trigger count
    s(&mut v, "Multi");
    s(&mut v, "");
    u(&mut v, 0); // is_comment
    u(&mut v, 0); // id
    u(&mut v, 1); // enabled
    u(&mut v, 0); // custom
    u(&mut v, 0); // initially_off
    u(&mut v, 0); // run_on_init
    u(&mut v, 1); // parent_id
    u(&mut v, ecas.len() as u32);
    for e in &ecas {
        v.extend_from_slice(e);
    }
    v
}

const V7_HAND_WRITTEN: &str = "globals
    integer udg_Count
    integer udg_Flag
    group udg_Targets
    trigger gg_trg_Multi
endglobals

function InitGlobals takes nothing returns nothing
    set udg_Count = 5
    set udg_Flag = 0
    set udg_Targets = null
endfunction

function Trig_Multi_Func001002C takes nothing returns boolean
    if ((udg_Flag == 0)) then
        return true
    endif
    if ((udg_Flag == 1)) then
        return true
    endif
    return false
endfunction

function Trig_Multi_Func001C takes nothing returns boolean
    if (not (udg_Count == 5)) then
        return false
    endif
    if (not Trig_Multi_Func001002C()) then
        return false
    endif
    return true
endfunction

function Trig_Multi_Conditions takes nothing returns boolean
    if (not Trig_Multi_Func001C()) then
        return false
    endif
    return true
endfunction

function Trig_Multi_Func002C takes nothing returns boolean
    if (not (udg_Flag == 1)) then
        return false
    endif
    return true
endfunction

function Trig_Multi_Func002A takes nothing returns nothing
    call KillUnit(GetEnumUnit())
endfunction

function Trig_Multi_Actions takes nothing returns nothing
    if (Trig_Multi_Func002C()) then
        call DisplayTextToPlayer(Player(0), \"then\")
    else
        call DisplayTextToPlayer(Player(0), \"else\")
    endif
    set bj_forLoopAIndex = 1
    set bj_forLoopAIndexEnd = 3
    loop
        exitwhen bj_forLoopAIndex > bj_forLoopAIndexEnd
        set udg_Count = (udg_Count + 1)
        set bj_forLoopAIndex = bj_forLoopAIndex + 1
    endloop
    call ForGroupBJ(udg_Targets, function Trig_Multi_Func002A)
endfunction

function InitTrig_Multi takes nothing returns nothing
    set gg_trg_Multi = CreateTrigger()
    call TriggerRegisterTimerEventSingle(gg_trg_Multi, 0.5)
    call TriggerAddCondition(gg_trg_Multi, Condition(function Trig_Multi_Conditions))
    call TriggerAddAction(gg_trg_Multi, function Trig_Multi_Actions)
endfunction

function InitCustomTriggers takes nothing returns nothing
    call InitTrig_Multi()
endfunction

function RunInitializationTriggers takes nothing returns nothing
endfunction
";

#[test]
fn lowered_v7_multiple_constructs_match_hand_written_script_in_vm() {
    let catalog = Catalog::parse(
        "synthetic-TriggerData.txt",
        "synthetic",
        "fixture",
        V7_TRIGGER_DATA,
    )
    .unwrap();
    let wtg_bytes = v7_multiple_wtg();
    let wct_bytes = empty_wct(1);

    let lowered = compile_editor_triggers(
        identity(),
        ScriptAsset {
            label: "common.j",
            bytes: V7_PRELUDE.as_bytes(),
        },
        ScriptAsset {
            label: "Blizzard.j",
            bytes: V7_BLIZZARD,
        },
        &wtg_bytes,
        &wct_bytes,
        &catalog,
    )
    .unwrap();
    let hand = MapScripts::compile(
        identity(),
        ScriptAsset {
            label: "common.j",
            bytes: V7_PRELUDE.as_bytes(),
        },
        ScriptAsset {
            label: "Blizzard.j",
            bytes: V7_BLIZZARD,
        },
        ScriptAsset {
            label: "war3map.j",
            bytes: V7_HAND_WRITTEN.as_bytes(),
        },
        None,
    )
    .unwrap();

    let globals = [
        "udg_Count",
        "udg_Flag",
        "bj_forLoopAIndex",
        "bj_forLoopAIndexEnd",
    ];
    let (lowered_trace, lowered_globals) = run(&lowered, "Trig_Multi_Actions", &globals);
    let (hand_trace, hand_globals) = run(&hand, "Trig_Multi_Actions", &globals);
    assert_eq!(lowered_trace, hand_trace);
    assert_eq!(lowered_globals, hand_globals);
    assert_eq!(
        lowered_globals,
        vec![
            ("udg_Count".to_string(), Value::Int(8)),
            ("udg_Flag".to_string(), Value::Int(0)),
            ("bj_forLoopAIndex".to_string(), Value::Int(4)),
            ("bj_forLoopAIndexEnd".to_string(), Value::Int(3)),
        ]
    );
    assert!(
        lowered_trace
            .iter()
            .any(|line| line.contains("ForGroupBJ(null, code Trig_Multi_Func002A)")),
        "{lowered_trace:?}"
    );
    assert!(
        lowered_trace
            .iter()
            .any(|line| line == "DisplayTextToPlayer(null, \"else\")"),
        "{lowered_trace:?}"
    );

    // Also run the lowered compound condition function and the ForGroup callback directly.
    let (cond_lowered, _) = run(&lowered, "Trig_Multi_Conditions", &globals);
    let (cond_hand, _) = run(&hand, "Trig_Multi_Conditions", &globals);
    assert_eq!(cond_lowered, cond_hand);
    let mut vm_lowered = lowered.vm(Recorder {
        names: lowered
            .program()
            .functions()
            .iter()
            .map(|f| f.name.clone())
            .collect(),
        trace: Vec::new(),
        next_handle: 0,
    });
    vm_lowered.init_globals().unwrap();
    vm_lowered.call("InitGlobals", &[]).unwrap();
    assert_eq!(
        vm_lowered.call("Trig_Multi_Conditions", &[]).unwrap(),
        Value::Bool(true)
    );
    vm_lowered.call("Trig_Multi_Func002A", &[]).unwrap();
    assert_eq!(
        vm_lowered.host().inner.trace,
        vec!["GetEnumUnit()", "KillUnit(null)"]
    );

    // Compile through `compile_editor_map_scripts`; invalid `war3map.j` proves it is never read.
    let map_bytes = editor_fixture::build_synthetic_map(
        "synthetic-v7",
        &[
            ("war3map.wtg", &wtg_bytes),
            ("war3map.wct", &wct_bytes),
            ("war3map.j", b"this is not jass (("),
        ],
    );
    let map = pcx_map::Map::parse(&map_bytes).unwrap();
    let from_map = pcx_play::editor_triggers::compile_editor_map_scripts(
        &map,
        "synthetic-v7.w3x",
        identity(),
        ScriptAsset {
            label: "common.j",
            bytes: V7_PRELUDE.as_bytes(),
        },
        ScriptAsset {
            label: "Blizzard.j",
            bytes: V7_BLIZZARD,
        },
        &catalog,
        pcx_mpq::checked::ReadBudget {
            max_archive_bytes: 1 << 20,
            max_archive_table_bytes: 1 << 16,
            max_raw_packed_bytes: 1 << 16,
            max_decoded_bytes: 1 << 16,
        },
    )
    .unwrap();
    assert_eq!(
        run(&from_map, "Trig_Multi_Actions", &globals),
        (lowered_trace, lowered_globals)
    );
}

#[test]
fn compile_editor_triggers_refuses_truncated_bad_magic_and_unsupported_wtg_versions() {
    let catalog = Catalog::parse(
        "synthetic-TriggerData.txt",
        "synthetic",
        "fixture",
        V7_TRIGGER_DATA,
    )
    .unwrap();
    let wct_bytes = empty_wct(0);
    for (bytes, expected) in [
        (b"WTG!".as_slice(), "truncated header"),
        (b"BAD!\x04\x00\x00\x00".as_slice(), "bad magic"),
        (
            b"WTG!\x06\x00\x00\x00".as_slice(),
            "unsupported war3map.wtg version 6",
        ),
        (
            b"WTG!\x08\x00\x00\x00".as_slice(),
            "unsupported war3map.wtg version 8",
        ),
    ] {
        let err = compile_editor_triggers(
            identity(),
            ScriptAsset {
                label: "common.j",
                bytes: V7_PRELUDE.as_bytes(),
            },
            ScriptAsset {
                label: "Blizzard.j",
                bytes: V7_BLIZZARD,
            },
            bytes,
            &wct_bytes,
            &catalog,
        )
        .err()
        .expect("expected refusal")
        .to_string();
        assert!(err.contains(expected), "got: {err}");
    }
}
