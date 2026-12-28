use super::*;

#[test]
fn shadowmeld_accepts_ashm_alias_clears_target_and_rejects_ineligible_units() {
    let (mut vm, [caster, enemy, _, _]) = holy_open_with_inputs(
        "",
        "",
        "Sshm,AHwe",
        HOLY_ART_END_MS,
        None,
        holy_tables_shadowmeld(),
        pcx_objects::editor::Overlay::default(),
    );
    // Without Sshm learned, ambush is rejected.
    assert_eq!(
        vm.host()
            .inner
            .issue_shadowmeld(caster, "IssueImmediateOrder")
            .unwrap(),
        Value::Bool(false)
    );
    // Grant a non-matching ability first; ambush stays rejected.
    vm.call("learn", &[Value::Int(i32::from_be_bytes(*b"AHwe"))])
        .unwrap();
    assert_eq!(
        vm.host()
            .inner
            .issue_shadowmeld(caster, "IssueImmediateOrder")
            .unwrap(),
        Value::Bool(false)
    );
    // Grant `Sshm` (`code = 'Ashm'`).
    vm.call("learn", &[Value::Int(i32::from_be_bytes(*b"Sshm"))])
        .unwrap();
    // Give the caster an attack target, then issue ambush.
    assert_eq!(
        vm.host()
            .inner
            .native(
                "IssueTargetOrder",
                &[
                    Value::Handle(caster),
                    Value::Str("beta".into()),
                    Value::Handle(enemy),
                ],
            )
            .unwrap(),
        Value::Bool(true)
    );
    assert_eq!(
        vm.host()
            .inner
            .executed_unit(caster)
            .unwrap()
            .combat
            .as_ref()
            .unwrap()
            .target,
        Some(enemy)
    );
    assert_eq!(
        vm.host()
            .inner
            .issue_shadowmeld(caster, "IssueImmediateOrder")
            .unwrap(),
        Value::Bool(true)
    );
    let record = vm.host().inner.executed_unit(caster).unwrap();
    assert!(!record.activity.as_ref().unwrap().moving());
    assert_eq!(record.combat.as_ref().unwrap().target, None);

    // Paused unit rejects ambush.
    vm.host()
        .inner
        .native("PauseUnit", &[Value::Handle(caster), Value::Bool(true)])
        .unwrap();
    assert_eq!(
        vm.host()
            .inner
            .issue_shadowmeld(caster, "IssueImmediateOrder")
            .unwrap(),
        Value::Bool(false)
    );
    vm.host()
        .inner
        .native("PauseUnit", &[Value::Handle(caster), Value::Bool(false)])
        .unwrap();

    // Removed unit rejects ambush.
    vm.host()
        .inner
        .native("RemoveUnit", &[Value::Handle(caster)])
        .unwrap();
    assert_eq!(
        vm.host()
            .inner
            .issue_shadowmeld(caster, "IssueImmediateOrder")
            .unwrap(),
        Value::Bool(false)
    );
}
