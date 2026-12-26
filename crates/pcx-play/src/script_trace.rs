//! Strict decoding and comparison for source-aware chapter execution traces.
use crate::campaign::{CallRecord, ChapterTrace, Gate, NativeRecord};
use crate::scripts::{AssetIdentity, SourceDigest};
use pcx_script::{HandleId, Value, value::FunctionId};

impl ChapterTrace {
    pub fn decode(bytes: &[u8]) -> Result<Self, String> {
        let text =
            std::str::from_utf8(bytes).map_err(|e| format!("script trace is not UTF-8: {e}"))?;
        let mut lines = text.lines();
        let wire_version = match lines.next() {
            Some("pcx-script-trace 1") => 1,
            Some("pcx-script-trace 2") => 2,
            _ => return Err("expected pcx-script-trace 1 or 2".into()),
        };
        let mut field = |name: &str| -> Result<String, String> {
            let line = lines.next().ok_or_else(|| format!("missing {name}"))?;
            let words: Vec<_> = line.split_whitespace().collect();
            if words.len() != 2 || words[0] != name {
                return Err(format!("expected {name}, found {line:?}"));
            }
            Ok(words[1].to_string())
        };
        let chapter = unhex(&field("chapter")?)?;
        let edition = unhex(&field("edition")?)?;
        let version = unhex(&field("version")?)?;
        let source = unhex(&field("asset-source")?)?;
        let ticks = number(&field("ticks")?)?;
        if chapter.is_empty()
            || edition.is_empty()
            || version.is_empty()
            || source.is_empty()
            || ticks == 0
        {
            return Err("script trace identity and positive tick count are required".into());
        }
        let mut trace = Self {
            chapter,
            identity: AssetIdentity {
                edition,
                version,
                source,
            },
            sources: Vec::new(),
            ticks,
            calls: Vec::new(),
            natives: Vec::new(),
            gates: Vec::new(),
        };
        let mut sequence = 0;
        let mut phase = 0;
        for (index, line) in lines.enumerate() {
            let error = |message: String| format!("script trace line {}: {message}", index + 7);
            let words: Vec<_> = line.split_whitespace().collect();
            (|| -> Result<(), String> {
                match words.as_slice() {
                    ["source", label, hash] if phase == 0 => {
                        let label = unhex(label)?;
                        if label.is_empty() || trace.sources.iter().any(|s| s.label == label) {
                            return Err("empty or duplicate source label".into());
                        }
                        trace.sources.push(SourceDigest {
                            label,
                            hash: u64::from_str_radix(hash, 16)
                                .map_err(|_| "invalid source checksum")?,
                        });
                    }
                    ["event", seq, "call", tick, call_phase, function, result] if phase <= 1 => {
                        phase = 1;
                        if number::<u64>(seq)? != sequence {
                            return Err(format!("expected event sequence {sequence}"));
                        }
                        let tick = parse_tick(tick, ticks)?;
                        trace.calls.push(CallRecord {
                            sequence,
                            tick,
                            phase: unhex(call_phase)?,
                            function: unhex(function)?,
                            result: parse_value(result, wire_version)?,
                        });
                        sequence += 1;
                    }
                    ["event", seq, "native", tick, name, count, rest @ ..] if phase <= 1 => {
                        phase = 1;
                        if number::<u64>(seq)? != sequence {
                            return Err(format!("expected event sequence {sequence}"));
                        }
                        let tick = parse_tick(tick, ticks)?;
                        let count: usize = number(count)?;
                        if rest.len().checked_sub(2) != Some(count)
                            || rest.get(count) != Some(&"result")
                        {
                            return Err(
                                "native argument count or result delimiter is invalid".into()
                            );
                        }
                        let args = rest[..count]
                            .iter()
                            .map(|v| parse_value(v, wire_version))
                            .collect::<Result<_, _>>()?;
                        trace.natives.push(NativeRecord {
                            sequence,
                            tick,
                            name: unhex(name)?,
                            args,
                            result: parse_value(rest[count + 1], wire_version)?,
                        });
                        sequence += 1;
                    }
                    ["gate", tick, gate, predicate] => {
                        phase = 2;
                        let tick = number(tick)?;
                        if tick >= ticks {
                            return Err("gate tick outside chapter".into());
                        }
                        let gate = match *gate {
                            "Dialogue" => Gate::Dialogue,
                            "Quest" => Gate::Quest,
                            "Victory" => Gate::Victory,
                            "EndGame" => Gate::EndGame,
                            _ => return Err(format!("unknown gate {gate:?}")),
                        };
                        trace.gates.push((tick, gate, unhex(predicate)?));
                    }
                    _ => return Err(format!("unsupported or out-of-order record {line:?}")),
                }
                Ok(())
            })()
            .map_err(error)?;
        }
        if trace.encode() != bytes {
            return Err("script trace is not canonical".into());
        }
        Ok(trace)
    }
}
fn number<T: std::str::FromStr>(text: &str) -> Result<T, String> {
    text.parse()
        .map_err(|_| format!("invalid integer {text:?}"))
}
fn unhex_bytes(text: &str) -> Result<Vec<u8>, String> {
    if text == "-" {
        return Ok(Vec::new());
    }
    if !text.len().is_multiple_of(2) || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!("invalid hex text {text:?}"));
    }
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(text.len() / 2)
        .map_err(|_| "trace value allocation failed")?;
    for chunk in text.as_bytes().as_chunks::<2>().0 {
        let value = std::str::from_utf8(chunk).map_err(|_| "invalid hex byte")?;
        bytes.push(u8::from_str_radix(value, 16).map_err(|_| "invalid hex byte")?);
    }
    Ok(bytes)
}
fn unhex(text: &str) -> Result<String, String> {
    String::from_utf8(unhex_bytes(text)?).map_err(|_| "hex text is not UTF-8".into())
}
fn parse_tick(text: &str, ticks: u64) -> Result<Option<u64>, String> {
    if text == "init" {
        return Ok(None);
    }
    let tick = number(text)?;
    if tick >= ticks {
        return Err(format!("event tick {tick} outside chapter"));
    }
    Ok(Some(tick))
}
fn parse_value(text: &str, version: u8) -> Result<Value, String> {
    if text == "null" {
        return Ok(Value::Null);
    }
    let (kind, value) = text
        .split_once(':')
        .ok_or_else(|| format!("invalid value {text:?}"))?;
    match kind {
        "bool" => match value {
            "true" => Ok(Value::Bool(true)),
            "false" => Ok(Value::Bool(false)),
            _ => Err("invalid boolean".into()),
        },
        "int" => Ok(Value::Int(number(value)?)),
        "real" => Ok(Value::Real(f32::from_bits(
            u32::from_str_radix(value, 16).map_err(|_| "invalid real bits")?,
        ))),
        "string" => Ok(Value::Str(if version == 1 {
            unhex(value)?.into()
        } else {
            unhex_bytes(value)?.into()
        })),
        "code" => Ok(Value::Code(FunctionId(number(value)?))),
        "host-handle" => Ok(Value::Handle(HandleId::new(
            std::num::NonZeroU64::new(number(value)?)
                .ok_or("a null handle must be spelled null")?,
        ))),
        _ => Err(format!("unknown value class {kind:?}")),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptDivergence {
    pub line: usize,
    pub tick: Option<u64>,
    pub field: String,
    pub left: String,
    pub right: String,
}
impl std::fmt::Display for ScriptDivergence {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let tick = self
            .tick
            .map(|t| t.to_string())
            .unwrap_or_else(|| "header/init".into());
        write!(
            f,
            "diverge tick={tick} field={} line={} left={:?} right={:?}",
            self.field, self.line, self.left, self.right
        )
    }
}
/// Compare canonical bytes, preserving NaN payloads and signed zero.
pub fn first_script_divergence(
    left: &ChapterTrace,
    right: &ChapterTrace,
) -> Option<ScriptDivergence> {
    let left = String::from_utf8(left.encode()).expect("encoder emits UTF-8");
    let right = String::from_utf8(right.encode()).expect("encoder emits UTF-8");
    let a: Vec<_> = left.lines().collect();
    let b: Vec<_> = right.lines().collect();
    for index in 0..a.len().max(b.len()) {
        if a.get(index) == b.get(index) {
            continue;
        }
        let source = a.get(index).or_else(|| b.get(index)).copied().unwrap_or("");
        let words: Vec<_> = source.split_whitespace().collect();
        let (tick, field) = if words.first() == Some(&"event") && words.len() > 4 {
            let tick = words[3].parse().ok();
            let label = if words[2] == "native" {
                words[4]
            } else {
                words.get(5).copied().unwrap_or("-")
            };
            (
                tick,
                format!(
                    "script.event[{}].{}:{}",
                    words[1],
                    words[2],
                    unhex(label).unwrap_or_else(|_| label.into())
                ),
            )
        } else {
            (
                None,
                format!("script.{}", words.first().copied().unwrap_or("end")),
            )
        };
        return Some(ScriptDivergence {
            line: index + 1,
            tick,
            field,
            left: a.get(index).copied().unwrap_or("<end>").into(),
            right: b.get(index).copied().unwrap_or("<end>").into(),
        });
    }
    None
}

struct ParsedScriptTrace {
    header: std::collections::BTreeMap<String, String>,
    sources: Vec<(String, String)>,
    init_events: Vec<(String, String)>,
    ticks: u64,
    tick_lines: std::collections::BTreeMap<u64, Vec<ScriptTickLine>>,
}

struct ScriptTickLine {
    field: String,
    label: String,
    raw: String,
    is_gate: bool,
    is_call: bool,
}

fn parse_script_lines(trace: &ChapterTrace) -> ParsedScriptTrace {
    let encoded = String::from_utf8(trace.encode()).expect("encoder emits UTF-8");
    let mut parsed = ParsedScriptTrace {
        header: std::collections::BTreeMap::new(),
        sources: Vec::new(),
        init_events: Vec::new(),
        ticks: trace.ticks,
        tick_lines: std::collections::BTreeMap::new(),
    };
    for line in encoded.lines() {
        let words: Vec<_> = line.split_whitespace().collect();
        match words.as_slice() {
            ["pcx-script-trace", version] => {
                parsed
                    .header
                    .insert("wire-version".into(), (*version).to_string());
            }
            [
                name @ ("chapter" | "edition" | "version" | "asset-source"),
                value,
            ] => {
                let decoded = unhex(value).unwrap_or_else(|_| (*value).to_string());
                parsed.header.insert((*name).to_string(), decoded);
            }
            ["ticks", _] => {}
            ["source", label, hash] => {
                let decoded = unhex(label).unwrap_or_else(|_| (*label).to_string());
                parsed.sources.push((decoded, (*hash).to_string()));
            }
            ["event", seq, kind, tick_word, rest @ ..] => {
                let name_hex = if *kind == "native" {
                    rest.first().copied().unwrap_or("-")
                } else {
                    rest.get(1).copied().unwrap_or("-")
                };
                let label = unhex(name_hex).unwrap_or_else(|_| name_hex.to_string());
                if *tick_word == "init" {
                    parsed.init_events.push((
                        format!("init.event[{seq}].{kind}:{label}"),
                        line.to_string(),
                    ));
                } else if let Ok(tick) = tick_word.parse::<u64>() {
                    parsed
                        .tick_lines
                        .entry(tick)
                        .or_default()
                        .push(ScriptTickLine {
                            field: format!("event[{seq}].{kind}:{label}"),
                            label,
                            raw: line.to_string(),
                            is_gate: false,
                            is_call: *kind == "call",
                        });
                }
            }
            ["gate", tick_word, gate, predicate] => {
                if let Ok(tick) = tick_word.parse::<u64>() {
                    let pred = unhex(predicate).unwrap_or_else(|_| (*predicate).to_string());
                    parsed
                        .tick_lines
                        .entry(tick)
                        .or_default()
                        .push(ScriptTickLine {
                            field: format!("gate.{gate}"),
                            label: format!("gate:{gate}:{pred}"),
                            raw: line.to_string(),
                            is_gate: true,
                            is_call: false,
                        });
                }
            }
            _ => {
                parsed
                    .init_events
                    .push(("script.other".to_string(), line.to_string()));
            }
        }
    }
    parsed
}

fn collect_script_header_diffs(
    left: &ParsedScriptTrace,
    right: &ParsedScriptTrace,
) -> Vec<crate::diff::FieldDiff> {
    let mut diffs = Vec::new();
    for field in [
        "wire-version",
        "chapter",
        "edition",
        "version",
        "asset-source",
    ] {
        let l = left.header.get(field).map_or("absent", String::as_str);
        let r = right.header.get(field).map_or("absent", String::as_str);
        if l != r {
            diffs.push(crate::diff::FieldDiff {
                field: field.to_string(),
                left: l.to_string(),
                right: r.to_string(),
            });
        }
    }
    let max_sources = left.sources.len().max(right.sources.len());
    for i in 0..max_sources {
        let l = left
            .sources
            .get(i)
            .map_or_else(|| "absent".into(), |(name, hash)| format!("{name}:{hash}"));
        let r = right
            .sources
            .get(i)
            .map_or_else(|| "absent".into(), |(name, hash)| format!("{name}:{hash}"));
        if l != r {
            diffs.push(crate::diff::FieldDiff {
                field: format!("source[{i}]"),
                left: l,
                right: r,
            });
        }
    }
    let max_init = left.init_events.len().max(right.init_events.len());
    for i in 0..max_init {
        let l = left.init_events.get(i);
        let r = right.init_events.get(i);
        if l.map(|(_, line)| line) != r.map(|(_, line)| line) {
            let field = l
                .or(r)
                .map(|(f, _)| f.clone())
                .unwrap_or_else(|| format!("init.event[{i}]"));
            diffs.push(crate::diff::FieldDiff {
                field,
                left: l.map_or("absent", |(_, line)| line.as_str()).to_string(),
                right: r.map_or("absent", |(_, line)| line.as_str()).to_string(),
            });
        }
    }
    diffs
}

fn summarize_script_tick(lines: Option<&[ScriptTickLine]>) -> String {
    const MAX_INLINE: usize = 4;
    let Some(lines) = lines.filter(|l| !l.is_empty()) else {
        return "idle".to_string();
    };
    let mut calls = 0usize;
    let mut natives = 0usize;
    let mut gates = 0usize;
    let mut labels = Vec::new();
    for entry in lines {
        if entry.is_gate {
            gates += 1;
        } else if entry.is_call {
            calls += 1;
        } else {
            natives += 1;
        }
        if labels.len() < MAX_INLINE {
            labels.push(entry.label.as_str());
        }
    }
    let suffix = if lines.len() > MAX_INLINE {
        format!(" +{}", lines.len() - MAX_INLINE)
    } else {
        String::new()
    };
    format!(
        "calls={calls} natives={natives} gates={gates} [{}{suffix}]",
        labels.join(", ")
    )
}

fn collect_script_tick_diffs(
    left: Option<&[ScriptTickLine]>,
    right: Option<&[ScriptTickLine]>,
) -> Vec<crate::diff::FieldDiff> {
    let l = left.unwrap_or(&[]);
    let r = right.unwrap_or(&[]);
    let mut diffs = Vec::new();
    for i in 0..l.len().max(r.len()) {
        let a = l.get(i);
        let b = r.get(i);
        if a.map(|x| x.raw.as_str()) != b.map(|x| x.raw.as_str()) {
            let field = a
                .or(b)
                .map(|x| x.field.clone())
                .unwrap_or_else(|| format!("entry[{i}]"));
            diffs.push(crate::diff::FieldDiff {
                field,
                left: a.map_or("absent", |x| x.raw.as_str()).to_string(),
                right: b.map_or("absent", |x| x.raw.as_str()).to_string(),
            });
        }
    }
    diffs
}

/// Produces a structured side-by-side comparison across header/source/init
/// records and ticks of two script-execution traces (`pcx-script-trace`).
///
/// Compares canonical encoded lines so NaN bit patterns, signed zero, and raw
/// string bytes are preserved identically to [`first_script_divergence`].
pub fn side_by_side_script(
    left: &ChapterTrace,
    right: &ChapterTrace,
    options: crate::diff::SideBySideOptions,
) -> crate::diff::SideBySideReport {
    use crate::diff::{
        Divergence, FieldDiff, HARD_MAX_TICKS, SideBySideReport, SideBySideRow, TickStatus,
    };
    let l = parse_script_lines(left);
    let r = parse_script_lines(right);
    let header_diffs = collect_script_header_diffs(&l, &r);
    let mut first_divergence = header_diffs.first().map(|d| Divergence {
        tick: None,
        field: d.field.clone(),
        left: d.left.clone(),
        right: d.right.clone(),
    });
    let common_ticks = l.ticks.min(r.ticks);
    let total_ticks = l.ticks.max(r.ticks);

    // Sparse active-tick scan keeps runtime proportional to events even on large tick counts.
    let mut active_common: std::collections::BTreeSet<u64> = std::collections::BTreeSet::new();
    for &t in l.tick_lines.keys().chain(r.tick_lines.keys()) {
        if t < common_ticks {
            active_common.insert(t);
        }
    }
    let mut diff_common_count = 0u64;
    let mut diff_common_map: std::collections::BTreeMap<u64, Vec<FieldDiff>> =
        std::collections::BTreeMap::new();
    for tick in active_common {
        let diffs = collect_script_tick_diffs(
            l.tick_lines.get(&tick).map(Vec::as_slice),
            r.tick_lines.get(&tick).map(Vec::as_slice),
        );
        if !diffs.is_empty() {
            diff_common_count += 1;
            if first_divergence.is_none()
                && let Some(first) = diffs.first()
            {
                first_divergence = Some(Divergence {
                    tick: Some(tick),
                    field: first.field.clone(),
                    left: first.left.clone(),
                    right: first.right.clone(),
                });
            }
            diff_common_map.insert(tick, diffs);
        }
    }
    let tail_ticks = total_ticks - common_ticks;
    if first_divergence.is_none() && tail_ticks > 0 {
        let (lv, rv) = if l.ticks > common_ticks {
            ("present", "absent")
        } else {
            ("absent", "present")
        };
        first_divergence = Some(Divergence {
            tick: Some(common_ticks),
            field: "record".to_string(),
            left: lv.to_string(),
            right: rv.to_string(),
        });
    }
    let diverging_ticks = diff_common_count + tail_ticks;
    let matching_ticks = common_ticks - diff_common_count;

    let row_cap = options.max_ticks.min(HARD_MAX_TICKS);
    let mut rows = Vec::new();
    let _ = rows.try_reserve((total_ticks as usize).min(row_cap).min(64));
    let mut truncated = false;

    if options.only_diffs {
        for (tick, diffs) in diff_common_map {
            if rows.len() >= row_cap {
                truncated = true;
                break;
            }
            rows.push(SideBySideRow {
                tick,
                status: TickStatus::Diverge,
                left: Some(summarize_script_tick(
                    l.tick_lines.get(&tick).map(Vec::as_slice),
                )),
                right: Some(summarize_script_tick(
                    r.tick_lines.get(&tick).map(Vec::as_slice),
                )),
                diffs,
            });
        }
        if !truncated && tail_ticks > 0 {
            let left_longer = l.ticks > common_ticks;
            for offset in 0..tail_ticks {
                if rows.len() >= row_cap {
                    truncated = true;
                    break;
                }
                let tick = common_ticks + offset;
                let (status, ls, rs, diffs) = if left_longer {
                    (
                        TickStatus::LeftOnly,
                        Some(summarize_script_tick(
                            l.tick_lines.get(&tick).map(Vec::as_slice),
                        )),
                        None,
                        vec![FieldDiff {
                            field: "record".to_string(),
                            left: "present".to_string(),
                            right: "absent".to_string(),
                        }],
                    )
                } else {
                    (
                        TickStatus::RightOnly,
                        None,
                        Some(summarize_script_tick(
                            r.tick_lines.get(&tick).map(Vec::as_slice),
                        )),
                        vec![FieldDiff {
                            field: "record".to_string(),
                            left: "absent".to_string(),
                            right: "present".to_string(),
                        }],
                    )
                };
                rows.push(SideBySideRow {
                    tick,
                    status,
                    left: ls,
                    right: rs,
                    diffs,
                });
            }
        }
    } else {
        for tick in 0..total_ticks {
            if rows.len() >= row_cap {
                truncated = true;
                break;
            }
            if tick < common_ticks {
                let diffs = diff_common_map.remove(&tick).unwrap_or_default();
                let status = if diffs.is_empty() {
                    TickStatus::Match
                } else {
                    TickStatus::Diverge
                };
                rows.push(SideBySideRow {
                    tick,
                    status,
                    left: Some(summarize_script_tick(
                        l.tick_lines.get(&tick).map(Vec::as_slice),
                    )),
                    right: Some(summarize_script_tick(
                        r.tick_lines.get(&tick).map(Vec::as_slice),
                    )),
                    diffs,
                });
            } else if l.ticks > common_ticks {
                rows.push(SideBySideRow {
                    tick,
                    status: TickStatus::LeftOnly,
                    left: Some(summarize_script_tick(
                        l.tick_lines.get(&tick).map(Vec::as_slice),
                    )),
                    right: None,
                    diffs: vec![FieldDiff {
                        field: "record".to_string(),
                        left: "present".to_string(),
                        right: "absent".to_string(),
                    }],
                });
            } else {
                rows.push(SideBySideRow {
                    tick,
                    status: TickStatus::RightOnly,
                    left: None,
                    right: Some(summarize_script_tick(
                        r.tick_lines.get(&tick).map(Vec::as_slice),
                    )),
                    diffs: vec![FieldDiff {
                        field: "record".to_string(),
                        left: "absent".to_string(),
                        right: "present".to_string(),
                    }],
                });
            }
        }
    }

    let identical = header_diffs.is_empty() && diverging_ticks == 0;
    SideBySideReport {
        schema: "script-execution".to_string(),
        identical,
        header_diffs,
        first_divergence,
        total_ticks,
        compared_ticks: total_ticks,
        matching_ticks,
        diverging_ticks,
        truncated,
        rows,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> ChapterTrace {
        ChapterTrace {
            chapter: "synthetic trace".into(),
            identity: AssetIdentity {
                edition: "synthetic".into(),
                version: "test".into(),
                source: "memory".into(),
            },
            sources: vec![SourceDigest {
                label: "local map".into(),
                hash: 5,
            }],
            ticks: 1,
            calls: vec![CallRecord {
                sequence: 1,
                tick: Some(0),
                phase: "entry".into(),
                function: "Entry".into(),
                result: Value::Real(f32::from_bits(0x7fc01234)),
            }],
            natives: vec![NativeRecord {
                sequence: 0,
                tick: Some(0),
                name: "Native".into(),
                args: vec![
                    Value::Str("\nα\t".into()),
                    Value::Handle(HandleId::new(std::num::NonZeroU64::new(9).unwrap())),
                    Value::Code(FunctionId(2)),
                    Value::Bool(false),
                    Value::Real(-0.0),
                ],
                result: Value::Int(-3),
            }],
            gates: vec![(0, Gate::Quest, "Observed".into())],
        }
    }
    #[test]
    fn canonical_roundtrip_preserves_all_classes_nan_bits_and_signed_zero() {
        let trace = fixture();
        let bytes = trace.encode();
        let decoded = ChapterTrace::decode(&bytes).unwrap();
        assert_eq!(bytes, decoded.encode());
        assert!(first_script_divergence(&trace, &decoded).is_none());
        let mut different = decoded;
        different.natives[0].result = Value::Int(4);
        let divergence = first_script_divergence(&trace, &different).unwrap();
        assert_eq!(divergence.tick, Some(0));
        assert_eq!(divergence.field, "script.event[0].native:Native");
    }
    #[test]
    fn byte_trace_version_preserves_full_values_and_checks_metadata() {
        let mut trace = fixture();
        let value = Value::Str(vec![0xc3, 0, 0xff].into());
        trace.natives[0].args[0] = value.clone();
        trace.calls[0].result = value.clone();
        trace.natives[0].result = value;
        let bytes = trace.encode();
        assert!(bytes.starts_with(b"pcx-script-trace 2\n"));
        let decoded = ChapterTrace::decode(&bytes).unwrap();
        assert_eq!(decoded.encode(), bytes);
        assert!(first_script_divergence(&trace, &decoded).is_none());
        let text = String::from_utf8(bytes).unwrap();
        assert!(ChapterTrace::decode(text.replacen("trace 2", "trace 1", 1).as_bytes()).is_err());
        assert!(
            ChapterTrace::decode(
                text.replacen("73796e746865746963207472616365", "ff", 1)
                    .as_bytes()
            )
            .is_err()
        );
        let valid = String::from_utf8(fixture().encode()).unwrap();
        assert!(ChapterTrace::decode(valid.replacen("trace 1", "trace 2", 1).as_bytes()).is_err());
    }
    #[test]
    fn corrupt_noncanonical_and_reordered_traces_are_refused() {
        let bytes = fixture().encode();
        let text = String::from_utf8(bytes).unwrap();
        for malformed in [
            text.replace("event 0", "event 7"),
            text.replace("host-handle:9", "host-handle:0"),
            text.replace("bool:false", "bool:maybe"),
            text.replace("event 0 native 0", "event 0 native 1"),
            text.replace("\n", "\r\n"),
            text.trim_end().to_string(),
            text.replace(
                "source 6c6f63616c206d6170 0000000000000005",
                "source 6c6f63616c206d6170 5",
            ),
        ] {
            assert!(
                ChapterTrace::decode(malformed.as_bytes()).is_err(),
                "accepted {malformed:?}"
            );
        }
    }

    #[test]
    fn side_by_side_script_preserves_bits_handles_init_and_unequal_lengths() {
        let mut a = fixture();
        a.ticks = 3;
        a.calls.push(CallRecord {
            sequence: 2,
            tick: None,
            phase: "init".into(),
            function: "main".into(),
            result: Value::Null,
        });
        let identical = side_by_side_script(&a, &a, crate::diff::SideBySideOptions::default());
        assert!(identical.identical);
        assert_eq!(identical.schema, "script-execution");
        assert_eq!(identical.total_ticks, 3);
        assert_eq!(identical.matching_ticks, 3);
        assert_eq!(identical.diverging_ticks, 0);
        assert_eq!(identical.rows[1].left.as_deref(), Some("idle"));

        // Different NaN payload bits must register as a tick-0 divergence.
        let mut b = a.clone();
        b.calls[0].result = Value::Real(f32::from_bits(0x7fc05678));
        b.ticks = 4;
        let report = side_by_side_script(&a, &b, crate::diff::SideBySideOptions::default());
        assert!(!report.identical);
        assert_eq!(report.total_ticks, 4);
        assert_eq!(report.matching_ticks, 2);
        assert_eq!(report.diverging_ticks, 2);
        assert_eq!(report.first_divergence.as_ref().unwrap().tick, Some(0));
        assert_eq!(report.rows[0].status, crate::diff::TickStatus::Diverge);
        assert_eq!(report.rows[3].status, crate::diff::TickStatus::RightOnly);
        assert!(report.rows[3].left.is_none());

        // Init-event difference lands in header_diffs with first_divergence.tick == None.
        let mut c = a.clone();
        c.calls[1].function = "other_init".into();
        let init_report = side_by_side_script(
            &a,
            &c,
            crate::diff::SideBySideOptions {
                max_ticks: 1,
                only_diffs: false,
            },
        );
        assert!(!init_report.identical);
        assert!(init_report.truncated);
        assert_eq!(init_report.rows.len(), 1);
        assert_eq!(init_report.first_divergence.as_ref().unwrap().tick, None);
        assert!(
            init_report.header_diffs[0]
                .field
                .starts_with("init.event[2]")
        );
    }
}
