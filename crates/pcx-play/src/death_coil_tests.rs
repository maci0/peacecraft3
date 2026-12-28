use super::*;
use pcx_objects::editor::SlkId;
use pcx_objects::editor::defaults::{DefaultTables, Identity};
use pcx_script::{HandleId, Host, Value};

fn sylk(headers: &[&str], rows: &[Vec<String>]) -> Vec<u8> {
    let mut text = String::from("ID;PWXL;N;E\r\n");
    for (y, row) in std::iter::once(headers.iter().map(|cell| (*cell).to_owned()).collect())
        .chain(rows.iter().cloned())
        .enumerate()
    {
        for (x, value) in row.iter().enumerate() {
            text.push_str(&format!("C;X{};Y{};K\"{}\"\r\n", x + 1, y + 1, value));
        }
    }
    text.push_str("E\r\n");
    text.into_bytes()
}

fn tables(tip: &str) -> DefaultTables {
    let headers = [
        "alias",
        "code",
        "levels",
        "reqLevel",
        "levelSkip",
        "hero",
        "DataA1",
        "DataA2",
        "DataA3",
        "Cost1",
        "Cost2",
        "Cost3",
        "Cool1",
        "Cool2",
        "Cool3",
        "Rng1",
        "Rng2",
        "Rng3",
        "targs1",
        "targs2",
        "targs3",
    ];
    let targs = "air,ground,organic,notself,invu,vuln,nonancient";
    let rows = vec![
        vec![
            "AHhb", "AHhb", "3", "1", "0", "1", "200", "400", "600", "65", "65", "65", "5", "5",
            "5", "60", "60", "60", targs, targs, targs,
        ]
        .into_iter()
        .map(str::to_owned)
        .collect(),
        vec![
            "AUdc", "AUdc", "3", "1", "0", "1", "200", "400", "600", "75", "75", "75", "6", "6",
            "6", "800", "800", "800", targs, targs, targs,
        ]
        .into_iter()
        .map(str::to_owned)
        .collect(),
    ];
    let profile = format!(
        "[AHhb]\r\nOrder=beta\r\nHotkey=T\r\nTargetart=Abilities\\Spells\\Human\\HolyBolt\\HolyBoltSpecialArt.mdl\r\nUberTip=\"deal half damage to an enemy Undead unit.\"\r\n[AUdc]\r\nOrder=alpha\r\nHotkey=C\r\nUberTip=\"{tip}\"\r\n"
    );
    DefaultTables::from_bytes(
        Identity {
            install: super::super::source().install,
            edition_version: "fixture".into(),
        },
        &[(SlkId::AbilityData.path(), &sylk(&headers, &rows))],
        &[("Units\\UndeadAbilityFunc.txt", profile.as_bytes())],
        pcx_objects::editor::EditorReadLimits {
            max_listed_paths: 4,
            max_asset_bytes: 64 << 10,
            max_aggregate_input_bytes: 256 << 10,
        },
    )
    .expect("synthetic death coil tables")
}

fn open(types: &str, heroes: &str) -> (Vm, [HandleId; 4]) {
    let (mut vm, ids) = holy_open_with_inputs(
        types,
        "",
        heroes,
        HOLY_ART_END_MS,
        None,
        tables("heal a friendly Undead unit or deal half damage to an enemy living unit."),
        Default::default(),
    );
    vm.host().inner.admit_death_coil().unwrap();
    (vm, ids)
}

fn cast(vm: &mut Vm, caster: HandleId, target: HandleId) -> bool {
    match vm
        .host()
        .inner
        .native(
            "IssueTargetOrder",
            &[
                Value::Handle(caster),
                Value::Str("alpha".into()),
                Value::Handle(target),
            ],
        )
        .unwrap()
    {
        Value::Bool(accepted) => accepted,
        other => panic!("expected bool, got {other:?}"),
    }
}

#[test]
fn death_coil_requires_half_damage_ubertip() {
    let (mut vm, _) = holy_open_with_inputs(
        "undead",
        "",
        "AUdc",
        HOLY_ART_END_MS,
        None,
        tables("a coil of death."),
        Default::default(),
    );
    assert!(vm.host().inner.admit_death_coil().is_err());
}

#[test]
fn death_coil_heals_allied_undead_and_rejects_self_or_living_ally() {
    let (mut vm, [caster, friend, enemy, _]) = open("undead", "AUdc");
    // Unlearned returns false without spending mana.
    assert!(!cast(&mut vm, caster, friend));
    holy_learn(&mut vm, i32::from_be_bytes(*b"AUdc"));
    // Self is forbidden by notself.
    assert!(!cast(&mut vm, caster, caster));
    // Enemy undead is ineligible.
    assert!(!cast(&mut vm, caster, enemy));
    // Null target returns false.
    assert_eq!(
        vm.host()
            .inner
            .native(
                "IssueTargetOrder",
                &[
                    Value::Handle(caster),
                    Value::Str("alpha".into()),
                    Value::Null
                ],
            )
            .unwrap(),
        Value::Bool(false)
    );
    // Damage friend first so heal is observable.
    vm.host().inner.damage_unit(enemy, friend, 300.0).unwrap();
    let before = holy_life(&mut vm, friend);
    let mana_before = holy_mana(&mut vm, caster);
    assert!(cast(&mut vm, caster, friend));
    assert_eq!(holy_life(&mut vm, friend), before + 200.0);
    assert_eq!(holy_mana(&mut vm, caster), mana_before - 75.0);
    // Cooldown rejects immediate recast.
    assert!(!cast(&mut vm, caster, friend));
}

#[test]
fn death_coil_damages_enemy_living_for_half_and_rejects_living_ally() {
    let (mut vm, [caster, friend, enemy, _]) = open("organic", "AUdc");
    holy_learn(&mut vm, i32::from_be_bytes(*b"AUdc"));
    // Living ally is ineligible (AUdc only heals allied undead).
    assert!(!cast(&mut vm, caster, friend));
    let before = holy_life(&mut vm, enemy);
    let mana_before = holy_mana(&mut vm, caster);
    assert!(cast(&mut vm, caster, enemy));
    assert_eq!(holy_life(&mut vm, enemy), before - 100.0);
    assert_eq!(holy_mana(&mut vm, caster), mana_before - 75.0);
}
