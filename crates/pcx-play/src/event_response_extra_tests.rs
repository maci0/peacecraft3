use super::*;
use crate::playercolor_host::EventSubject;

const RESPONSE_DECLARATIONS: &str = r#"
constant native GetOrderedUnit takes nothing returns unit
constant native GetChangingUnit takes nothing returns unit
constant native GetChangingUnitPrevOwner takes nothing returns player
constant native GetEventDamage takes nothing returns real
"#;

#[test]
fn ordered_and_changing_unit_responses_gate_on_their_event_fields() {
    let mut h = position_host_admitting(
        1000,
        16,
        "// synthetic event responses",
        RESPONSE_DECLARATIONS,
        &[],
        |h| h,
    );
    let prev = h.native("Player", &[Value::Int(0)]).unwrap();
    let unit = h
        .native(
            "CreateUnit",
            &[
                prev.clone(),
                Value::Int(i32::from_be_bytes(*b"U001")),
                Value::Real(16.),
                Value::Real(16.),
                Value::Real(0.),
            ],
        )
        .unwrap();
    let Value::Handle(unit_id) = unit else {
        panic!("unit");
    };
    let Value::Handle(prev_id) = prev else {
        panic!("player");
    };

    // Outside matching events, all three return null.
    for name in [
        "GetOrderedUnit",
        "GetChangingUnit",
        "GetChangingUnitPrevOwner",
    ] {
        assert_eq!(h.native(name, &[]).unwrap(), Value::Null);
    }

    // Order event context answers GetOrderedUnit only.
    h.set_event_subject_for_test(EventSubject {
        unit: Some(unit_id),
        issued_order: Some(851986),
        ..EventSubject::default()
    });
    assert_eq!(h.native("GetOrderedUnit", &[]).unwrap(), unit);
    assert_eq!(h.native("GetChangingUnit", &[]).unwrap(), Value::Null);
    assert_eq!(
        h.native("GetChangingUnitPrevOwner", &[]).unwrap(),
        Value::Null
    );

    // Owner-change event context answers GetChangingUnit and GetChangingUnitPrevOwner.
    h.set_event_subject_for_test(EventSubject {
        unit: Some(unit_id),
        prev_owner: Some(prev_id),
        ..EventSubject::default()
    });
    assert_eq!(h.native("GetOrderedUnit", &[]).unwrap(), Value::Null);
    assert_eq!(h.native("GetChangingUnit", &[]).unwrap(), unit);
    assert_eq!(h.native("GetChangingUnitPrevOwner", &[]).unwrap(), prev);
}

#[test]
fn get_event_damage_returns_zero_without_damage_context_and_event_amount_with_it() {
    let mut h = position_host_admitting(
        1000,
        16,
        "// synthetic event damage response",
        RESPONSE_DECLARATIONS,
        &[],
        |h| h,
    );
    assert_eq!(h.native("GetEventDamage", &[]).unwrap(), Value::Real(0.0));
    h.set_event_subject_for_test(EventSubject {
        damage_bits: Some(42.5_f32.to_bits()),
        ..EventSubject::default()
    });
    assert_eq!(h.native("GetEventDamage", &[]).unwrap(), Value::Real(42.5));
}
