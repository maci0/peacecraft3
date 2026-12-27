//! Source-derived `UnitData.slk` `race` string to `Hrace;` enumerand table.
//! Mirrors the reviewed client's mapper (`0x692890`) and null-terminated table
//! (`0x10dcd80`) with zero hard-coded race strings or numeric IDs.
use crate::camera_margins::SourceWindow;
use crate::neutral_player::{RuleInputBudget, Sha256Digest, sha256};
use crate::neutral_rule_input::Pe;
use crate::script_numeric::{Error, NumericPolicy, Problem};
use pcx_objects::editor::{FieldSource, SlkId};
use pcx_sim::world::{Definition, FieldValue};

/// Maximum byte length of a single race token read from the image.
const MAX_TOKEN_BYTES: usize = 64;
/// Maximum number of `(ptr, value)` entries accepted from the table (including terminator).
const MAX_TABLE_ENTRIES: usize = 64;

#[derive(Clone, Debug)]
pub struct Binding {
    pub image_sha256: Sha256Digest,
    pub mapper: SourceWindow,
    pub table: SourceWindow,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnitRaceTable {
    null_race: i32,
    entries: Vec<(String, i32)>,
}

fn word(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        bytes.get(at..at.checked_add(4)?)?.try_into().ok()?,
    ))
}

impl UnitRaceTable {
    pub(crate) fn read(
        image: &[u8],
        binding: &Binding,
        numeric: &NumericPolicy,
        budget: RuleInputBudget,
    ) -> Result<Self, Error> {
        let fail = |problem| Error {
            source_context: numeric.origin().source.clone(),
            problem,
        };
        if binding.image_sha256 != *numeric.image_sha256() || sha256(image) != binding.image_sha256
        {
            return Err(fail(Problem::Identity));
        }
        let pe = Pe::parse(image, budget).map_err(|e| fail(Problem::Image(e)))?;
        let mapper = pe
            .window(&binding.mapper, true)
            .map_err(|e| fail(Problem::Image(e)))?;
        let table = pe
            .window(&binding.table, false)
            .map_err(|e| fail(Problem::Image(e)))?;
        if mapper.len() != 83
            || !mapper.starts_with(&[
                0x55, 0x8b, 0xec, 0x57, 0x8b, 0x7d, 0x08, 0x85, 0xff, 0x75, 0x06, 0x8d, 0x47,
            ])
            || mapper.get(0x24) != Some(&0xe8)
            || !mapper.ends_with(&[0x5e, 0x5f, 0x5d, 0xc3])
            || [0x16, 0x1d, 0x34, 0x3c]
                .iter()
                .any(|&off| word(mapper, off) != Some(binding.table.va))
            || word(mapper, 0x4b) != Some(binding.table.va.wrapping_add(4))
        {
            return Err(fail(Problem::Shape));
        }
        let null_race = i32::from(mapper[0x0d]);
        if table.len() % 8 != 0 || table.is_empty() || table.len() / 8 > MAX_TABLE_ENTRIES {
            return Err(fail(Problem::Shape));
        }
        let mut entries = Vec::new();
        let mut terminated = false;
        for chunk in table.as_chunks::<8>().0 {
            let ptr = u32::from_le_bytes(chunk[0..4].try_into().unwrap());
            let value = i32::from_le_bytes(chunk[4..8].try_into().unwrap());
            if ptr == 0 {
                if value != 0 {
                    return Err(fail(Problem::Shape));
                }
                terminated = true;
                break;
            }
            let raw = pe
                .read_from(ptr, false)
                .map_err(|e| fail(Problem::Image(e)))?;
            let bounded = &raw[..raw.len().min(MAX_TOKEN_BYTES + 1)];
            let end = bounded
                .iter()
                .position(|&b| b == 0)
                .ok_or_else(|| fail(Problem::Shape))?;
            if end == 0 || end > MAX_TOKEN_BYTES {
                return Err(fail(Problem::Shape));
            }
            let text = std::str::from_utf8(&bounded[..end]).map_err(|_| fail(Problem::Shape))?;
            entries.push((text.to_owned(), value));
        }
        if !terminated {
            return Err(fail(Problem::Shape));
        }
        Ok(Self { null_race, entries })
    }

    /// Map a `UnitData.slk` `race` string to its `Hrace;` enumerand.
    /// Null/empty/`-`/`_` yields the mapper's null fallback; an unrecognized
    /// token yields `0` (matching `0x692890`'s miss return).
    pub fn lookup(&self, race: Option<&str>) -> i32 {
        let Some(token) = race
            .map(str::trim)
            .filter(|s| !matches!(*s, "" | "-" | "_"))
        else {
            return self.null_race;
        };
        self.entries
            .iter()
            .find(|(name, _)| name == token)
            .map_or(0, |(_, value)| *value)
    }

    #[cfg(test)]
    pub(crate) fn from_fixture(null_race: i32, entries: Vec<(String, i32)>) -> Self {
        Self { null_race, entries }
    }
}

/// Read `UnitData.slk` `points` (`0x4979a0` -> `0x698ff0`).
/// Missing, empty, or `-`/`_` markers yield `0`.
pub(crate) fn unit_data_points(definition: &Definition) -> Result<i32, &'static str> {
    let mut fields = definition.fields.iter().filter(|(_, field)| {
        field.metadata.as_ref().is_some_and(|meta| {
            matches!(
                &meta.source,
                FieldSource::Column {
                    slk: SlkId::UnitData,
                    column,
                } if column == "points"
            )
        })
    });
    let Some((_, field)) = fields.next() else {
        return Ok(0);
    };
    if fields.next().is_some() {
        return Err("ambiguous UnitData points field");
    }
    match field
        .value
        .as_ref()
        .map_err(|_| "malformed UnitData points field")?
    {
        FieldValue::Cell(cell) => match cell.trim() {
            "" | "-" | "_" => Ok(0),
            text => text
                .parse::<i32>()
                .map_err(|_| "UnitData points cell is not an integer"),
        },
        FieldValue::Override(pcx_objects::Value::Int(bits)) => Ok(*bits as i32),
        _ => Err("unsupported UnitData points value kind"),
    }
}

/// Read `UnitData.slk` `race` (`0x497a20` -> `0x692930`).
pub(crate) fn unit_data_race(definition: &Definition) -> Result<Option<&str>, &'static str> {
    let mut fields = definition.fields.iter().filter(|(_, field)| {
        field.metadata.as_ref().is_some_and(|meta| {
            matches!(
                &meta.source,
                FieldSource::Column {
                    slk: SlkId::UnitData,
                    column,
                } if column == "race"
            )
        })
    });
    let Some((_, field)) = fields.next() else {
        return Ok(None);
    };
    if fields.next().is_some() {
        return Err("ambiguous UnitData race field");
    }
    match field
        .value
        .as_ref()
        .map_err(|_| "malformed UnitData race field")?
    {
        FieldValue::Cell(text) => Ok(Some(text.as_str())),
        FieldValue::Override(pcx_objects::Value::Str(bytes)) => std::str::from_utf8(bytes)
            .map(Some)
            .map_err(|_| "UnitData race override is not UTF-8"),
        _ => Err("unsupported UnitData race value kind"),
    }
}

/// Read `Profile` `Name` bytes for `GetUnitName` (`0x497960` -> `0x6935a0` -> `0x5c6b50`).
/// Missing `Name` is reported explicitly instead of substituting a placeholder string.
pub(crate) fn unit_profile_name(definition: &Definition) -> Result<&[u8], &'static str> {
    let mut fields = definition.fields.iter().filter(|(_, field)| {
        field.metadata.as_ref().is_some_and(|meta| {
            matches!(
                &meta.source,
                FieldSource::Profile { key, index, .. }
                    if key.eq_ignore_ascii_case("Name") && matches!(index, -1 | 0)
            )
        })
    });
    let Some((_, field)) = fields.next() else {
        return Err("missing Profile Name field");
    };
    if fields.next().is_some() {
        return Err("ambiguous Profile Name field");
    }
    match field
        .value
        .as_ref()
        .map_err(|_| "malformed Profile Name field")?
    {
        FieldValue::Cell(text) => Ok(text.as_bytes()),
        FieldValue::Override(pcx_objects::Value::Str(bytes)) => Ok(bytes.as_slice()),
        _ => Err("unsupported Profile Name value kind"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pcx_objects::editor::{FieldDef, FieldKind, ObjectKind};
    use pcx_sim::world::ObjectField;
    use std::collections::BTreeMap;

    fn def_with(column: &str, kind: FieldKind, value: FieldValue) -> Definition {
        let mut fields = BTreeMap::new();
        let fourcc = *b"test";
        fields.insert(
            fourcc,
            ObjectField {
                metadata: Some(FieldDef {
                    fourcc,
                    from: SlkId::UnitMetaData,
                    slk: "UnitData".into(),
                    field: column.into(),
                    index: -1,
                    kind,
                    declared: if kind == FieldKind::Int {
                        "int".into()
                    } else {
                        "unitRace".into()
                    },
                    category: "stats".into(),
                    source: FieldSource::Column {
                        slk: SlkId::UnitData,
                        column: column.into(),
                    },
                    measured: true,
                }),
                value: Ok(value),
            },
        );
        Definition {
            kind: ObjectKind::Unit,
            rawcode: *b"hfoo",
            base_rawcode: "hfoo".into(),
            fields,
            modifications: Vec::new(),
        }
    }

    #[test]
    fn lookup_preserves_null_match_case_and_miss_semantics() {
        let table = UnitRaceTable::from_fixture(
            99,
            vec![
                ("alpha".into(), 11),
                ("beta".into(), 22),
                ("gamma".into(), 33),
            ],
        );
        assert_eq!(table.lookup(None), 99);
        assert_eq!(table.lookup(Some("")), 99);
        assert_eq!(table.lookup(Some(" - ")), 99);
        assert_eq!(table.lookup(Some("_")), 99);
        assert_eq!(table.lookup(Some("alpha")), 11);
        assert_eq!(table.lookup(Some(" beta ")), 22);
        assert_eq!(table.lookup(Some("gamma")), 33);
        // `0x692890` calls `0x433450` (case-sensitive compare) and returns 0 on miss.
        assert_eq!(table.lookup(Some("Alpha")), 0);
        assert_eq!(table.lookup(Some("missing")), 0);
    }

    #[test]
    fn unit_data_points_and_race_handle_cells_overrides_markers_and_missing() {
        let empty = Definition {
            kind: ObjectKind::Unit,
            rawcode: *b"hfoo",
            base_rawcode: "hfoo".into(),
            fields: BTreeMap::new(),
            modifications: Vec::new(),
        };
        assert_eq!(unit_data_points(&empty), Ok(0));
        assert_eq!(unit_data_race(&empty), Ok(None));

        assert_eq!(
            unit_data_points(&def_with(
                "points",
                FieldKind::Int,
                FieldValue::Cell("100".into())
            )),
            Ok(100)
        );
        assert_eq!(
            unit_data_points(&def_with(
                "points",
                FieldKind::Int,
                FieldValue::Cell("-".into())
            )),
            Ok(0)
        );
        assert_eq!(
            unit_data_points(&def_with(
                "points",
                FieldKind::Int,
                FieldValue::Override(pcx_objects::Value::Int(250))
            )),
            Ok(250)
        );
        assert!(
            unit_data_points(&def_with(
                "points",
                FieldKind::Int,
                FieldValue::Cell("bad".into())
            ))
            .is_err()
        );
        assert_eq!(
            unit_data_race(&def_with(
                "race",
                FieldKind::Token,
                FieldValue::Cell("alpha".into())
            )),
            Ok(Some("alpha"))
        );
        assert_eq!(
            unit_data_race(&def_with(
                "race",
                FieldKind::Token,
                FieldValue::Override(pcx_objects::Value::Str(b"beta".to_vec()))
            )),
            Ok(Some("beta"))
        );
    }

    #[test]
    fn unit_profile_name_reads_profile_cell_override_and_refuses_missing() {
        let empty = Definition {
            kind: ObjectKind::Unit,
            rawcode: *b"hfoo",
            base_rawcode: "hfoo".into(),
            fields: BTreeMap::new(),
            modifications: Vec::new(),
        };
        assert!(unit_profile_name(&empty).is_err());

        let profile_def = |value: FieldValue| {
            let mut fields = BTreeMap::new();
            let fourcc = *b"unam";
            fields.insert(
                fourcc,
                ObjectField {
                    metadata: Some(FieldDef {
                        fourcc,
                        from: SlkId::UnitMetaData,
                        slk: "Profile".into(),
                        field: "Name".into(),
                        index: -1,
                        kind: FieldKind::Token,
                        declared: "string".into(),
                        category: "text".into(),
                        source: FieldSource::Profile {
                            key: "Name".into(),
                            index: -1,
                            slots: 1,
                        },
                        measured: true,
                    }),
                    value: Ok(value),
                },
            );
            Definition {
                kind: ObjectKind::Unit,
                rawcode: *b"hfoo",
                base_rawcode: "hfoo".into(),
                fields,
                modifications: Vec::new(),
            }
        };
        assert_eq!(
            unit_profile_name(&profile_def(FieldValue::Cell("Footman".into()))),
            Ok(b"Footman".as_slice())
        );
        assert_eq!(
            unit_profile_name(&profile_def(FieldValue::Override(pcx_objects::Value::Str(
                b"TRIGSTR_42".to_vec()
            )))),
            Ok(b"TRIGSTR_42".as_slice())
        );
    }
}
