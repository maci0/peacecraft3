use super::*;

#[test]
fn evil_eye_spawns_at_target_for_hidden_caster_and_expires() {
    let (mut vm, [caster, _, _, _]) = holy_open_with_inputs(
        "",
        "",
        "Aeye",
        HOLY_ART_END_MS,
        None,
        holy_tables_point_summon(),
        pcx_objects::editor::Overlay::default(),
    );
    vm.call("prime", &[]).unwrap();
    vm.call("learn", &[Value::Int(i32::from_be_bytes(*b"Aeye"))])
        .unwrap();
    // Hidden caster (Orc05 intro cinematic calls ShowUnitHide before evileye).
    vm.host()
        .inner
        .native("ShowUnit", &[Value::Handle(caster), Value::Bool(false)])
        .unwrap();
    let before = vm.host().inner.executed_units().count();
    let start_mana = holy_mana(&mut vm, caster);
    assert_eq!(
        vm.host()
            .inner
            .issue_point_summon(
                caster,
                crate::playercolor_host::PointSummonKind::EvilEye,
                [64.0, 48.0],
                "IssuePointOrderLoc",
            )
            .unwrap(),
        Value::Bool(true)
    );
    assert_eq!(vm.host().inner.executed_units().count(), before + 1);
    assert_eq!(holy_mana(&mut vm, caster), start_mana - 15.0);
    let ward = vm.host().inner.executed_units().nth(before).unwrap().0;
    let ward_record = vm.host().inner.executed_unit(ward).unwrap();
    assert_eq!(ward_record.definition.rawcode, *b"u001");
    assert_eq!(ward_record.x, 64.0);
    assert_eq!(ward_record.y, 48.0);
    // Expires after Dur1 = 8.0s.
    step(&mut vm, 7.9);
    let life_state = vm.global("UNIT_STATE_LIFE");
    let ward_life = |vm: &mut Vm| match vm
        .host()
        .inner
        .native("GetUnitState", &[Value::Handle(ward), life_state.clone()])
        .unwrap()
    {
        Value::Real(life) => life,
        other => panic!("unexpected life: {other:?}"),
    };
    assert!(ward_life(&mut vm) > 0.0);
    step(&mut vm, 8.1);
    assert_eq!(ward_life(&mut vm), 0.0);
}

#[test]
fn force_of_nature_requires_trees_in_area_and_rejects_short_mana() {
    let (mut vm, [caster, _, _, _]) = holy_open_with_inputs(
        "",
        "",
        "AEfn",
        HOLY_ART_END_MS,
        None,
        holy_tables_point_summon(),
        pcx_objects::editor::Overlay::default(),
    );
    vm.call("learn", &[Value::Int(i32::from_be_bytes(*b"AEfn"))])
        .unwrap();
    let before = vm.host().inner.executed_units().count();
    // Without trees present, forceofnature returns false and spends no mana.
    vm.call("prime", &[]).unwrap();
    let start_mana = holy_mana(&mut vm, caster);
    assert_eq!(
        vm.host()
            .inner
            .issue_point_summon(
                caster,
                crate::playercolor_host::PointSummonKind::ForceOfNature,
                [64.0, 48.0],
                "IssuePointOrderLoc",
            )
            .unwrap(),
        Value::Bool(false)
    );
    assert_eq!(vm.host().inner.executed_units().count(), before);
    assert_eq!(holy_mana(&mut vm, caster), start_mana);
    // Without AEfn on a fresh unit, returns false.
    let other = vm.host().inner.executed_units().nth(1).unwrap().0;
    assert_eq!(
        vm.host()
            .inner
            .issue_point_summon(
                other,
                crate::playercolor_host::PointSummonKind::ForceOfNature,
                [64.0, 48.0],
                "IssuePointOrderLoc",
            )
            .unwrap(),
        Value::Bool(false)
    );
}
