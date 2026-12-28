use super::{COMMON, budget, context, id, slots_rule};
use crate::map_admission::ParsedMapContext;
use crate::playercolor_host::{EnumHost, Limits, ObjectHost, PlayerAllianceBudget};
use pcx_script::{Host, Value};
use std::sync::Arc;

const SETTER: &str = "native SetPlayerAlliance takes player sourcePlayer, player otherPlayer, alliancetype setting, boolean value returns nothing";
fn common() -> String {
    COMMON.replacen("globals\n", &format!("type alliancetype extends handle\nconstant native ConvertAllianceType takes integer i returns alliancetype\nconstant native ConvertOtherAlliance takes integer i returns alliancetype\n{SETTER}\nconstant native GetPlayerAlliance takes player a, player b, alliancetype setting returns boolean\nglobals\nconstant alliancetype AX = ConvertAllianceType(-17)\nconstant alliancetype AY = ConvertAllianceType(97)\nconstant alliancetype AZ = ConvertOtherAlliance(800)\n"), 1)
}
fn fixture(common: &str, map: &str, selected: bool) -> (Arc<ParsedMapContext>, ObjectHost) {
    let ctx = context(301, common, map, "synthetic-alliance");
    let mut names = vec![
        "ConvertPlacement",
        "ConvertPlayerColor",
        "ConvertRacePref",
        "ConvertMapControl",
    ];
    if selected {
        names.extend(["ConvertAllianceType", "ConvertOtherAlliance"]);
    }
    let enums = EnumHost::checked_selected(
        ctx.scripts.shared_program(),
        &ctx.map_digest.label,
        &names,
        Limits {
            max_handles: 32,
            admission_steps: 2000,
            expression_depth: 16,
            expression_work: 2000,
        },
    )
    .unwrap();
    let host = ObjectHost::checked(enums)
        .unwrap()
        .with_players(Arc::clone(&ctx), slots_rule(301, -3, 9), budget())
        .unwrap();
    (ctx, host)
}
#[test]
fn startup_alliances_use_source_classes_and_explicit_false_overrides_only_its_direction() {
    let common = common().replacen("globals\n", "globals\nconstant alliancetype Shared = ConvertAllianceType(-16)\nconstant mapcontrol Rescue = ConvertMapControl(92)\nconstant mapcontrol Active = ConvertMapControl(93)\nconstant mapcontrol Unused = ConvertMapControl(94)\n", 1);
    let (ctx, host) = fixture(&common, "// map", true);
    let mut host = host
        .with_player_alliances(PlayerAllianceBudget { max_records: 2 })
        .unwrap();
    let a = host.native("Player", &[Value::Int(0)]).unwrap();
    let b = host.native("Player", &[Value::Int(1)]).unwrap();
    let kind = host
        .native("ConvertAllianceType", &[Value::Int(-17)])
        .unwrap();
    let mut controls = Vec::new();
    for slot in 0..host.player_slots().unwrap() {
        let code = match slot {
            0 => 91,
            1 => 93,
            _ => 94,
        };
        let control = host
            .native("ConvertMapControl", &[Value::Int(code)])
            .unwrap();
        controls.push((i32::try_from(slot).unwrap(), id(&control)));
    }
    let rules = crate::player_alliance_rules::tests::fixture([91, 92], 93, (-17_i8) as u8).unwrap();
    assert!(
        host.admit_startup_alliances(&ctx, rules.clone(), &controls[..1])
            .is_err()
    );
    host.admit_startup_alliances(&ctx, rules.clone(), &controls)
        .unwrap();
    assert!(
        host.admit_startup_alliances(&ctx, rules, &controls)
            .is_err()
    );
    let read = |host: &ObjectHost, source: &Value, target: &Value| {
        host.effective_alliance(
            host.player_settings(id(source)).unwrap(),
            host.player_settings(id(target)).unwrap(),
            -17,
        )
    };
    assert!(read(&host, &a, &b));
    assert!(read(&host, &b, &a));
    assert!(
        host.player_settings(id(&a)).unwrap().alliances.is_empty(),
        "initial defaults are not executed script writes"
    );
    host.native(
        "SetPlayerAlliance",
        &[a.clone(), b.clone(), kind.clone(), Value::Bool(false)],
    )
    .unwrap();
    assert!(!read(&host, &a, &b));
    assert!(read(&host, &b, &a));
    host.native(
        "SetPlayerAlliance",
        &[a.clone(), b.clone(), kind, Value::Bool(true)],
    )
    .unwrap();
    assert!(read(&host, &a, &b));

    let shared_kind = host
        .native("ConvertAllianceType", &[Value::Int(-16)])
        .unwrap();
    let shared = |host: &ObjectHost, source: &Value, target: &Value| {
        host.effective_alliance(
            host.player_settings(id(source)).unwrap(),
            host.player_settings(id(target)).unwrap(),
            -16,
        )
    };
    assert!(shared(&host, &a, &a));
    assert!(!shared(&host, &a, &b));
    assert!(!shared(&host, &b, &a));
    host.native(
        "SetPlayerAlliance",
        &[a.clone(), b.clone(), shared_kind, Value::Bool(true)],
    )
    .unwrap();
    assert!(shared(&host, &a, &b));
    assert!(!shared(&host, &b, &a));
}

#[test]
fn owned_vm_keeps_directed_symbolic_assignments_and_updates_at_capacity() {
    let common = common();
    let map = "globals\nplayer A = Player(0)\nplayer Alias = Player(0)\nplayer B = Player(1)\nendglobals\nfunction same_team takes nothing returns nothing\ncall SetPlayerTeam(A,4)\ncall SetPlayerTeam(B,4)\nendfunction\nfunction assign takes player a, player b, alliancetype setting, boolean value returns nothing\ncall SetPlayerAlliance(a,b,setting,value)\nendfunction\n";
    let (ctx, host) = fixture(&common, map, true);
    let host = host
        .with_player_alliances(PlayerAllianceBudget { max_records: 3 })
        .unwrap();
    let mut vm = Arc::clone(&ctx.scripts).owned_vm(host);
    drop(ctx);
    drop(common);
    vm.init_globals().unwrap();
    let a = vm.global("A");
    let alias = vm.global("Alias");
    let b = vm.global("B");
    let x = vm.global("AX");
    let y = vm.global("AY");
    assert_eq!(a, alias);
    vm.call("same_team", &[]).unwrap();
    assert!(
        vm.host()
            .inner
            .player_settings(id(&a))
            .unwrap()
            .alliances
            .is_empty()
    );
    assert!(
        vm.host()
            .inner
            .player_settings(id(&b))
            .unwrap()
            .alliances
            .is_empty()
    );
    let handles = vm.host().inner.inner().handles();
    for args in [
        vec![a.clone(), b.clone(), x.clone(), Value::Bool(true)],
        vec![b.clone(), a.clone(), x.clone(), Value::Bool(false)],
        vec![alias.clone(), b.clone(), y.clone(), Value::Bool(false)],
    ] {
        vm.call("assign", &args).unwrap();
    }
    let first = vec![(id(&b), id(&x), true), (id(&b), id(&y), false)];
    assert_eq!(
        vm.host().inner.player_settings(id(&a)).unwrap().alliances,
        first
    );
    assert_eq!(
        vm.host().inner.player_settings(id(&b)).unwrap().alliances,
        vec![(id(&a), id(&x), false)]
    );
    vm.call(
        "assign",
        &[a.clone(), b.clone(), x.clone(), Value::Bool(false)],
    )
    .unwrap();
    assert_eq!(
        vm.host().inner.player_settings(id(&a)).unwrap().alliances,
        vec![(id(&b), id(&x), false), (id(&b), id(&y), false)]
    );
    let error = vm
        .call(
            "assign",
            &[b.clone(), a.clone(), y.clone(), Value::Bool(true)],
        )
        .unwrap_err();
    assert!(
        error.to_string().contains("player alliance assignments"),
        "{error}"
    );
    assert_eq!(
        vm.host().inner.player_settings(id(&b)).unwrap().alliances,
        vec![(id(&a), id(&x), false)]
    );
    assert_eq!(vm.host().inner.inner().handles(), handles);
    assert!(
        vm.host()
            .inner
            .native("GetPlayerAlliance", &[a, b, x])
            .unwrap_err()
            .contains("unsupported")
    );
}
#[test]
fn refused_alliance_calls_leave_prior_records_and_arena_unchanged() {
    let (_, host) = fixture(&common(), "// map", true);
    let mut host = host
        .with_player_alliances(PlayerAllianceBudget { max_records: 2 })
        .unwrap();
    let a = host.native("Player", &[Value::Int(0)]).unwrap();
    let b = host.native("Player", &[Value::Int(1)]).unwrap();
    let x = host
        .native("ConvertAllianceType", &[Value::Int(-17)])
        .unwrap();
    let outside = host
        .native("ConvertOtherAlliance", &[Value::Int(800)])
        .unwrap();
    let timer = host.native("CreateTimer", &[]).unwrap();
    let unknown = Value::Handle(pcx_script::HandleId::new(
        std::num::NonZeroU64::new(u64::MAX).unwrap(),
    ));
    host.native(
        "SetPlayerAlliance",
        &[a.clone(), b.clone(), x.clone(), Value::Bool(false)],
    )
    .unwrap();
    let handles = host.inner().handles();
    for args in [
        vec![],
        vec![unknown.clone(), b.clone(), x.clone(), Value::Bool(true)],
        vec![a.clone(), unknown.clone(), x.clone(), Value::Bool(true)],
        vec![a.clone(), b.clone(), unknown, Value::Bool(true)],
        vec![a.clone(), b.clone(), x.clone(), Value::Int(1)],
        vec![timer.clone(), b.clone(), x.clone(), Value::Bool(true)],
        vec![a.clone(), timer.clone(), x.clone(), Value::Bool(true)],
        vec![a.clone(), b.clone(), timer, Value::Bool(true)],
        vec![a.clone(), b.clone(), outside, Value::Bool(true)],
    ] {
        assert!(host.native("SetPlayerAlliance", &args).is_err());
        assert_eq!(
            host.player_settings(id(&a)).unwrap().alliances,
            vec![(id(&b), id(&x), false)]
        );
        assert_eq!(host.inner().handles(), handles);
    }
    // Direct self assignments are retained; wrapper guards do not alter this native.
    host.native(
        "SetPlayerAlliance",
        &[a.clone(), a.clone(), x.clone(), Value::Bool(true)],
    )
    .unwrap();
    assert_eq!(host.player_settings(id(&a)).unwrap().alliances.len(), 2);
    let (_, host) = fixture(&common(), "// map", true);
    let mut host = host
        .with_player_alliances(PlayerAllianceBudget { max_records: 0 })
        .unwrap();
    let a = host.native("Player", &[Value::Int(0)]).unwrap();
    let x = host
        .native("ConvertAllianceType", &[Value::Int(-17)])
        .unwrap();
    let handles = host.inner().handles();
    assert!(
        host.native(
            "SetPlayerAlliance",
            &[a.clone(), a.clone(), x, Value::Bool(false)]
        )
        .is_err()
    );
    assert!(host.player_settings(id(&a)).unwrap().alliances.is_empty());
    assert_eq!(host.inner().handles(), handles);
}
#[test]
fn alliance_admission_requires_selected_contract_source_and_domain() {
    let c = common();
    let ctx = context(301, &c, "// map", "unadmitted-alliance-players");
    let host = ObjectHost::checked(super::enums(&ctx, 32)).unwrap();
    assert!(
        host.with_player_alliances(PlayerAllianceBudget { max_records: 1 })
            .is_err()
    );
    let (_, host) = fixture(&c, "// map", true);
    assert!(
        host.with_player_alliances(PlayerAllianceBudget {
            max_records: usize::MAX
        })
        .is_err()
    );
    for c in [
        c.replace(SETTER, ""),
        c.replace(SETTER, &format!("constant {SETTER}")),
        c.replace(
            "alliancetype setting, boolean value returns nothing",
            "alliancetype setting, integer value returns nothing",
        ),
    ] {
        let (_, host) = fixture(&c, "// map", true);
        assert!(
            host.with_player_alliances(PlayerAllianceBudget { max_records: 1 })
                .is_err()
        );
    }
    let (_, host) = fixture(&c, "// map", false);
    assert!(
        host.with_player_alliances(PlayerAllianceBudget { max_records: 1 })
            .is_err()
    );
    let (_, host) = fixture(&c, "// map", true);
    let host = host
        .with_player_alliances(PlayerAllianceBudget { max_records: 1 })
        .unwrap();
    assert!(
        host.with_player_alliances(PlayerAllianceBudget { max_records: 1 })
            .is_err()
    );
    let (_, host) = fixture(&c.replace(SETTER, ""), &format!("{SETTER}\n"), true);
    assert!(
        host.with_player_alliances(PlayerAllianceBudget { max_records: 1 })
            .is_err()
    );
    let (_, host) = fixture(&c, &format!("{SETTER}\n"), true);
    assert!(
        host.with_player_alliances(PlayerAllianceBudget { max_records: 1 })
            .is_err()
    );
}
#[test]
fn null_player_arguments_retain_no_assignment_and_other_shapes_still_refuse() {
    let common = common();
    let (_, host) = fixture(&common, "// map", true);
    let mut host = host
        .with_player_alliances(PlayerAllianceBudget { max_records: 1 })
        .unwrap();
    let a = host.native("Player", &[Value::Int(0)]).unwrap();
    let x = host
        .native("ConvertAllianceType", &[Value::Int(-17)])
        .unwrap();
    let handles = host.inner().handles();
    // The shipped UndeadX07c script passes an unassigned `player` global as the other player.
    for args in [
        vec![Value::Null, a.clone(), x.clone(), Value::Bool(true)],
        vec![a.clone(), Value::Null, x.clone(), Value::Bool(true)],
        vec![Value::Null, Value::Null, x.clone(), Value::Bool(false)],
    ] {
        assert!(matches!(
            host.native("SetPlayerAlliance", &args),
            Ok(Value::Null)
        ));
    }
    assert!(host.player_settings(id(&a)).unwrap().alliances.is_empty());
    assert_eq!(host.inner().handles(), handles);
    for args in [
        vec![Value::Int(0), a.clone(), x.clone(), Value::Bool(true)],
        vec![a.clone(), Value::Bool(false), x.clone(), Value::Bool(true)],
        vec![a.clone(), Value::Null, Value::Null, Value::Bool(true)],
        vec![Value::Null, a.clone(), x.clone(), Value::Int(1)],
    ] {
        assert!(host.native("SetPlayerAlliance", &args).is_err());
    }
    assert!(host.player_settings(id(&a)).unwrap().alliances.is_empty());
}

#[test]
fn is_player_ally_and_enemy_match_native_passive_alliance_and_null_guards() {
    let common = format!(
        "{}\n\
constant native IsPlayerAlly takes player whichPlayer, player otherPlayer returns boolean\n\
constant native IsPlayerEnemy takes player whichPlayer, player otherPlayer returns boolean\n",
        common().replacen(
            "globals\n",
            "globals\nconstant mapcontrol Neutral = ConvertMapControl(91)\nconstant mapcontrol Active = ConvertMapControl(93)\n",
            1,
        )
    );
    let (ctx, host) = fixture(&common, "// map", true);
    let mut host = host
        .with_player_alliances(PlayerAllianceBudget { max_records: 4 })
        .unwrap();
    let p0 = host.native("Player", &[Value::Int(0)]).unwrap();
    let p1 = host.native("Player", &[Value::Int(1)]).unwrap();
    let p2 = host.native("Player", &[Value::Int(2)]).unwrap();
    let passive = host
        .native("ConvertAllianceType", &[Value::Int(-17)])
        .unwrap();
    let mut controls = Vec::new();
    for slot in 0..host.player_slots().unwrap() {
        let code = match slot {
            0 => 91,
            _ => 93,
        };
        let control = host
            .native("ConvertMapControl", &[Value::Int(code)])
            .unwrap();
        controls.push((i32::try_from(slot).unwrap(), id(&control)));
    }
    let rules = crate::player_alliance_rules::tests::fixture([91, 92], 93, (-17_i8) as u8).unwrap();
    host.admit_startup_alliances(&ctx, rules, &controls)
        .unwrap();
    // Neutral (p0) <-> active (p1) starts allied; active (p1) <-> active (p2) starts enemy.
    assert_eq!(
        host.native("IsPlayerAlly", &[p1.clone(), p0.clone()])
            .unwrap(),
        Value::Bool(true)
    );
    assert_eq!(
        host.native("IsPlayerEnemy", &[p1.clone(), p0.clone()])
            .unwrap(),
        Value::Bool(false)
    );
    assert_eq!(
        host.native("IsPlayerAlly", &[p1.clone(), p2.clone()])
            .unwrap(),
        Value::Bool(false)
    );
    assert_eq!(
        host.native("IsPlayerEnemy", &[p1.clone(), p2.clone()])
            .unwrap(),
        Value::Bool(true)
    );
    // Explicit directional override flips only p1 -> p2.
    host.native(
        "SetPlayerAlliance",
        &[p1.clone(), p2.clone(), passive, Value::Bool(true)],
    )
    .unwrap();
    assert_eq!(
        host.native("IsPlayerAlly", &[p1.clone(), p2.clone()])
            .unwrap(),
        Value::Bool(true)
    );
    assert_eq!(
        host.native("IsPlayerEnemy", &[p1.clone(), p2.clone()])
            .unwrap(),
        Value::Bool(false)
    );
    assert_eq!(
        host.native("IsPlayerAlly", &[p2.clone(), p1.clone()])
            .unwrap(),
        Value::Bool(false)
    );
    assert_eq!(
        host.native("IsPlayerEnemy", &[p2.clone(), p1.clone()])
            .unwrap(),
        Value::Bool(true)
    );
    // Both natives return false when either player is null (`0x499525` / `0x499595`).
    for native in ["IsPlayerAlly", "IsPlayerEnemy"] {
        for args in [
            vec![Value::Null, p0.clone()],
            vec![p0.clone(), Value::Null],
            vec![Value::Null, Value::Null],
        ] {
            assert_eq!(host.native(native, &args).unwrap(), Value::Bool(false));
        }
    }
}

#[test]
fn get_player_alliance_reads_startup_defaults_self_control_and_overrides() {
    let common = common().replacen(
        "globals\n",
        "globals\nconstant mapcontrol Neutral = ConvertMapControl(91)\nconstant mapcontrol Active = ConvertMapControl(93)\nconstant alliancetype SharedControl = ConvertAllianceType(-16)\n",
        1,
    );
    let (ctx, host) = fixture(&common, "// map", true);
    let mut host = host
        .with_player_alliances(PlayerAllianceBudget { max_records: 4 })
        .unwrap();
    let p0 = host.native("Player", &[Value::Int(0)]).unwrap();
    let p1 = host.native("Player", &[Value::Int(1)]).unwrap();
    let p2 = host.native("Player", &[Value::Int(2)]).unwrap();
    let passive = host
        .native("ConvertAllianceType", &[Value::Int(-17)])
        .unwrap();
    let shared_control = host
        .native("ConvertAllianceType", &[Value::Int(-16)])
        .unwrap();
    let other_kind = host
        .native("ConvertAllianceType", &[Value::Int(97)])
        .unwrap();
    let outside = host
        .native("ConvertOtherAlliance", &[Value::Int(800)])
        .unwrap();
    let mut controls = Vec::new();
    for slot in 0..host.player_slots().unwrap() {
        let code = if slot == 0 { 91 } else { 93 };
        let control = host
            .native("ConvertMapControl", &[Value::Int(code)])
            .unwrap();
        controls.push((i32::try_from(slot).unwrap(), id(&control)));
    }
    let rules = crate::player_alliance_rules::tests::fixture([91, 92], 93, (-17_i8) as u8).unwrap();
    host.admit_startup_alliances(&ctx, rules, &controls)
        .unwrap();
    // Admitted startup passive alliances: neutral (p0) <-> active (p1) true, active <-> active false.
    assert_eq!(
        host.native(
            "GetPlayerAlliance",
            &[p1.clone(), p0.clone(), passive.clone()]
        )
        .unwrap(),
        Value::Bool(true)
    );
    assert_eq!(
        host.native(
            "GetPlayerAlliance",
            &[p1.clone(), p2.clone(), passive.clone()]
        )
        .unwrap(),
        Value::Bool(false)
    );
    // Admitted self shared-control default: true for self, false for other players.
    assert_eq!(
        host.native(
            "GetPlayerAlliance",
            &[p1.clone(), p1.clone(), shared_control.clone()]
        )
        .unwrap(),
        Value::Bool(true)
    );
    assert_eq!(
        host.native(
            "GetPlayerAlliance",
            &[p1.clone(), p2.clone(), shared_control.clone()]
        )
        .unwrap(),
        Value::Bool(false)
    );
    // Un-admitted kind reads false until explicitly written.
    assert_eq!(
        host.native(
            "GetPlayerAlliance",
            &[p1.clone(), p2.clone(), other_kind.clone()]
        )
        .unwrap(),
        Value::Bool(false)
    );
    host.native(
        "SetPlayerAlliance",
        &[
            p1.clone(),
            p2.clone(),
            other_kind.clone(),
            Value::Bool(true),
        ],
    )
    .unwrap();
    assert_eq!(
        host.native(
            "GetPlayerAlliance",
            &[p1.clone(), p2.clone(), other_kind.clone()]
        )
        .unwrap(),
        Value::Bool(true)
    );
    assert_eq!(
        host.native(
            "GetPlayerAlliance",
            &[p2.clone(), p1.clone(), other_kind.clone()]
        )
        .unwrap(),
        Value::Bool(false)
    );
    // Null source or target returns false.
    for args in [
        vec![Value::Null, p1.clone(), passive.clone()],
        vec![p1.clone(), Value::Null, passive.clone()],
        vec![Value::Null, Value::Null, Value::Null],
    ] {
        assert_eq!(
            host.native("GetPlayerAlliance", &args).unwrap(),
            Value::Bool(false)
        );
    }
    // Foreign alliance domain and non-handle setting refuse explicitly.
    assert!(
        host.native("GetPlayerAlliance", &[p1.clone(), p2.clone(), outside])
            .is_err()
    );
    assert!(
        host.native("GetPlayerAlliance", &[p1, p2, Value::Null])
            .is_err()
    );
}

fn fixture_with_forces(
    common: &str,
    flags: u32,
    forces: Vec<pcx_map::info::Force>,
) -> (Arc<ParsedMapContext>, ObjectHost) {
    // Version-18 `war3map.w3i` layout matching `neutral_player_test_fixtures::info`.
    let mut bytes = Vec::new();
    for word in [18u32, 0, 301] {
        bytes.extend(word.to_le_bytes());
    }
    bytes.extend([0; 4]); // Four NUL strings.
    bytes.extend([0; 32 + 16 + 8]); // Camera and bounds.
    bytes.extend(flags.to_le_bytes());
    bytes.push(0); // Tileset byte.
    bytes.extend(0u32.to_le_bytes()); // Loading word.
    bytes.extend([0; 3]);
    bytes.extend(0u32.to_le_bytes()); // Prologue word.
    bytes.extend([0; 3]);
    bytes.extend(0u32.to_le_bytes()); // Players count.
    bytes.extend(u32::try_from(forces.len()).unwrap().to_le_bytes());
    for force in &forces {
        bytes.extend(force.flags.to_le_bytes());
        bytes.extend(force.mask.to_le_bytes());
        bytes.extend(force.name.as_bytes());
        bytes.push(0);
    }
    bytes.extend([0; 12]); // Upgrades, techs, random groups (all empty).
    let ctx = crate::neutral_player::tests::context_with_info(
        bytes,
        common,
        "// map",
        "synthetic-help-response",
        None,
    );
    assert_eq!(ctx.world.info.flags, flags);
    assert_eq!(ctx.world.info.forces, forces);
    let enums = EnumHost::checked_selected(
        ctx.scripts.shared_program(),
        &ctx.map_digest.label,
        &[
            "ConvertPlacement",
            "ConvertPlayerColor",
            "ConvertRacePref",
            "ConvertMapControl",
            "ConvertAllianceType",
            "ConvertOtherAlliance",
        ],
        Limits {
            max_handles: 32,
            admission_steps: 2000,
            expression_depth: 16,
            expression_work: 2000,
        },
    )
    .unwrap();
    let host = ObjectHost::checked(enums)
        .unwrap()
        .with_players(Arc::clone(&ctx), slots_rule(301, -3, 9), budget())
        .unwrap()
        .with_player_alliances(PlayerAllianceBudget { max_records: 8 })
        .unwrap();
    (ctx, host)
}

#[test]
fn startup_help_response_follows_custom_force_allied_flag_and_excludes_virtual_slots() {
    let common = common().replacen(
        "globals\n",
        "globals\nconstant mapcontrol Active = ConvertMapControl(93)\n",
        1,
    );
    let forces = vec![
        pcx_map::info::Force {
            flags: 0x0b, // FORCE_ALLIED set
            mask: 0x3,
            name: "Allied".into(),
        },
        pcx_map::info::Force {
            flags: 0x00, // FORCE_ALLIED clear
            mask: 0xc,
            name: "Unallied".into(),
        },
    ];
    let (ctx, mut host) = fixture_with_forces(&common, 0x40, forces);
    let slots = host.player_slots().unwrap();
    assert!(slots >= 5, "fixture needs normal + virtual slots");
    let p = |host: &mut ObjectHost, slot: i32| host.native("Player", &[Value::Int(slot)]).unwrap();
    let p0 = p(&mut host, 0);
    let p1 = p(&mut host, 1);
    let p2 = p(&mut host, 2);
    let p3 = p(&mut host, 3);
    let virtual_slot = i32::try_from(slots - 1).unwrap();
    let pv = p(&mut host, virtual_slot);
    // Assign teams matching config InitCustomTeams; even matching team on virtual slot stays excluded.
    for (player, team) in [(&p0, 0), (&p1, 0), (&p2, 1), (&p3, 1), (&pv, 0)] {
        host.native("SetPlayerTeam", &[player.clone(), Value::Int(team)])
            .unwrap();
    }
    let mut controls = Vec::new();
    for slot in 0..slots {
        let code = if slot == 0 { 91 } else { 93 }; // p0 is neutral controller; passive != help response
        let control = host
            .native("ConvertMapControl", &[Value::Int(code)])
            .unwrap();
        controls.push((i32::try_from(slot).unwrap(), id(&control)));
    }
    let rules = crate::player_alliance_rules::tests::fixture([91, 92], 93, (-17_i8) as u8).unwrap();
    host.admit_startup_alliances(&ctx, rules, &controls)
        .unwrap();
    let query = |host: &ObjectHost, a: &Value, b: &Value| {
        host.initial_help_response(
            host.player_settings(id(a)).unwrap(),
            host.player_settings(id(b)).unwrap(),
        )
    };
    // Before help-response admission, initial state remains unknown (None).
    assert_eq!(query(&host, &p0, &p1), None);
    let normal_slots = slots - 1;
    assert!(
        host.admit_startup_help_responses(&ctx, slots + 1).is_err(),
        "normal_slots exceeding slots must refuse"
    );
    host.admit_startup_help_responses(&ctx, normal_slots)
        .unwrap();
    assert!(
        host.admit_startup_help_responses(&ctx, normal_slots)
            .is_err(),
        "duplicate admission must refuse"
    );
    // Self starts true for every slot including virtual slots (`0x47ce82`).
    for player in [&p0, &p1, &p2, &p3, &pv] {
        assert_eq!(query(&host, player, player), Some(true));
    }
    // Same FORCE_ALLIED force -> true symmetrically.
    assert_eq!(query(&host, &p0, &p1), Some(true));
    assert_eq!(query(&host, &p1, &p0), Some(true));
    // Same force without FORCE_ALLIED -> false (and passive alliance does not leak).
    assert_eq!(query(&host, &p2, &p3), Some(false));
    assert_eq!(query(&host, &p3, &p2), Some(false));
    // Different forces -> false even though p0 is neutral controller (passive = true).
    assert_eq!(query(&host, &p0, &p2), Some(false));
    assert_eq!(query(&host, &p2, &p0), Some(false));
    // Virtual/neutral slot never joins force help-response (`0x51c66a`).
    assert_eq!(query(&host, &pv, &p0), Some(false));
    assert_eq!(query(&host, &p0, &pv), Some(false));

    // Without USE_CUSTOM_FORCES (0x40), matching teams start allied even with force flags == 0.
    let (ctx2, mut host2) = fixture_with_forces(
        &common,
        0x00,
        vec![pcx_map::info::Force {
            flags: 0x00,
            mask: 0xf,
            name: "NoCustom".into(),
        }],
    );
    let q0 = host2.native("Player", &[Value::Int(0)]).unwrap();
    let q1 = host2.native("Player", &[Value::Int(1)]).unwrap();
    for player in [&q0, &q1] {
        host2
            .native("SetPlayerTeam", &[player.clone(), Value::Int(0)])
            .unwrap();
    }
    let mut controls2 = Vec::new();
    for slot in 0..slots {
        let control = host2
            .native("ConvertMapControl", &[Value::Int(93)])
            .unwrap();
        controls2.push((i32::try_from(slot).unwrap(), id(&control)));
    }
    let rules2 =
        crate::player_alliance_rules::tests::fixture([91, 92], 93, (-17_i8) as u8).unwrap();
    host2
        .admit_startup_alliances(&ctx2, rules2, &controls2)
        .unwrap();
    host2
        .admit_startup_help_responses(&ctx2, normal_slots)
        .unwrap();
    assert_eq!(query(&host2, &q0, &q1), Some(true));
    assert_eq!(query(&host2, &q1, &q0), Some(true));
}
