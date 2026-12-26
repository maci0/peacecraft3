use super::{COMMON, budget, context, enums, id, slots_rule};
use crate::playercolor_host::{ForceBudget, ObjectHost};
use pcx_script::{HandleId, Host, Value};
use std::sync::Arc;
const CREATE: &str = "native CreateForce takes nothing returns force";
const ADD: &str = "native ForceAddPlayer takes force f, player p returns nothing";
fn common() -> String {
    format!(
        "{COMMON}\ntype force extends agent\n{CREATE}\n{ADD}\nnative DestroyForce takes force f returns nothing\nnative ForceEnumPlayers takes force f, boolexpr b returns nothing\ntype boolexpr extends agent\ntype filterfunc extends boolexpr\nnative Filter takes code c returns filterfunc\n"
    )
}
fn host(c: &str, map: &str, handles: usize, players: bool) -> ObjectHost {
    let ctx = context(301, c, map, "synthetic:forces");
    let host = ObjectHost::checked(enums(&ctx, handles)).unwrap();
    if players {
        host.with_players(Arc::clone(&ctx), slots_rule(301, -3, 9), budget())
            .unwrap()
    } else {
        host
    }
}
fn bound(records: usize, members: usize) -> ForceBudget {
    ForceBudget {
        max_records: records,
        max_memberships: members,
    }
}
#[test]
fn owned_vm_keeps_distinct_forces_and_alias_memberships_without_callbacks() {
    let c = common();
    let map = "globals\nplayer A = Player(0)\nplayer Alias = Player(0)\nplayer B = Player(1)\nforce F = null\nforce Same = null\nforce G = null\ninteger hits = 0\nendglobals\nfunction pred takes nothing returns boolean\nset hits = hits + 1\nreturn true\nendfunction\nfunction setup takes nothing returns nothing\nset F = CreateForce()\nset Same = F\nset G = CreateForce()\ncall ForceAddPlayer(F,A)\ncall ForceAddPlayer(G,B)\ncall ForceAddPlayer(Same,Alias)\nendfunction\n";
    let host = host(&c, map, 16, true)
        .with_forces(bound(2, 2))
        .unwrap()
        .with_filters(crate::playercolor_host::FilterBudget { max_records: 1 })
        .unwrap();
    drop(c);
    let mut vm = host.into_vm();
    vm.init_globals().unwrap();
    vm.call("setup", &[]).unwrap();
    let f = vm.global("F");
    let same = vm.global("Same");
    let g = vm.global("G");
    let a = vm.global("A");
    let b = vm.global("B");
    assert_eq!(f, same);
    assert_ne!(f, g);
    assert_eq!(vm.host().force_members(id(&f)).unwrap(), &[id(&a)]);
    assert_eq!(vm.host().force_members(id(&g)).unwrap(), &[id(&b)]);
    let function = vm.program().function_id("pred").unwrap();
    let filter = vm
        .host()
        .native("Filter", &[Value::Code(function)])
        .unwrap();
    let timer = vm.host().native("CreateTimer", &[]).unwrap();
    for other in [&a, &b, &filter, &timer, &g] {
        assert_ne!(&f, other);
    }
    assert_eq!(vm.host().inner().kind(id(&f)).unwrap(), "force");
    let handles = vm.host().inner().handles();
    for args in [vec![f.clone(), b.clone()], vec![g.clone(), a.clone()]] {
        assert!(vm.host().native("ForceAddPlayer", &args).is_err());
    }
    assert_eq!(vm.host().force_members(id(&f)).unwrap(), &[id(&a)]);
    assert_eq!(vm.host().force_members(id(&g)).unwrap(), &[id(&b)]);
    assert_eq!(vm.host().inner().handles(), handles);
    assert_eq!(vm.global("hits"), Value::Int(0));
    assert!(
        vm.host()
            .native("ForceEnumPlayers", &[f.clone(), filter])
            .unwrap_err()
            .contains("unsupported")
    );
    assert_eq!(vm.host().force_members(id(&f)).unwrap(), &[id(&a)]);
}
#[test]
fn invalid_force_or_player_never_adopts_generic_objects_or_changes_membership() {
    let ctx = context(301, &common(), "// map", "synthetic:reserved-forces");
    let mut inner = enums(&ctx, 16);
    let reserved_force = Value::Handle(inner.reserve_identity("force").unwrap());
    let reserved_player = Value::Handle(inner.reserve_identity("player").unwrap());
    let mut h = ObjectHost::checked(inner)
        .unwrap()
        .with_players(ctx, slots_rule(301, -3, 9), budget())
        .unwrap()
        .with_forces(bound(2, 2))
        .unwrap();
    let a = h.native("Player", &[Value::Int(0)]).unwrap();
    let f = h.native("CreateForce", &[]).unwrap();
    let timer = h.native("CreateTimer", &[]).unwrap();
    let unknown = Value::Handle(HandleId::new(std::num::NonZeroU64::new(u64::MAX).unwrap()));
    h.native("ForceAddPlayer", &[f.clone(), a.clone()]).unwrap();
    let handles = h.inner().handles();
    for bad in [&reserved_force, &reserved_player, &timer, &unknown] {
        assert!(h.force_members(id(bad)).is_err());
    }
    for args in [
        vec![],
        vec![f.clone()],
        vec![Value::Null, a.clone()],
        vec![reserved_force, a.clone()],
        vec![unknown.clone(), a.clone()],
        vec![f.clone(), reserved_player],
        vec![f.clone(), timer],
        vec![f.clone(), unknown],
        vec![f.clone(), Value::Int(0)],
    ] {
        assert!(h.native("ForceAddPlayer", &args).is_err());
        assert_eq!(h.force_members(id(&f)).unwrap(), &[id(&a)]);
        assert_eq!(h.inner().handles(), handles);
    }
    assert!(h.native("CreateForce", &[Value::Null]).is_err());
    let g = h.native("CreateForce", &[]).unwrap();
    assert!(h.force_members(id(&g)).unwrap().is_empty());
    h.native("ForceAddPlayer", &[g.clone(), a.clone()]).unwrap();
    assert_eq!(h.force_members(id(&g)).unwrap(), &[id(&a)]);
}
#[test]
fn record_membership_and_shared_arena_limits_refuse_atomically() {
    for records in [0, 1] {
        let mut h = host(&common(), "// map", 8, true)
            .with_forces(bound(records, 0))
            .unwrap();
        if records == 1 {
            h.native("CreateForce", &[]).unwrap();
        }
        let handles = h.inner().handles();
        assert!(
            h.native("CreateForce", &[])
                .unwrap_err()
                .contains("force records")
        );
        assert_eq!(h.inner().handles(), handles);
    }
    let mut h = host(&common(), "// map", 4, true)
        .with_forces(bound(1, 0))
        .unwrap();
    let f = h.native("CreateForce", &[]).unwrap();
    let a = h.native("Player", &[Value::Int(0)]).unwrap();
    assert!(
        h.native("ForceAddPlayer", &[f.clone(), a])
            .unwrap_err()
            .contains("force memberships")
    );
    assert!(h.force_members(id(&f)).unwrap().is_empty());
    let mut h = host(&common(), "// map", 4, true)
        .with_forces(bound(2, 1))
        .unwrap();
    for _ in 0..3 {
        h.native("CreateTimer", &[]).unwrap();
    }
    let timer = h.native("CreateTimer", &[]).unwrap();
    assert!(
        h.native("CreateForce", &[])
            .unwrap_err()
            .contains("capacity")
    );
    h.native("DestroyTimer", &[timer]).unwrap();
    assert!(h.native("CreateForce", &[]).is_err());
    assert_eq!(h.inner().handles(), 4);
}
#[test]
fn admission_requires_players_and_loaded_contracts_and_ancestry_sources() {
    let c = common();
    assert!(
        host(&c, "// map", 8, false)
            .with_forces(bound(1, 1))
            .is_err()
    );
    let mut bare = host(&c, "// map", 8, true);
    assert!(
        bare.native("CreateForce", &[])
            .unwrap_err()
            .contains("unsupported")
    );
    for changed in [
        c.replace(CREATE, ""),
        c.replace(CREATE, &format!("constant {CREATE}")),
        c.replace(ADD, ""),
        c.replace(ADD, &format!("constant {ADD}")),
        c.replace("CreateForce takes nothing", "CreateForce takes integer i"),
        c.replace(
            "CreateForce takes nothing returns force",
            "CreateForce takes nothing returns player",
        ),
        c.replace(
            "ForceAddPlayer takes force f, player p",
            "ForceAddPlayer takes force f, integer p",
        ),
        c.replace(
            "ForceAddPlayer takes force f, player p returns nothing",
            "ForceAddPlayer takes force f, player p returns boolean",
        ),
        c.replace("force extends agent", "force extends handle"),
    ] {
        assert!(
            host(&changed, "// map", 8, true)
                .with_forces(bound(1, 1))
                .is_err()
        );
    }
    for map in [
        format!("{CREATE}\n"),
        format!("{ADD}\n"),
        "type force extends agent\n".to_string(),
        "function CreateForce takes nothing returns force\nreturn null\nendfunction\n".to_string(),
    ] {
        assert!(host(&c, &map, 8, true).with_forces(bound(1, 1)).is_err());
    }
    let moved = c.replace(ADD, "");
    assert!(host(&moved, ADD, 8, true).with_forces(bound(1, 1)).is_err());
    let extended = c.replace(
        "type force extends agent",
        "type extra extends agent\ntype force extends extra",
    );
    assert!(
        host(&extended, "// map", 8, true)
            .with_forces(bound(1, 1))
            .is_ok()
    );
    assert!(
        host(&c, "// map", 8, true)
            .with_forces(bound(1, 1))
            .unwrap()
            .with_forces(bound(1, 1))
            .is_err()
    );
    for budget in [bound(usize::MAX, 1), bound(1, usize::MAX)] {
        assert!(host(&c, "// map", 8, true).with_forces(budget).is_err());
    }
}

#[test]
fn force_remove_clear_and_destroy_release_memberships_and_revoke_identity() {
    let decls = format!(
        "{}\nnative ForceRemovePlayer takes force f, player p returns nothing\nnative ForceClear takes force f returns nothing\n",
        common()
    );
    let mut h = host(&decls, "// map", 16, true)
        .with_forces(bound(2, 2))
        .unwrap();
    let p0 = h.native("Player", &[Value::Int(0)]).unwrap();
    let p1 = h.native("Player", &[Value::Int(1)]).unwrap();
    let f = h.native("CreateForce", &[]).unwrap();
    let g = h.native("CreateForce", &[]).unwrap();
    h.native("ForceAddPlayer", &[f.clone(), p0.clone()])
        .unwrap();
    h.native("ForceAddPlayer", &[f.clone(), p1.clone()])
        .unwrap();
    assert_eq!(h.force_members(id(&f)).unwrap(), &[id(&p0), id(&p1)]);
    // Budget is now full (2/2); removing p0 frees a slot and preserves order.
    assert!(
        h.native("ForceAddPlayer", &[g.clone(), p0.clone()])
            .is_err()
    );
    h.native("ForceRemovePlayer", &[f.clone(), p0.clone()])
        .unwrap();
    assert_eq!(h.force_members(id(&f)).unwrap(), &[id(&p1)]);
    // Removing an absent player is a no-op; null force or null player is a no-op.
    h.native("ForceRemovePlayer", &[f.clone(), p0.clone()])
        .unwrap();
    h.native("ForceRemovePlayer", &[f.clone(), Value::Null])
        .unwrap();
    h.native("ForceRemovePlayer", &[Value::Null, p0.clone()])
        .unwrap();
    h.native("ForceClear", &[Value::Null]).unwrap();
    h.native("DestroyForce", &[Value::Null]).unwrap();
    // Released slot can be reused by another force.
    h.native("ForceAddPlayer", &[g.clone(), p0.clone()])
        .unwrap();
    assert_eq!(h.force_members(id(&g)).unwrap(), &[id(&p0)]);
    // ForceClear empties f and releases its slot.
    h.native("ForceClear", std::slice::from_ref(&f)).unwrap();
    assert!(h.force_members(id(&f)).unwrap().is_empty());
    h.native("ForceAddPlayer", &[g.clone(), p1.clone()])
        .unwrap();
    assert_eq!(h.force_members(id(&g)).unwrap(), &[id(&p0), id(&p1)]);
    // DestroyForce clears g's memberships, releases budget, and revokes g's identity.
    h.native("DestroyForce", std::slice::from_ref(&g)).unwrap();
    assert!(h.force_members(id(&g)).is_err());
    assert!(h.inner().kind(id(&g)).is_err());
    assert!(h.native("DestroyForce", std::slice::from_ref(&g)).is_err());
    assert!(h.native("ForceClear", std::slice::from_ref(&g)).is_err());
    assert!(
        h.native("ForceRemovePlayer", &[g.clone(), p0.clone()])
            .is_err()
    );
    assert!(
        h.native("ForceAddPlayer", &[g.clone(), p0.clone()])
            .is_err()
    );
    // Surviving force f can now claim both freed membership slots.
    h.native("ForceAddPlayer", &[f.clone(), p0.clone()])
        .unwrap();
    h.native("ForceAddPlayer", &[f.clone(), p1.clone()])
        .unwrap();
    assert_eq!(h.force_members(id(&f)).unwrap(), &[id(&p0), id(&p1)]);
}

#[path = "force_enumeration_tests.rs"]
mod enumeration;

const QUERY: &str = "constant native IsPlayerInForce takes player p, force f returns boolean\n";
#[test]
fn membership_query_reads_the_owned_force_without_allocating_or_inferring_participation() {
    let c = format!("{}{QUERY}", common());
    let map = "globals\nplayer A=Player(0)\nplayer Alias=Player(0)\nplayer B=Player(1)\nforce F=CreateForce()\nforce Empty=CreateForce()\nendglobals\nfunction add takes nothing returns boolean\ncall ForceAddPlayer(F,A)\nreturn IsPlayerInForce(Alias,F)\nendfunction\n";
    let h = host(&c, map, 16, true).with_forces(bound(2, 1)).unwrap();
    let mut vm = h.into_vm();
    vm.init_globals().unwrap();
    let a = vm.global("A");
    let b = vm.global("B");
    let f = vm.global("F");
    let empty = vm.global("Empty");
    assert_eq!(
        vm.host()
            .native("IsPlayerInForce", &[a.clone(), f.clone()])
            .unwrap(),
        Value::Bool(false)
    );
    assert_eq!(vm.call("add", &[]).unwrap(), Value::Bool(true));
    let handles = vm.host().inner().handles();
    for _ in 0..32 {
        assert_eq!(
            vm.host()
                .native("IsPlayerInForce", &[a.clone(), f.clone()])
                .unwrap(),
            Value::Bool(true)
        );
        assert_eq!(
            vm.host()
                .native("IsPlayerInForce", &[b.clone(), f.clone()])
                .unwrap(),
            Value::Bool(false)
        );
        assert_eq!(
            vm.host()
                .native("IsPlayerInForce", &[a.clone(), empty.clone()])
                .unwrap(),
            Value::Bool(false)
        );
    }
    vm.host().invalidate_force_enumeration();
    assert_eq!(
        vm.host()
            .native("IsPlayerInForce", &[a.clone(), f.clone()])
            .unwrap(),
        Value::Bool(true)
    );
    assert_eq!(vm.host().inner().handles(), handles);
    assert_eq!(vm.host().force_members(id(&f)).unwrap(), &[id(&a)]);
}
#[test]
fn membership_query_rejects_invalid_identities_without_adopting_or_mutating_them() {
    let c = format!("{}{QUERY}", common());
    let ctx = context(301, &c, "// map", "synthetic:force-query");
    let mut inner = enums(&ctx, 16);
    let reserved = inner.reserve_identity("force").unwrap();
    let reserved_player = inner.reserve_identity("player").unwrap();
    let mut h = ObjectHost::checked(inner)
        .unwrap()
        .with_players(ctx, slots_rule(301, -3, 9), budget())
        .unwrap()
        .with_forces(bound(1, 1))
        .unwrap();
    let player = h.native("Player", &[Value::Int(0)]).unwrap();
    let f = h.native("CreateForce", &[]).unwrap();
    h.native("ForceAddPlayer", &[f.clone(), player.clone()])
        .unwrap();
    let timer = h.native("CreateTimer", &[]).unwrap();
    let handles = h.inner().handles();
    let unknown = Value::Handle(HandleId::new(std::num::NonZeroU64::new(u64::MAX).unwrap()));
    for args in [
        vec![],
        vec![unknown.clone(), f.clone()],
        vec![player.clone(), unknown],
        vec![player.clone()],
        vec![Value::Null, f.clone()],
        vec![player.clone(), Value::Null],
        vec![timer.clone(), f.clone()],
        vec![player.clone(), timer],
        vec![f.clone(), player.clone()],
        vec![Value::Handle(reserved_player), f.clone()],
        vec![player.clone(), Value::Handle(reserved)],
    ] {
        assert!(h.native("IsPlayerInForce", &args).is_err());
    }
    assert_eq!(h.inner().handles(), handles);
    assert_eq!(h.force_members(id(&f)).unwrap(), &[id(&player)]);
}
#[test]
fn membership_query_requires_its_optional_exact_same_source_declaration() {
    let mut h = host(&common(), "// map", 16, true)
        .with_forces(bound(1, 1))
        .unwrap();
    assert!(
        h.native("IsPlayerInForce", &[Value::Null, Value::Null])
            .unwrap_err()
            .contains("unsupported")
    );
    for declaration in [
        QUERY.replace("boolean", "integer"),
        QUERY.replace("constant native IsPlayerInForce", "native IsPlayerInForce"),
        QUERY.replace("player p, force f", "force f, player p"),
    ] {
        assert!(
            host(&format!("{}{declaration}", common()), "// map", 16, true)
                .with_forces(bound(1, 1))
                .is_err()
        );
    }
    assert!(
        host(&common(), QUERY, 16, true)
            .with_forces(bound(1, 1))
            .is_err()
    );
}

const FOR_FORCE: &str = "native ForForce takes force f, code c returns nothing\nconstant native GetEnumPlayer takes nothing returns player\n";

#[test]
fn for_force_visits_members_in_insertion_order_and_exposes_enum_player() {
    let c = format!("{}{FOR_FORCE}", common());
    let map = "globals\nplayer A = Player(0)\nplayer B = Player(1)\nforce F = null\nforce E = null\nplayer last = null\ninteger hits = 0\nendglobals\nfunction visit takes nothing returns nothing\nset hits = hits + 1\nset last = GetEnumPlayer()\nendfunction\nfunction setup takes nothing returns nothing\nset F = CreateForce()\nset E = CreateForce()\ncall ForceAddPlayer(F,A)\ncall ForceAddPlayer(F,B)\nendfunction\nfunction run takes nothing returns nothing\ncall ForForce(F, function visit)\nendfunction\nfunction run_empty takes nothing returns nothing\ncall ForForce(E, function visit)\nendfunction\n";
    let host = host(&c, map, 16, true).with_forces(bound(2, 2)).unwrap();
    drop(c);
    let mut vm = host.into_vm();
    vm.init_globals().unwrap();
    vm.call("setup", &[]).unwrap();
    assert_eq!(vm.host().native("GetEnumPlayer", &[]).unwrap(), Value::Null);
    vm.call("run_empty", &[]).unwrap();
    assert_eq!(vm.global("hits"), Value::Int(0));
    vm.call("run", &[]).unwrap();
    assert_eq!(vm.global("hits"), Value::Int(2));
    assert_eq!(vm.global("last"), vm.global("B"));
    assert_eq!(vm.host().native("GetEnumPlayer", &[]).unwrap(), Value::Null);
}
