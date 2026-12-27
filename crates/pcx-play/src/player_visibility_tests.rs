use super::*;

const VISIBILITY_DECLARATIONS: &str = r#"
type location extends agent
type gamespeed extends handle
type fgamestate extends handle
native Location takes real x, real y returns location
native RemoveLocation takes location l returns nothing
native MoveLocation takes location l, real x, real y returns nothing
native ShowUnit takes unit u, boolean show returns nothing
constant native ConvertGameSpeed takes integer i returns gamespeed
constant native GetGameSpeed takes nothing returns gamespeed
constant native ConvertFGameState takes integer i returns fgamestate
constant native GetFloatGameState takes fgamestate s returns real
native SetFloatGameState takes fgamestate s, real v returns nothing
native SuspendTimeOfDay takes boolean b returns nothing
native SetTimeOfDayScale takes real r returns nothing
native GetTimeOfDayScale takes nothing returns real
native TimerStart takes timer t, real timeout, boolean periodic, code handler returns nothing
native TimerGetElapsed takes timer t returns real
native TimerGetRemaining takes timer t returns real
native TimerGetTimeout takes timer t returns real
native GetExpiredTimer takes nothing returns timer
native FogEnable takes boolean b returns nothing
native FogMaskEnable takes boolean b returns nothing
native IsFogEnabled takes nothing returns boolean
native IsFogMaskEnabled takes nothing returns boolean
constant native IsVisibleToPlayer takes real x, real y, player whichPlayer returns boolean
constant native IsLocationVisibleToPlayer takes location whichLocation, player whichPlayer returns boolean
constant native IsFoggedToPlayer takes real x, real y, player whichPlayer returns boolean
constant native IsLocationFoggedToPlayer takes location whichLocation, player whichPlayer returns boolean
constant native IsMaskedToPlayer takes real x, real y, player whichPlayer returns boolean
constant native IsLocationMaskedToPlayer takes location whichLocation, player whichPlayer returns boolean
constant native IsUnitVisible takes unit whichUnit, player whichPlayer returns boolean
constant native IsUnitInvisible takes unit whichUnit, player whichPlayer returns boolean
constant native IsUnitFogged takes unit whichUnit, player whichPlayer returns boolean
constant native IsUnitMasked takes unit whichUnit, player whichPlayer returns boolean
native UnitShareVision takes unit u, player p, boolean share returns nothing
native RemoveUnit takes unit u returns nothing
globals
constant gamespeed TEST_SPEED = ConvertGameSpeed(3)
constant fgamestate CLOCK = ConvertFGameState(2)
constant real bj_TOD_DAWN = 6.0
constant real bj_TOD_DUSK = 18.0
endglobals
"#;

fn sight_fields(day: &str, night: &str) -> Vec<([u8; 4], ObjectField)> {
    [(b"V001", "sight", day), (b"V002", "nsight", night)]
        .into_iter()
        .map(|(id, column, value)| {
            let mut field = geometry_field(Ok(FieldValue::Cell(value.into())));
            let metadata = field.metadata.as_mut().unwrap();
            metadata.fourcc = *id;
            metadata.field = column.into();
            metadata.kind = FieldKind::Real;
            metadata.declared = "real".into();
            metadata.source = FieldSource::Column {
                slk: SlkId::UnitBalance,
                column: column.into(),
            };
            (*id, field)
        })
        .collect()
}

fn visibility_host(fog_enabled: bool, fog_mask_enabled: bool) -> (ObjectHost, Value, Value, Value) {
    let mut h = position_host_admitting(
        1000,
        16,
        "// synthetic visibility map",
        VISIBILITY_DECLARATIONS,
        &sight_fields("16", "16"),
        |h| h,
    );
    let ctx = Arc::clone(h.player_context().unwrap());
    h = h
        .with_locations()
        .unwrap()
        .with_startup_clock(crate::startup_clock::tests::input(9), "CLOCK", 64, 16, 1000)
        .unwrap()
        .with_timer_runtime(0.)
        .unwrap();
    h.admit_time_of_day(&pcx_objects::editor::misc::DayCycle {
        day_length: 480.,
        day_hours: 24.,
        sources: vec!["synthetic".into()],
    })
    .unwrap();
    let Value::Handle(speed) = h.native("ConvertGameSpeed", &[Value::Int(3)]).unwrap() else {
        panic!("speed");
    };
    h.admit_startup_settings(
        &ctx,
        crate::playercolor_host::StartupSettings {
            speed,
            fog_enabled,
            fog_mask_enabled,
        },
    )
    .unwrap();
    let owner = h.native("Player", &[Value::Int(0)]).unwrap();
    let other = h.native("Player", &[Value::Int(1)]).unwrap();
    let unit = h
        .native(
            "CreateUnit",
            &[
                owner.clone(),
                Value::Int(i32::from_be_bytes(*b"U001")),
                Value::Real(16.),
                Value::Real(16.),
                Value::Real(0.),
            ],
        )
        .unwrap();
    assert!(h.admit_shared_vision().unwrap());
    let work = h.shared_vision_work_limit().unwrap();
    h.sample_shared_vision(work).unwrap();
    (h, owner, other, unit)
}

fn triple(h: &mut ObjectHost, x: f32, y: f32, player: &Value) -> (bool, bool, bool) {
    let loc = h
        .native("Location", &[Value::Real(x), Value::Real(y)])
        .unwrap();
    let v = h
        .native(
            "IsVisibleToPlayer",
            &[Value::Real(x), Value::Real(y), player.clone()],
        )
        .unwrap();
    let f = h
        .native(
            "IsFoggedToPlayer",
            &[Value::Real(x), Value::Real(y), player.clone()],
        )
        .unwrap();
    let m = h
        .native(
            "IsMaskedToPlayer",
            &[Value::Real(x), Value::Real(y), player.clone()],
        )
        .unwrap();
    assert_eq!(
        h.native("IsLocationVisibleToPlayer", &[loc.clone(), player.clone()])
            .unwrap(),
        v
    );
    assert_eq!(
        h.native("IsLocationFoggedToPlayer", &[loc.clone(), player.clone()])
            .unwrap(),
        f
    );
    assert_eq!(
        h.native("IsLocationMaskedToPlayer", &[loc.clone(), player.clone()])
            .unwrap(),
        m
    );
    h.native("RemoveLocation", &[loc]).unwrap();
    let Value::Bool(v) = v else { panic!("bool") };
    let Value::Bool(f) = f else { panic!("bool") };
    let Value::Bool(m) = m else { panic!("bool") };
    (v, f, m)
}

#[test]
fn visibility_queries_match_native_fog_mask_table_and_null_clamping() {
    let (mut h, owner, other, unit) = visibility_host(true, true);
    // Owner sees its unit's position; another player has it masked.
    assert_eq!(triple(&mut h, 16., 16., &owner), (true, false, false));
    assert_eq!(triple(&mut h, 16., 16., &other), (false, false, true));

    // Out-of-bounds coordinates clamp to the admitted world bounds (0x7f4a60 / 0x480cc0).
    let [[x0, y0], [x1, y1]] = h.vision_world_bounds().unwrap();
    assert_eq!(
        triple(&mut h, x0 - 500., y0 - 500., &owner),
        triple(&mut h, x0, y0, &owner)
    );
    assert_eq!(
        triple(&mut h, x1 + 500., y1 + 500., &owner),
        triple(&mut h, x1, y1, &owner)
    );

    // Hide the unit and resample: previously seen cell becomes fogged (explored);
    // never-seen cell stays masked.
    h.native("ShowUnit", &[unit, Value::Bool(false)]).unwrap();
    let work = h.shared_vision_work_limit().unwrap();
    h.sample_shared_vision(work).unwrap();
    assert_eq!(triple(&mut h, 16., 16., &owner), (false, true, false));
    assert_eq!(triple(&mut h, 16., 16., &other), (false, false, true));

    // Toggle all 4 (fog, mask) combinations against Legacy 0x4775e0 table.
    h.native("FogEnable", &[Value::Bool(true)]).unwrap();
    h.native("FogMaskEnable", &[Value::Bool(false)]).unwrap();
    assert_eq!(triple(&mut h, 16., 16., &owner), (false, true, false));
    assert_eq!(triple(&mut h, 16., 16., &other), (false, true, false));

    h.native("FogEnable", &[Value::Bool(false)]).unwrap();
    h.native("FogMaskEnable", &[Value::Bool(true)]).unwrap();
    assert_eq!(triple(&mut h, 16., 16., &owner), (true, false, false));
    assert_eq!(triple(&mut h, 16., 16., &other), (false, false, true));

    h.native("FogEnable", &[Value::Bool(false)]).unwrap();
    h.native("FogMaskEnable", &[Value::Bool(false)]).unwrap();
    assert_eq!(triple(&mut h, 16., 16., &owner), (true, false, false));
    assert_eq!(triple(&mut h, 16., 16., &other), (true, false, false));

    // Null location and null player return false (0x4992d0, 0x49a4a0).
    let loc = h
        .native("Location", &[Value::Real(16.), Value::Real(16.)])
        .unwrap();
    for coord_name in ["IsVisibleToPlayer", "IsFoggedToPlayer", "IsMaskedToPlayer"] {
        assert_eq!(
            h.native(
                coord_name,
                &[Value::Real(16.), Value::Real(16.), Value::Null]
            )
            .unwrap(),
            Value::Bool(false)
        );
        assert!(
            h.native(
                coord_name,
                &[Value::Real(f32::NAN), Value::Real(16.), owner.clone()],
            )
            .is_err()
        );
        assert!(
            h.native(
                coord_name,
                &[Value::Real(f32::INFINITY), Value::Real(16.), owner.clone()],
            )
            .is_err()
        );
    }
    for loc_name in [
        "IsLocationVisibleToPlayer",
        "IsLocationFoggedToPlayer",
        "IsLocationMaskedToPlayer",
    ] {
        assert_eq!(
            h.native(loc_name, &[Value::Null, owner.clone()]).unwrap(),
            Value::Bool(false)
        );
        assert_eq!(
            h.native(loc_name, &[loc.clone(), Value::Null]).unwrap(),
            Value::Bool(false)
        );
        assert_eq!(
            h.native(loc_name, &[Value::Null, Value::Null]).unwrap(),
            Value::Bool(false)
        );
    }

    // Removed location and wrong handle family are rejected.
    h.native("RemoveLocation", std::slice::from_ref(&loc))
        .unwrap();
    assert!(
        h.native("IsLocationVisibleToPlayer", &[loc, owner.clone()])
            .is_err()
    );
    assert!(
        h.native("IsLocationVisibleToPlayer", &[owner.clone(), owner])
            .is_err()
    );
}

#[test]
fn unit_fogged_and_masked_match_unit_position_and_null_or_removed_rules() {
    let (mut h, owner, other, unit) = visibility_host(true, true);
    assert_eq!(
        h.native("IsUnitFogged", &[unit.clone(), owner.clone()])
            .unwrap(),
        Value::Bool(false)
    );
    assert_eq!(
        h.native("IsUnitVisible", &[unit.clone(), owner.clone()])
            .unwrap(),
        Value::Bool(true)
    );
    assert_eq!(
        h.native("IsUnitInvisible", &[unit.clone(), owner.clone()])
            .unwrap(),
        Value::Bool(false)
    );
    assert_eq!(
        h.native("IsUnitVisible", &[unit.clone(), other.clone()])
            .unwrap(),
        Value::Bool(false)
    );
    assert_eq!(
        h.native("IsUnitInvisible", &[unit.clone(), other.clone()])
            .unwrap(),
        Value::Bool(true)
    );
    // Per-unit UnitShareVision grant counts as visible immediately (0x66d2d7..0x66d2ef).
    h.native(
        "UnitShareVision",
        &[unit.clone(), other.clone(), Value::Bool(true)],
    )
    .unwrap();
    assert_eq!(
        h.native("IsUnitVisible", &[unit.clone(), other.clone()])
            .unwrap(),
        Value::Bool(true)
    );
    assert_eq!(
        h.native("IsUnitInvisible", &[unit.clone(), other.clone()])
            .unwrap(),
        Value::Bool(false)
    );
    h.native(
        "UnitShareVision",
        &[unit.clone(), other.clone(), Value::Bool(false)],
    )
    .unwrap();
    assert_eq!(
        h.native("IsUnitVisible", &[unit.clone(), other.clone()])
            .unwrap(),
        Value::Bool(false)
    );
    assert_eq!(
        h.native("IsUnitMasked", &[unit.clone(), owner.clone()])
            .unwrap(),
        Value::Bool(false)
    );
    assert_eq!(
        h.native("IsUnitFogged", &[unit.clone(), other.clone()])
            .unwrap(),
        Value::Bool(false)
    );
    assert_eq!(
        h.native("IsUnitMasked", &[unit.clone(), other.clone()])
            .unwrap(),
        Value::Bool(true)
    );

    h.native("ShowUnit", &[unit.clone(), Value::Bool(false)])
        .unwrap();
    let work = h.shared_vision_work_limit().unwrap();
    h.sample_shared_vision(work).unwrap();
    assert_eq!(
        h.native("IsUnitFogged", &[unit.clone(), owner.clone()])
            .unwrap(),
        Value::Bool(true)
    );
    assert_eq!(
        h.native("IsUnitMasked", &[unit.clone(), owner.clone()])
            .unwrap(),
        Value::Bool(false)
    );
    assert_eq!(
        h.native("IsUnitFogged", &[unit.clone(), other.clone()])
            .unwrap(),
        Value::Bool(false)
    );
    assert_eq!(
        h.native("IsUnitMasked", &[unit.clone(), other.clone()])
            .unwrap(),
        Value::Bool(true)
    );

    for name in [
        "IsUnitVisible",
        "IsUnitInvisible",
        "IsUnitFogged",
        "IsUnitMasked",
    ] {
        assert_eq!(
            h.native(name, &[Value::Null, owner.clone()]).unwrap(),
            Value::Bool(false)
        );
        assert_eq!(
            h.native(name, &[unit.clone(), Value::Null]).unwrap(),
            Value::Bool(false)
        );
        assert_eq!(
            h.native(name, &[Value::Null, Value::Null]).unwrap(),
            Value::Bool(false)
        );
        assert!(h.native(name, &[owner.clone(), owner.clone()]).is_err());
    }

    h.native("RemoveUnit", std::slice::from_ref(&unit)).unwrap();
    for name in [
        "IsUnitVisible",
        "IsUnitInvisible",
        "IsUnitFogged",
        "IsUnitMasked",
    ] {
        assert_eq!(
            h.native(name, &[unit.clone(), other.clone()]).unwrap(),
            Value::Bool(false)
        );
    }
}

#[test]
fn visibility_queries_return_false_for_null_and_refuse_non_null_when_unadmitted() {
    let mut h = position_host_admitting(
        1000,
        16,
        "// synthetic visibility unadmitted",
        VISIBILITY_DECLARATIONS,
        &sight_fields("16", "16"),
        |h| h,
    )
    .with_locations()
    .unwrap();
    let owner = h.native("Player", &[Value::Int(0)]).unwrap();
    let loc = h
        .native("Location", &[Value::Real(16.), Value::Real(16.)])
        .unwrap();
    assert_eq!(
        h.native("IsLocationVisibleToPlayer", &[Value::Null, owner.clone()])
            .unwrap(),
        Value::Bool(false)
    );
    assert_eq!(
        h.native("IsLocationVisibleToPlayer", &[loc.clone(), Value::Null])
            .unwrap(),
        Value::Bool(false)
    );
    assert!(
        h.native("IsLocationVisibleToPlayer", &[loc, owner.clone()])
            .is_err()
    );
    assert!(
        h.native(
            "IsVisibleToPlayer",
            &[Value::Real(16.), Value::Real(16.), owner],
        )
        .is_err()
    );
}
