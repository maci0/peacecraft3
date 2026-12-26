//! Trace comparison: the first divergence, with its tick and field.
//!
//! The `pcx-diff` CLI drives this comparison. The comparison order is:
//! header identity (version, scenario, map,
//! asset mode, seed, fix rows), then tick records in order, then the record
//! tail when one trace simply ran longer. Header identity first because two
//! traces that name different scenarios or asset modes are not comparable
//! runs; past that, the first observable difference is what the report names.
//!
//! Output is one line. `unchanged` when the traces agree, otherwise
//! `diverge tick=<n|header> field=<path> left=<v> right=<v>`. Field paths
//! index lists by position (`unit[j]` is the j-th unit of the tick's id-sorted
//! list), which stays unambiguous even when the lists differ.

use std::fmt;

use crate::trace::{TickRecord, Trace};

/// The first difference between two traces.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Divergence {
    /// The tick the difference is on, `None` for header differences.
    pub tick: Option<u64>,
    /// Field path within that scope, for example `asset-mode` or `unit[0].x`.
    pub field: String,
    pub left: String,
    pub right: String,
}

impl fmt::Display for Divergence {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let tick = match self.tick {
            Some(t) => t.to_string(),
            None => "header".to_string(),
        };
        write!(
            f,
            "diverge tick={tick} field={} left={} right={}",
            self.field, self.left, self.right
        )
    }
}

/// Reports the first difference between `left` and `right`, `None` when they agree.
pub fn first_divergence(left: &Trace, right: &Trace) -> Option<Divergence> {
    if let Some(d) = compare_header(left, right) {
        return Some(d);
    }
    let common = left.ticks.len().min(right.ticks.len());
    for i in 0..common {
        if let Some(d) = compare_tick(i as u64, &left.ticks[i], &right.ticks[i]) {
            return Some(d);
        }
    }
    if left.ticks.len() != right.ticks.len() {
        let tick = common as u64;
        let (l, r) = if left.ticks.len() > common {
            ("present", "absent")
        } else {
            ("absent", "present")
        };
        return Some(Divergence {
            tick: Some(tick),
            field: "record".to_string(),
            left: l.to_string(),
            right: r.to_string(),
        });
    }
    None
}

/// Compares one field pair and returns from the enclosing comparison function
/// on the first difference.
macro_rules! check {
    ($tick:expr, $field:expr, $left:expr, $right:expr) => {{
        let (left, right) = ($left, $right);
        if left != right {
            return Some(Divergence {
                tick: $tick,
                field: $field.to_string(),
                left,
                right,
            });
        }
    }};
}

fn compare_header(left: &Trace, right: &Trace) -> Option<Divergence> {
    let (l, r) = (&left.header, &right.header);
    check!(
        None,
        "version",
        l.format_version.to_string(),
        r.format_version.to_string()
    );
    check!(None, "scenario", l.scenario.clone(), r.scenario.clone());
    check!(None, "map", l.map.clone(), r.map.clone());
    check!(
        None,
        "asset-mode",
        l.asset_mode.as_str().to_string(),
        r.asset_mode.as_str().to_string()
    );
    check!(None, "seed", l.seed.to_string(), r.seed.to_string());
    let common = l.fix_rows.len().min(r.fix_rows.len());
    for i in 0..common {
        check!(
            None,
            format!("fix[{i}]"),
            format!(
                "{}.{}",
                l.fix_rows[i].disposition.as_str(),
                l.fix_rows[i].id
            ),
            format!(
                "{}.{}",
                r.fix_rows[i].disposition.as_str(),
                r.fix_rows[i].id
            )
        );
    }
    if l.fix_rows.len() != r.fix_rows.len() {
        let i = common;
        // A configuration row is named in full: "one side has no fix[0]" is
        // useless without knowing which row the other side activated.
        let extra = if l.fix_rows.len() > common {
            &l.fix_rows[i]
        } else {
            &r.fix_rows[i]
        };
        let token = format!("{}.{}", extra.disposition.as_str(), extra.id);
        let (left, right) = if l.fix_rows.len() > common {
            (token.as_str(), "absent")
        } else {
            ("absent", token.as_str())
        };
        return Some(Divergence {
            tick: None,
            field: format!("fix[{i}]"),
            left: left.to_string(),
            right: right.to_string(),
        });
    }
    None
}

fn compare_tick(tick: u64, left: &TickRecord, right: &TickRecord) -> Option<Divergence> {
    check!(
        Some(tick),
        "tick",
        left.tick.to_string(),
        right.tick.to_string()
    );

    let mut common = left.units.len().min(right.units.len());
    for i in 0..common {
        let (a, b) = (&left.units[i], &right.units[i]);
        check!(
            Some(tick),
            format!("unit[{i}].id"),
            a.id.to_string(),
            b.id.to_string()
        );
        check!(
            Some(tick),
            format!("unit[{i}].owner"),
            a.owner.to_string(),
            b.owner.to_string()
        );
        check!(
            Some(tick),
            format!("unit[{i}].x"),
            a.x.to_string(),
            b.x.to_string()
        );
        check!(
            Some(tick),
            format!("unit[{i}].y"),
            a.y.to_string(),
            b.y.to_string()
        );
        check!(
            Some(tick),
            format!("unit[{i}].target"),
            fmt_target(&a.target),
            fmt_target(&b.target)
        );
    }
    if let Some(d) = list_tail(tick, "unit", left.units.len(), right.units.len(), common) {
        return Some(d);
    }

    common = left.rng_draws.len().min(right.rng_draws.len());
    for i in 0..common {
        let (a, b) = (&left.rng_draws[i], &right.rng_draws[i]);
        check!(
            Some(tick),
            format!("rng[{i}].index"),
            a.index.to_string(),
            b.index.to_string()
        );
        check!(
            Some(tick),
            format!("rng[{i}].value"),
            format!("{:#018x}", a.value),
            format!("{:#018x}", b.value)
        );
    }
    if let Some(d) = list_tail(
        tick,
        "rng",
        left.rng_draws.len(),
        right.rng_draws.len(),
        common,
    ) {
        return Some(d);
    }

    common = left.timers.len().min(right.timers.len());
    for i in 0..common {
        let (a, b) = (&left.timers[i], &right.timers[i]);
        check!(
            Some(tick),
            format!("timer[{i}].seq"),
            a.seq.to_string(),
            b.seq.to_string()
        );
        check!(
            Some(tick),
            format!("timer[{i}].kind"),
            a.kind.as_str().to_string(),
            b.kind.as_str().to_string()
        );
        check!(
            Some(tick),
            format!("timer[{i}].name"),
            a.name.clone(),
            b.name.clone()
        );
    }
    if let Some(d) = list_tail(tick, "timer", left.timers.len(), right.timers.len(), common) {
        return Some(d);
    }
    None
}

/// Reports the first element one side has and the other lacks, if any.
fn list_tail(
    tick: u64,
    kind: &str,
    left_len: usize,
    right_len: usize,
    common: usize,
) -> Option<Divergence> {
    if left_len == right_len {
        return None;
    }
    let (left, right) = if left_len > common {
        ("present", "absent")
    } else {
        ("absent", "present")
    };
    Some(Divergence {
        tick: Some(tick),
        field: format!("{kind}[{common}]"),
        left: left.to_string(),
        right: right.to_string(),
    })
}

fn fmt_target(target: &Option<(i32, i32)>) -> String {
    match target {
        Some((x, y)) => format!("{x},{y}"),
        None => "absent".to_string(),
    }
}

/// Default cap on emitted rows in a side-by-side tick report.
pub const DEFAULT_MAX_TICKS: usize = 1024;

/// Hard upper bound on emitted rows in a side-by-side tick report.
pub const HARD_MAX_TICKS: usize = 100_000;

/// One differing field between left and right at header or tick scope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldDiff {
    pub field: String,
    pub left: String,
    pub right: String,
}

impl FieldDiff {
    pub(crate) fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "field": self.field,
            "left": self.left,
            "right": self.right,
        })
    }
}

/// Per-tick comparison status for side-by-side reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TickStatus {
    Match,
    Diverge,
    LeftOnly,
    RightOnly,
}

impl TickStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            TickStatus::Match => "match",
            TickStatus::Diverge => "diverge",
            TickStatus::LeftOnly => "left_only",
            TickStatus::RightOnly => "right_only",
        }
    }
}

/// One row of a side-by-side tick-by-tick comparison report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SideBySideRow {
    pub tick: u64,
    pub status: TickStatus,
    pub left: Option<String>,
    pub right: Option<String>,
    pub diffs: Vec<FieldDiff>,
}

impl SideBySideRow {
    pub(crate) fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "tick": self.tick,
            "status": self.status.as_str(),
            "left": self.left,
            "right": self.right,
            "diffs": self.diffs.iter().map(FieldDiff::to_json).collect::<Vec<_>>(),
        })
    }
}

/// Options controlling row emission in a side-by-side report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SideBySideOptions {
    pub max_ticks: usize,
    pub only_diffs: bool,
}

impl Default for SideBySideOptions {
    fn default() -> Self {
        Self {
            max_ticks: DEFAULT_MAX_TICKS,
            only_diffs: false,
        }
    }
}

/// Structured side-by-side comparison report shared across unit-state and
/// script-execution traces.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SideBySideReport {
    pub schema: String,
    pub identical: bool,
    pub header_diffs: Vec<FieldDiff>,
    pub first_divergence: Option<Divergence>,
    pub total_ticks: u64,
    pub compared_ticks: u64,
    pub matching_ticks: u64,
    pub diverging_ticks: u64,
    pub truncated: bool,
    pub rows: Vec<SideBySideRow>,
}

impl SideBySideReport {
    /// Serializes the report to the shared JSON contract consumed by
    /// `reference.py tick-compare --side-by-side-json`.
    pub fn to_json(&self) -> serde_json::Value {
        let first_divergence = self.first_divergence.as_ref().map(|d| {
            serde_json::json!({
                "tick": d.tick,
                "field": d.field,
                "left": d.left,
                "right": d.right,
            })
        });
        serde_json::json!({
            "schema": self.schema,
            "identical": self.identical,
            "header_diffs": self.header_diffs.iter().map(FieldDiff::to_json).collect::<Vec<_>>(),
            "first_divergence": first_divergence,
            "total_ticks": self.total_ticks,
            "compared_ticks": self.compared_ticks,
            "matching_ticks": self.matching_ticks,
            "diverging_ticks": self.diverging_ticks,
            "truncated": self.truncated,
            "rows": self.rows.iter().map(SideBySideRow::to_json).collect::<Vec<_>>(),
        })
    }

    /// Renders a human-readable side-by-side summary table.
    pub fn to_text(&self) -> String {
        use std::fmt::Write as _;
        let mut out = String::new();
        let verdict = if self.identical {
            "identical"
        } else {
            "diverged"
        };
        let _ = writeln!(
            out,
            "schema={} status={} total_ticks={} compared_ticks={} matching_ticks={} diverging_ticks={} truncated={}",
            self.schema,
            verdict,
            self.total_ticks,
            self.compared_ticks,
            self.matching_ticks,
            self.diverging_ticks,
            self.truncated
        );
        if let Some(d) = &self.first_divergence {
            let _ = writeln!(out, "first_divergence: {d}");
        }
        for d in &self.header_diffs {
            let _ = writeln!(
                out,
                "  header {} left={} right={}",
                d.field, d.left, d.right
            );
        }
        if !self.rows.is_empty() {
            let _ = writeln!(out, "tick | status | left | right");
            for row in &self.rows {
                let left = row.left.as_deref().unwrap_or("-");
                let right = row.right.as_deref().unwrap_or("-");
                let _ = writeln!(
                    out,
                    "{} | {} | {} | {}",
                    row.tick,
                    row.status.as_str(),
                    left,
                    right
                );
                for d in &row.diffs {
                    let _ = writeln!(
                        out,
                        "    diff {} left={} right={}",
                        d.field, d.left, d.right
                    );
                }
            }
        }
        out
    }
}

/// Produces a structured side-by-side comparison across all header fields and
/// ticks of two unit-state traces.
pub fn side_by_side(left: &Trace, right: &Trace, options: SideBySideOptions) -> SideBySideReport {
    let header_diffs = collect_header_diffs(left, right);
    let mut first_divergence = header_diffs.first().map(|d| Divergence {
        tick: None,
        field: d.field.clone(),
        left: d.left.clone(),
        right: d.right.clone(),
    });
    let total_ticks = left.ticks.len().max(right.ticks.len()) as u64;
    let row_cap = options.max_ticks.min(HARD_MAX_TICKS);
    let mut matching_ticks = 0u64;
    let mut diverging_ticks = 0u64;
    let mut truncated = false;
    let mut rows = Vec::new();
    let reserve_hint = (total_ticks as usize).min(row_cap).min(64);
    let _ = rows.try_reserve(reserve_hint);

    for i in 0..left.ticks.len().max(right.ticks.len()) {
        let tick = i as u64;
        let (status, left_summary, right_summary, diffs) =
            match (left.ticks.get(i), right.ticks.get(i)) {
                (Some(l), Some(r)) => {
                    let diffs = collect_tick_diffs(l, r);
                    let status = if diffs.is_empty() {
                        TickStatus::Match
                    } else {
                        TickStatus::Diverge
                    };
                    (
                        status,
                        Some(summarize_unit_tick(l)),
                        Some(summarize_unit_tick(r)),
                        diffs,
                    )
                }
                (Some(l), None) => (
                    TickStatus::LeftOnly,
                    Some(summarize_unit_tick(l)),
                    None,
                    vec![FieldDiff {
                        field: "record".to_string(),
                        left: "present".to_string(),
                        right: "absent".to_string(),
                    }],
                ),
                (None, Some(r)) => (
                    TickStatus::RightOnly,
                    None,
                    Some(summarize_unit_tick(r)),
                    vec![FieldDiff {
                        field: "record".to_string(),
                        left: "absent".to_string(),
                        right: "present".to_string(),
                    }],
                ),
                (None, None) => unreachable!("i < max(len_l, len_r)"),
            };
        if status == TickStatus::Match {
            matching_ticks += 1;
        } else {
            diverging_ticks += 1;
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
        }
        let include = !options.only_diffs || status != TickStatus::Match;
        if include {
            if rows.len() < row_cap {
                rows.push(SideBySideRow {
                    tick,
                    status,
                    left: left_summary,
                    right: right_summary,
                    diffs,
                });
            } else {
                truncated = true;
            }
        }
    }

    let identical = header_diffs.is_empty() && diverging_ticks == 0;
    SideBySideReport {
        schema: "unit-state".to_string(),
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

fn push_diff(out: &mut Vec<FieldDiff>, field: impl Into<String>, left: String, right: String) {
    if left != right {
        out.push(FieldDiff {
            field: field.into(),
            left,
            right,
        });
    }
}

fn collect_header_diffs(left: &Trace, right: &Trace) -> Vec<FieldDiff> {
    let mut diffs = Vec::new();
    let (l, r) = (&left.header, &right.header);
    push_diff(
        &mut diffs,
        "version",
        l.format_version.to_string(),
        r.format_version.to_string(),
    );
    push_diff(
        &mut diffs,
        "scenario",
        l.scenario.clone(),
        r.scenario.clone(),
    );
    push_diff(&mut diffs, "map", l.map.clone(), r.map.clone());
    push_diff(
        &mut diffs,
        "asset-mode",
        l.asset_mode.as_str().to_string(),
        r.asset_mode.as_str().to_string(),
    );
    push_diff(&mut diffs, "seed", l.seed.to_string(), r.seed.to_string());
    let max_fix = l.fix_rows.len().max(r.fix_rows.len());
    for i in 0..max_fix {
        let lv = l.fix_rows.get(i).map_or_else(
            || "absent".to_string(),
            |row| format!("{}.{}", row.disposition.as_str(), row.id),
        );
        let rv = r.fix_rows.get(i).map_or_else(
            || "absent".to_string(),
            |row| format!("{}.{}", row.disposition.as_str(), row.id),
        );
        push_diff(&mut diffs, format!("fix[{i}]"), lv, rv);
    }
    diffs
}

fn collect_tick_diffs(left: &TickRecord, right: &TickRecord) -> Vec<FieldDiff> {
    let mut diffs = Vec::new();
    push_diff(
        &mut diffs,
        "tick",
        left.tick.to_string(),
        right.tick.to_string(),
    );
    let common_units = left.units.len().min(right.units.len());
    for i in 0..common_units {
        let (a, b) = (&left.units[i], &right.units[i]);
        push_diff(
            &mut diffs,
            format!("unit[{i}].id"),
            a.id.to_string(),
            b.id.to_string(),
        );
        push_diff(
            &mut diffs,
            format!("unit[{i}].owner"),
            a.owner.to_string(),
            b.owner.to_string(),
        );
        push_diff(
            &mut diffs,
            format!("unit[{i}].x"),
            a.x.to_string(),
            b.x.to_string(),
        );
        push_diff(
            &mut diffs,
            format!("unit[{i}].y"),
            a.y.to_string(),
            b.y.to_string(),
        );
        push_diff(
            &mut diffs,
            format!("unit[{i}].target"),
            fmt_target(&a.target),
            fmt_target(&b.target),
        );
    }
    push_list_tail_diffs(&mut diffs, "unit", left.units.len(), right.units.len());

    let common_rng = left.rng_draws.len().min(right.rng_draws.len());
    for i in 0..common_rng {
        let (a, b) = (&left.rng_draws[i], &right.rng_draws[i]);
        push_diff(
            &mut diffs,
            format!("rng[{i}].index"),
            a.index.to_string(),
            b.index.to_string(),
        );
        push_diff(
            &mut diffs,
            format!("rng[{i}].value"),
            format!("{:#018x}", a.value),
            format!("{:#018x}", b.value),
        );
    }
    push_list_tail_diffs(
        &mut diffs,
        "rng",
        left.rng_draws.len(),
        right.rng_draws.len(),
    );

    let common_timers = left.timers.len().min(right.timers.len());
    for i in 0..common_timers {
        let (a, b) = (&left.timers[i], &right.timers[i]);
        push_diff(
            &mut diffs,
            format!("timer[{i}].seq"),
            a.seq.to_string(),
            b.seq.to_string(),
        );
        push_diff(
            &mut diffs,
            format!("timer[{i}].kind"),
            a.kind.as_str().to_string(),
            b.kind.as_str().to_string(),
        );
        push_diff(
            &mut diffs,
            format!("timer[{i}].name"),
            a.name.clone(),
            b.name.clone(),
        );
    }
    push_list_tail_diffs(&mut diffs, "timer", left.timers.len(), right.timers.len());
    diffs
}

fn push_list_tail_diffs(diffs: &mut Vec<FieldDiff>, kind: &str, left_len: usize, right_len: usize) {
    let common = left_len.min(right_len);
    for i in common..left_len.max(right_len) {
        let (left, right) = if i < left_len {
            ("present", "absent")
        } else {
            ("absent", "present")
        };
        diffs.push(FieldDiff {
            field: format!("{kind}[{i}]"),
            left: left.to_string(),
            right: right.to_string(),
        });
    }
}

fn summarize_unit_tick(record: &TickRecord) -> String {
    const MAX_INLINE_UNITS: usize = 4;
    let mut parts = Vec::new();
    for u in record.units.iter().take(MAX_INLINE_UNITS) {
        let order = match u.target {
            Some((tx, ty)) => format!("->({tx},{ty})"),
            None => "->idle".to_string(),
        };
        parts.push(format!("u{}:({},{}){order}", u.id, u.x, u.y));
    }
    if record.units.len() > MAX_INLINE_UNITS {
        parts.push(format!("+{}", record.units.len() - MAX_INLINE_UNITS));
    }
    let unit_list = if parts.is_empty() {
        String::new()
    } else {
        format!(" [{}]", parts.join(" "))
    };
    format!(
        "units={}{unit_list} rng={} timers={}",
        record.units.len(),
        record.rng_draws.len(),
        record.timers.len()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runner::run;
    use crate::scenario::{smoke, smoke_config};
    use crate::trace::{AssetMode, FixDisposition, FixRow, Trace, TraceHeader};

    fn diverges(left: &Trace, right: &Trace) -> Divergence {
        first_divergence(left, right).expect("a divergence was expected")
    }

    #[test]
    fn identical_traces_are_unchanged() {
        let a = run(&smoke(), &smoke_config()).unwrap();
        let b = run(&smoke(), &smoke_config()).unwrap();
        assert_eq!(first_divergence(&a, &b), None);
    }

    #[test]
    fn a_different_asset_mode_is_reported_from_the_header() {
        let a = run(&smoke(), &smoke_config()).unwrap();
        let config = crate::scenario::RunConfig {
            asset_mode: AssetMode::Reforged,
            ..smoke_config()
        };
        let b = run(&smoke(), &config).unwrap();
        let divergence = diverges(&a, &b);
        assert_eq!(divergence.tick, None);
        assert_eq!(divergence.field, "asset-mode");
        assert_eq!(divergence.left, "vanilla");
        assert_eq!(divergence.right, "reforged");
        assert_ne!(
            a.canonical_hash(),
            b.canonical_hash(),
            "a vanilla run must never hash like a reforged one"
        );
    }

    #[test]
    fn a_fix_ledger_difference_is_reported() {
        let a = run(&smoke(), &smoke_config()).unwrap();
        let config = crate::scenario::RunConfig {
            fix_rows: vec![FixRow {
                id: "fix.armor-spread".to_string(),
                disposition: FixDisposition::Adopt,
            }],
            ..smoke_config()
        };
        let b = run(&smoke(), &config).unwrap();
        let divergence = diverges(&a, &b);
        assert_eq!(divergence.tick, None);
        assert_eq!(divergence.field, "fix[0]");
        assert_eq!(divergence.left, "absent");
        assert_eq!(divergence.right, "adopt.fix.armor-spread");
    }

    #[test]
    fn a_longer_run_reports_the_first_missing_record() {
        let mut scenario = smoke();
        scenario.ticks = 50;
        let short = run(&scenario, &smoke_config()).unwrap();
        let long = run(&smoke(), &smoke_config()).unwrap();
        let divergence = diverges(&short, &long);
        assert_eq!(divergence.tick, Some(50));
        assert_eq!(divergence.field, "record");
        assert_eq!(divergence.left, "absent");
        assert_eq!(divergence.right, "present");
    }

    #[test]
    fn the_report_is_one_line() {
        let a = run(&smoke(), &smoke_config()).unwrap();
        let mut b = a.clone();
        b.header = TraceHeader {
            asset_mode: AssetMode::Hd,
            ..a.header.clone()
        };
        let line = diverges(&a, &b).to_string();
        assert_eq!(
            line,
            "diverge tick=header field=asset-mode left=vanilla right=hd"
        );
    }

    #[test]
    fn side_by_side_json_contract_and_counts_are_exact() {
        let a = run(&smoke(), &smoke_config()).unwrap();
        let report = side_by_side(&a, &a, SideBySideOptions::default());
        assert!(report.identical);
        assert!(report.header_diffs.is_empty());
        assert_eq!(report.first_divergence, None);
        assert_eq!(report.total_ticks, a.ticks.len() as u64);
        assert_eq!(report.compared_ticks, report.total_ticks);
        assert_eq!(report.matching_ticks, report.total_ticks);
        assert_eq!(report.diverging_ticks, 0);
        assert!(!report.truncated);
        let json = report.to_json();
        assert_eq!(json["schema"], "unit-state");
        assert_eq!(json["identical"], true);
        assert!(json["first_divergence"].is_null());
        assert_eq!(json["rows"][0]["status"], "match");
        assert!(json["rows"][0]["left"].is_string());
        assert!(json["rows"][0]["right"].is_string());
        assert_eq!(json["rows"][0]["diffs"], serde_json::json!([]));

        // Header-only divergence keeps first_divergence.tick == null.
        let mut header_diff = a.clone();
        header_diff.header.seed = 424242;
        let header_report = side_by_side(&a, &header_diff, SideBySideOptions::default());
        assert!(!header_report.identical);
        assert_eq!(header_report.diverging_ticks, 0);
        assert_eq!(header_report.first_divergence.as_ref().unwrap().tick, None);
        assert_eq!(
            header_report.first_divergence.as_ref().unwrap().field,
            "seed"
        );
        assert!(header_report.to_json()["first_divergence"]["tick"].is_null());

        // Per-tick multi-field diff + unequal tail + only_diffs + truncation.
        let mut b = a.clone();
        b.ticks[2].units[0].x += 5;
        b.ticks[2].units[0].y -= 3;
        b.ticks.pop();
        let filtered = side_by_side(
            &a,
            &b,
            SideBySideOptions {
                max_ticks: 1,
                only_diffs: true,
            },
        );
        assert!(!filtered.identical);
        assert_eq!(filtered.total_ticks, a.ticks.len() as u64);
        assert_eq!(filtered.diverging_ticks, 2);
        assert_eq!(filtered.matching_ticks, filtered.total_ticks - 2);
        assert!(filtered.truncated);
        assert_eq!(filtered.rows.len(), 1);
        assert_eq!(filtered.rows[0].tick, 2);
        assert_eq!(filtered.rows[0].status, TickStatus::Diverge);
        assert_eq!(filtered.rows[0].diffs.len(), 2);

        let full = side_by_side(&a, &b, SideBySideOptions::default());
        assert!(!full.truncated);
        let tail = full.rows.last().unwrap();
        assert_eq!(tail.status, TickStatus::LeftOnly);
        assert!(tail.left.is_some());
        assert!(tail.right.is_none());
    }
}
