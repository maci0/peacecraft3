use super::*;
use crate::camera_margins::SourceWindow;
use crate::inventory::{InventoryBudget, Rules};
use crate::neutral_player::sha256;
use crate::playercolor_host::{ItemCommand, ItemDrop, UseCheck, UseCommit, UseGrant};
use pcx_objects::editor::Overlay;
use pcx_script::HandleId;

const CALLS: &str = r#"
native UnitResetCooldown takes unit u returns nothing
native RemoveUnit takes unit u returns nothing
type item extends widget
type playerunitevent extends eventid
constant native ConvertPlayerUnitEvent takes integer i returns playerunitevent
native TriggerRegisterPlayerUnitEvent takes trigger t, player p, playerunitevent e, boolexpr b returns event
constant native GetTriggerUnit takes nothing returns unit
constant native GetTriggerPlayer takes nothing returns player
constant native GetManipulatingUnit takes nothing returns unit
constant native GetManipulatedItem takes nothing returns item
native SetItemVisible takes item i, boolean show returns nothing
native IsItemVisible takes item i returns boolean
native CreateItem takes integer i, real x, real y returns item
native GetItemCharges takes item i returns integer
native SetItemCharges takes item i, integer c returns nothing
native RemoveItem takes item i returns nothing
native UnitHasItem takes unit u, item i returns boolean
native UnitAddItem takes unit u, item i returns boolean
native UnitAddItemToSlotById takes unit u, integer itemId, integer itemSlot returns boolean
native UnitRemoveItem takes unit u, item i returns nothing
native UnitItemInSlot takes unit u, integer i returns item
native UnitRemoveItemFromSlot takes unit u, integer i returns item
native UnitInventorySize takes unit u returns integer
native SetItemDroppable takes item i, boolean b returns nothing
native SetItemDropOnDeath takes item i, boolean b returns nothing
native SetItemInvulnerable takes item i, boolean b returns nothing
native IsItemInvulnerable takes item i returns boolean
native IssueTargetOrder takes unit u, string o, widget target returns boolean
globals
constant playerunitevent EVENT_PLAYER_UNIT_PICKUP_ITEM=ConvertPlayerUnitEvent(-71)
constant playerunitevent EVENT_PLAYER_UNIT_DROP_ITEM=ConvertPlayerUnitEvent(99)
endglobals
"#;
fn tables(slots: &str) -> Arc<DefaultTables> {
    tables_with_capacity(slots, "1")
}
fn tables_with_capacity(slots: &str, data_ordinal: &str) -> Arc<DefaultTables> {
    let ordinal = data_ordinal.parse::<usize>().unwrap();
    let second_data = if data_ordinal == "2" { "1" } else { "2" };
    let mut row = [
        "L000".to_owned(),
        "Xinv".to_owned(),
        "1".to_owned(),
        "0".to_owned(),
        "0".to_owned(),
        "0".to_owned(),
        "0".to_owned(),
        "1".to_owned(),
        "1".to_owned(),
        "1".to_owned(),
        "0".to_owned(),
    ];
    row[5 + ordinal - 1] = slots.to_owned();
    let row: Vec<&str> = row.iter().map(String::as_str).collect();
    let other = ["AIh1", "AIhe", "1", "0", "0", "0", "0", "0", "0", "0", "20"];
    let data = sylk(
        &[
            "alias",
            "code",
            "levels",
            "reqLevel",
            "levelSkip",
            "DataA1",
            "DataB1",
            "DataC1",
            "DataD1",
            "DataE1",
            "Cool1",
        ],
        &[row.as_slice(), &other],
    );
    let meta = sylk(
        &[
            "ID",
            "field",
            "slk",
            "index",
            "type",
            "category",
            "data",
            "useSpecific",
            "maxVal",
        ],
        &[
            &[
                "alev",
                "levels",
                "AbilityData",
                "-1",
                "int",
                "data",
                "0",
                "",
                "1",
            ],
            &[
                "arlv",
                "reqLevel",
                "AbilityData",
                "-1",
                "int",
                "data",
                "0",
                "",
                "0",
            ],
            &[
                "alsk",
                "levelSkip",
                "AbilityData",
                "-1",
                "int",
                "data",
                "0",
                "",
                "0",
            ],
            &[
                "inv1",
                "Data",
                "AbilityData",
                "-1",
                "int",
                "data",
                data_ordinal,
                "L000",
                "9",
            ],
            &[
                "inv2",
                "Data",
                "AbilityData",
                "-1",
                "bool",
                "data",
                second_data,
                "L000",
                "1",
            ],
            &[
                "inv3",
                "Data",
                "AbilityData",
                "-1",
                "bool",
                "data",
                "3",
                "L000",
                "1",
            ],
            &[
                "inv4",
                "Data",
                "AbilityData",
                "-1",
                "bool",
                "data",
                "4",
                "L000",
                "1",
            ],
            &[
                "inv5",
                "Data",
                "AbilityData",
                "-1",
                "bool",
                "data",
                "5",
                "L000",
                "1",
            ],
        ],
    );
    Arc::new(
        DefaultTables::from_bytes(
            Identity {
                install: "synthetic inventory".into(),
                edition_version: "fixture".into(),
            },
            &[
                (SlkId::AbilityData.path(), &data),
                (SlkId::AbilityMetaData.path(), &meta),
            ],
            &[],
            pcx_objects::editor::EditorReadLimits {
                max_listed_paths: 2,
                max_asset_bytes: 65536,
                max_aggregate_input_bytes: 131072,
            },
        )
        .unwrap(),
    )
}
pub(super) fn order_inputs() -> (
    Arc<crate::order_registry::Registry>,
    crate::unit_activity::Rules,
) {
    let (mut image, mut binding, budget) = crate::order_registry::tests::fixture([431, 744]);
    let third = 0x220 + 9 + 15 + 17;
    image[third + 1..third + 5].copy_from_slice(&0x301480u32.to_le_bytes());
    image[third + 6..third + 10].copy_from_slice(&2122i32.to_le_bytes());
    image[0x680..0x686].copy_from_slice(b"delta\0");
    let mut code = image[0x220..0x220 + binding.initializer.len as usize - 2].to_vec();
    for (address, id) in [(0x301450u32, 937i32), (0x301460, 1133)] {
        code.push(0x68);
        code.extend_from_slice(&address.to_le_bytes());
        code.push(0x68);
        code.extend_from_slice(&id.to_le_bytes());
        code.extend_from_slice(&[0x8b, 0xce, 0xe8]);
        let next = binding.initializer.va + code.len() as u32 + 4;
        code.extend_from_slice(&binding.register.wrapping_sub(next).to_le_bytes());
    }
    code.extend_from_slice(&[0x5e, 0xc3]);
    image[0x220..0x220 + code.len()].copy_from_slice(&code);
    binding.initializer.len = code.len() as u32;
    binding.initializer.digest = sha256(&code);
    image[0x650..0x656].copy_from_slice(b"smart\0");
    image[0x660..0x668].copy_from_slice(b"getitem\0");
    let mut put = |at: usize, prefix: &[u8], id: i32| {
        let mut b = prefix.to_vec();
        b.extend_from_slice(&id.to_le_bytes());
        image[at..at + b.len()].copy_from_slice(&b);
        SourceWindow {
            va: 0x301000 + at as u32 - 0x200,
            len: b.len() as u32,
            digest: sha256(&b),
        }
    };
    let hold = put(0x320, &[0x3d], 431);
    let stop = put(0x330, &[0x81, 0xfb], 744);
    let movement = put(0x340, &[0x3d], 1631);
    let patrol = put(0x350, &[0x3d], 2122);
    binding.image_sha256 = sha256(&image);
    let registry = Arc::new(
        crate::order_registry::Registry::read(&image, binding.clone(), budget, 8, 80).unwrap(),
    );
    let rules = crate::unit_activity::Rules::read(
        &image,
        crate::unit_activity::Binding {
            origin: binding.origin,
            image_sha256: binding.image_sha256,
            hold,
            stop,
            movement,
            patrol,
        },
        &registry,
        budget,
    )
    .unwrap();
    (registry, rules)
}
struct Items;
impl ObjectCatalog for Items {
    fn resolve(&self, rawcode: [u8; 4]) -> Result<Definition, ResolutionProblem> {
        let base = [
            (*b"ipow", "powerup", "0"),
            (*b"idro", "droppable", "1"),
            (*b"idrp", "drop", "0"),
            (*b"iusa", "usable", "0"),
        ];
        let mut rows = base.to_vec();
        if rawcode == *b"T001" {
            for row in &mut rows {
                if row.1 == "powerup" {
                    row.2 = "1";
                }
            }
        }
        if rawcode == *b"W001" {
            rows.extend([
                (*b"iuse", "uses", "-"),
                (*b"iper", "perishable", "0"),
                (*b"iicd", "ignoreCD", "0"),
            ]);
        }
        if rawcode == *b"P001" {
            rows.extend([
                (*b"iusa", "usable", "1"),
                (*b"iuse", "uses", "2"),
                (*b"iper", "perishable", "1"),
                (*b"iicd", "ignoreCD", "0"),
                (*b"icid", "cooldownID", "AIhe"),
                (*b"iabi", "abilList", "AIh1"),
            ]);
        }
        let fields = rows
            .into_iter()
            .map(|(id, column, value)| {
                let mut field = geometry_field(Ok(FieldValue::Cell(value.into())));
                let m = field.metadata.as_mut().unwrap();
                m.fourcc = id;
                m.kind = FieldKind::Bool;
                m.source = FieldSource::Column {
                    slk: SlkId::ItemData,
                    column: column.into(),
                };
                (id, field)
            })
            .collect();
        Ok(definition(
            rawcode,
            pcx_objects::fourcc_text(rawcode),
            ObjectKind::Item,
            fields,
        ))
    }
}
fn open() -> ObjectHost {
    open_with_abilities(true)
}
fn open_expr() -> ObjectHost {
    finish_open(true, true)
}
fn open_with_abilities(admit: bool) -> ObjectHost {
    finish_open(admit, false)
}
fn finish_open(admit: bool, expr: bool) -> ObjectHost {
    let declarations = format!("{}\n{}\n{}", enumeration::TRIGGERS, activity::ORDERS, CALLS);
    let map = if expr {
        "function Pred takes nothing returns boolean\nreturn true\nendfunction\n"
    } else {
        "// inventory"
    };
    let fields = [(*b"uabi", ability_field("abilList", "L000"))];
    let h = position_host_admitting(65536, 16, map, &declarations, &fields, |h| h);
    let tables = tables("2");
    let (registry, activity) = order_inputs();
    let rules = Rules::read(
        Arc::clone(&tables),
        Overlay::default(),
        Arc::clone(&registry),
        &[(
            "synthetic MiscGame",
            b"[Misc]\nPickupItemRange=5\nDropItemRange=7\nGiveItemRange=9",
        )],
        1024,
    )
    .unwrap();
    let h = h
        .with_order_registry(registry)
        .unwrap()
        .with_player_unit_events(8)
        .unwrap();
    let h = if admit {
        h.with_hero_skills(
            tables,
            crate::scripts::AssetIdentity {
                source: "synthetic inventory".into(),
                edition: "fixture".into(),
                version: "fixture".into(),
            },
            Overlay::default(),
            crate::hero_skills::tests::rules(),
            crate::playercolor_host::HeroBudget {
                abilities_per_unit: 8,
                overlay_objects: 4,
                modifications_per_ability: 8,
            },
        )
        .unwrap()
    } else {
        h
    };
    let mut visibility = crate::item_visibility::Rules::fixture();
    visibility.image_sha256 = h.player_client_sha256().unwrap();
    let mut h = h
        .with_item_catalog(
            Arc::new(Items),
            source(),
            crate::playercolor_host::ItemBudget {
                max_records: 8,
                max_retained_fields: 16,
                max_modifications: 0,
            },
        )
        .unwrap()
        .with_item_visibility(visibility)
        .unwrap()
        .with_inventory(
            rules,
            InventoryBudget {
                max_slots_per_unit: 9,
                max_pending_orders: 4,
            },
        )
        .unwrap();
    h.admit_unit_activity(activity, 65536).unwrap();
    h
}
fn unit(h: &mut ObjectHost, x: f32) -> Value {
    let p = h.native("Player", &[Value::Int(4)]).unwrap();
    h.native(
        "CreateUnit",
        &[
            p,
            Value::Int(i32::from_be_bytes(*b"u001")),
            Value::Real(x),
            Value::Real(16.),
            Value::Real(0.),
        ],
    )
    .unwrap()
}
fn item(h: &mut ObjectHost, x: f32) -> Value {
    h.native(
        "CreateItem",
        &[
            Value::Int(i32::from_be_bytes(*b"I001")),
            Value::Real(x),
            Value::Real(16.),
        ],
    )
    .unwrap()
}
fn id(v: &Value) -> HandleId {
    let Value::Handle(id) = v else {
        panic!("handle")
    };
    *id
}
#[test]
fn inventory_slots_transfer_drop_remove_and_null_lifetimes_are_canonical() {
    let mut h = open();
    let a = unit(&mut h, 16.);
    let b = unit(&mut h, 32.);
    let first = item(&mut h, 48.);
    let second = item(&mut h, 64.);
    let third = item(&mut h, 80.);
    assert_eq!(
        h.native("UnitHasItem", &[a.clone(), first.clone()])
            .unwrap(),
        Value::Bool(false)
    );
    assert_eq!(
        h.native("UnitInventorySize", std::slice::from_ref(&a))
            .unwrap(),
        Value::Int(2)
    );
    for i in [&first, &second] {
        assert_eq!(
            h.native("UnitAddItem", &[a.clone(), i.clone()]).unwrap(),
            Value::Bool(true)
        );
    }
    assert_eq!(
        h.native("UnitAddItem", &[a.clone(), third.clone()])
            .unwrap(),
        Value::Bool(false)
    );
    assert_eq!(
        h.native("UnitItemInSlot", &[a.clone(), Value::Int(0)])
            .unwrap(),
        first
    );
    assert_eq!(
        h.native("UnitAddItem", &[b.clone(), first.clone()])
            .unwrap(),
        Value::Bool(true)
    );
    assert_eq!(
        h.native("UnitHasItem", &[a.clone(), first.clone()])
            .unwrap(),
        Value::Bool(false)
    );
    assert_eq!(
        h.native("UnitRemoveItemFromSlot", &[b.clone(), Value::Int(0)])
            .unwrap(),
        first
    );
    assert_eq!(h.executed_item(id(&first)).unwrap().held_by, None);
    assert_eq!(h.executed_item(id(&first)).unwrap().x, 32.);
    h.native("RemoveItem", std::slice::from_ref(&second))
        .unwrap();
    assert_eq!(
        h.native("UnitHasItem", &[a.clone(), second]).unwrap(),
        Value::Bool(false)
    );
    assert_eq!(
        h.native("UnitHasItem", &[a, Value::Null]).unwrap(),
        Value::Bool(false)
    );
}
const LOCAL: i32 = 4;

fn in_slot(h: &mut ObjectHost, unit: &Value, slot: i32) -> Value {
    h.native("UnitItemInSlot", &[unit.clone(), Value::Int(slot)])
        .unwrap()
}
fn hold(h: &mut ObjectHost, unit: &Value, item: &Value) {
    assert_eq!(
        h.native("UnitAddItem", &[unit.clone(), item.clone()])
            .unwrap(),
        Value::Bool(true)
    );
}
/// Runs the simulation to `until` seconds so walking holders arrive.
fn walk(h: &mut ObjectHost, until: f64) {
    h.next_timer_expiry(until, &mut 1000).unwrap();
    h.advance_unit_activity(until, &mut 65536).unwrap();
}
fn watch_item_events(h: &mut ObjectHost) {
    let t = h.native("CreateTrigger", &[]).unwrap();
    let player = h.native("Player", &[Value::Int(LOCAL)]).unwrap();
    for code in [-71, 99] {
        let event = h
            .native("ConvertPlayerUnitEvent", &[Value::Int(code)])
            .unwrap();
        h.native(
            "TriggerRegisterPlayerUnitEvent",
            &[t.clone(), player.clone(), event, Value::Null],
        )
        .unwrap();
    }
}

#[test]
fn dragging_between_slots_moves_or_trades_and_fires_no_event() {
    let mut h = open();
    watch_item_events(&mut h);
    let a = unit(&mut h, 16.);
    let (first, second) = (item(&mut h, 48.), item(&mut h, 64.));
    hold(&mut h, &a, &first);
    while h.take_fired_event().is_some() {}
    let moved = |h: &mut ObjectHost, from, to| {
        h.player_move_item(LOCAL, id(&a), from, ItemDrop::Slot(to))
            .unwrap()
    };
    assert_eq!(moved(&mut h, 0, 1), ItemCommand::Done);
    assert_eq!(in_slot(&mut h, &a, 0), Value::Null);
    assert_eq!(in_slot(&mut h, &a, 1), first);
    hold(&mut h, &a, &second);
    while h.take_fired_event().is_some() {}
    assert_eq!(in_slot(&mut h, &a, 0), second);
    assert_eq!(moved(&mut h, 0, 1), ItemCommand::Done);
    assert_eq!(
        (in_slot(&mut h, &a, 0), in_slot(&mut h, &a, 1)),
        (first.clone(), second.clone())
    );
    // Released on its own slot: nothing changes.
    assert_eq!(moved(&mut h, 1, 1), ItemCommand::Done);
    assert_eq!(in_slot(&mut h, &a, 1), second);
    assert_eq!(
        h.executed_item(id(&first)).unwrap().held_by,
        Some((id(&a), 0))
    );
    // Refusals say why and change nothing.
    assert_eq!(
        moved(&mut h, 0, 2),
        ItemCommand::Refused("that slot does not exist")
    );
    assert_eq!(
        h.player_move_item(LOCAL + 1, id(&a), 0, ItemDrop::Slot(1))
            .unwrap(),
        ItemCommand::Refused("that unit is not yours")
    );
    assert_eq!(
        moved(&mut h, 5, 0),
        ItemCommand::Refused("there is no item in that slot")
    );
    assert_eq!(in_slot(&mut h, &a, 0), first);
    assert!(h.take_fired_event().is_none(), "trades fire no event");
}

#[test]
fn a_drop_in_range_lands_on_the_point_and_a_far_one_walks_there_first() {
    let mut h = open();
    watch_item_events(&mut h);
    let a = unit(&mut h, 16.);
    let (near, far) = (item(&mut h, 48.), item(&mut h, 64.));
    hold(&mut h, &a, &near);
    hold(&mut h, &a, &far);
    let drop_at = |h: &mut ObjectHost, slot, x: f32| {
        h.player_move_item(LOCAL, id(&a), slot, ItemDrop::Ground([x, 16.]))
            .unwrap()
    };
    // The source drop range is 7: 4 away drops now, onto the clicked point.
    assert_eq!(drop_at(&mut h, 0, 20.), ItemCommand::Done);
    let dropped = h.executed_item(id(&near)).unwrap();
    assert_eq!((dropped.held_by, dropped.x, dropped.y), (None, 20., 16.));
    let fired = h.take_fired_event().unwrap();
    h.begin_fired_event(&fired).unwrap().unwrap();
    assert_eq!(h.native("GetManipulatedItem", &[]).unwrap(), near);
    h.finish_fired_event();
    // 44 away: the holder walks, keeps the item meanwhile, then drops it at the point.
    assert_eq!(drop_at(&mut h, 1, 60.), ItemCommand::Walking);
    assert_eq!(in_slot(&mut h, &a, 1), far);
    walk(&mut h, 9.);
    let dropped = h.executed_item(id(&far)).unwrap();
    assert_eq!((dropped.held_by, dropped.x, dropped.y), (None, 60., 16.));
    let position = h.executed_unit(id(&a)).unwrap().position.unwrap();
    assert!((position[0] - 60.).abs() <= 7.0, "{position:?}");
    assert!(h.take_fired_event().is_some());
}

#[test]
fn another_order_cancels_a_walking_drop() {
    let mut h = open();
    let a = unit(&mut h, 16.);
    let held = item(&mut h, 48.);
    hold(&mut h, &a, &held);
    assert_eq!(
        h.player_move_item(LOCAL, id(&a), 0, ItemDrop::Ground([80., 16.]))
            .unwrap(),
        ItemCommand::Walking
    );
    // Any other order replaces it; here a pickup of an item on the other side.
    let elsewhere = item(&mut h, 4.);
    assert_eq!(
        h.native(
            "IssueTargetOrder",
            &[a.clone(), Value::Str("getitem".into()), elsewhere]
        )
        .unwrap(),
        Value::Bool(true)
    );
    walk(&mut h, 9.);
    assert_eq!(in_slot(&mut h, &a, 0), held);
    assert_eq!(h.executed_item(id(&held)).unwrap().x, 48.);
}

#[test]
fn giving_walks_to_an_ally_and_moves_the_item_into_its_inventory() {
    let mut h = open();
    watch_item_events(&mut h);
    let (a, b) = (unit(&mut h, 16.), unit(&mut h, 40.));
    let held = item(&mut h, 48.);
    hold(&mut h, &a, &held);
    // 24 away with a source give range of 9.
    assert_eq!(
        h.player_move_item(LOCAL, id(&a), 0, ItemDrop::Unit(id(&b)))
            .unwrap(),
        ItemCommand::Walking
    );
    assert_eq!(in_slot(&mut h, &a, 0), held);
    walk(&mut h, 9.);
    assert_eq!(in_slot(&mut h, &a, 0), Value::Null);
    assert_eq!(in_slot(&mut h, &b, 0), held);
    // A drop event for the giver and a pickup for the receiver.
    assert!(h.take_fired_event().is_some());
}

#[test]
fn a_give_within_the_source_range_is_immediate() {
    let mut h = open();
    let (a, b) = (unit(&mut h, 16.), unit(&mut h, 24.));
    let (held, other) = (item(&mut h, 48.), item(&mut h, 52.));
    hold(&mut h, &a, &held);
    hold(&mut h, &b, &other);
    for unit in [&a, &b] {
        let at = h.executed_unit(id(unit)).unwrap().position.unwrap();
        assert!(
            at[0] <= 24.0 + 1.0,
            "fixture spread the units apart: {at:?}"
        );
    }
    assert_eq!(
        h.player_move_item(LOCAL, id(&a), 0, ItemDrop::Unit(id(&b)))
            .unwrap(),
        ItemCommand::Done
    );
    assert_eq!(in_slot(&mut h, &a, 0), Value::Null);
    // The receiver puts it in its first free slot.
    assert_eq!(in_slot(&mut h, &b, 1), held);
    assert_eq!(in_slot(&mut h, &b, 0), other);
}

#[test]
fn a_give_is_refused_with_its_reason() {
    let mut h = open();
    let (a, b) = (unit(&mut h, 16.), unit(&mut h, 20.));
    let (first, second, third) = (item(&mut h, 48.), item(&mut h, 52.), item(&mut h, 56.));
    hold(&mut h, &a, &first);
    let give = |h: &mut ObjectHost, to: &Value| {
        h.player_move_item(LOCAL, id(&a), 0, ItemDrop::Unit(id(to)))
            .unwrap()
    };
    assert_eq!(
        give(&mut h, &a),
        ItemCommand::Refused("the unit already holds that item")
    );
    let enemy_player = h.native("Player", &[Value::Int(LOCAL + 1)]).unwrap();
    let Value::Handle(_) = h
        .native(
            "CreateUnit",
            &[
                enemy_player,
                Value::Int(i32::from_be_bytes(*b"u001")),
                Value::Real(24.),
                Value::Real(16.),
                Value::Real(0.),
            ],
        )
        .unwrap()
    else {
        panic!("unit")
    };
    let stranger = h
        .executed_units()
        .map(|(handle, _)| handle)
        .find(|handle| *handle != id(&a) && *handle != id(&b))
        .unwrap();
    assert_eq!(
        give(&mut h, &Value::Handle(stranger)),
        ItemCommand::Refused("only allies can be given items")
    );
    hold(&mut h, &b, &second);
    hold(&mut h, &b, &third);
    assert_eq!(
        give(&mut h, &b),
        ItemCommand::Refused("that unit's inventory is full")
    );
    h.native("SetItemDroppable", &[first.clone(), Value::Bool(false)])
        .unwrap();
    assert_eq!(
        give(&mut h, &b),
        ItemCommand::Refused("that item cannot be dropped")
    );
    assert_eq!(
        h.player_move_item(LOCAL, id(&a), 0, ItemDrop::Ground([17., 16.]))
            .unwrap(),
        ItemCommand::Refused("that item cannot be dropped")
    );
    assert_eq!(in_slot(&mut h, &a, 0), first);
}

#[test]
fn pickup_routes_then_delivers_real_item_unit_player_context() {
    let mut h = open();
    let a = unit(&mut h, 16.);
    let target = item(&mut h, 80.);
    let t = h.native("CreateTrigger", &[]).unwrap();
    let player = h.native("Player", &[Value::Int(4)]).unwrap();
    let event = h
        .native("ConvertPlayerUnitEvent", &[Value::Int(-71)])
        .unwrap();
    h.native(
        "TriggerRegisterPlayerUnitEvent",
        &[t, player.clone(), event, Value::Null],
    )
    .unwrap();
    assert_eq!(
        h.native(
            "IssueTargetOrder",
            &[a.clone(), Value::Str("getitem".into()), target.clone()]
        )
        .unwrap(),
        Value::Bool(true)
    );
    assert_eq!(
        h.native("UnitHasItem", &[a.clone(), target.clone()])
            .unwrap(),
        Value::Bool(false)
    );
    assert_eq!(
        h.native("GetUnitCurrentOrder", std::slice::from_ref(&a))
            .unwrap(),
        Value::Int(1133)
    );
    h.next_timer_expiry(9., &mut 1000).unwrap();
    h.advance_unit_activity(9., &mut 65536).unwrap();
    assert_eq!(
        h.native("UnitHasItem", &[a.clone(), target.clone()])
            .unwrap(),
        Value::Bool(true)
    );
    let fired = h.take_fired_event().unwrap();
    h.begin_fired_event(&fired).unwrap().unwrap();
    assert_eq!(h.native("GetManipulatedItem", &[]).unwrap(), target);
    assert_eq!(h.native("GetManipulatingUnit", &[]).unwrap(), a);
    assert_eq!(h.native("GetTriggerPlayer", &[]).unwrap(), player);
    h.finish_fired_event();
    assert!(h.take_fired_event().is_none());
}

#[test]
fn inventory_source_capacity_overlays_and_permission_flags_drive_policy() {
    let (registry, _) = order_inputs();
    let profiles = [(
        "synthetic",
        b"[Misc]\nPickupItemRange=3\nDropItemRange=4\nGiveItemRange=5".as_slice(),
    )];
    let mut overlay = Overlay::default();
    let modification = |field, pointer, value| pcx_objects::Mod {
        field,
        value_type: pcx_objects::ValueType::Int,
        selectors: Some([1, pointer]),
        value: pcx_objects::Value::Int(value),
        end_word: 0,
    };
    overlay.mods.insert(
        "L000".into(),
        vec![
            modification(*b"inv1", 1, 4),
            modification(*b"inv4", 4, 0),
            modification(*b"inv2", 2, 1),
        ],
    );
    let rules = Rules::read(tables("2"), overlay, Arc::clone(&registry), &profiles, 1024).unwrap();
    let policy = rules.policy([(*b"L000", 1)].into_iter(), 9).unwrap();
    assert_eq!(policy.slots, 4);
    assert!(!policy.get_items);
    assert!(policy.drop_on_death);
    assert!(rules.policy([(*b"L000", 1)].into_iter(), 3).is_err());
    assert!(
        rules
            .policy([(*b"L000", 1), (*b"L000", 1)].into_iter(), 9)
            .is_err()
    );
    assert!(
        Rules::read(
            tables("2"),
            Overlay::default(),
            registry,
            &[("missing", b"[Misc]\nPickupItemRange=3")],
            1024
        )
        .is_err()
    );
}

#[test]
fn inventory_capacity_reads_and_validates_the_metadata_data_pointer() {
    let (registry, _) = order_inputs();
    let profiles = [(
        "synthetic",
        b"[Misc]\nPickupItemRange=3\nDropItemRange=4\nGiveItemRange=5".as_slice(),
    )];
    let rules = |overlay| {
        Rules::read(
            tables_with_capacity("4", "2"),
            overlay,
            Arc::clone(&registry),
            &profiles,
            1024,
        )
        .unwrap()
    };
    let policy = rules(Overlay::default())
        .policy([(*b"L000", 1)].into_iter(), 9)
        .unwrap();
    assert_eq!(policy.slots, 4, "DataB is the metadata Data column");

    let capacity = |pointer, value_type, value| pcx_objects::Mod {
        field: *b"inv1",
        value_type,
        selectors: Some([1, pointer]),
        value,
        end_word: 0,
    };
    let mut overlay = Overlay::default();
    overlay.mods.insert(
        "L000".into(),
        vec![capacity(
            2,
            pcx_objects::ValueType::Int,
            pcx_objects::Value::Int(6),
        )],
    );
    assert_eq!(
        rules(overlay)
            .policy([(*b"L000", 1)].into_iter(), 9)
            .unwrap()
            .slots,
        6
    );

    for pointer in [0, 1] {
        let mut overlay = Overlay::default();
        overlay.mods.insert(
            "L000".into(),
            vec![capacity(
                pointer,
                pcx_objects::ValueType::Int,
                pcx_objects::Value::Int(6),
            )],
        );
        let error = rules(overlay)
            .policy([(*b"L000", 1)].into_iter(), 9)
            .unwrap_err();
        assert!(
            error.contains(&format!(
                "data pointer {pointer} does not match metadata data column 2"
            )),
            "{error}"
        );
    }

    let mut overlay = Overlay::default();
    overlay.mods.insert(
        "L000".into(),
        vec![capacity(
            2,
            pcx_objects::ValueType::Str,
            pcx_objects::Value::Str(b"6".to_vec()),
        )],
    );
    assert_eq!(
        rules(overlay)
            .policy([(*b"L000", 1)].into_iter(), 9)
            .unwrap_err(),
        "noninteger inventory override"
    );

    let mut overlay = Overlay::default();
    overlay.mods.insert(
        "L000".into(),
        vec![
            capacity(2, pcx_objects::ValueType::Int, pcx_objects::Value::Int(3)),
            capacity(2, pcx_objects::ValueType::Int, pcx_objects::Value::Int(6)),
        ],
    );
    assert_eq!(
        rules(overlay)
            .policy([(*b"L000", 1)].into_iter(), 9)
            .unwrap()
            .slots,
        6,
        "the latest matching capacity override wins"
    );
}

#[test]
fn inventory_refusals_preserve_ground_ownership_and_pending_replacement() {
    let mut h = open();
    let a = unit(&mut h, 16.);
    let target = item(&mut h, 80.);
    assert!(h.native("UnitAddItem", &[a.clone(), a.clone()]).is_err());
    assert!(
        h.native("UnitHasItem", &[Value::Null, Value::Int(1)])
            .is_err()
    );
    assert_eq!(h.executed_item(id(&target)).unwrap().held_by, None);
    h.native(
        "IssueTargetOrder",
        &[a.clone(), Value::Str("smart".into()), target.clone()],
    )
    .unwrap();
    h.native(
        "IssueImmediateOrder",
        &[a.clone(), Value::Str("beta".into())],
    )
    .unwrap();
    h.next_timer_expiry(20., &mut 1000).unwrap();
    h.advance_unit_activity(20., &mut 65536).unwrap();
    assert_eq!(
        h.native("UnitHasItem", &[a.clone(), target.clone()])
            .unwrap(),
        Value::Bool(false)
    );
    h.native("UnitAddItem", &[a.clone(), target.clone()])
        .unwrap();
    h.forget_inventory_unit(id(&a), true).unwrap();
    assert_eq!(h.executed_item(id(&target)).unwrap().held_by, None);
}

#[test]
#[ignore = "requires PCX_INVENTORY_CATALOG retained selected source copy and PCX_PLAYER_RESOURCE_IMAGE selected original executable"]
fn supplied_inventory_sources_produce_hart_policy() {
    use pcx_objects::editor::defaults::Family;
    let root = std::path::PathBuf::from(
        std::env::var("PCX_INVENTORY_CATALOG").expect("PCX_INVENTORY_CATALOG"),
    );
    let image_path = std::env::var("PCX_PLAYER_RESOURCE_IMAGE").expect("PCX_PLAYER_RESOURCE_IMAGE");
    let owned: Vec<_> = SlkId::ALL
        .iter()
        .filter_map(|id| {
            std::fs::read(root.join(id.path().replace('\\', "/").to_ascii_lowercase()))
                .ok()
                .map(|bytes| (id.path(), bytes))
        })
        .collect();
    let supplied: Vec<_> = owned
        .iter()
        .map(|(path, bytes)| (*path, bytes.as_slice()))
        .collect();
    let tables = Arc::new(
        DefaultTables::from_bytes(
            Identity {
                install: root.display().to_string(),
                edition_version: "explicit selected original source copy".into(),
            },
            &supplied,
            &[],
            pcx_objects::editor::EditorReadLimits {
                max_listed_paths: 128,
                max_asset_bytes: 16 << 20,
                max_aggregate_input_bytes: 128 << 20,
            },
        )
        .unwrap(),
    );
    let image = std::fs::read(&image_path).unwrap();
    let registry = Arc::new(
        crate::campaign_client::order_registry(
            &image,
            crate::scripts::AssetIdentity {
                source: image_path,
                edition: "Legacy".into(),
                version: "caller selected; image digest checked".into(),
            },
        )
        .unwrap(),
    );
    let misc = std::fs::read(root.join("units/miscgame.txt")).unwrap();
    let rules = Rules::read(
        Arc::clone(&tables),
        Overlay::default(),
        registry,
        &[("selected Units/MiscGame.txt", &misc)],
        8 << 20,
    )
    .unwrap();
    let table = tables.editor().table(SlkId::UnitAbilities).unwrap();
    let row = tables.editor().row(SlkId::UnitAbilities, "Hart").unwrap();
    let list = table
        .get(row, table.column_of("abilList").unwrap())
        .unwrap();
    let aliases: Vec<_> = list
        .split(',')
        .map(|s| {
            let object = tables.object(Family::Ability, s.trim()).unwrap();
            let first = *object.level_columns().keys().next().unwrap();
            (
                s.trim().as_bytes().try_into().unwrap(),
                i32::try_from(first).unwrap(),
            )
        })
        .collect();
    let policy = rules.policy(aliases.into_iter(), 128).unwrap();
    assert!(policy.slots > 0 && policy.get_items && policy.drop_items && policy.use_items);
    eprintln!(
        "original Hart inventory policy={policy:?} pickup_range={} source={:?} assets={:?}",
        rules.pickup_range,
        tables.identity(),
        tables.assets()
    );
}

#[test]
fn inventory_death_and_drop_flags_and_ordinary_unit_lifecycle_remain_distinct() {
    let mut h = open();
    let unit = unit(&mut h, 16.);
    let item = item(&mut h, 32.);
    h.native("UnitAddItem", &[unit.clone(), item.clone()])
        .unwrap();
    assert!(h.can_drop_inventory_item(id(&unit), id(&item)).unwrap());
    assert!(!h.can_use_inventory_item(id(&unit), id(&item)).unwrap());
    h.native("SetItemDroppable", &[item.clone(), Value::Bool(false)])
        .unwrap();
    assert!(!h.can_drop_inventory_item(id(&unit), id(&item)).unwrap());
    h.forget_inventory_unit(id(&unit), false).unwrap();
    assert_eq!(
        h.native("UnitHasItem", &[unit.clone(), item.clone()])
            .unwrap(),
        Value::Bool(true)
    );
    h.native("SetItemDropOnDeath", &[item.clone(), Value::Bool(true)])
        .unwrap();
    h.forget_inventory_unit(id(&unit), false).unwrap();
    assert_eq!(h.executed_item(id(&item)).unwrap().held_by, None);
    let mut ordinary = open_with_abilities(false);
    let value = self::unit(&mut ordinary, 16.);
    assert!(ordinary.inventory_policy(id(&value)).is_err());
    ordinary.forget_inventory_unit(id(&value), false).unwrap();
    ordinary.forget_inventory_unit(id(&value), true).unwrap();
}

/// Inventory host with the game clock and item use admitted. Potions are `P001` rows.
fn open_with_item_use() -> ObjectHost {
    open_with_item_use_budget(8)
}

fn open_with_item_use_budget(records: usize) -> ObjectHost {
    open()
        .with_item_use(
            crate::item_use_rules::Rules::new(tables("2"), Overlay::default()),
            records,
        )
        .unwrap()
}

fn potion(h: &mut ObjectHost) -> HandleId {
    id(&h
        .native(
            "CreateItem",
            &[
                Value::Int(i32::from_be_bytes(*b"P001")),
                Value::Real(0.),
                Value::Real(16.),
            ],
        )
        .unwrap())
}

fn give(h: &mut ObjectHost, unit: HandleId, item: HandleId) {
    assert_eq!(
        h.native("UnitAddItem", &[Value::Handle(unit), Value::Handle(item)])
            .unwrap(),
        Value::Bool(true)
    );
}

fn charges_of(h: &mut ObjectHost, item: HandleId) -> Value {
    h.native("GetItemCharges", &[Value::Handle(item)]).unwrap()
}

/// Two units, and one potion held by the first. Handles are deterministic for each fresh host.
fn holder_setup(h: &mut ObjectHost) -> (HandleId, HandleId, HandleId) {
    let a = id(&unit(h, 16.));
    let b = id(&unit(h, 32.));
    let p = potion(h);
    give(h, a, p);
    (a, b, p)
}

fn grant<E: std::fmt::Debug>(check: Result<UseCheck, E>) -> UseGrant {
    match check.unwrap() {
        UseCheck::Ready(grant) => grant,
        other => panic!("expected ready, got {other:?}"),
    }
}

#[test]
fn use_path_checks_the_holder_then_commits_one_charge_and_the_group_cooldown() {
    let mut h = open_with_item_use();
    let (a, _, p) = holder_setup(&mut h);
    let g = grant(h.check_item_use(a, p));
    assert_eq!((g.unit(), g.item(), g.time()), (a, p, 0.0));
    let commit = h.commit_item_use(g).unwrap();
    assert_eq!(
        commit,
        UseCommit {
            charges: Some(1),
            remove: false
        }
    );
    assert_eq!(charges_of(&mut h, p), Value::Int(1));
    assert_eq!(
        h.check_item_use(a, p).unwrap(),
        UseCheck::OnCooldown { remaining: 20.0 }
    );
}

#[test]
fn a_unit_that_does_not_hold_the_item_is_not_held() {
    let mut h = open_with_item_use();
    let (a, b, p) = holder_setup(&mut h);
    assert_eq!(h.check_item_use(b, p).unwrap(), UseCheck::NotHeld);
    let loose = potion(&mut h);
    assert_eq!(h.check_item_use(a, loose).unwrap(), UseCheck::NotHeld);
    assert_eq!(charges_of(&mut h, p), Value::Int(2));
}

#[test]
fn a_transfer_between_check_and_commit_makes_the_grant_stale_without_writes() {
    let mut h = open_with_item_use();
    let (a, b, p) = holder_setup(&mut h);
    let g = grant(h.check_item_use(a, p));
    h.native("UnitRemoveItem", &[Value::Handle(a), Value::Handle(p)])
        .unwrap();
    give(&mut h, b, p);
    assert!(h.commit_item_use(g).is_err());
    assert_eq!(charges_of(&mut h, p), Value::Int(2));
    assert!(
        h.check_item_use(b, p)
            .map(|c| matches!(c, UseCheck::Ready(_)))
            .unwrap()
    );
}

#[test]
fn a_drop_between_check_and_commit_makes_the_grant_stale() {
    let mut h = open_with_item_use();
    let (a, _, p) = holder_setup(&mut h);
    let g = grant(h.check_item_use(a, p));
    h.native("UnitRemoveItem", &[Value::Handle(a), Value::Handle(p)])
        .unwrap();
    assert!(h.commit_item_use(g).is_err());
    assert_eq!(charges_of(&mut h, p), Value::Int(2));
}

#[test]
fn removing_the_item_between_check_and_commit_refuses_and_reads_zero() {
    let mut h = open_with_item_use();
    let (a, _, p) = holder_setup(&mut h);
    let g = grant(h.check_item_use(a, p));
    h.native("RemoveItem", &[Value::Handle(p)]).unwrap();
    assert!(h.commit_item_use(g).is_err());
    assert_eq!(charges_of(&mut h, p), Value::Int(0));
}

#[test]
fn a_delayed_commit_after_the_game_clock_advances_refuses_and_a_fresh_check_starts_at_the_new_time()
{
    let mut h = open_with_item_use();
    let (a, _, p) = holder_setup(&mut h);
    let stale = grant(h.check_item_use(a, p));
    h.set_timer_game_time(1.0).unwrap();
    let err = h.commit_item_use(stale).unwrap_err();
    assert!(err.to_string().contains("expired"), "{err}");
    assert_eq!(charges_of(&mut h, p), Value::Int(2));
    let fresh = grant(h.check_item_use(a, p));
    assert_eq!(fresh.time(), 1.0);
    h.commit_item_use(fresh).unwrap();
    assert_eq!(
        h.check_item_use(a, p).unwrap(),
        UseCheck::OnCooldown { remaining: 20.0 }
    );
    h.set_timer_game_time(20.5).unwrap();
    assert_eq!(
        h.check_item_use(a, p).unwrap(),
        UseCheck::OnCooldown { remaining: 0.5 }
    );
}

#[test]
fn a_grant_from_another_host_session_refuses_even_with_the_same_handles() {
    let mut first = open_with_item_use();
    let mut second = open_with_item_use();
    let (a1, _, p1) = holder_setup(&mut first);
    let (a2, _, p2) = holder_setup(&mut second);
    assert_eq!((a1, p1), (a2, p2), "same handles in both hosts");
    let g = grant(first.check_item_use(a1, p1));
    let err = second.commit_item_use(g).unwrap_err();
    assert!(err.to_string().contains("another host session"), "{err}");
    assert_eq!(charges_of(&mut second, p2), Value::Int(2));
    let own = grant(second.check_item_use(a2, p2));
    assert!(second.commit_item_use(own).is_ok());
}

/// Two holders, each with one potion of the same group. A's use at t=0 is the only event.
fn two_holder_readiness() -> UseCheck {
    let mut h = open_with_item_use();
    let a = id(&unit(&mut h, 16.));
    let b = id(&unit(&mut h, 32.));
    let pa = potion(&mut h);
    let pb = potion(&mut h);
    give(&mut h, a, pa);
    give(&mut h, b, pb);
    h.commit_item_use(grant(h.check_item_use(a, pa))).unwrap();
    h.check_item_use(b, pb).unwrap()
}

#[test]
fn using_a_potion_does_not_start_another_holders_group() {
    assert!(matches!(two_holder_readiness(), UseCheck::Ready(_)));
}

#[test]
fn reset_only_clears_the_named_holders_item_groups_without_refunding_charges() {
    let mut h = open_with_item_use();
    let a = id(&unit(&mut h, 16.));
    let b = id(&unit(&mut h, 32.));
    let pa = potion(&mut h);
    let pb = potion(&mut h);
    give(&mut h, a, pa);
    give(&mut h, b, pb);
    h.commit_item_use(grant(h.check_item_use(a, pa))).unwrap();
    h.commit_item_use(grant(h.check_item_use(b, pb))).unwrap();
    h.native("UnitResetCooldown", &[Value::Handle(a)]).unwrap();
    assert!(matches!(
        h.check_item_use(a, pa).unwrap(),
        UseCheck::Ready(_)
    ));
    assert_eq!(
        h.check_item_use(b, pb).unwrap(),
        UseCheck::OnCooldown { remaining: 20. }
    );
    assert_eq!(charges_of(&mut h, pa), Value::Int(1));
    assert_eq!(charges_of(&mut h, pb), Value::Int(1));
    let next = grant(h.check_item_use(a, pa));
    h.commit_item_use(next).unwrap();
    assert_eq!(charges_of(&mut h, pa), Value::Int(0));
}

#[test]
fn resetting_or_removing_a_holder_reclaims_its_bounded_group_records() {
    for native in ["UnitResetCooldown", "RemoveUnit"] {
        let mut h = open_with_item_use_budget(1);
        let (a, b, p) = holder_setup(&mut h);
        h.commit_item_use(grant(h.check_item_use(a, p))).unwrap();
        h.native("UnitRemoveItem", &[Value::Handle(a), Value::Handle(p)])
            .unwrap();
        give(&mut h, b, p);
        // Same item record, a new holder/group record: refusal must not spend its last charge.
        let err = h
            .commit_item_use(grant(h.check_item_use(b, p)))
            .unwrap_err();
        assert!(err.to_string().contains("item cooldown groups"), "{err}");
        assert_eq!(charges_of(&mut h, p), Value::Int(1));
        h.native(native, &[Value::Handle(a)]).unwrap();
        h.native("UnitResetCooldown", &[Value::Handle(a)]).unwrap();
        h.commit_item_use(grant(h.check_item_use(b, p))).unwrap();
        assert_eq!(charges_of(&mut h, p), Value::Int(0));
    }
}

#[test]
fn reset_is_admitted_on_ordinary_units_without_hero_skill_rules() {
    let mut h = open_with_abilities(false);
    let a = unit(&mut h, 16.);
    assert_eq!(h.native("UnitResetCooldown", &[a]), Ok(Value::Null));
}

#[test]
fn a_refused_effect_drops_the_grant_and_leaves_charges_and_cooldown_untouched() {
    let mut h = open_with_item_use();
    let (a, _, p) = holder_setup(&mut h);
    drop(grant(h.check_item_use(a, p)));
    assert_eq!(charges_of(&mut h, p), Value::Int(2));
    assert!(matches!(
        h.check_item_use(a, p).unwrap(),
        UseCheck::Ready(_)
    ));
}

#[test]
fn duplicate_grants_for_one_holders_group_commit_once() {
    let mut h = open_with_item_use();
    let (a, _, pa) = holder_setup(&mut h);
    let pb = potion(&mut h);
    give(&mut h, a, pb);
    let first = grant(h.check_item_use(a, pa));
    let second = grant(h.check_item_use(a, pb));
    h.commit_item_use(first).unwrap();
    assert!(h.commit_item_use(second).is_err());
    assert_eq!(charges_of(&mut h, pb), Value::Int(2));
}

#[test]
fn independent_holders_grants_do_not_invalidate_one_another() {
    let mut h = open_with_item_use();
    let (a, b, pa) = holder_setup(&mut h);
    let pb = potion(&mut h);
    give(&mut h, b, pb);
    let first = grant(h.check_item_use(a, pa));
    let second = grant(h.check_item_use(b, pb));
    h.commit_item_use(first).unwrap();
    h.commit_item_use(second).unwrap();
    assert_eq!(charges_of(&mut h, pa), Value::Int(1));
    assert_eq!(charges_of(&mut h, pb), Value::Int(1));
}

#[test]
fn the_last_charge_marks_the_perishable_potion_for_removal() {
    let mut h = open_with_item_use();
    let (a, _, p) = holder_setup(&mut h);
    h.commit_item_use(grant(h.check_item_use(a, p))).unwrap();
    h.set_timer_game_time(20.0).unwrap();
    let last = h.commit_item_use(grant(h.check_item_use(a, p))).unwrap();
    assert_eq!(last.charges, Some(0));
    assert!(last.remove);
}

#[test]
fn zero_charges_refuse_the_use_without_a_cooldown_or_writes() {
    let mut h = open_with_item_use();
    let (a, _, p) = holder_setup(&mut h);
    h.native("SetItemCharges", &[Value::Handle(p), Value::Int(0)])
        .unwrap();
    assert_eq!(h.check_item_use(a, p).unwrap(), UseCheck::NoCharges);
    assert_eq!(charges_of(&mut h, p), Value::Int(0));
    assert!(matches!(
        h.check_item_use(a, p).unwrap(),
        UseCheck::NoCharges
    ));
}

fn wand(h: &mut ObjectHost) -> HandleId {
    id(&h
        .native(
            "CreateItem",
            &[
                Value::Int(i32::from_be_bytes(*b"W001")),
                Value::Real(0.),
                Value::Real(16.),
            ],
        )
        .unwrap())
}

#[test]
fn an_uncharged_item_without_a_group_commits_each_check_as_its_own_use_at_one_tick() {
    // Native rule not measured: with no charge and no cooldown group, nothing in the source rows
    // gates a second use, so each check commits as its own use. The grant is move-only, so this is
    // two checks, not one grant committed twice.
    let mut h = open_with_item_use();
    let a = id(&unit(&mut h, 16.));
    let w = wand(&mut h);
    give(&mut h, a, w);
    let first = grant(h.check_item_use(a, w));
    let second = grant(h.check_item_use(a, w));
    assert_eq!(
        h.commit_item_use(first).unwrap(),
        UseCommit {
            charges: None,
            remove: false
        }
    );
    assert_eq!(
        h.commit_item_use(second).unwrap(),
        UseCommit {
            charges: None,
            remove: false
        }
    );
}

#[test]
fn a_second_ready_check_for_a_charged_grouped_item_refuses_on_commit_after_the_first_starts_the_group()
 {
    let mut h = open_with_item_use();
    let (a, _, p) = holder_setup(&mut h);
    let first = grant(h.check_item_use(a, p));
    let second = grant(h.check_item_use(a, p));
    h.commit_item_use(first).unwrap();
    assert!(h.commit_item_use(second).is_err());
    assert_eq!(charges_of(&mut h, p), Value::Int(1));
}

// Combined sale fixture: the inventory fixture plus player gold, stock, sale rules and the
// sell-item event. Only declarations needed by the transaction are added.
const SALE_CALLS: &str = r#"
type timer extends agent
type itemtype extends handle
type playerstate extends handle
native CreateTimer takes nothing returns timer
native SetAllItemTypeSlots takes integer slots returns nothing
native SetAllUnitTypeSlots takes integer slots returns nothing
native SetUnitTypeSlots takes unit whichUnit, integer slots returns nothing
native SetItemTypeSlots takes unit whichUnit, integer slots returns nothing
native AddItemToStock takes unit whichUnit, integer itemId, integer currentStock, integer stockMax returns nothing
native RemoveItemFromStock takes unit whichUnit, integer itemId returns nothing
native IsItemIdSellable takes integer itemId returns boolean
native ChooseRandomItemEx takes itemtype whichType, integer level returns integer
constant native ConvertItemType takes integer i returns itemtype
constant native ConvertPlayerState takes integer i returns playerstate
native SetPlayerState takes player p, playerstate setting, integer value returns nothing
constant native GetPlayerState takes player p, playerstate setting returns integer
constant native GetBuyingUnit takes nothing returns unit
constant native GetSellingUnit takes nothing returns unit
constant native GetSoldItem takes nothing returns item
constant native GetSoldUnit takes nothing returns unit
globals
constant playerunitevent EVENT_PLAYER_UNIT_SELL_ITEM=ConvertPlayerUnitEvent(274)
constant playerstate PLAYER_STATE_RESOURCE_GOLD=ConvertPlayerState(1)
constant playerstate PLAYER_STATE_RESOURCE_LUMBER=ConvertPlayerState(2)
constant playerstate PLAYER_STATE_RESOURCE_FOOD_USED=ConvertPlayerState(5)
constant playerstate PLAYER_STATE_RESOURCE_FOOD_CAP=ConvertPlayerState(4)
constant playerstate PLAYER_STATE_FOOD_CAP_CEILING=ConvertPlayerState(6)
constant playerstate PLAYER_STATE_GOLD_GATHERED=ConvertPlayerState(15)
constant playerstate PLAYER_STATE_LUMBER_GATHERED=ConvertPlayerState(16)
endglobals
"#;

/// Sale-test catalog: `P001` is a powerup row, every other rawcode is a plain sellable item.
struct SaleItems;
impl ObjectCatalog for SaleItems {
    fn resolve(&self, rawcode: [u8; 4]) -> Result<Definition, ResolutionProblem> {
        let powerup = if rawcode == *b"P001" { "1" } else { "0" };
        let fields = [
            (*b"ipow", "powerup", powerup),
            (*b"idro", "droppable", "1"),
            (*b"idrp", "drop", "0"),
            (*b"iuse", "usable", "0"),
        ]
        .into_iter()
        .map(|(id, column, value)| {
            let mut field = geometry_field(Ok(FieldValue::Cell(value.into())));
            let m = field.metadata.as_mut().unwrap();
            m.fourcc = id;
            m.kind = FieldKind::Bool;
            m.source = FieldSource::Column {
                slk: SlkId::ItemData,
                column: column.into(),
            };
            (id, field)
        })
        .collect();
        Ok(definition(
            rawcode,
            pcx_objects::fourcc_text(rawcode),
            ObjectKind::Item,
            fields,
        ))
    }
}

/// The inventory fixture with gold for the owner, a stock budget, sale rules for `I001`
/// (price `price`) and `P001` (price 10), and an item-record budget of `item_budget`.
fn open_sale(price: i32, item_budget: usize) -> ObjectHost {
    use crate::item_sales::{ItemSale, ItemSaleTable};
    let declarations = format!(
        "{}\n{}\n{}\n{}",
        enumeration::TRIGGERS,
        activity::ORDERS,
        CALLS,
        SALE_CALLS
    );
    let fields = [(*b"uabi", ability_field("abilList", "L000"))];
    let h = position_host_admitting(65536, 16, "// inventory", &declarations, &fields, |h| {
        h.with_player_state_requests(crate::playercolor_host::PlayerStateRequestBudget {
            max_records: 8,
        })
        .unwrap()
        .with_player_resources(crate::player_resources::fixture::rules())
        .unwrap()
    });
    let tables = tables("2");
    let (registry, activity) = order_inputs();
    let rules = Rules::read(
        Arc::clone(&tables),
        Overlay::default(),
        Arc::clone(&registry),
        &[(
            "synthetic MiscGame",
            b"[Misc]\nPickupItemRange=5\nDropItemRange=7\nGiveItemRange=9",
        )],
        1024,
    )
    .unwrap();
    let origin = crate::scripts::AssetIdentity {
        source: "synthetic inventory".into(),
        edition: "fixture".into(),
        version: "fixture".into(),
    };
    let sales = ItemSaleTable::new(
        origin.clone(),
        BTreeMap::from([
            (
                i32::from_be_bytes(*b"I001"),
                ItemSale {
                    level: Some(1),
                    class_ordinal: 0,
                    gold: price,
                    sellable: Some(true),
                },
            ),
            (
                i32::from_be_bytes(*b"P001"),
                ItemSale {
                    level: Some(1),
                    class_ordinal: 0,
                    gold: 10,
                    sellable: Some(true),
                },
            ),
        ]),
    );
    let shop = crate::shop_table::ShopTable {
        origin,
        image_sha256: [0; 32],
        item: crate::shop_table::SlotTable {
            slot_ceiling: 11,
            entries: 12,
            default_slots: 11,
        },
        unit: crate::shop_table::SlotTable {
            slot_ceiling: 11,
            entries: 12,
            default_slots: 11,
        },
    };
    let h = h
        .with_order_registry(registry)
        .unwrap()
        .with_player_unit_events(8)
        .unwrap()
        .with_hero_skills(
            Arc::clone(&tables),
            crate::scripts::AssetIdentity {
                source: "synthetic inventory".into(),
                edition: "fixture".into(),
                version: "fixture".into(),
            },
            Overlay::default(),
            crate::hero_skills::tests::rules(),
            crate::playercolor_host::HeroBudget {
                abilities_per_unit: 8,
                overlay_objects: 4,
                modifications_per_ability: 8,
            },
        )
        .unwrap();
    let mut h = h
        .with_item_catalog(
            Arc::new(SaleItems),
            source(),
            crate::playercolor_host::ItemBudget {
                max_records: item_budget,
                max_retained_fields: 4,
                max_modifications: 0,
            },
        )
        .unwrap()
        .with_inventory(
            rules,
            InventoryBudget {
                max_slots_per_unit: 9,
                max_pending_orders: 4,
            },
        )
        .unwrap()
        .with_stock(crate::playercolor_host::StockBudget {
            max_records: 16,
            shop: crate::playercolor_host::ShopCapacity::new(shop),
        })
        .unwrap()
        .with_item_sales(sales)
        .unwrap();
    h.admit_unit_activity(activity, 65536).unwrap();
    h
}

/// Owner gold, shop stock, buyer inventory, handles and the sell-event queue at one point.
#[derive(Debug, PartialEq)]
struct SaleState {
    gold: Value,
    stock: Option<(i32, i32)>,
    held: Vec<Value>,
    handles: usize,
}

fn sale_state(
    h: &mut ObjectHost,
    owner: &Value,
    shop: &Value,
    buyer: &Value,
    item: i32,
) -> SaleState {
    let gold_setting = h.native("ConvertPlayerState", &[Value::Int(1)]).unwrap();
    let gold = h
        .native("GetPlayerState", &[owner.clone(), gold_setting])
        .unwrap();
    let slots = h
        .native("UnitInventorySize", std::slice::from_ref(buyer))
        .unwrap();
    let Value::Int(slots) = slots else {
        panic!("inventory size")
    };
    let mut held = Vec::new();
    for slot in 0..slots {
        held.push(
            h.native("UnitItemInSlot", &[buyer.clone(), Value::Int(slot)])
                .unwrap(),
        );
    }
    SaleState {
        gold,
        stock: h.item_stock(id(shop), item).unwrap(),
        held,
        handles: h.inner().handles(),
    }
}

fn set_gold(h: &mut ObjectHost, owner: &Value, amount: i32) {
    let gold_setting = h.native("ConvertPlayerState", &[Value::Int(1)]).unwrap();
    h.native(
        "SetPlayerState",
        &[owner.clone(), gold_setting, Value::Int(amount)],
    )
    .unwrap();
}

fn stock(h: &mut ObjectHost, shop: &Value, item: i32, current: i32) {
    h.native("SetItemTypeSlots", &[shop.clone(), Value::Int(4)])
        .unwrap();
    h.native(
        "AddItemToStock",
        &[
            shop.clone(),
            Value::Int(item),
            Value::Int(current),
            Value::Int(current),
        ],
    )
    .unwrap();
}

fn sold(outcome: &crate::playercolor_host::PurchaseOutcome) -> Option<HandleId> {
    match outcome {
        crate::playercolor_host::PurchaseOutcome::Sold { item } => Some(*item),
        crate::playercolor_host::PurchaseOutcome::Refused(_) => None,
    }
}

fn refusal(
    outcome: &crate::playercolor_host::PurchaseOutcome,
) -> crate::playercolor_host::PurchaseRefusal {
    match outcome {
        crate::playercolor_host::PurchaseOutcome::Refused(r) => *r,
        crate::playercolor_host::PurchaseOutcome::Sold { .. } => panic!("expected a refusal"),
    }
}

const I001: i32 = i32::from_be_bytes(*b"I001");
const P001: i32 = i32::from_be_bytes(*b"P001");

#[test]
fn sale_debits_gold_places_the_item_decrements_stock_and_delivers_completed_state() {
    let mut h = open_sale(50, 8);
    let shop = unit(&mut h, 16.);
    let buyer = unit(&mut h, 32.);
    let owner = h.native("Player", &[Value::Int(4)]).unwrap();
    set_gold(&mut h, &owner, 120);
    stock(&mut h, &shop, I001, 2);
    let t = h.native("CreateTrigger", &[]).unwrap();
    let sell = h
        .native("ConvertPlayerUnitEvent", &[Value::Int(274)])
        .unwrap();
    h.native(
        "TriggerRegisterPlayerUnitEvent",
        &[t, owner.clone(), sell, Value::Null],
    )
    .unwrap();
    let before = sale_state(&mut h, &owner, &shop, &buyer, I001);
    assert_eq!(before.gold, Value::Int(100));
    let outcome = h.purchase_stock_item(id(&shop), id(&buyer), I001).unwrap();
    let sold_item = sold(&outcome).expect("sale succeeds");
    let after = sale_state(&mut h, &owner, &shop, &buyer, I001);
    assert_eq!(after.gold, Value::Int(50), "debited by the loaded price");
    assert_eq!(after.stock, Some((1, 2)), "one loaded stock unit sold");
    assert_eq!(after.handles, before.handles + 1, "one item created");
    assert!(after.held.contains(&Value::Handle(sold_item)));
    let fired = h.take_fired_event().expect("sell event queued");
    h.begin_fired_event(&fired).unwrap().unwrap();
    assert_eq!(h.native("GetSellingUnit", &[]).unwrap(), shop);
    assert_eq!(h.native("GetBuyingUnit", &[]).unwrap(), buyer);
    assert_eq!(
        h.native("GetSoldItem", &[]).unwrap(),
        Value::Handle(sold_item)
    );
    assert_eq!(h.native("GetSoldUnit", &[]).unwrap(), Value::Null);
    // Callback sees the completed sale.
    let during = sale_state(&mut h, &owner, &shop, &buyer, I001);
    assert_eq!(during.gold, Value::Int(50));
    assert_eq!(during.stock, Some((1, 2)));
    assert!(during.held.contains(&Value::Handle(sold_item)));
    h.finish_fired_event();
    assert_eq!(
        h.native("GetSellingUnit", &[]).unwrap(),
        Value::Null,
        "no context after delivery"
    );
    assert_eq!(h.native("GetBuyingUnit", &[]).unwrap(), Value::Null);
    assert_eq!(h.native("GetSoldItem", &[]).unwrap(), Value::Null);
    assert_eq!(h.native("GetSoldUnit", &[]).unwrap(), Value::Null);
    let Value::Handle(buyer_handle) = buyer else {
        panic!("expected buyer unit handle");
    };
    h.set_event_subject_for_test(crate::playercolor_host::EventSubject {
        sold_unit: Some(buyer_handle),
        ..crate::playercolor_host::EventSubject::default()
    });
    assert_eq!(h.native("GetSoldUnit", &[]).unwrap(), buyer);
    assert_eq!(h.native("GetBuyingUnit", &[]).unwrap(), Value::Null);
    h.set_event_subject_for_test(crate::playercolor_host::EventSubject::default());
    assert!(h.take_fired_event().is_none());
}

#[test]
fn sale_price_comes_from_the_loaded_row_not_a_default() {
    let mut h = open_sale(70, 8);
    let shop = unit(&mut h, 16.);
    let buyer = unit(&mut h, 32.);
    let owner = h.native("Player", &[Value::Int(4)]).unwrap();
    set_gold(&mut h, &owner, 100);
    stock(&mut h, &shop, I001, 1);
    h.purchase_stock_item(id(&shop), id(&buyer), I001).unwrap();
    assert_eq!(
        sale_state(&mut h, &owner, &shop, &buyer, I001).gold,
        Value::Int(30)
    );
}

#[test]
fn sale_with_insufficient_gold_refuses_and_changes_nothing() {
    let mut h = open_sale(50, 8);
    let shop = unit(&mut h, 16.);
    let buyer = unit(&mut h, 32.);
    let owner = h.native("Player", &[Value::Int(4)]).unwrap();
    set_gold(&mut h, &owner, 49);
    stock(&mut h, &shop, I001, 2);
    let t = h.native("CreateTrigger", &[]).unwrap();
    let sell = h
        .native("ConvertPlayerUnitEvent", &[Value::Int(274)])
        .unwrap();
    h.native(
        "TriggerRegisterPlayerUnitEvent",
        &[t, owner.clone(), sell, Value::Null],
    )
    .unwrap();
    let before = sale_state(&mut h, &owner, &shop, &buyer, I001);
    let outcome = h.purchase_stock_item(id(&shop), id(&buyer), I001).unwrap();
    assert_eq!(
        refusal(&outcome),
        crate::playercolor_host::PurchaseRefusal::InsufficientGold
    );
    assert_eq!(sale_state(&mut h, &owner, &shop, &buyer, I001), before);
    assert!(h.take_fired_event().is_none());
}

#[test]
fn sale_into_a_full_inventory_refuses_and_changes_nothing() {
    let mut h = open_sale(50, 8);
    let shop = unit(&mut h, 16.);
    let buyer = unit(&mut h, 32.);
    let owner = h.native("Player", &[Value::Int(4)]).unwrap();
    set_gold(&mut h, &owner, 500);
    stock(&mut h, &shop, I001, 2);
    let slots = match h
        .native("UnitInventorySize", std::slice::from_ref(&buyer))
        .unwrap()
    {
        Value::Int(n) => n,
        other => panic!("inventory size {other:?}"),
    };
    for _ in 0..slots {
        let filler = item(&mut h, 48.);
        assert_eq!(
            h.native("UnitAddItem", &[buyer.clone(), filler]).unwrap(),
            Value::Bool(true)
        );
    }
    let before = sale_state(&mut h, &owner, &shop, &buyer, I001);
    let outcome = h.purchase_stock_item(id(&shop), id(&buyer), I001).unwrap();
    assert_eq!(
        refusal(&outcome),
        crate::playercolor_host::PurchaseRefusal::NoFreeSlot
    );
    assert_eq!(sale_state(&mut h, &owner, &shop, &buyer, I001), before);
    assert!(h.take_fired_event().is_none());
}

#[test]
fn unsupported_powerup_is_refused_before_any_item_is_created() {
    // Item budget of one record: a refusal that created the item would spend it.
    let mut h = open_sale(10, 1);
    let shop = unit(&mut h, 16.);
    let buyer = unit(&mut h, 32.);
    let owner = h.native("Player", &[Value::Int(4)]).unwrap();
    set_gold(&mut h, &owner, 100);
    stock(&mut h, &shop, P001, 1);
    let before = sale_state(&mut h, &owner, &shop, &buyer, P001);
    let outcome = h.purchase_stock_item(id(&shop), id(&buyer), P001).unwrap();
    assert_eq!(
        refusal(&outcome),
        crate::playercolor_host::PurchaseRefusal::UnsupportedItem
    );
    assert_eq!(sale_state(&mut h, &owner, &shop, &buyer, P001), before);
    // The budget is intact: one ordinary creation still succeeds.
    item(&mut h, 48.);
}

#[test]
fn item_budget_refusal_is_an_error_that_changes_nothing() {
    let mut h = open_sale(50, 1);
    let shop = unit(&mut h, 16.);
    let buyer = unit(&mut h, 32.);
    let owner = h.native("Player", &[Value::Int(4)]).unwrap();
    set_gold(&mut h, &owner, 100);
    stock(&mut h, &shop, I001, 2);
    item(&mut h, 48.);
    let before = sale_state(&mut h, &owner, &shop, &buyer, I001);
    let err = h
        .purchase_stock_item(id(&shop), id(&buyer), I001)
        .unwrap_err();
    assert!(err.to_string().contains("item creation"), "{err}");
    assert_eq!(sale_state(&mut h, &owner, &shop, &buyer, I001), before);
    assert!(h.take_fired_event().is_none());
}

#[test]
fn stale_stock_from_a_cleared_cell_refuses_without_changes() {
    let mut h = open_sale(50, 8);
    let shop = unit(&mut h, 16.);
    let buyer = unit(&mut h, 32.);
    let owner = h.native("Player", &[Value::Int(4)]).unwrap();
    set_gold(&mut h, &owner, 100);
    stock(&mut h, &shop, I001, 2);
    h.native("SetItemTypeSlots", &[shop.clone(), Value::Int(0)])
        .unwrap();
    let before = sale_state(&mut h, &owner, &shop, &buyer, I001);
    let outcome = h.purchase_stock_item(id(&shop), id(&buyer), I001).unwrap();
    assert_eq!(
        refusal(&outcome),
        crate::playercolor_host::PurchaseRefusal::NotInStock
    );
    assert_eq!(sale_state(&mut h, &owner, &shop, &buyer, I001), before);
}

#[test]
fn consecutive_sales_deliver_their_own_context_and_never_leak() {
    let mut h = open_sale(50, 8);
    let shop = unit(&mut h, 16.);
    let buyer = unit(&mut h, 32.);
    let owner = h.native("Player", &[Value::Int(4)]).unwrap();
    set_gold(&mut h, &owner, 500);
    stock(&mut h, &shop, I001, 2);
    let t = h.native("CreateTrigger", &[]).unwrap();
    let sell = h
        .native("ConvertPlayerUnitEvent", &[Value::Int(274)])
        .unwrap();
    h.native(
        "TriggerRegisterPlayerUnitEvent",
        &[t, owner.clone(), sell, Value::Null],
    )
    .unwrap();
    assert_eq!(
        h.native("GetSoldItem", &[]).unwrap(),
        Value::Null,
        "no context before a sale"
    );
    let first = sold(&h.purchase_stock_item(id(&shop), id(&buyer), I001).unwrap()).unwrap();
    let second = sold(&h.purchase_stock_item(id(&shop), id(&buyer), I001).unwrap()).unwrap();
    let f1 = h.take_fired_event().unwrap();
    let f2 = h.take_fired_event().unwrap();
    assert!(h.take_fired_event().is_none());
    h.begin_fired_event(&f1).unwrap().unwrap();
    assert_eq!(h.native("GetSoldItem", &[]).unwrap(), Value::Handle(first));
    h.finish_fired_event();
    assert_eq!(
        h.native("GetSoldItem", &[]).unwrap(),
        Value::Null,
        "first context ends"
    );
    h.begin_fired_event(&f2).unwrap().unwrap();
    assert_eq!(h.native("GetSoldItem", &[]).unwrap(), Value::Handle(second));
    h.finish_fired_event();
    assert_eq!(h.native("GetSellingUnit", &[]).unwrap(), Value::Null);
}

#[test]
fn item_visibility_shares_inventory_ownership_and_ignores_held_setters() {
    let mut h = open();
    let a = unit(&mut h, 16.);
    let first = item(&mut h, 16.);
    let visible = |h: &mut ObjectHost, item: &Value| {
        h.native("IsItemVisible", std::slice::from_ref(item))
            .unwrap()
    };
    assert_eq!(visible(&mut h, &first), Value::Bool(true));
    h.native("SetItemVisible", &[first.clone(), Value::Bool(false)])
        .unwrap();
    assert_eq!(visible(&mut h, &first), Value::Bool(false));
    assert_eq!(
        h.native(
            "IssueTargetOrder",
            &[a.clone(), Value::Str("smart".into()), first.clone()]
        )
        .unwrap(),
        Value::Bool(false)
    );
    // Scripted insertion is independent of world visibility.
    assert_eq!(
        h.native("UnitAddItem", &[a.clone(), first.clone()])
            .unwrap(),
        Value::Bool(true)
    );
    h.native("SetItemVisible", &[first.clone(), Value::Bool(true)])
        .unwrap();
    assert_eq!(h.executed_item(id(&first)).unwrap().shown, Some(false));
    assert_eq!(visible(&mut h, &first), Value::Bool(false));
    h.native("UnitRemoveItem", &[a, first.clone()]).unwrap();
    assert_eq!(visible(&mut h, &first), Value::Bool(true));
    h.native("RemoveItem", std::slice::from_ref(&first))
        .unwrap();
    assert_eq!(visible(&mut h, &first), Value::Bool(false));
    h.native("SetItemVisible", &[first, Value::Bool(true)])
        .unwrap();
}

fn slot_call(h: &mut ObjectHost, unit: &Value, rawcode: i32, slot: i32) -> Result<Value, String> {
    h.native(
        "UnitAddItemToSlotById",
        &[unit.clone(), Value::Int(rawcode), Value::Int(slot)],
    )
}

const SLOT_RAW: i32 = i32::from_be_bytes(*b"I001");

#[test]
fn created_item_enters_the_requested_slot_at_the_unit_position() {
    let mut h = open();
    let a = unit(&mut h, 48.);
    let player = h.native("Player", &[Value::Int(4)]).unwrap();
    let trigger = h.native("CreateTrigger", &[]).unwrap();
    let event = h
        .native("ConvertPlayerUnitEvent", &[Value::Int(-71)])
        .unwrap();
    h.native(
        "TriggerRegisterPlayerUnitEvent",
        &[trigger, player, event, Value::Null],
    )
    .unwrap();
    assert_eq!(
        slot_call(&mut h, &a, SLOT_RAW, 1).unwrap(),
        Value::Bool(true)
    );
    assert_eq!(
        h.native("UnitItemInSlot", &[a.clone(), Value::Int(0)])
            .unwrap(),
        Value::Null
    );
    let held = h
        .native("UnitItemInSlot", &[a.clone(), Value::Int(1)])
        .unwrap();
    let Value::Handle(item) = held else {
        panic!("requested slot holds the new item")
    };
    let position = h.executed_unit(id(&a)).unwrap().position.unwrap();
    let record = h.executed_item(item).unwrap();
    assert_eq!(record.held_by, Some((id(&a), 1)));
    assert_eq!([record.x, record.y], position);
    let fired = h.take_fired_event().expect("pickup queued");
    h.begin_fired_event(&fired).unwrap().unwrap();
    assert_eq!(
        h.native("UnitItemInSlot", &[a, Value::Int(1)]).unwrap(),
        Value::Handle(item)
    );
    h.finish_fired_event();
}

#[test]
fn invalid_or_occupied_slot_leaves_the_new_item_unheld_at_the_unit() {
    let mut h = open();
    let a = unit(&mut h, 48.);
    let player = h.native("Player", &[Value::Int(4)]).unwrap();
    let trigger = h.native("CreateTrigger", &[]).unwrap();
    let event = h
        .native("ConvertPlayerUnitEvent", &[Value::Int(-71)])
        .unwrap();
    h.native(
        "TriggerRegisterPlayerUnitEvent",
        &[trigger, player, event, Value::Null],
    )
    .unwrap();
    let position = h.executed_unit(id(&a)).unwrap().position.unwrap();
    assert_eq!(
        slot_call(&mut h, &a, SLOT_RAW, -1).unwrap(),
        Value::Bool(false)
    );
    assert_eq!(
        slot_call(&mut h, &a, SLOT_RAW, 2).unwrap(),
        Value::Bool(false)
    );
    assert!(h.take_fired_event().is_none());
    let ground: Vec<_> = h
        .executed_items()
        .map(|(_, record)| (record.held_by, [record.x, record.y]))
        .collect();
    assert_eq!(ground.len(), 2);
    assert!(
        ground
            .iter()
            .all(|(held, at)| held.is_none() && *at == position)
    );
    let filler = item(&mut h, 80.);
    assert_eq!(
        h.native("UnitAddItem", &[a.clone(), filler.clone()])
            .unwrap(),
        Value::Bool(true)
    );
    h.take_fired_event().expect("filler pickup");
    let before = h.executed_items().count();
    assert_eq!(
        slot_call(&mut h, &a, SLOT_RAW, 0).unwrap(),
        Value::Bool(false)
    );
    assert_eq!(h.executed_items().count(), before + 1);
    assert_eq!(
        h.native("UnitItemInSlot", &[a.clone(), Value::Int(0)])
            .unwrap(),
        filler
    );
    assert!(h.take_fired_event().is_none());
    assert_eq!(
        h.executed_items()
            .filter(|(_, record)| record.held_by.is_none())
            .count(),
        3
    );
}

#[test]
fn slot_creation_refusals_allocate_no_item() {
    let mut h = open();
    let a = unit(&mut h, 16.);
    let handles = h.inner().handles();
    assert_eq!(
        h.native(
            "UnitAddItemToSlotById",
            &[Value::Null, Value::Int(SLOT_RAW), Value::Int(0)]
        )
        .unwrap(),
        Value::Bool(false)
    );
    assert_eq!(h.inner().handles(), handles);
    assert_eq!(h.executed_items().count(), 0);
    h.native("RemoveUnit", std::slice::from_ref(&a)).unwrap();
    assert_eq!(
        slot_call(&mut h, &a, SLOT_RAW, 0).unwrap(),
        Value::Bool(false)
    );
    assert_eq!(h.executed_items().count(), 0);

    let mut h = open();
    let a = unit(&mut h, 16.);
    for _ in 0..8 {
        item(&mut h, 32.);
    }
    let count = h.executed_items().count();
    let err = slot_call(&mut h, &a, SLOT_RAW, 0).unwrap_err();
    assert!(err.contains("item creation"), "{err}");
    assert_eq!(h.executed_items().count(), count);
    assert_eq!(
        h.native("UnitItemInSlot", &[a.clone(), Value::Int(0)])
            .unwrap(),
        Value::Null
    );
    let err = slot_call(&mut h, &a, i32::from_be_bytes(*b"T001"), 0).unwrap_err();
    assert!(err.contains("not admitted"), "{err}");
    assert_eq!(h.executed_items().count(), count);
    assert!(h.take_fired_event().is_none());
}

#[test]
fn unprepared_powerup_does_not_leave_a_ground_item_for_an_invalid_slot() {
    let mut h = open();
    let a = unit(&mut h, 48.);
    assert_eq!(
        slot_call(&mut h, &a, SLOT_RAW, -1).unwrap(),
        Value::Bool(false)
    );
    assert_eq!(h.executed_items().count(), 1);
    let err = slot_call(&mut h, &a, i32::from_be_bytes(*b"T001"), -1).unwrap_err();
    assert!(err.contains("not admitted"), "{err}");
    assert_eq!(h.executed_items().count(), 1);
    assert!(h.take_fired_event().is_none());
}

#[test]
fn pickup_accepts_a_condition_and_a_filter_before_the_item_is_published() {
    let mut vm = open_expr().into_vm();
    let pred = Value::Code(vm.program().function_id("Pred").unwrap());
    let h = vm.host();
    let a = unit(h, 24.);
    let condition = h.native("Condition", std::slice::from_ref(&pred)).unwrap();
    let filter = h.native("Filter", std::slice::from_ref(&pred)).unwrap();
    let player = h.native("Player", &[Value::Int(4)]).unwrap();
    let event = h
        .native("ConvertPlayerUnitEvent", &[Value::Int(-71)])
        .unwrap();
    let condition_trigger = h.native("CreateTrigger", &[]).unwrap();
    let filter_trigger = h.native("CreateTrigger", &[]).unwrap();
    h.native(
        "TriggerRegisterPlayerUnitEvent",
        &[
            condition_trigger.clone(),
            player.clone(),
            event.clone(),
            condition,
        ],
    )
    .unwrap();
    let existing = item(h, 64.);
    assert_eq!(
        h.native("UnitAddItem", &[a.clone(), existing]).unwrap(),
        Value::Bool(true)
    );
    let fired = h.take_fired_event().expect("condition pickup");
    assert_eq!(Value::Handle(fired.trigger), condition_trigger);
    h.native(
        "TriggerRegisterPlayerUnitEvent",
        &[filter_trigger.clone(), player, event, filter],
    )
    .unwrap();
    assert_eq!(slot_call(h, &a, SLOT_RAW, 1).unwrap(), Value::Bool(true));
    let first = h.take_fired_event().expect("first slot pickup");
    let second = h.take_fired_event().expect("second slot pickup");
    assert!(h.take_fired_event().is_none());
    assert_eq!(Value::Handle(first.trigger), condition_trigger);
    assert_eq!(Value::Handle(second.trigger), filter_trigger);
    let held = h.native("UnitItemInSlot", &[a, Value::Int(1)]).unwrap();
    assert!(matches!(held, Value::Handle(_)));
}
