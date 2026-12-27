use super::*;

const WIDGET_DECLARATIONS: &str = r#"
native GetWidgetX takes widget whichWidget returns real
native GetWidgetY takes widget whichWidget returns real
native RemoveUnit takes unit u returns nothing
"#;

#[test]
fn widget_xy_handles_unit_destructable_null_removed_and_wrong_family() {
    use crate::playercolor_host::{
        DestructableCreation, DestructableOrigin, DestructableState, PlacedDestructable,
        PlacedSource,
    };
    let placed = PlacedDestructable {
        creation: DestructableCreation {
            origin: DestructableOrigin::Placed { creation_number: 1 },
            objectid: i32::from_be_bytes(*b"T001"),
            x: 88.0,
            y: 19.5,
            z: None,
            face: 0.0,
            scale: 1.0,
            variation: 0,
            dead: false,
        },
        state: DestructableState {
            life: Some(50.0),
            max_life: Some(50.0),
            ..DestructableState::default()
        },
        source: PlacedSource {
            creation_number: 1,
            type_id: *b"T001",
            variation: 0,
            position: [88.0, 19.5, 0.0],
            angle: 0.0,
            scale: [1.0, 1.0, 1.0],
            flags: 0,
            life: 100,
        },
    };
    let mut h = position_host_admitting_placed(
        1000,
        16,
        "// synthetic widget xy",
        WIDGET_DECLARATIONS,
        &[],
        &[placed],
        |h| h,
    );
    let player = h.native("Player", &[Value::Int(0)]).unwrap();
    let unit = h
        .native(
            "CreateUnit",
            &[
                player.clone(),
                Value::Int(i32::from_be_bytes(*b"U001")),
                Value::Real(12.5),
                Value::Real(24.25),
                Value::Real(0.),
            ],
        )
        .unwrap();
    let tree = Value::Handle(h.destructables_with_handles().next().unwrap().0);

    assert_eq!(
        h.native("GetWidgetX", std::slice::from_ref(&unit)).unwrap(),
        Value::Real(12.5)
    );
    assert_eq!(
        h.native("GetWidgetY", std::slice::from_ref(&unit)).unwrap(),
        Value::Real(24.25)
    );
    assert_eq!(
        h.native("GetWidgetX", std::slice::from_ref(&tree)).unwrap(),
        Value::Real(88.0)
    );
    assert_eq!(
        h.native("GetWidgetY", std::slice::from_ref(&tree)).unwrap(),
        Value::Real(19.5)
    );

    // Null widget returns 0.0 (0x497e20 / 0x497e60 -> untouched bss float).
    for name in ["GetWidgetX", "GetWidgetY"] {
        assert_eq!(h.native(name, &[Value::Null]).unwrap(), Value::Real(0.0));
        assert!(h.native(name, std::slice::from_ref(&player)).is_err());
        assert!(h.native(name, &[Value::Int(1)]).is_err());
    }

    // Removed unit answers removal-time point during same tick (or 0.0 without clock).
    h.native("RemoveUnit", std::slice::from_ref(&unit)).unwrap();
    assert_eq!(
        h.native("GetWidgetX", std::slice::from_ref(&unit)).unwrap(),
        Value::Real(0.0)
    );
    assert_eq!(
        h.native("GetWidgetY", std::slice::from_ref(&unit)).unwrap(),
        Value::Real(0.0)
    );
}
