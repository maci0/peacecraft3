use super::*;
use pcx_objects::editor::SlkId;
use pcx_objects::editor::defaults::{DefaultTables, Identity};
use pcx_objects::{Mod, Value as ObjectValue, ValueType};

fn sylk(headers: &[&str], rows: &[Vec<&str>]) -> String {
    let mut s = String::from("ID;PWXL;N;E\r\n");
    for (col, name) in headers.iter().enumerate() {
        s.push_str(&format!("C;X{};Y1;K\"{name}\"\r\n", col + 1));
    }
    for (r, row) in rows.iter().enumerate() {
        for (col, value) in row.iter().enumerate() {
            let value = if value.parse::<f64>().is_ok() {
                (*value).to_owned()
            } else {
                format!("\"{value}\"")
            };
            s.push_str(&format!("C;X{};Y{};K{value}\r\n", col + 1, r + 2));
        }
    }
    s.push_str("E\r\n");
    s
}

const ABILITY_HEADERS: &[&str] = &[
    "alias",
    "code",
    "levels",
    "reqLevel",
    "levelSkip",
    "DataA1",
    "DataB1",
    "DataC1",
    "Rng1",
    "Area1",
    "Dur1",
];
const UNIT_HEADERS: &[&str] = &["unitAbilID", "comment(s)", "abilList", "heroAbilList"];
const DEST_HEADERS: &[&str] = &["DestructableID", "comment", "targType", "HP"];
fn weapon_headers() -> Vec<&'static str> {
    vec![
        "unitWeapID",
        "weapsOn",
        "targs1",
        "cool1",
        "dmgpt1",
        "backSw1",
        "rangeN1",
        "RngBuff1",
        "targs2",
        "cool2",
        "dmgpt2",
        "backSw2",
        "rangeN2",
        "RngBuff2",
    ]
}

fn tables_with(
    ability_rows: &[Vec<&str>],
    unit_rows: &[Vec<&str>],
    dest_rows: &[Vec<&str>],
    weapon_rows: &[Vec<&str>],
) -> DefaultTables {
    tables_with_upgrades(ability_rows, unit_rows, dest_rows, weapon_rows, &[])
}

fn tables_with_upgrades(
    ability_rows: &[Vec<&str>],
    unit_rows: &[Vec<&str>],
    dest_rows: &[Vec<&str>],
    weapon_rows: &[Vec<&str>],
    upgrade_rows: &[Vec<&str>],
) -> DefaultTables {
    tables_with_upgrade_metadata(
        ability_rows,
        unit_rows,
        dest_rows,
        weapon_rows,
        upgrade_rows,
        &default_upgrade_metadata_rows(),
    )
}

fn default_upgrade_metadata_rows() -> Vec<Vec<&'static str>> {
    vec![
        vec!["glvl", "maxlevel", "UpgradeData", "-1", "int", "tech"],
        vec!["gef1", "effect1", "UpgradeData", "-1", "token", "tech"],
        vec!["gef2", "effect2", "UpgradeData", "-1", "token", "tech"],
        vec!["gef3", "effect3", "UpgradeData", "-1", "token", "tech"],
        vec!["gef4", "effect4", "UpgradeData", "-1", "token", "tech"],
        vec!["gba1", "base1", "UpgradeData", "-1", "unreal", "tech"],
        vec!["gba2", "base2", "UpgradeData", "-1", "unreal", "tech"],
        vec!["gba3", "base3", "UpgradeData", "-1", "unreal", "tech"],
        vec!["gba4", "base4", "UpgradeData", "-1", "unreal", "tech"],
        vec!["gmo1", "mod1", "UpgradeData", "-1", "unreal", "tech"],
        vec!["gmo2", "mod2", "UpgradeData", "-1", "unreal", "tech"],
        vec!["gmo3", "mod3", "UpgradeData", "-1", "unreal", "tech"],
        vec!["gmo4", "mod4", "UpgradeData", "-1", "unreal", "tech"],
    ]
}

fn tables_with_upgrade_metadata(
    ability_rows: &[Vec<&str>],
    unit_rows: &[Vec<&str>],
    dest_rows: &[Vec<&str>],
    weapon_rows: &[Vec<&str>],
    upgrade_rows: &[Vec<&str>],
    upgrade_metadata_rows: &[Vec<&str>],
) -> DefaultTables {
    let mut members: Vec<(String, Vec<u8>)> = Vec::new();
    members.push((
        SlkId::AbilityData.path().to_string(),
        sylk(ABILITY_HEADERS, ability_rows).into_bytes(),
    ));
    if !ability_rows.is_empty() {
        members.push((
            SlkId::AbilityMetaData.path().to_string(),
            sylk(
                &[
                    "ID",
                    "field",
                    "slk",
                    "index",
                    "repeat",
                    "data",
                    "appendIndex",
                    "useSpecific",
                    "notSpecific",
                    "type",
                    "category",
                ],
                &[
                    vec![
                        "Gld2",
                        "Data",
                        "AbilityData",
                        "-1",
                        "4",
                        "2",
                        "0",
                        "Agld",
                        "-",
                        "unreal",
                        "stats",
                    ],
                    vec![
                        "Gld3",
                        "Data",
                        "AbilityData",
                        "-1",
                        "4",
                        "3",
                        "0",
                        "Agld",
                        "-",
                        "int",
                        "stats",
                    ],
                    vec![
                        "Har1",
                        "Data",
                        "AbilityData",
                        "-1",
                        "4",
                        "1",
                        "0",
                        "Ahar",
                        "-",
                        "int",
                        "stats",
                    ],
                    vec![
                        "Har2",
                        "Data",
                        "AbilityData",
                        "-1",
                        "4",
                        "2",
                        "0",
                        "Ahar",
                        "-",
                        "int",
                        "stats",
                    ],
                    vec![
                        "Har3",
                        "Data",
                        "AbilityData",
                        "-1",
                        "4",
                        "3",
                        "0",
                        "Ahar",
                        "-",
                        "int",
                        "stats",
                    ],
                    vec![
                        "Wha1",
                        "Data",
                        "AbilityData",
                        "-1",
                        "4",
                        "1",
                        "0",
                        "Awha,Awh2",
                        "-",
                        "unreal",
                        "stats",
                    ],
                    vec![
                        "wdur",
                        "Dur",
                        "AbilityData",
                        "-1",
                        "4",
                        "0",
                        "0",
                        "Awha,Awh2",
                        "-",
                        "unreal",
                        "stats",
                    ],
                    vec![
                        "wran",
                        "Rng",
                        "AbilityData",
                        "-1",
                        "4",
                        "0",
                        "0",
                        "Awha,Awh2",
                        "-",
                        "unreal",
                        "stats",
                    ],
                    vec![
                        "adur",
                        "Dur",
                        "AbilityData",
                        "-1",
                        "4",
                        "0",
                        "0",
                        "Ahar",
                        "-",
                        "unreal",
                        "stats",
                    ],
                    vec![
                        "aran",
                        "Rng",
                        "AbilityData",
                        "-1",
                        "4",
                        "0",
                        "0",
                        "Ahar",
                        "-",
                        "unreal",
                        "stats",
                    ],
                    vec![
                        "aare",
                        "Area",
                        "AbilityData",
                        "-1",
                        "4",
                        "0",
                        "0",
                        "Ahar",
                        "-",
                        "unreal",
                        "stats",
                    ],
                    vec![
                        "Arg1",
                        "Data",
                        "AbilityData",
                        "-1",
                        "4",
                        "1",
                        "0",
                        "Argl",
                        "-",
                        "bool",
                        "stats",
                    ],
                    vec![
                        "Arg2",
                        "Data",
                        "AbilityData",
                        "-1",
                        "4",
                        "2",
                        "0",
                        "Argl",
                        "-",
                        "bool",
                        "stats",
                    ],
                ],
            )
            .into_bytes(),
        ));
    }
    if !unit_rows.is_empty() {
        members.push((
            SlkId::UnitAbilities.path().to_string(),
            sylk(UNIT_HEADERS, unit_rows).into_bytes(),
        ));
    }
    if !dest_rows.is_empty() {
        members.push((
            SlkId::DestructableData.path().to_string(),
            sylk(DEST_HEADERS, dest_rows).into_bytes(),
        ));
    }
    if !weapon_rows.is_empty() {
        members.push((
            SlkId::UnitWeapons.path().to_string(),
            sylk(&weapon_headers(), weapon_rows).into_bytes(),
        ));
    }
    if !upgrade_rows.is_empty() {
        members.push((
            SlkId::UpgradeData.path().to_string(),
            sylk(
                &["upgradeid", "maxlevel", "effect1", "base1", "mod1"],
                upgrade_rows,
            )
            .into_bytes(),
        ));
        members.push((
            SlkId::UpgradeMetaData.path().to_string(),
            sylk(
                &["ID", "field", "slk", "index", "type", "category"],
                upgrade_metadata_rows,
            )
            .into_bytes(),
        ));
    }
    let owned: Vec<(&str, &[u8])> = members
        .iter()
        .map(|(n, b)| (n.as_str(), b.as_slice()))
        .collect();
    DefaultTables::from_bytes(
        Identity {
            install: "synthetic-install".into(),
            edition_version: "synthetic-edition".into(),
        },
        &owned,
        &[],
        pcx_objects::editor::EditorReadLimits {
            max_listed_paths: 8,
            max_asset_bytes: 64 << 10,
            max_aggregate_input_bytes: 128 << 10,
        },
    )
    .unwrap()
}

fn ahar_ability(
    data_a: &'static str,
    data_b: &'static str,
    data_c: &'static str,
    alias: &'static str,
    code: &'static str,
) -> Vec<&'static str> {
    vec![
        alias, code, "1", "0", "0", data_a, data_b, data_c, "200", "1000", "3.5",
    ]
}

fn stock_tables() -> DefaultTables {
    let ability_rows = vec![
        ahar_ability("7", "25", "30", "Ahar", "Ahar"),
        vec!["Argl", "Artn", "1", "0", "0", "1", "1", "-", "-", "-", "-"],
        vec!["Arlm", "Artn", "1", "0", "0", "0", "1", "-", "-", "-", "-"],
    ];
    let unit_rows = vec![
        vec!["hpea", "Peasant", "Ahar", "-"],
        vec!["htow", "Town Hall", "Argl", "-"],
        vec!["hlum", "Lumber Mill", "Arlm", "-"],
        vec!["hnon", "NoHarvest", "-", "-"],
    ];
    let dest_rows = vec![vec!["LTlt", "Tree Wall", "tree", "120"]];
    let weapon_rows = vec![vec![
        "hpea", "2", "ground", "2", "0.433", "0.567", "90", "250", "tree", "1.7", "0.3", "0.6",
        "70", "140",
    ]];
    tables_with(&ability_rows, &unit_rows, &dest_rows, &weapon_rows)
}

fn upgrade_tables() -> DefaultTables {
    let ability_rows = vec![ahar_ability("7", "25", "30", "Ahar", "Ahar")];
    let unit_rows = vec![vec!["hpea", "Peasant", "Ahar", "-"]];
    let weapon_rows = vec![vec![
        "hpea", "2", "ground", "2", "0.433", "0.567", "90", "250", "tree", "1.7", "0.3", "0.6",
        "70", "140",
    ]];
    tables_with_upgrades(
        &ability_rows,
        &unit_rows,
        &[],
        &weapon_rows,
        &[vec!["Rhlh", "2", "rlum", "10", "10"]],
    )
}

fn stock_capacity_tables() -> DefaultTables {
    let ability_rows = vec![ahar_ability("7", "10", "30", "Ahar", "Ahar")];
    let unit_rows = vec![vec!["hpea", "Peasant", "Ahar", "-"]];
    let weapon_rows = vec![vec![
        "hpea", "2", "ground", "2", "0.433", "0.567", "90", "250", "tree", "1.7", "0.3", "0.6",
        "70", "140",
    ]];
    tables_with_upgrades(
        &ability_rows,
        &unit_rows,
        &[],
        &weapon_rows,
        &[vec!["Rhlh", "2", "rlum", "5", "5"]],
    )
}

#[test]
fn harvest_rules_read_source_cells() {
    let tables = stock_tables();
    let rules = HarvestRules::from_tables(&tables, *b"hpea")
        .unwrap()
        .expect("Ahar");
    assert_eq!(rules.harvest_alias, "Ahar");
    assert_eq!(rules.damage, 7.0);
    assert_eq!(rules.lumber_capacity, 25);
    assert_eq!(rules.gold_capacity, 30);
    assert_eq!(rules.search_radius, 1000.0);
    assert_eq!(rules.range, 200.0);
    assert_eq!(rules.work_duration, 3.5);
    assert!(rules.source.contains("synthetic-edition"));
}

#[test]
fn unit_without_ahar_is_absent_not_numbers() {
    let tables = stock_tables();
    assert!(
        HarvestRules::from_tables(&tables, *b"hnon")
            .unwrap()
            .is_none()
    );
}

#[test]
fn custom_ahar_alias_reads_from_the_resolved_alias() {
    let ability_rows = vec![ahar_ability("3", "11", "12", "Harv", "Ahar")];
    let unit_rows = vec![vec!["hpea", "Peasant", "Harv", "-"]];
    let tables = tables_with(&ability_rows, &unit_rows, &[], &[]);
    let rules = HarvestRules::from_tables(&tables, *b"hpea")
        .unwrap()
        .expect("Ahar");
    assert_eq!(rules.harvest_alias, "Harv");
    assert_eq!(rules.damage, 3.0);
    assert_eq!(rules.lumber_capacity, 11);
    assert_eq!(rules.gold_capacity, 12);
}

#[test]
fn harvest_damage_rejects_fractional_and_out_of_range_integer_cells() {
    for damage in ["0.5", "2147483648", "-2147483649"] {
        let tables = tables_with(
            &[ahar_ability(damage, "11", "12", "Harv", "Ahar")],
            &[vec!["hpea", "Peasant", "Harv", "-"]],
            &[],
            &[],
        );
        let error = HarvestRules::from_tables(&tables, *b"hpea")
            .expect_err("DataA1 is an integer source field");
        assert!(
            matches!(&error, HarvestError::Malformed { rawcode, column, .. }
                if rawcode == "Harv" && column == "DataA1"),
            "{damage}: {error}"
        );
    }
}

#[test]
fn case_different_code_is_not_ahar() {
    // alias "Ahar" (uppercase AHAR) resolves to code "AHAR" != "Ahar".
    let ability_rows = vec![ahar_ability("1", "2", "3", "AHAR", "AHAR")];
    let unit_rows = vec![vec!["hpea", "Peasant", "AHAR", "-"]];
    let tables = tables_with(&ability_rows, &unit_rows, &[], &[]);
    assert!(
        HarvestRules::from_tables(&tables, *b"hpea")
            .unwrap()
            .is_none()
    );
}

#[test]
fn non_four_byte_alias_is_refused() {
    let ability_rows = vec![ahar_ability("1", "2", "3", "AharX", "Ahar")];
    let unit_rows = vec![vec!["hpea", "Peasant", "AharX", "-"]];
    let tables = tables_with(&ability_rows, &unit_rows, &[], &[]);
    let err = HarvestRules::from_tables(&tables, *b"hpea").unwrap_err();
    assert!(matches!(err, HarvestError::Malformed { .. }), "{err:?}");
}

#[test]
fn negative_capacity_is_refused() {
    let ability_rows = vec![ahar_ability("7", "-1", "30", "Ahar", "Ahar")];
    let unit_rows = vec![vec!["hpea", "Peasant", "Ahar", "-"]];
    let tables = tables_with(&ability_rows, &unit_rows, &[], &[]);
    let err = HarvestRules::from_tables(&tables, *b"hpea").unwrap_err();
    match err {
        HarvestError::Malformed { column, .. } => assert_eq!(column, "DataB1"),
        other => panic!("expected malformed, got {other:?}"),
    }
}

#[test]
fn ambiguous_harvest_aliases_are_refused() {
    let ability_rows = vec![
        ahar_ability("1", "2", "3", "Haab", "Ahar"),
        ahar_ability("4", "5", "6", "Habc", "Ahar"),
    ];
    let unit_rows = vec![vec!["hpea", "Peasant", "Haab,Habc", "-"]];
    let tables = tables_with(&ability_rows, &unit_rows, &[], &[]);
    let err = HarvestRules::from_tables(&tables, *b"hpea").unwrap_err();
    assert!(matches!(err, HarvestError::Ambiguous { .. }), "{err:?}");
}

#[test]
fn tree_class_reads_source_classification_and_csv_list() {
    let tables = stock_tables();
    let tree = TreeClass::from_tables(&tables, *b"LTlt").unwrap();
    assert!(tree.is_tree);
    assert_eq!(tree.hp, 120.0);
    // multitarget list must still find the tree token.
    let dest_rows = vec![vec!["LTlt", "Tree Wall", "tree,debris", "50"]];
    let tables = tables_with(&[], &[], &dest_rows, &[]);
    let tree = TreeClass::from_tables(&tables, *b"LTlt").unwrap();
    assert!(tree.is_tree);
    assert_eq!(tree.hp, 50.0);
}

#[test]
fn depot_return_uses_exact_artn_bools() {
    let tables = stock_tables();
    let hall = DepotReturn::from_tables(&tables, *b"htow").unwrap();
    assert!(hall.accepts_gold && hall.accepts_lumber);
    let mill = DepotReturn::from_tables(&tables, *b"hlum").unwrap();
    assert!(!mill.accepts_gold && mill.accepts_lumber);
}

#[test]
fn absent_ability_markers_are_not_depots_workers_or_mines() {
    for marker in ["", "-", "_", " _, - "] {
        let tables = tables_with(&[], &[vec!["u001", "empty", marker, "-"]], &[], &[]);
        let depot = DepotReturn::from_tables(&tables, *b"u001").unwrap();
        assert!(!depot.accepts_gold && !depot.accepts_lumber);
        assert!(
            HarvestRules::from_tables(&tables, *b"u001")
                .unwrap()
                .is_none()
        );
        let definition = selected_unit(
            *b"u001",
            &[(*b"uabi", SlkId::UnitAbilities, "abilList", marker)],
        );
        let depot =
            DepotReturn::from_definition(&tables, &Overlay::default(), &definition).unwrap();
        assert!(!depot.accepts_gold && !depot.accepts_lumber);
        assert!(
            GoldMineRules::from_definition(&tables, &Overlay::default(), &definition)
                .unwrap()
                .is_none()
        );
    }
    let tables = tables_with(&[], &[], &[], &[]);
    let definition = selected_unit(
        *b"u001",
        &[(*b"uabi", SlkId::UnitAbilities, "abilList", "bad")],
    );
    assert!(DepotReturn::from_definition(&tables, &Overlay::default(), &definition).is_err());
}

#[test]
fn depot_return_refuses_bool_2() {
    let ability_rows = vec![vec![
        "Argl", "Artn", "1", "0", "0", "2", "1", "-", "-", "-", "-",
    ]];
    let unit_rows = vec![vec!["htow", "Town Hall", "Argl", "-"]];
    let tables = tables_with(&ability_rows, &unit_rows, &[], &[]);
    let err = DepotReturn::from_tables(&tables, *b"htow").unwrap_err();
    assert!(matches!(err, HarvestError::Malformed { .. }), "{err:?}");
}

#[test]
fn work_weapon_selects_the_tree_slot_and_reads_source() {
    let tables = stock_tables();
    let rules = HarvestRules::from_tables(&tables, *b"hpea")
        .unwrap()
        .expect("Ahar");
    let weapon = rules.work_weapon.expect("tree weapon");
    assert_eq!(weapon.slot, 2);
    assert_eq!(weapon.cool, 1.7);
    assert_eq!(weapon.damage_point, 0.3);
    assert_eq!(weapon.backswing, 0.6);
    assert_eq!(weapon.range, 70.0);
}

#[test]
fn invalid_weapon_masks_are_refused() {
    let ability_rows = vec![ahar_ability("7", "25", "30", "Ahar", "Ahar")];
    let unit_rows = vec![vec!["hpea", "Peasant", "Ahar", "-"]];
    for mask in ["-1", "4", "0x40000000"] {
        let weapon_rows = vec![vec![
            "hpea", mask, "tree", "2", "0.433", "0.567", "90", "250", "tree", "1.7", "0.3", "0.6",
            "70", "140",
        ]];
        let tables = tables_with(&ability_rows, &unit_rows, &[], &weapon_rows);
        let err = HarvestRules::from_tables(&tables, *b"hpea").unwrap_err();
        assert!(
            matches!(err, HarvestError::Malformed { .. }),
            "mask {mask}: {err:?}"
        );
    }
}

#[test]
fn malformed_weapon_cool_is_refused_with_context() {
    let ability_rows = vec![ahar_ability("7", "25", "30", "Ahar", "Ahar")];
    let unit_rows = vec![vec!["hpea", "Peasant", "Ahar", "-"]];
    let weapon_rows = vec![vec![
        "hpea", "2", "ground", "2", "0.433", "0.567", "90", "250", "tree", "x", "0.3", "0.6", "70",
        "140",
    ]];
    let tables = tables_with(&ability_rows, &unit_rows, &[], &weapon_rows);
    let err = HarvestRules::from_tables(&tables, *b"hpea").unwrap_err();
    match err {
        HarvestError::Malformed {
            rawcode, column, ..
        } => {
            assert_eq!(rawcode, "hpea");
            assert_eq!(column, "cool2");
        }
        other => panic!("expected malformed, got {other:?}"),
    }
}

#[test]
fn ambiguous_tree_weapon_slots_are_refused() {
    let ability_rows = vec![ahar_ability("7", "25", "30", "Ahar", "Ahar")];
    let unit_rows = vec![vec!["hpea", "Peasant", "Ahar", "-"]];
    let weapon_rows = vec![vec![
        "hpea", "3", "tree", "2", "0.433", "0.567", "90", "250", "tree", "1.7", "0.3", "0.6", "70",
        "140",
    ]];
    let tables = tables_with(&ability_rows, &unit_rows, &[], &weapon_rows);
    let err = HarvestRules::from_tables(&tables, *b"hpea").unwrap_err();
    assert!(matches!(err, HarvestError::Ambiguous { .. }), "{err:?}");
}

fn selected_field(
    fourcc: [u8; 4],
    slk: SlkId,
    column: &str,
    text: &str,
) -> pcx_sim::world::ObjectField {
    pcx_sim::world::ObjectField {
        metadata: Some(pcx_objects::editor::FieldDef {
            fourcc,
            from: slk,
            field: column.into(),
            slk: format!("{slk:?}"),
            index: -1,
            declared: "token".into(),
            kind: pcx_objects::editor::FieldKind::Token,
            category: String::new(),
            source: pcx_objects::editor::FieldSource::Column {
                slk,
                column: column.into(),
            },
            measured: true,
        }),
        value: Ok(pcx_sim::world::FieldValue::Cell(text.into())),
    }
}

fn selected_unit(rawcode: [u8; 4], fields: &[([u8; 4], SlkId, &str, &str)]) -> Definition {
    let mut map = std::collections::BTreeMap::new();
    for (fourcc, slk, column, text) in fields {
        map.insert(*fourcc, selected_field(*fourcc, *slk, column, text));
    }
    Definition {
        rawcode,
        base_rawcode: String::from_utf8_lossy(&rawcode).into_owned(),
        kind: pcx_objects::editor::ObjectKind::Unit,
        fields: map,
        modifications: Vec::new(),
    }
}

#[test]
fn wisp_rules_follow_dur_rng_and_truncated_dataa_with_map_overrides() {
    let tables = tables_with(
        &[
            vec![
                "Awha", "Awha", "1", "0", "0", "5.9", "5", "150", "700", "-", "8",
            ],
            vec![
                "Awh2", "Awha", "1", "0", "0", "5.9", "5", "150", "700", "-", "8",
            ],
            vec!["Zzzz", "Zzzz", "1", "0", "0", "-", "-", "-", "-", "-", "0"],
        ],
        &[],
        &[],
        &[],
    );
    let definition = |list| {
        selected_unit(
            *b"wisp",
            &[(*b"uabi", SlkId::UnitAbilities, "abilList", list)],
        )
    };
    let rules = WispRules::from_definition(&tables, &Overlay::default(), &definition("Awha"))
        .unwrap()
        .unwrap();
    assert_eq!(rules.interval, 8.0);
    assert_eq!(rules.range, 700.0);
    assert_eq!(rules.lumber_per_interval, 5, "5.9 truncates toward zero");
    assert_eq!(rules.ability_alias, "Awha");
    // The invulnerable variant shares the class code.
    let rules = WispRules::from_definition(&tables, &Overlay::default(), &definition("Awh2"))
        .unwrap()
        .unwrap();
    assert_eq!(rules.ability_alias, "Awh2");
    let overlay = edit(
        "Awha",
        *b"Wha1",
        ValueType::Unreal,
        ObjectValue::Unreal(6.5),
    );
    let rules = WispRules::from_definition(&tables, &overlay, &definition("Awha"))
        .unwrap()
        .unwrap();
    assert_eq!(rules.lumber_per_interval, 6);
    assert!(
        WispRules::from_definition(&tables, &Overlay::default(), &definition("Zzzz"))
            .unwrap()
            .is_none()
    );
    assert!(
        WispRules::from_definition(&tables, &Overlay::default(), &definition("Awha,Awh2")).is_err(),
        "two wisp-harvest abilities are ambiguous"
    );
}

#[test]
fn wisp_rules_refuse_malformed_cells_instead_of_defaulting() {
    for (data, range, interval, column) in [
        ("5", "900", "0", "Dur1"),
        ("5", "-1", "8", "Rng1"),
        ("-1", "900", "8", "DataA1"),
        ("nope", "900", "8", "DataA1"),
    ] {
        let tables = tables_with(
            &[vec![
                "Awha", "Awha", "1", "0", "0", data, "5", "150", range, "-", interval,
            ]],
            &[],
            &[],
            &[],
        );
        let definition = selected_unit(
            *b"wisp",
            &[(*b"uabi", SlkId::UnitAbilities, "abilList", "Awha")],
        );
        let error = WispRules::from_definition(&tables, &Overlay::default(), &definition)
            .unwrap_err()
            .to_string();
        assert!(error.contains(column), "{column}: {error}");
    }
}

#[test]
fn gold_mine_duration_and_slots_follow_selected_ability_and_overrides() {
    let tables = tables_with(
        &[vec![
            "Agld", "Agld", "1", "0", "0", "4200", "2.75", "3", "-", "-", "0",
        ]],
        &[],
        &[],
        &[],
    );
    let definition = selected_unit(
        *b"mine",
        &[(*b"uabi", SlkId::UnitAbilities, "abilList", "Agld")],
    );
    let rules = GoldMineRules::from_definition(&tables, &Overlay::default(), &definition)
        .unwrap()
        .unwrap();
    assert_eq!(rules.work_duration, 2.75);
    assert_eq!(rules.max_workers, 3);
    assert_eq!(rules.ability_alias, "Agld");
    let mut overlay = edit(
        "Agld",
        *b"Gld2",
        ValueType::Unreal,
        ObjectValue::Unreal(4.5),
    );
    overlay.mods.get_mut("Agld").unwrap().push(Mod {
        field: *b"Gld3",
        value_type: ValueType::Int,
        selectors: Some([1, 0]),
        value: ObjectValue::Int(7),
        end_word: 0,
    });
    let rules = GoldMineRules::from_definition(&tables, &overlay, &definition)
        .unwrap()
        .unwrap();
    assert_eq!(rules.work_duration, 4.5);
    assert_eq!(rules.max_workers, 7);
    for overlay in [
        edit("Agld", *b"Gld2", ValueType::Int, ObjectValue::Int(5)),
        edit(
            "Agld",
            *b"Gld2",
            ValueType::Unreal,
            ObjectValue::Unreal(f32::NAN),
        ),
        edit(
            "Agld",
            *b"Gld2",
            ValueType::Unreal,
            ObjectValue::Unreal(0.0),
        ),
        edit("Agld", *b"Gld3", ValueType::Int, ObjectValue::Int(0)),
        edit("Agld", *b"Gld3", ValueType::Int, ObjectValue::Int(u32::MAX)),
    ] {
        assert!(GoldMineRules::from_definition(&tables, &overlay, &definition).is_err());
    }
}

#[test]
fn gold_mine_aliases_are_resolved_and_missing_or_ambiguous_rules_are_not_invented() {
    let tables = tables_with(
        &[
            vec![
                "Agld", "Agld", "1", "0", "0", "4200", "2", "3", "-", "-", "0",
            ],
            vec!["none", "none", "1", "0", "0", "-", "-", "-", "-", "-", "0"],
        ],
        &[],
        &[],
        &[],
    );
    let definition = |list| {
        selected_unit(
            *b"mine",
            &[(*b"uabi", SlkId::UnitAbilities, "abilList", list)],
        )
    };
    let mut overlay = Overlay::default();
    overlay.custom.insert(
        "mine".into(),
        (
            "Agld".into(),
            vec![
                Mod {
                    field: *b"Gld2",
                    value_type: ValueType::Unreal,
                    selectors: Some([1, 0]),
                    value: ObjectValue::Unreal(5.0),
                    end_word: 0,
                },
                Mod {
                    field: *b"Gld3",
                    value_type: ValueType::Int,
                    selectors: Some([1, 0]),
                    value: ObjectValue::Int(2),
                    end_word: 0,
                },
            ],
        ),
    );
    let rules = GoldMineRules::from_definition(&tables, &overlay, &definition("mine"))
        .unwrap()
        .unwrap();
    assert_eq!((rules.work_duration, rules.max_workers), (5.0, 2));
    assert_eq!(rules.ability_alias, "mine");
    assert!(
        GoldMineRules::from_definition(&tables, &Overlay::default(), &definition("none"))
            .unwrap()
            .is_none()
    );
    assert!(GoldMineRules::from_definition(&tables, &overlay, &definition("Agld,mine")).is_err());
    assert!(
        GoldMineRules::from_definition(&tables, &Overlay::default(), &definition("lost")).is_err()
    );
    let mut wrong_selector = edit(
        "Agld",
        *b"Gld2",
        ValueType::Unreal,
        ObjectValue::Unreal(3.0),
    );
    wrong_selector.mods.get_mut("Agld").unwrap()[0].selectors = Some([1, 2]);
    assert!(GoldMineRules::from_definition(&tables, &wrong_selector, &definition("Agld")).is_err());
}

#[test]
#[ignore = "requires PCX_GOLD_RULE_SOURCE containing locally selected original AbilityData.slk and AbilityMetaData.slk"]
fn selected_original_gold_mine_rules_follow_the_supplied_tables() {
    let directory = std::path::PathBuf::from(
        std::env::var_os("PCX_GOLD_RULE_SOURCE").expect("selected source directory"),
    );
    let data = std::fs::read(directory.join("AbilityData.slk")).unwrap();
    let metadata = std::fs::read(directory.join("AbilityMetaData.slk")).unwrap();
    let tables = DefaultTables::from_bytes(
        Identity {
            install: directory.display().to_string(),
            edition_version: "explicit locally selected gold-mine tables".into(),
        },
        &[
            (SlkId::AbilityData.path(), &data),
            (SlkId::AbilityMetaData.path(), &metadata),
        ],
        &[],
        pcx_objects::editor::EditorReadLimits {
            max_listed_paths: 2,
            max_asset_bytes: 16 << 20,
            max_aggregate_input_bytes: 32 << 20,
        },
    )
    .unwrap();
    let definition = selected_unit(
        *b"mine",
        &[(*b"uabi", SlkId::UnitAbilities, "abilList", "Agld")],
    );
    let rules = GoldMineRules::from_definition(&tables, &Overlay::default(), &definition)
        .unwrap()
        .unwrap();
    let ability = tables
        .object(pcx_objects::editor::defaults::Family::Ability, "Agld")
        .unwrap();
    assert_eq!(
        rules.work_duration,
        ability
            .level_cell("DataB", 1)
            .unwrap()
            .text
            .parse::<f32>()
            .unwrap()
    );
    assert_eq!(
        rules.max_workers,
        ability
            .level_cell("DataC", 1)
            .unwrap()
            .text
            .parse::<u32>()
            .unwrap()
    );
}

#[test]
fn definition_rules_use_the_selected_unit_fields() {
    let tables = stock_tables();
    let definition = selected_unit(
        *b"hpea",
        &[
            (*b"uabi", SlkId::UnitAbilities, "abilList", "Ahar"),
            (*b"ua1w", SlkId::UnitWeapons, "weapsOn", "2"),
            (*b"ua1t", SlkId::UnitWeapons, "targs1", "ground"),
            (*b"ua1c", SlkId::UnitWeapons, "cool1", "2"),
            (*b"ua1d", SlkId::UnitWeapons, "dmgpt1", "0.433"),
            (*b"ua1b", SlkId::UnitWeapons, "backSw1", "0.567"),
            (*b"ua1r", SlkId::UnitWeapons, "rangeN1", "90"),
            (*b"ua2t", SlkId::UnitWeapons, "targs2", "tree"),
            (*b"ua2c", SlkId::UnitWeapons, "cool2", "1.7"),
            (*b"ua2d", SlkId::UnitWeapons, "dmgpt2", "0.3"),
            (*b"ua2b", SlkId::UnitWeapons, "backSw2", "0.6"),
            (*b"ua2r", SlkId::UnitWeapons, "rangeN2", "70"),
        ],
    );
    let rules = HarvestRules::from_definition(&tables, &Overlay::default(), &definition)
        .unwrap()
        .expect("Ahar");
    assert_eq!(rules.damage, 7.0);
    assert_eq!(rules.lumber_capacity, 25);
    let weapon = rules.work_weapon.expect("tree weapon");
    assert_eq!(weapon.slot, 2);
    assert_eq!(weapon.range, 70.0);
    assert_eq!(weapon.cool, 1.7);
}

#[test]
fn definition_without_ability_list_is_a_contextual_refusal() {
    let tables = stock_tables();
    let definition = selected_unit(*b"hpea", &[]);
    let error = HarvestRules::from_definition(&tables, &Overlay::default(), &definition)
        .expect_err("missing abilList");
    match error {
        HarvestError::Missing { column, .. } => assert_eq!(column, "abilList"),
        other => panic!("expected missing, got {other:?}"),
    }
}

#[test]
fn definition_without_ahar_is_absent() {
    let tables = stock_tables();
    let definition = selected_unit(
        *b"hnon",
        &[(*b"uabi", SlkId::UnitAbilities, "abilList", "-")],
    );
    assert!(
        HarvestRules::from_definition(&tables, &Overlay::default(), &definition)
            .unwrap()
            .is_none()
    );
}

fn edit(
    rawcode: &str,
    field: [u8; 4],
    value_type: pcx_objects::ValueType,
    value: pcx_objects::Value,
) -> Overlay {
    let mut overlay = Overlay::default();
    overlay.mods.insert(
        rawcode.into(),
        vec![pcx_objects::Mod {
            field,
            value_type,
            selectors: Some([1, 0]),
            value,
            end_word: 0,
        }],
    );
    overlay
}

fn definition_rules(overlay: &Overlay) -> HarvestRules {
    let tables = stock_tables();
    let definition = selected_unit(
        *b"hpea",
        &[(*b"uabi", SlkId::UnitAbilities, "abilList", "Ahar")],
    );
    HarvestRules::from_definition(&tables, overlay, &definition)
        .unwrap()
        .expect("Ahar")
}

#[test]
fn metadata_data_ordinal_selects_and_accepts_a_typed_override() {
    let rules = definition_rules(&edit(
        "Ahar",
        *b"Har2",
        pcx_objects::ValueType::Int,
        pcx_objects::Value::Int(17),
    ));
    assert_eq!(rules.damage, 7.0);
    assert_eq!(rules.lumber_capacity, 17);
    assert_eq!(rules.gold_capacity, 30);
}

#[test]
fn metadata_data_ordinal_damage_override_and_unrelated_edits_survive() {
    let mut overlay = edit(
        "Ahar",
        *b"Har1",
        pcx_objects::ValueType::Int,
        pcx_objects::Value::Int(11),
    );
    overlay
        .mods
        .entry("Ahar".into())
        .or_default()
        .push(pcx_objects::Mod {
            field: *b"acdn",
            value_type: pcx_objects::ValueType::Real,
            selectors: Some([1, 0]),
            value: pcx_objects::Value::Real(9.5),
            end_word: 0,
        });
    let rules = definition_rules(&overlay);
    assert_eq!(rules.damage, 11.0);
    assert_eq!(rules.lumber_capacity, 25);
}

#[test]
fn metadata_scalar_override_uses_the_named_field_not_a_data_column() {
    let rules = definition_rules(&edit(
        "Ahar",
        *b"adur",
        pcx_objects::ValueType::Unreal,
        pcx_objects::Value::Unreal(4.25),
    ));
    assert_eq!(rules.work_duration, 4.25);
}

#[test]
fn depot_return_metadata_override_changes_both_authored_flags() {
    let tables = stock_tables();
    let definition = selected_unit(
        *b"htow",
        &[(*b"uabi", SlkId::UnitAbilities, "abilList", "Argl")],
    );
    let mut overlay = edit(
        "Argl",
        *b"Arg1",
        pcx_objects::ValueType::Int,
        pcx_objects::Value::Int(0),
    );
    overlay
        .mods
        .entry("Argl".into())
        .or_default()
        .push(pcx_objects::Mod {
            field: *b"Arg2",
            value_type: pcx_objects::ValueType::Int,
            selectors: Some([1, 0]),
            value: pcx_objects::Value::Int(0),
            end_word: 0,
        });
    let returned = DepotReturn::from_definition(&tables, &overlay, &definition).unwrap();
    assert!(!returned.accepts_gold);
    assert!(!returned.accepts_lumber);
}
#[test]
fn metadata_override_with_the_wrong_type_is_a_contextual_refusal() {
    let error = HarvestRules::from_definition(
        &stock_tables(),
        &edit(
            "Ahar",
            *b"Har2",
            pcx_objects::ValueType::Real,
            pcx_objects::Value::Real(17.5),
        ),
        &selected_unit(
            *b"hpea",
            &[(*b"uabi", SlkId::UnitAbilities, "abilList", "Ahar")],
        ),
    )
    .unwrap_err();
    match error {
        HarvestError::Malformed { column, detail, .. } => {
            assert_eq!(column, "Data2");
            assert!(detail.contains("type"), "{detail}");
        }
        other => panic!("expected malformed, got {other:?}"),
    }
}

fn definition_weapon_fields() -> [([u8; 4], SlkId, &'static str, &'static str); 11] {
    [
        (*b"ua1w", SlkId::UnitWeapons, "weapsOn", "2"),
        (*b"ua1t", SlkId::UnitWeapons, "targs1", "ground"),
        (*b"ua1c", SlkId::UnitWeapons, "cool1", "2"),
        (*b"ua1d", SlkId::UnitWeapons, "dmgpt1", "0.433"),
        (*b"ua1b", SlkId::UnitWeapons, "backSw1", "0.567"),
        (*b"ua1r", SlkId::UnitWeapons, "rangeN1", "90"),
        (*b"ua2t", SlkId::UnitWeapons, "targs2", "tree"),
        (*b"ua2c", SlkId::UnitWeapons, "cool2", "1.25"),
        (*b"ua2d", SlkId::UnitWeapons, "dmgpt2", "0.3"),
        (*b"ua2b", SlkId::UnitWeapons, "backSw2", "0.6"),
        (*b"ua2r", SlkId::UnitWeapons, "rangeN2", "73"),
    ]
}

#[test]
fn definition_reads_nonstock_ahar_damage_and_capacity() {
    let ability_rows = vec![ahar_ability("13", "41", "7", "Ahar", "Ahar")];
    let tables = tables_with(&ability_rows, &[], &[], &[]);
    let mut fields = definition_weapon_fields().to_vec();
    fields.push((*b"uabi", SlkId::UnitAbilities, "abilList", "Ahar"));
    let definition = selected_unit(*b"hpea", &fields);
    let rules = HarvestRules::from_definition(&tables, &Overlay::default(), &definition)
        .unwrap()
        .expect("nonstock Ahar");
    assert_eq!(rules.harvest_alias, "Ahar");
    assert_eq!(rules.damage, 13.0);
    assert_eq!(rules.lumber_capacity, 41);
    assert_eq!(rules.gold_capacity, 7);
    let weapon = rules.work_weapon.expect("tree weapon");
    assert_eq!(weapon.cool, 1.25);
    assert_eq!(weapon.range, 73.0);
}

#[test]
fn definition_with_several_ahar_upgrade_aliases_is_refused() {
    let ability_rows = vec![
        ahar_ability("7", "25", "30", "Ahar", "Ahar"),
        ahar_ability("13", "41", "7", "Ahrl", "Ahar"),
    ];
    let tables = tables_with(&ability_rows, &[], &[], &[]);
    let definition = selected_unit(
        *b"hpea",
        &[(*b"uabi", SlkId::UnitAbilities, "abilList", "Ahar,Ahrl")],
    );
    let error = HarvestRules::from_definition(&tables, &Overlay::default(), &definition)
        .expect_err("two Ahar levels are ambiguous");
    assert!(matches!(error, HarvestError::Ambiguous { .. }), "{error:?}");
}

#[test]
fn definition_reads_nonstock_depot_return_flags() {
    let ability_rows = vec![vec![
        "Argl", "Artn", "1", "0", "0", "0", "1", "-", "-", "-", "-",
    ]];
    let tables = tables_with(&ability_rows, &[], &[], &[]);
    let definition = selected_unit(
        *b"hdep",
        &[(*b"uabi", SlkId::UnitAbilities, "abilList", "Argl")],
    );
    let returned = DepotReturn::from_definition(&tables, &Overlay::default(), &definition).unwrap();
    assert!(!returned.accepts_gold);
    assert!(returned.accepts_lumber);
}

#[test]
fn definition_with_authored_upgrades_keeps_reading_rules() {
    let tables = stock_tables();
    let definition = selected_unit(
        *b"hpea",
        &[
            (*b"uabi", SlkId::UnitAbilities, "abilList", "Ahar"),
            (*b"upgr", SlkId::UnitBalance, "upgradeList", "Rhlh,Rguv"),
        ],
    );
    let mut rules = HarvestRules::from_definition(&tables, &Overlay::default(), &definition)
        .unwrap()
        .expect("Ahar");
    rules
        .apply_lumber_harvesting_upgrades(&tables, &Overlay::default(), &definition, |_| Ok(0))
        .unwrap();
    assert_eq!(rules.damage, 7.0);
    assert_eq!(rules.lumber_capacity, 25);
}

#[test]
fn active_lumber_harvesting_upgrade_adds_authored_capacity() {
    let tables = upgrade_tables();
    let definition = selected_unit(
        *b"hpea",
        &[
            (*b"uabi", SlkId::UnitAbilities, "abilList", "Ahar"),
            (*b"upgr", SlkId::UnitBalance, "upgradeList", "Rhlh"),
        ],
    );
    let mut rules = HarvestRules::from_definition(&tables, &Overlay::default(), &definition)
        .unwrap()
        .expect("Ahar");
    let requested = std::cell::Cell::new(0);
    rules
        .apply_lumber_harvesting_upgrades(&tables, &Overlay::default(), &definition, |tech| {
            requested.set(tech);
            Ok(2)
        })
        .unwrap();
    assert_eq!(requested.get(), i32::from_be_bytes(*b"Rhlh"));
    assert_eq!(rules.lumber_capacity, 45);
}

#[test]
fn w3q_custom_upgrade_overrides_the_base_capacity_and_maximum() {
    let tables = upgrade_tables();
    let mut overlay = Overlay::default();
    overlay.custom.insert(
        "R999".into(),
        (
            "Rhlh".into(),
            vec![
                Mod {
                    field: *b"glvl",
                    value_type: ValueType::Int,
                    selectors: Some([0, 0]),
                    value: ObjectValue::Int(3),
                    end_word: 0,
                },
                Mod {
                    field: *b"gmo1",
                    value_type: ValueType::Unreal,
                    selectors: Some([0, 0]),
                    value: ObjectValue::Unreal(15.0),
                    end_word: 0,
                },
            ],
        ),
    );
    let definition = selected_unit(
        *b"hpea",
        &[
            (*b"uabi", SlkId::UnitAbilities, "abilList", "Ahar"),
            (*b"upgr", SlkId::UnitBalance, "upgradeList", "R999"),
        ],
    );
    let mut rules = HarvestRules::from_definition(&tables, &Overlay::default(), &definition)
        .unwrap()
        .expect("Ahar");
    rules
        .apply_lumber_harvesting_upgrades(&tables, &overlay, &definition, |_| Ok(3))
        .unwrap();
    assert_eq!(rules.lumber_capacity, 65);
}

fn w3q_capacity_override(selectors: [u32; 2], value: f32) -> Overlay {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&1u32.to_le_bytes());
    bytes.extend_from_slice(&1u32.to_le_bytes());
    bytes.extend_from_slice(b"Rhlh");
    bytes.extend_from_slice(&[0u8; 4]);
    bytes.extend_from_slice(&1u32.to_le_bytes());
    bytes.extend_from_slice(b"gba1");
    bytes.extend_from_slice(&ValueType::Unreal.word().to_le_bytes());
    bytes.extend_from_slice(&selectors[0].to_le_bytes());
    bytes.extend_from_slice(&selectors[1].to_le_bytes());
    bytes.extend_from_slice(&value.to_bits().to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    assert_eq!(bytes.len(), 48);
    let file = pcx_objects::ObjectFile::parse("war3map.w3q", &bytes).expect("48-byte W3Q");
    Overlay::of(&file)
}

fn apply_capacity_override(tables: &DefaultTables, overlay: &Overlay) -> Result<i32, HarvestError> {
    let definition = selected_unit(
        *b"hpea",
        &[
            (*b"uabi", SlkId::UnitAbilities, "abilList", "Ahar"),
            (*b"upgr", SlkId::UnitBalance, "upgradeList", "Rhlh"),
        ],
    );
    let mut rules = HarvestRules::from_definition(tables, &Overlay::default(), &definition)
        .unwrap()
        .expect("Ahar");
    rules.apply_lumber_harvesting_upgrades(tables, overlay, &definition, |_| Ok(1))?;
    Ok(rules.lumber_capacity)
}

fn apply_stock_capacity_override(overlay: &Overlay) -> Result<i32, HarvestError> {
    apply_capacity_override(&stock_capacity_tables(), overlay)
}

#[test]
fn w3q_neutral_selector_applies_the_first_level_capacity_override() {
    assert_eq!(
        apply_stock_capacity_override(&w3q_capacity_override([0, 0], 9.0)).unwrap(),
        19
    );
}

#[test]
fn w3q_level_selector_is_refused_for_a_first_level_capacity_override() {
    let error = apply_stock_capacity_override(&w3q_capacity_override([1, 0], 9.0))
        .expect_err("level-selector base1 must not apply to level 1");
    match error {
        HarvestError::Malformed { column, detail, .. } => {
            assert_eq!(column, "base1");
            assert!(detail.contains("[0, 0]"), "{detail}");
        }
        other => panic!("expected malformed, got {other:?}"),
    }
}

fn capacity_override(
    selectors: Option<[u32; 2]>,
    value_type: ValueType,
    value: ObjectValue,
) -> Overlay {
    let mut overlay = Overlay::default();
    overlay.mods.insert(
        "Rhlh".into(),
        vec![Mod {
            field: *b"gba1",
            value_type,
            selectors,
            value,
            end_word: 0,
        }],
    );
    overlay
}

#[test]
fn w3q_unqualified_capacity_override_is_refused() {
    let error = apply_stock_capacity_override(&capacity_override(
        None,
        ValueType::Unreal,
        ObjectValue::Unreal(9.0),
    ))
    .expect_err("unqualified base1 must be refused");
    match error {
        HarvestError::Malformed { column, detail, .. } => {
            assert_eq!(column, "base1");
            assert!(detail.contains("[0, 0]"), "{detail}");
        }
        other => panic!("expected malformed, got {other:?}"),
    }
}

#[test]
fn w3q_fractional_capacity_override_is_refused() {
    let error = apply_stock_capacity_override(&w3q_capacity_override([0, 0], 9.5))
        .expect_err("fractional capacity must be refused");
    match error {
        HarvestError::Malformed { column, detail, .. } => {
            assert_eq!(column, "base1");
            assert!(detail.contains("finite integer"), "{detail}");
        }
        other => panic!("expected malformed, got {other:?}"),
    }
}

#[test]
fn w3q_non_finite_capacity_override_is_refused() {
    let error = apply_stock_capacity_override(&w3q_capacity_override([0, 0], f32::NAN))
        .expect_err("non-finite capacity must be refused");
    match error {
        HarvestError::Malformed { column, detail, .. } => {
            assert_eq!(column, "base1");
            assert!(detail.contains("finite integer"), "{detail}");
        }
        other => panic!("expected malformed, got {other:?}"),
    }
}

#[test]
fn w3q_out_of_range_capacity_override_is_refused() {
    let error = apply_stock_capacity_override(&w3q_capacity_override([0, 0], 3.0e9))
        .expect_err("capacity outside i32 must be refused");
    match error {
        HarvestError::Malformed { column, detail, .. } => {
            assert_eq!(column, "base1");
            assert!(detail.contains("outside the i32 range"), "{detail}");
        }
        other => panic!("expected malformed, got {other:?}"),
    }
}

#[test]
fn w3q_capacity_override_with_the_wrong_wire_type_is_refused() {
    let error = apply_stock_capacity_override(&capacity_override(
        Some([0, 0]),
        ValueType::Int,
        ObjectValue::Int(9),
    ))
    .expect_err("int wire must not satisfy unreal metadata");
    match error {
        HarvestError::Malformed { column, detail, .. } => {
            assert_eq!(column, "base1");
            assert!(detail.contains("differs from metadata kind"), "{detail}");
        }
        other => panic!("expected malformed, got {other:?}"),
    }
}

#[test]
fn ambiguous_upgrade_metadata_is_refused() {
    let tables = tables_with_upgrade_metadata(
        &[ahar_ability("7", "10", "30", "Ahar", "Ahar")],
        &[vec!["hpea", "Peasant", "Ahar", "-"]],
        &[],
        &[vec![
            "hpea", "2", "ground", "2", "0.433", "0.567", "90", "250", "tree", "1.7", "0.3", "0.6",
            "70", "140",
        ]],
        &[vec!["Rhlh", "2", "rlum", "5", "5"]],
        &{
            let mut rows = default_upgrade_metadata_rows();
            rows.push(vec!["gba9", "base1", "UpgradeData", "-1", "unreal", "tech"]);
            rows
        },
    );
    let error = apply_capacity_override(
        &tables,
        &capacity_override(Some([0, 0]), ValueType::Unreal, ObjectValue::Unreal(9.0)),
    )
    .expect_err("ambiguous upgrade metadata must be refused");
    match error {
        HarvestError::Malformed { column, detail, .. } => {
            assert_eq!(column, "base1");
            assert!(detail.contains("more than one"), "{detail}");
        }
        other => panic!("expected malformed, got {other:?}"),
    }
}

#[test]
fn indexed_upgrade_metadata_is_not_read_as_a_scalar_capacity() {
    let mut metadata = default_upgrade_metadata_rows();
    metadata.iter_mut().find(|row| row[0] == "gba1").unwrap()[3] = "2";
    let tables = tables_with_upgrade_metadata(
        &[ahar_ability("7", "10", "30", "Ahar", "Ahar")],
        &[vec!["hpea", "Peasant", "Ahar", "-"]],
        &[],
        &[vec![
            "hpea", "2", "ground", "2", "0.433", "0.567", "90", "250", "tree", "1.7", "0.3", "0.6",
            "70", "140",
        ]],
        &[vec!["Rhlh", "2", "rlum", "5", "5"]],
        &metadata,
    );
    let error = apply_capacity_override(
        &tables,
        &capacity_override(Some([0, 0]), ValueType::Unreal, ObjectValue::Unreal(9.0)),
    )
    .expect_err("an indexed metadata column is not an admitted scalar");
    assert!(matches!(error, HarvestError::Malformed { column, .. } if column == "base1"));
}

fn capacity_tables_without_upgrade_metadata() -> DefaultTables {
    tables_with_upgrade_metadata(
        &[ahar_ability("7", "10", "30", "Ahar", "Ahar")],
        &[vec!["hpea", "Peasant", "Ahar", "-"]],
        &[],
        &[vec![
            "hpea", "2", "ground", "2", "0.433", "0.567", "90", "250", "tree", "1.7", "0.3", "0.6",
            "70", "140",
        ]],
        &[vec!["Rhlh", "2", "rlum", "5", "5"]],
        &[],
    )
}

#[test]
fn stock_capacity_without_upgrade_metadata_still_reads_the_table() {
    let tables = capacity_tables_without_upgrade_metadata();
    assert_eq!(
        apply_capacity_override(&tables, &Overlay::default()).unwrap(),
        15
    );
}

#[test]
fn map_override_without_upgrade_metadata_is_refused() {
    let tables = capacity_tables_without_upgrade_metadata();
    let error = apply_capacity_override(
        &tables,
        &capacity_override(Some([0, 0]), ValueType::Unreal, ObjectValue::Unreal(9.0)),
    )
    .expect_err("a map override without metadata must not publish the stock default");
    match error {
        HarvestError::Malformed { column, detail, .. } => {
            assert_eq!(column, "maxlevel");
            assert!(detail.contains("missing upgrade metadata"), "{detail}");
        }
        other => panic!("expected malformed, got {other:?}"),
    }
}

#[test]
fn active_upgrade_level_beyond_the_authored_maximum_is_refused() {
    let tables = upgrade_tables();
    let definition = selected_unit(
        *b"hpea",
        &[
            (*b"uabi", SlkId::UnitAbilities, "abilList", "Ahar"),
            (*b"upgr", SlkId::UnitBalance, "upgradeList", "Rhlh"),
        ],
    );
    let mut rules = HarvestRules::from_definition(&tables, &Overlay::default(), &definition)
        .unwrap()
        .expect("Ahar");
    let error = rules
        .apply_lumber_harvesting_upgrades(&tables, &Overlay::default(), &definition, |_| Ok(3))
        .unwrap_err();
    match error {
        HarvestError::Malformed { column, detail, .. } => {
            assert_eq!(column, "maxlevel");
            assert!(detail.contains("exceeds"), "{detail}");
        }
        other => panic!("expected malformed, got {other:?}"),
    }
}

#[test]
fn definition_with_an_empty_upgrade_list_keeps_reading_rules() {
    let tables = stock_tables();
    let definition = selected_unit(
        *b"hpea",
        &[
            (*b"uabi", SlkId::UnitAbilities, "abilList", "Ahar"),
            (*b"upgr", SlkId::UnitBalance, "upgradeList", "-"),
        ],
    );
    let mut rules = HarvestRules::from_definition(&tables, &Overlay::default(), &definition)
        .unwrap()
        .expect("Ahar");
    rules
        .apply_lumber_harvesting_upgrades(&tables, &Overlay::default(), &definition, |_| {
            panic!("empty upgrade list must not query player levels")
        })
        .unwrap();
    assert_eq!(rules.damage, 7.0);
}

#[test]
fn sentinel_weapon_timing_cells_parse_as_zero() {
    // Undead03.w3m enables nhem weapon 2 for trees (uaen=3, ua2g=tree, ua2c=1.1, ua2r=66)
    // while leaving shipped UnitWeapons.slk dmgpt2 and backSw2 as "-".
    let tables = tables_with(
        &[ahar_ability("7", "10", "30", "Ahar", "Ahar")],
        &[vec!["nhem", "High Elf", "Ahar", "-"]],
        &[],
        &[vec![
            "nhem", "3", "ground", "2", "0.4", "0.5", "90", "250", "tree", "1.1", "-", "-", "66",
            "140",
        ]],
    );
    let definition = selected_unit(
        *b"nhem",
        &[
            (*b"uabi", SlkId::UnitAbilities, "abilList", "Ahar"),
            (*b"uaen", SlkId::UnitWeapons, "weapsOn", "3"),
            (*b"ua1g", SlkId::UnitWeapons, "targs1", "ground"),
            (*b"ua1c", SlkId::UnitWeapons, "cool1", "2"),
            (*b"ua1p", SlkId::UnitWeapons, "dmgpt1", "-"),
            (*b"ua1b", SlkId::UnitWeapons, "backSw1", "-"),
            (*b"ua1r", SlkId::UnitWeapons, "rangeN1", "90"),
            (*b"ua2g", SlkId::UnitWeapons, "targs2", "tree"),
            (*b"ua2c", SlkId::UnitWeapons, "cool2", "1.1"),
            (*b"ua2p", SlkId::UnitWeapons, "dmgpt2", "-"),
            (*b"ua2b", SlkId::UnitWeapons, "backSw2", "-"),
            (*b"ua2r", SlkId::UnitWeapons, "rangeN2", "66"),
        ],
    );
    let from_def = HarvestRules::from_definition(&tables, &Overlay::default(), &definition)
        .unwrap()
        .expect("Ahar");
    assert_eq!(
        from_def.work_weapon,
        Some(WorkWeapon {
            slot: 2,
            cool: 1.1,
            damage_point: 0.0,
            backswing: 0.0,
            range: 66.0,
        })
    );
    let from_tbl = HarvestRules::from_tables(&tables, *b"nhem")
        .unwrap()
        .expect("Ahar");
    assert_eq!(from_tbl.work_weapon, from_def.work_weapon);
}

#[test]
fn ahrl_reads_the_lumber_cells_and_never_reads_datac() {
    // Ahrl (CAbilityHarvestLumber) loads Area, DataA and DataB only; DataC is "-" in its row.
    let ability_rows = vec![ahar_ability("2", "20", "-", "Ahrl", "Ahrl")];
    let unit_rows = vec![vec!["ugho", "Ghoul", "Ahrl", "-"]];
    let tables = tables_with(&ability_rows, &unit_rows, &[], &[]);
    let rules = HarvestRules::from_tables(&tables, *b"ugho")
        .unwrap()
        .expect("Ahrl");
    assert_eq!(rules.harvest_alias, "Ahrl");
    assert_eq!(rules.damage, 2.0);
    assert_eq!(rules.lumber_capacity, 20);
    assert_eq!(rules.gold_capacity, 0);
    assert_eq!(rules.search_radius, 1000.0);
    assert_eq!(rules.range, 200.0);
    assert_eq!(rules.work_duration, 3.5);
}

#[test]
fn a_unit_with_both_harvest_classes_is_ambiguous() {
    let ability_rows = vec![
        ahar_ability("2", "20", "-", "Ahrl", "Ahrl"),
        ahar_ability("7", "25", "30", "Ahar", "Ahar"),
    ];
    let unit_rows = vec![vec!["ugho", "Ghoul", "Ahrl,Ahar", "-"]];
    let tables = tables_with(&ability_rows, &unit_rows, &[], &[]);
    assert!(matches!(
        HarvestRules::from_tables(&tables, *b"ugho"),
        Err(HarvestError::Ambiguous { .. })
    ));
}
