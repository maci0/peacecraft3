use super::{bound, common, host, id};
use crate::playercolor_host::{FilterBudget, ObjectHost};
use pcx_script::{HandleId, Host, Value};
use std::sync::Arc;
fn player(h: &mut ObjectHost, number: i32) -> Value {
    h.native("Player", &[Value::Int(number)]).unwrap()
}
fn force(h: &mut ObjectHost) -> Value {
    h.native("CreateForce", &[]).unwrap()
}
fn add(h: &mut ObjectHost, f: &Value, p: &Value) {
    h.native("ForceAddPlayer", &[f.clone(), p.clone()]).unwrap();
}
fn enumerate(h: &mut ObjectHost, f: &Value) -> Result<Value, String> {
    h.native("ForceEnumPlayers", &[f.clone(), Value::Null])
}
#[test]
fn owned_vm_null_replacement_uses_only_explicit_players_and_preserves_other_forces() {
    let map = "globals\nplayer A = Player(0)\nplayer B = Player(1)\nplayer C = Player(2)\nforce F = null\nforce Same = null\nforce G = null\nfilterfunc P = null\ninteger hits = 0\nendglobals\nfunction pred takes nothing returns boolean\nset hits = hits + 1\nreturn true\nendfunction\nfunction setup takes nothing returns nothing\nset F = CreateForce()\nset Same = F\nset G = CreateForce()\ncall ForceAddPlayer(F,A)\ncall ForceAddPlayer(F,C)\ncall ForceAddPlayer(G,C)\nset P = Filter(function pred)\nendfunction\nfunction enumerate takes force f returns nothing\ncall ForceEnumPlayers(f,null)\nendfunction\n";
    let h = host(&common(), map, 32, true)
        .with_forces(bound(2, 3))
        .unwrap()
        .with_filters(FilterBudget { max_records: 1 })
        .unwrap();
    let ctx = Arc::clone(h.player_context().unwrap());
    let mut vm = h.into_vm();
    vm.init_globals().unwrap();
    vm.call("setup", &[]).unwrap();
    let (a, b, c, f, same, g, p) = (
        vm.global("A"),
        vm.global("B"),
        vm.global("C"),
        vm.global("F"),
        vm.global("Same"),
        vm.global("G"),
        vm.global("P"),
    );
    let handles = vm.host().inner().handles();
    vm.host()
        .admit_startup_force_players(&ctx, &[id(&b), id(&a)])
        .unwrap();
    for _ in 0..2 {
        vm.call("enumerate", std::slice::from_ref(&same)).unwrap();
    }
    assert_eq!(vm.host().force_members(id(&f)).unwrap(), &[id(&b), id(&a)]);
    assert_eq!(vm.host().force_members(id(&g)).unwrap(), &[id(&c)]);
    assert!(
        vm.host()
            .native("ForceEnumPlayers", &[f.clone(), p])
            .unwrap_err()
            .contains("unsupported")
    );
    assert_eq!(vm.global("hits"), Value::Int(0));
    assert!(
        vm.host()
            .admit_startup_force_players(&ctx, &[id(&a), id(&a)])
            .is_err()
    );
    enumerate(vm.host(), &f).unwrap();
    assert_eq!(vm.host().force_members(id(&f)).unwrap(), &[id(&b), id(&a)]);
    assert_eq!(vm.host().inner().handles(), handles);
    assert!(
        vm.host()
            .player_settings(id(&a))
            .unwrap()
            .controller
            .is_none()
    );
}
#[test]
fn aggregate_budget_is_checked_for_final_replacement_and_empty_is_not_invalidated() {
    let mut h = host(&common(), "// map", 16, true)
        .with_forces(bound(2, 3))
        .unwrap();
    let (a, b, c) = (player(&mut h, 0), player(&mut h, 1), player(&mut h, 2));
    let (f, g) = (force(&mut h), force(&mut h));
    add(&mut h, &f, &a);
    add(&mut h, &g, &a);
    add(&mut h, &g, &c);
    let ctx = h.player_context().unwrap().clone();
    h.admit_startup_force_players(&ctx, &[id(&b), id(&c)])
        .unwrap();
    assert!(
        enumerate(&mut h, &f)
            .unwrap_err()
            .contains("force memberships")
    );
    assert_eq!(h.force_members(id(&f)).unwrap(), &[id(&a)]);
    assert_eq!(h.force_members(id(&g)).unwrap(), &[id(&a), id(&c)]);
    h.admit_startup_force_players(&ctx, &[]).unwrap();
    enumerate(&mut h, &f).unwrap();
    assert!(h.force_members(id(&f)).unwrap().is_empty());
    add(&mut h, &f, &b);
    assert!(h.native("ForceAddPlayer", &[f.clone(), c.clone()]).is_err());
    h.admit_startup_force_players(&ctx, &[id(&c)]).unwrap();
    enumerate(&mut h, &f).unwrap();
    assert_eq!(h.force_members(id(&f)).unwrap(), &[id(&c)]);
    h.invalidate_force_enumeration();
    assert!(enumerate(&mut h, &f).unwrap_err().contains("unsupported"));
    assert_eq!(h.force_members(id(&f)).unwrap(), &[id(&c)]);
    let mut zero = host(&common(), "// map", 8, true)
        .with_forces(bound(1, 0))
        .unwrap();
    let f = force(&mut zero);
    let ctx = zero.player_context().unwrap().clone();
    zero.admit_startup_force_players(&ctx, &[]).unwrap();
    enumerate(&mut zero, &f).unwrap();
    assert!(zero.force_members(id(&f)).unwrap().is_empty());
}
#[test]
fn controller_writes_invalidate_only_after_acceptance_and_fresh_input_recovers() {
    let mut h = host(&common(), "// map", 16, true)
        .with_forces(bound(1, 2))
        .unwrap();
    let a = player(&mut h, 0);
    let f = force(&mut h);
    let timer = h.native("CreateTimer", &[]).unwrap();
    let ctx = h.player_context().unwrap().clone();
    h.admit_startup_force_players(&ctx, &[id(&a)]).unwrap();
    assert!(
        h.native("SetPlayerController", &[a.clone(), timer])
            .is_err()
    );
    enumerate(&mut h, &f).unwrap();
    let control = h.native("ConvertMapControl", &[Value::Int(91)]).unwrap();
    h.native("SetPlayerController", &[a.clone(), control])
        .unwrap();
    assert!(enumerate(&mut h, &f).unwrap_err().contains("unsupported"));
    assert_eq!(h.force_members(id(&f)).unwrap(), &[id(&a)]);
    h.admit_startup_force_players(&ctx, &[]).unwrap();
    enumerate(&mut h, &f).unwrap();
    assert!(h.force_members(id(&f)).unwrap().is_empty());
}
#[test]
fn context_contract_and_identity_refusals_preserve_admitted_input_and_destination() {
    use super::super::{budget, context, enums, slots_rule};
    let c = common();
    let ctx = context(301, &c, "// map", "synthetic:force-enumeration");
    let mut inner = enums(&ctx, 32);
    let reserved = inner.reserve_identity("player").unwrap();
    let mut h = ObjectHost::checked(inner)
        .unwrap()
        .with_players(ctx.clone(), slots_rule(301, -3, 9), budget())
        .unwrap()
        .with_forces(bound(1, 1))
        .unwrap();
    let a = player(&mut h, 0);
    let b = player(&mut h, 1);
    let f = force(&mut h);
    let timer = h.native("CreateTimer", &[]).unwrap();
    h.admit_startup_force_players(&ctx, &[id(&a)]).unwrap();
    let other = context(301, &c, "// map", "synthetic:force-enumeration");
    assert!(h.admit_startup_force_players(&other, &[id(&b)]).is_err());
    let unknown = HandleId::new(std::num::NonZeroU64::new(u64::MAX).unwrap());
    for ids in [
        vec![id(&a), id(&b)],
        vec![reserved],
        vec![unknown],
        vec![id(&timer)],
    ] {
        assert!(h.admit_startup_force_players(&ctx, &ids).is_err());
    }
    enumerate(&mut h, &f).unwrap();
    let handles = h.inner().handles();
    // Native `ForceEnumPlayers` (`0x490851`) treats a null force as a no-op.
    assert_eq!(
        h.native("ForceEnumPlayers", &[Value::Null, Value::Null])
            .unwrap(),
        Value::Null
    );
    assert_eq!(h.force_members(id(&f)).unwrap(), &[id(&a)]);
    assert_eq!(h.inner().handles(), handles);
    for args in [
        vec![],
        vec![f.clone()],
        vec![timer, Value::Null],
        vec![Value::Handle(unknown), Value::Null],
        vec![f.clone(), Value::Int(0)],
    ] {
        assert!(h.native("ForceEnumPlayers", &args).is_err());
        assert_eq!(h.force_members(id(&f)).unwrap(), &[id(&a)]);
        assert_eq!(h.inner().handles(), handles);
    }
    let declaration = "native ForceEnumPlayers takes force f, boolexpr b returns nothing";
    for c in [
        c.replace(declaration, ""),
        c.replace(declaration, &format!("constant {declaration}")),
        c.replace(
            "ForceEnumPlayers takes force f, boolexpr b",
            "ForceEnumPlayers takes force f, integer b",
        ),
        c.replace(
            "ForceEnumPlayers takes force f, boolexpr b returns nothing",
            "ForceEnumPlayers takes force f, boolexpr b returns boolean",
        ),
    ] {
        let mut h = host(&c, "// map", 8, true)
            .with_forces(bound(1, 1))
            .unwrap();
        let ctx = h.player_context().unwrap().clone();
        assert!(h.admit_startup_force_players(&ctx, &[]).is_err());
    }
    for map in [
        format!("{declaration}\n"),
        "type boolexpr extends agent\n".into(),
        "function ForceEnumPlayers takes force f, boolexpr b returns nothing\nendfunction\n".into(),
    ] {
        let mut h = host(&c, &map, 8, true).with_forces(bound(1, 1)).unwrap();
        let ctx = h.player_context().unwrap().clone();
        assert!(h.admit_startup_force_players(&ctx, &[]).is_err());
    }
    let moved = c.replace(declaration, "");
    let mut h = host(&moved, declaration, 8, true)
        .with_forces(bound(1, 1))
        .unwrap();
    let ctx = h.player_context().unwrap().clone();
    assert!(h.admit_startup_force_players(&ctx, &[]).is_err());
    let mut h = host(&c, "// map", 8, true);
    let ctx = h.player_context().unwrap().clone();
    assert!(h.admit_startup_force_players(&ctx, &[]).is_err());
}

#[test]
fn force_enum_counted_allies_enemies_and_filter_player_match_native_semantics() {
    let c = format!(
        "{}\n\
type alliancetype extends handle\n\
constant native ConvertAllianceType takes integer i returns alliancetype\n\
native SetPlayerAlliance takes player sourcePlayer, player otherPlayer, alliancetype whichAllianceSetting, boolean value returns nothing\n\
constant native GetFilterPlayer takes nothing returns player\n\
native ForceEnumPlayersCounted takes force f, boolexpr filter, integer countLimit returns nothing\n\
native ForceEnumAllies takes force f, player whichPlayer, boolexpr filter returns nothing\n\
native ForceEnumEnemies takes force f, player whichPlayer, boolexpr filter returns nothing\n\
globals\n\
constant alliancetype PASSIVE = ConvertAllianceType(0)\n\
constant mapcontrol CTRL_ACTIVE = ConvertMapControl(93)\n\
endglobals\n",
        common()
    );
    let map = r#"
globals
player P0 = Player(0)
player P1 = Player(1)
player P2 = Player(2)
player P3 = Player(3)
force F = null
integer seen = 0
integer outer_before = -1
integer outer_after = -1
boolean skip_p0 = false
endglobals
function accept_all takes nothing returns boolean
    local player fp = GetFilterPlayer()
    if fp != null then
        set seen = seen + 1
    endif
    return true
endfunction
function filter_out_p0 takes nothing returns boolean
    local player fp = GetFilterPlayer()
    set seen = seen + 1
    if skip_p0 and fp == P0 then
        return false
    endif
    return true
endfunction
function nested_inner takes nothing returns boolean
    set seen = seen + 1
    return GetFilterPlayer() == P2
endfunction
function nested_outer takes nothing returns boolean
    local force inner = CreateForce()
    if GetFilterPlayer() == P1 then
        set outer_before = 1
        call ForceEnumPlayers(inner, Filter(function nested_inner))
        if GetFilterPlayer() == P1 then
            set outer_after = 1
        endif
    endif
    call DestroyForce(inner)
    return GetFilterPlayer() != P0
endfunction
function run_counted takes integer n returns nothing
    set seen = 0
    call ForceAddPlayer(F, P3)
    call ForceEnumPlayersCounted(F, Filter(function filter_out_p0), n)
endfunction
function run_allies takes boolean use_filter returns nothing
    set seen = 0
    if use_filter then
        call ForceEnumAllies(F, P0, Filter(function accept_all))
    else
        call ForceEnumAllies(F, P0, null)
    endif
endfunction
function run_enemies takes boolean use_filter returns nothing
    set seen = 0
    if use_filter then
        call ForceEnumEnemies(F, P0, Filter(function accept_all))
    else
        call ForceEnumEnemies(F, P0, null)
    endif
endfunction
function setup takes nothing returns nothing
    set F = CreateForce()
endfunction
function run_nested takes nothing returns nothing
    set seen = 0
    call ForceEnumPlayers(F, Filter(function nested_outer))
endfunction
function run_null_guards takes nothing returns nothing
    call ForceAddPlayer(F, P3)
    call ForceEnumPlayersCounted(null, null, 1)
    call ForceEnumAllies(null, P0, null)
    call ForceEnumAllies(F, null, null)
    call ForceEnumEnemies(null, P0, null)
    call ForceEnumEnemies(F, null, null)
endfunction
"#;
    let rules = crate::player_alliance_rules::tests::fixture([91, 92], 93, 0).unwrap();
    let ctx = super::context(301, &c, map, "synthetic:force-enum-extended");
    let enums = crate::playercolor_host::EnumHost::checked_selected(
        ctx.scripts.shared_program(),
        &ctx.map_digest.label,
        &[
            "ConvertPlacement",
            "ConvertPlayerColor",
            "ConvertRacePref",
            "ConvertMapControl",
            "ConvertAllianceType",
        ],
        crate::playercolor_host::Limits {
            max_handles: 64,
            admission_steps: 2000,
            expression_depth: 16,
            expression_work: 2000,
        },
    )
    .unwrap();
    let mut h = ObjectHost::checked(enums)
        .unwrap()
        .with_players(
            Arc::clone(&ctx),
            super::slots_rule(301, -3, 9),
            super::budget(),
        )
        .unwrap()
        .with_forces(bound(8, 16))
        .unwrap()
        .with_filters(FilterBudget { max_records: 16 })
        .unwrap()
        .with_player_alliances(crate::playercolor_host::PlayerAllianceBudget { max_records: 8 })
        .unwrap();
    let (p0, p1, p2, p3) = (
        player(&mut h, 0),
        player(&mut h, 1),
        player(&mut h, 2),
        player(&mut h, 3),
    );
    let mut controls = Vec::new();
    for slot in 0..h.player_slots().unwrap() {
        // `Rules::allied` starts neutral<->active/neutral true and active<->active false.
        let code = if slot == 0 { 91 } else { 93 };
        let control = h.native("ConvertMapControl", &[Value::Int(code)]).unwrap();
        controls.push((i32::try_from(slot).unwrap(), id(&control)));
    }
    h.admit_startup_alliances(&ctx, rules, &controls).unwrap();
    h.admit_startup_force_players(&ctx, &[id(&p0), id(&p1), id(&p2), id(&p3)])
        .unwrap();
    let mut vm = h.into_vm();
    vm.init_globals().unwrap();
    vm.call("setup", &[]).unwrap();
    let f = id(&vm.global("F"));
    // Outside any force filter, GetFilterPlayer returns null.
    assert_eq!(
        vm.host().native("GetFilterPlayer", &[]).unwrap(),
        Value::Null
    );
    // Null force / null whichPlayer are no-ops and preserve F.
    vm.call("run_null_guards", &[]).unwrap();
    assert_eq!(vm.host().force_members(f).unwrap(), &[id(&p3)]);
    // countLimit == 0 clears F without calling filter (`0x501a7a`).
    vm.call("run_counted", &[Value::Int(0)]).unwrap();
    assert!(vm.host().force_members(f).unwrap().is_empty());
    assert_eq!(vm.global("seen"), Value::Int(0));
    // countLimit == 1 stops after first match.
    vm.call("run_counted", &[Value::Int(1)]).unwrap();
    assert_eq!(vm.host().force_members(f).unwrap(), &[id(&p0)]);
    assert_eq!(vm.global("seen"), Value::Int(1));
    // countLimit == -1 is unsigned u32::MAX (unlimited).
    vm.call("run_counted", &[Value::Int(-1)]).unwrap();
    assert_eq!(
        vm.host().force_members(f).unwrap(),
        &[id(&p0), id(&p1), id(&p2), id(&p3)]
    );
    assert_eq!(vm.global("seen"), Value::Int(4));
    // Override P2 -> P0 to NOT allied; P0, P1, P3 stay allied (active=1).
    let passive = vm
        .host()
        .native("ConvertAllianceType", &[Value::Int(0)])
        .unwrap();
    vm.host()
        .native(
            "SetPlayerAlliance",
            &[p2.clone(), p0.clone(), passive, Value::Bool(false)],
        )
        .unwrap();
    // ForceEnumAllies calls filter on ALL 4 candidates before alliance check (`0x501aaa`).
    vm.call("run_allies", &[Value::Bool(true)]).unwrap();
    assert_eq!(vm.global("seen"), Value::Int(4));
    assert_eq!(
        vm.host().force_members(f).unwrap(),
        &[id(&p0), id(&p1), id(&p3)]
    );
    // ForceEnumEnemies picks only P2, after running filter on all 4 candidates.
    vm.call("run_enemies", &[Value::Bool(true)]).unwrap();
    assert_eq!(vm.global("seen"), Value::Int(4));
    assert_eq!(vm.host().force_members(f).unwrap(), &[id(&p2)]);
    // Null filter path matches.
    vm.call("run_enemies", &[Value::Bool(false)]).unwrap();
    assert_eq!(vm.host().force_members(f).unwrap(), &[id(&p2)]);
    // Nested ForceEnumPlayers preserves outer GetFilterPlayer across inner call.
    vm.call("run_nested", &[]).unwrap();
    assert_eq!(vm.global("outer_before"), Value::Int(1));
    assert_eq!(vm.global("outer_after"), Value::Int(1));
    assert_eq!(
        vm.host().force_members(f).unwrap(),
        &[id(&p1), id(&p2), id(&p3)]
    );
    assert_eq!(
        vm.host().native("GetFilterPlayer", &[]).unwrap(),
        Value::Null
    );
}
